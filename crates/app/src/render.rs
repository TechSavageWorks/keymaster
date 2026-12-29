//! Draws the scene into a texture the interface shows.

use bytemuck::{Pod, Zeroable};
use eframe::egui;
use eframe::egui_wgpu::{wgpu, RenderState};
use keymaster_core::color::{rgb, Coat, Ink, BARE};
use keymaster_core::glam::{DMat4, DVec3};
use keymaster_core::mesh::{TriMesh, NONE};
use rayon_lite::par_chunks;
use std::sync::Arc;
use wgpu::util::DeviceExt;

/// Small stand-in so the app doesn't need its own thread pool dependency.
mod rayon_lite {
    pub fn par_chunks<T: Send>(out: &mut [T], size: usize, f: impl Fn(usize, &mut [T]) + Sync) {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
        let per = (out.len() / size).div_ceil(threads).max(1024);
        std::thread::scope(|s| {
            for (i, c) in out.chunks_mut(per * size).enumerate() {
                let f = &f;
                s.spawn(move || c.chunks_mut(size).enumerate().for_each(|(k, c)| f(i * per + k, c)));
            }
        });
    }
}

const SAMPLES: u32 = 4;
const COLOR: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth24PlusStencil8;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct FrameData {
    clip: [f32; 16],
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    view: [f32; 4],
    cut: [f32; 4],
    mid: [f32; 4],
    aim: [f32; 4],
    warn: [f32; 4],
    lasso: [[f32; 4]; LASSO / 2],
}

/// Most corners of a frame being drawn that the graphics card is told about.
pub const LASSO: usize = 128;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ItemData {
    move_by: [f32; 4],
    color: [f32; 4],
    paint: [f32; 4],
    look: [f32; 4],
    until: [f32; 4],
    act: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct Corner {
    p: [f32; 3],
    n: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Line {
    pub a: [f32; 3],
    pub b: [f32; 3],
    pub color: [f32; 4],
    pub width: f32,
}

impl Line {
    pub fn new(a: DVec3, b: DVec3, color: egui::Color32, width: f32) -> Line {
        Line { a: a.as_vec3().to_array(), b: b.as_vec3().to_array(), color: rgba(color), width }
    }
}

pub fn rgba(c: egui::Color32) -> [f32; 4] {
    c.to_srgba_unmultiplied().map(|x| x as f32 / 255.0)
}

/// Mesh on the graphics card.
pub struct GpuMesh {
    corners: wgpu::Buffer,
    paint: wgpu::Buffer,
    /// Colors of the model itself. See-through where it has none.
    tint: wgpu::Buffer,
    count: u32,
    /// The coat `tint` was filled from.
    pub coat: Option<Arc<Coat>>,
}

/// One thing to draw.
pub struct Item<'a> {
    pub mesh: &'a GpuMesh,
    pub offset: DVec3,
    pub color: [f32; 4],
    /// Color of painted triangles.
    pub paint: [f32; 4],
    /// How strongly the whole mesh takes the highlight color, 0 to 1. Below zero, its own color
    /// without shadows.
    pub glow: f32,
    pub kind: ItemKind,
    /// Color the triangles a part is cut at only up to this plane: its normal, toward the color, and
    /// distance. With no normal, painted triangles aren't colored at all.
    pub until: Option<(DVec3, f64)>,
    pub act: Act,
    /// How strongly the model's own colors show, 0 to 1.
    pub tint: f32,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Act {
    Still,
    /// The frame being drawn picks from it.
    Framed,
    /// Drawn over something else, and only where it is painted.
    Over,
    /// Faces of something else in another color: never seen from behind.
    Faces,
}

#[derive(Clone, Copy, PartialEq)]
pub enum ItemKind {
    Part,
    /// A key, which stays solid when parts are see-through.
    Key,
    /// A key already built into a part: only shown when looking inside.
    Inner,
}

pub struct View {
    pub clip: DMat4,
    pub eye: DVec3,
    pub right: DVec3,
    pub up: DVec3,
    pub size: [u32; 2],
    pub scale: f32,
    pub sky: [[f32; 4]; 2],
    pub see_through: bool,
    /// Whether lines behind something show as pale dashes.
    pub behind: bool,
    /// Shows the edges of the triangles.
    pub wire: bool,
    /// Hides everything beyond a plane, given by its normal and distance.
    pub cut: Option<(DVec3, f64)>,
    /// Middle and half size of everything shown.
    pub mid: (DVec3, f64),
    /// Colors of what is pointed at, to paint and to erase, and whether it is erasing.
    pub aim: ([[f32; 4]; 2], bool),
    /// Corners of the frame being drawn, in pixels.
    pub lasso: Vec<[f32; 2]>,
}

struct Target {
    size: [u32; 2],
    msaa: wgpu::TextureView,
    depth: wgpu::TextureView,
    out: wgpu::Texture,
    id: egui::TextureId,
}

pub struct Renderer {
    rs: RenderState,
    solid: wgpu::RenderPipeline,
    glass: wgpu::RenderPipeline,
    lamp: wgpu::RenderPipeline,
    /// Marks the nearest skin, so see-through parts don't show every fold behind it.
    skin: wgpu::RenderPipeline,
    /// Counts the way in and out of a solid; what is left over is inside at the cut.
    count: wgpu::RenderPipeline,
    cap: wgpu::RenderPipeline,
    line: wgpu::RenderPipeline,
    ghost_line: wgpu::RenderPipeline,
    sky: wgpu::RenderPipeline,
    frame: wgpu::Buffer,
    frame_group: wgpu::BindGroup,
    item_layout: wgpu::BindGroupLayout,
    target: Option<Target>,
    stride: u32,
}

/// For every triangle: the area of the flat side it belongs to.
fn sides(unit: &[DVec3], cross: &[DVec3], nb: &[[u32; 3]]) -> Vec<f64> {
    let mut out = vec![0.0; unit.len()];
    let mut seen = vec![false; unit.len()];
    let mut list: Vec<usize> = Vec::new();
    for s in 0..unit.len() {
        if seen[s] {
            continue;
        }
        seen[s] = true;
        list.clear();
        list.push(s);
        let (mut i, mut area) = (0, 0.0);
        while i < list.len() {
            let t = list[i];
            i += 1;
            area += cross[t].length();
            for &o in nb[t].iter().filter(|o| **o != NONE) {
                // Against the first one, so it doesn't creep round a curve.
                if !seen[o as usize] && unit[o as usize].dot(unit[s]) > 0.99998 {
                    seen[o as usize] = true;
                    list.push(o as usize);
                }
            }
        }
        list.iter().for_each(|&t| out[t] = area);
    }
    out
}

impl Renderer {
    pub fn new(rs: &RenderState) -> Renderer {
        let d = &rs.device;
        let shader = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scene"),
            source: wgpu::ShaderSource::Wgsl(include_str!("scene.wgsl").into()),
        });
        let layout = |dynamic: bool| {
            d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: dynamic,
                        min_binding_size: None,
                    },
                    count: None,
                }],
            })
        };
        let (frame_layout, item_layout) = (layout(false), layout(true));
        let both = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&frame_layout), Some(&item_layout)],
            immediate_size: 0,
        });
        let corner = wgpu::VertexBufferLayout {
            array_stride: 24,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
        };
        let paint = wgpu::VertexBufferLayout {
            array_stride: 4,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![2 => Float32],
        };
        let tint = wgpu::VertexBufferLayout {
            array_stride: 4,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![4 => Unorm8x4],
        };
        let seg = wgpu::VertexBufferLayout {
            array_stride: 44,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4, 3 => Float32],
        };
        let make = |vs: &str, fs: &str, buffers: &[Option<wgpu::VertexBufferLayout>], strip: bool, write: bool, cmp: wgpu::CompareFunction, stencil: wgpu::StencilState| {
            d.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vs),
                layout: Some(&both),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology: if strip { wgpu::PrimitiveTopology::TriangleStrip } else { wgpu::PrimitiveTopology::TriangleList },
                    ..Default::default()
                },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(cmp),
                    stencil,
                    bias: Default::default(),
                }),
                multisample: wgpu::MultisampleState { count: SAMPLES, ..Default::default() },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fs),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR,
                        blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                        write_mask: if fs == "mark_fs" { wgpu::ColorWrites::empty() } else { wgpu::ColorWrites::ALL },
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        use wgpu::CompareFunction::{Always, Greater, LessEqual, NotEqual};
        use wgpu::StencilOperation::{DecrementWrap, IncrementWrap, Keep, Zero};
        let off = wgpu::StencilState::default;
        let sides = |front: wgpu::StencilFaceState, back| wgpu::StencilState { front, back, read_mask: 0xff, write_mask: 0xff };
        let tally = |pass_op| wgpu::StencilFaceState { compare: Always, fail_op: Keep, depth_fail_op: Keep, pass_op };
        // Drawing the cap also clears the count for the next part.
        let used = wgpu::StencilFaceState { compare: NotEqual, fail_op: Keep, depth_fail_op: Zero, pass_op: Zero };
        let frame = d.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: std::mem::size_of::<FrameData>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let frame_group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &frame_layout,
            entries: &[wgpu::BindGroupEntry { binding: 0, resource: frame.as_entire_binding() }],
        });
        let mesh_bufs = [Some(corner), Some(paint), Some(tint)];
        Renderer {
            solid: make("mesh_vs", "mesh_fs", &mesh_bufs, false, true, LessEqual, off()),
            glass: make("mesh_vs", "glass_fs", &mesh_bufs, false, false, LessEqual, off()),
            lamp: make("mesh_vs", "lamp_fs", &mesh_bufs, false, false, Greater, off()),
            skin: make("mesh_vs", "mark_fs", &mesh_bufs, false, true, LessEqual, off()),
            count: make("mesh_vs", "mark_fs", &mesh_bufs, false, false, Always, sides(tally(DecrementWrap), tally(IncrementWrap))),
            cap: make("cap_vs", "cap_fs", &[], true, true, LessEqual, sides(used, used)),
            line: make("line_vs", "line_fs", &[Some(seg.clone())], true, false, LessEqual, off()),
            ghost_line: make("line_vs", "ghost_fs", &[Some(seg)], true, false, Greater, off()),
            sky: make("sky_vs", "sky_fs", &[], false, false, Always, off()),
            stride: d.limits().min_uniform_buffer_offset_alignment.max(std::mem::size_of::<ItemData>() as u32),
            rs: rs.clone(),
            frame,
            frame_group,
            item_layout,
            target: None,
        }
    }

    /// Uploads a mesh, smoothing across edges flatter than 30 degrees. A flat side keeps one shade
    /// all over, whatever small triangles lie along its edge.
    pub fn upload(&self, m: &TriMesh, nb: Option<&[[u32; 3]]>) -> GpuMesh {
        let own;
        let nb = match nb {
            Some(n) => n,
            None => {
                own = m.neighbors();
                &own
            }
        };
        let mut cross = vec![DVec3::ZERO; m.t.len()];
        par_chunks(&mut cross, 1, |i, c| c[0] = m.cross(i));
        let unit: Vec<DVec3> = cross.iter().map(|c| c.normalize_or_zero()).collect();
        let side = sides(&unit, &cross, nb);
        let crease = |a: usize, b: usize| {
            let dot = unit[a].dot(unit[b]);
            dot < 0.866 || dot < 0.998 && side[a].max(side[b]) > side[a].min(side[b]) * 12.0
        };
        let mut data = vec![Corner::default(); m.t.len() * 3];
        par_chunks(&mut data, 3, |i, out| {
            for k in 0..3 {
                let v = m.t[i][k];
                let mut n = cross[i];
                // Walk the fan both ways until a crease or the start.
                for dir in [0usize, 1] {
                    let (mut t, mut prev) = (i, i);
                    for _ in 0..24 {
                        let Some(c) = m.t[t].iter().position(|&x| x == v) else { break };
                        let next = nb[t][if dir == 0 { c } else { (c + 2) % 3 }];
                        if next == NONE || next as usize == i || next as usize == prev {
                            break;
                        }
                        prev = t;
                        t = next as usize;
                        if crease(i, t) {
                            break;
                        }
                        n += cross[t];
                    }
                }
                let n = n.normalize_or(DVec3::Z).as_vec3().to_array();
                out[k] = Corner { p: m.v[v as usize].as_vec3().to_array(), n };
            }
        });
        let d = &self.rs.device;
        let empty = [Corner::default(); 3];
        let data = if data.is_empty() { &empty[..] } else { &data };
        GpuMesh {
            corners: d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("corners"),
                contents: bytemuck::cast_slice(data),
                usage: wgpu::BufferUsages::VERTEX,
            }),
            paint: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("paint"),
                size: data.len() as u64 * 4,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            tint: d.create_buffer(&wgpu::BufferDescriptor {
                label: Some("tint"),
                size: data.len() as u64 * 4,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            }),
            count: m.t.len() as u32 * 3,
            coat: None,
        }
    }

    /// Gives a mesh the colors of its triangles.
    pub fn tint(&self, g: &GpuMesh, inks: &[Ink]) {
        let mut data = vec![[0u8; 4]; inks.len() * 3];
        par_chunks(&mut data, 3, |i, out| {
            let [r, g, b] = rgb(inks[i]);
            out.fill([r, g, b, if inks[i] == BARE { 0 } else { 255 }]);
        });
        if data.len() == g.count as usize {
            self.rs.queue.write_buffer(&g.tint, 0, bytemuck::cast_slice(&data));
        }
    }

    /// Colors all triangles, those in `edge` only as far as they are inside.
    pub fn paint_all(&self, g: &GpuMesh, on: &[bool], edge: &[(usize, [f32; 3])], marked: &[usize], over: &[usize]) {
        let mut data: Vec<f32> = on.iter().flat_map(|&o| [o as u8 as f32; 3]).collect();
        // Told apart in the shader.
        edge.iter().for_each(|(t, f)| data[t * 3..t * 3 + 3].copy_from_slice(&f.map(|f| 7.0 + f)));
        marked.iter().for_each(|&t| data[t * 3..t * 3 + 3].fill(2.0));
        over.iter().for_each(|&t| data[t * 3..t * 3 + 3].fill(if on[t] { 4.0 } else { 3.0 }));
        self.rs.queue.write_buffer(&g.paint, 0, bytemuck::cast_slice(&data));
    }

    /// Colors a part: all of its triangles whole, but those it is cut at only up to the plane.
    pub fn paint_part(&self, g: &GpuMesh, on: &[bool], cut: &[usize]) {
        let mut data: Vec<f32> = on.iter().flat_map(|&o| [o as u8 as f32; 3]).collect();
        cut.iter().for_each(|&t| data[t * 3..t * 3 + 3].fill(5.0));
        self.rs.queue.write_buffer(&g.paint, 0, bytemuck::cast_slice(&data));
    }

    /// Colors just a few triangles.
    pub fn paint_some(&self, g: &GpuMesh, tris: &[usize], on: bool) {
        for &t in tris {
            self.rs.queue.write_buffer(&g.paint, t as u64 * 12, bytemuck::cast_slice(&[on as u8 as f32; 3]));
        }
    }

    fn resize(&mut self, size: [u32; 2]) {
        if self.target.as_ref().is_some_and(|t| t.size == size) {
            return;
        }
        let d = &self.rs.device;
        let tex = |format, samples, usage| {
            d.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let draw = wgpu::TextureUsages::RENDER_ATTACHMENT;
        let out = tex(COLOR, 1, draw | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC);
        let view = out.create_view(&Default::default());
        let mut r = self.rs.renderer.write();
        let id = match &self.target {
            Some(t) => {
                r.update_egui_texture_from_wgpu_texture(d, &view, wgpu::FilterMode::Linear, t.id);
                t.id
            }
            None => r.register_native_texture(d, &view, wgpu::FilterMode::Linear),
        };
        self.target = Some(Target {
            size,
            msaa: tex(COLOR, SAMPLES, draw).create_view(&Default::default()),
            depth: tex(DEPTH, SAMPLES, draw).create_view(&Default::default()),
            out,
            id,
        });
    }

    pub fn draw(&mut self, v: &View, items: &[Item], lines: &[Line], seams: &[Line]) -> egui::TextureId {
        self.resize([v.size[0].max(1), v.size[1].max(1)]);
        let (d, q) = (&self.rs.device, &self.rs.queue);
        let ext = |p: DVec3| [p.x as f32, p.y as f32, p.z as f32, 0.0];
        let mut lasso = [[0.0; 4]; LASSO / 2];
        let corners = v.lasso.len().min(LASSO);
        for k in 0..corners {
            // Evenly spread where there are too many.
            let p = v.lasso[k * v.lasso.len() / corners];
            lasso[k / 2][k % 2 * 2..k % 2 * 2 + 2].copy_from_slice(&p);
        }
        let with = |c: [f32; 4], w: f32| [c[0], c[1], c[2], w];
        q.write_buffer(&self.frame, 0, bytemuck::bytes_of(&FrameData {
            aim: with(v.aim.0[0], v.aim.1 as u8 as f32),
            warn: with(v.aim.0[1], corners as f32),
            lasso,
            clip: v.clip.as_mat4().to_cols_array(),
            eye: ext(v.eye),
            right: ext(v.right),
            up: ext(v.up),
            view: [v.size[0] as f32, v.size[1] as f32, v.scale, v.wire as u8 as f32],
            cut: v.cut.map_or([0.0, 0.0, 0.0, 1.0], |(n, d)| [n.x as f32, n.y as f32, n.z as f32, d as f32]),
            mid: [v.mid.0.x as f32, v.mid.0.y as f32, v.mid.0.z as f32, v.mid.1 as f32],
        }));
        let mut raw = vec![0u8; self.stride as usize * (items.len() + 1)];
        let data = std::iter::once(ItemData { move_by: [0.0; 4], color: v.sky[0], paint: v.sky[1], look: [0.0; 4], until: [0.0; 4], act: [0.0; 4] })
            .chain(items.iter().map(|i| ItemData {
                move_by: ext(i.offset),
                color: i.color,
                paint: i.paint,
                until: i.until.map_or([0.0, 0.0, 0.0, -1.0], |(n, d)| [n.x as f32, n.y as f32, n.z as f32, d as f32]),
                act: [(i.act == Act::Framed) as u8 as f32, (i.act == Act::Over) as u8 as f32, (i.act == Act::Faces) as u8 as f32, i.tint],
                look: match i.kind {
                    ItemKind::Part => [i.glow, 0.0, 1.0, 1.0 - v.sky[0][1]],
                    // A key shares its skin with the part it belongs to; this puts it in front.
                    _ => [i.glow, 1e-5, 0.0, 0.0],
                },
            }));
        for (k, i) in data.enumerate() {
            let at = k * self.stride as usize;
            raw[at..at + std::mem::size_of::<ItemData>()].copy_from_slice(bytemuck::bytes_of(&i));
        }
        let buf = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("items"),
            contents: &raw,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let group = d.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &self.item_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: wgpu::BufferSize::new(std::mem::size_of::<ItemData>() as u64),
                }),
            }],
        });
        let load = |l: &[Line]| {
            (!l.is_empty()).then(|| {
                let b = d.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("lines"),
                    contents: bytemuck::cast_slice(l),
                    usage: wgpu::BufferUsages::VERTEX,
                });
                (b, l.len() as u32)
            })
        };
        let (lines, seams) = (load(lines), load(seams));
        let t = self.target.as_ref().unwrap();
        let out = t.out.create_view(&Default::default());
        let mut enc = d.create_command_encoder(&Default::default());
        {
            let mut p = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("scene"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &t.msaa,
                    depth_slice: None,
                    resolve_target: Some(&out),
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Discard },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &t.depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Discard }),
                    stencil_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Discard }),
                }),
                ..Default::default()
            });
            p.set_bind_group(0, &self.frame_group, &[]);
            p.set_bind_group(1, &group, &[0]);
            p.set_pipeline(&self.sky);
            p.draw(0..3, 0..1);
            let mesh = |p: &mut wgpu::RenderPass, k: usize, i: &Item| {
                p.set_bind_group(1, &group, &[(k as u32 + 1) * self.stride]);
                p.set_vertex_buffer(0, i.mesh.corners.slice(..));
                p.set_vertex_buffer(1, i.mesh.paint.slice(..));
                p.set_vertex_buffer(2, i.mesh.tint.slice(..));
                p.draw(0..i.mesh.count, 0..1);
            };
            let some = |want: &[ItemKind]| -> Vec<(usize, &Item)> {
                items.iter().enumerate().filter(|(_, i)| i.mesh.count > 0 && want.contains(&i.kind)).collect()
            };
            use ItemKind::{Inner, Key, Part};
            p.set_pipeline(&self.solid);
            for (k, i) in some(if v.see_through { &[Key, Inner] } else { &[Part, Key] }) {
                mesh(&mut p, k, i);
            }
            if v.cut.is_some() {
                // Keys go last, over the parts they sit in.
                for (k, i) in some(&[Part]).into_iter().chain(some(&[Key, Inner])) {
                    p.set_pipeline(&self.count);
                    mesh(&mut p, k, i);
                    p.set_pipeline(&self.cap);
                    p.draw(0..4, 0..1);
                }
            }
            let draw = |p: &mut wgpu::RenderPass, l: &Option<(wgpu::Buffer, u32)>, pipe: &wgpu::RenderPipeline| {
                if let Some((b, n)) = l {
                    p.set_bind_group(1, &group, &[0]);
                    p.set_vertex_buffer(0, b.slice(..));
                    p.set_pipeline(pipe);
                    p.draw(0..4, 0..*n);
                }
            };
            draw(&mut p, &lines, &self.line);
            if v.see_through {
                for pipe in [&self.skin, &self.glass] {
                    p.set_pipeline(pipe);
                    for (k, i) in some(&[Part]) {
                        mesh(&mut p, k, i);
                    }
                }
                p.set_pipeline(&self.lamp);
                // Faces belong where they are: glowing through from the far side they look loose.
                for (k, i) in some(&[Key, Inner]).into_iter().filter(|(_, i)| i.act != Act::Faces) {
                    mesh(&mut p, k, i);
                }
            }
            // Once the skin is known, seams on the far side can look different, also through glass.
            if v.behind {
                draw(&mut p, &seams, &self.ghost_line);
            }
            draw(&mut p, &seams, &self.line);
        }
        q.submit([enc.finish()]);
        t.id
    }
}
