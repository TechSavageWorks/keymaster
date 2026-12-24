struct Frame {
    clip: mat4x4<f32>,
    eye: vec4<f32>,
    right: vec4<f32>,
    up: vec4<f32>,
    // Width, height, pixels per point, unused.
    view: vec4<f32>,
}
struct Item {
    move_by: vec4<f32>,
    color: vec4<f32>,
    paint: vec4<f32>,
    // Emphasis, flat shading off/on, unused, unused.
    look: vec4<f32>,
}
@group(0) @binding(0) var<uniform> frame: Frame;
@group(1) @binding(0) var<uniform> item: Item;

struct MeshOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) paint: f32,
}

@vertex
fn mesh_vs(@location(0) p: vec3<f32>, @location(1) n: vec3<f32>, @location(2) paint: f32) -> MeshOut {
    var o: MeshOut;
    o.world = p + item.move_by.xyz;
    o.clip = frame.clip * vec4(o.world, 1.0);
    o.normal = n;
    o.paint = paint;
    return o;
}

@fragment
fn mesh_fs(i: MeshOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let v = normalize(frame.eye.xyz - i.world);
    var n = normalize(i.normal);
    if (dot(n, v) < 0.0) { n = -n; }
    let back = normalize(cross(frame.right.xyz, frame.up.xyz));
    let key = normalize(frame.right.xyz * -0.45 + frame.up.xyz * 0.65 + back * 0.75);
    let fill = normalize(frame.right.xyz * 0.8 + frame.up.xyz * -0.1 + back * 0.5);
    var c = mix(item.color.rgb, item.paint.rgb, i.paint * item.paint.a);
    if (!front && item.color.a >= 1.0) { c = mix(c, vec3(0.55, 0.16, 0.12), 0.6); }
    let sky = 0.5 + 0.5 * n.z;
    let wrap = max(dot(n, key) * 0.8 + 0.2, 0.0);
    var lit = c * (0.20 + 0.16 * sky + 0.78 * wrap * wrap + 0.16 * max(dot(n, fill), 0.0));
    let h = normalize(key + v);
    lit += vec3(0.10) * pow(max(dot(n, h), 0.0), 28.0);
    // A soft darkening toward the silhouette makes folds readable.
    let rim = 1.0 - max(dot(n, v), 0.0);
    lit *= 1.0 - 0.28 * rim * rim * rim;
    lit = mix(lit, item.paint.rgb, item.look.x);
    return vec4(lit * item.color.a, item.color.a);
}

struct LineOut {
    @builtin(position) clip: vec4<f32>,
    @location(0) color: vec4<f32>,
}

@vertex
fn line_vs(
    @builtin(vertex_index) i: u32,
    @location(0) a: vec3<f32>, @location(1) b: vec3<f32>,
    @location(2) color: vec4<f32>, @location(3) width: f32,
) -> LineOut {
    var pa = frame.clip * vec4(a, 1.0);
    var pb = frame.clip * vec4(b, 1.0);
    // Keep both ends in front of the eye.
    let near = 0.01;
    if (pa.w < near && pb.w > near) { pa = mix(pb, pa, (pb.w - near) / (pb.w - pa.w)); }
    if (pb.w < near && pa.w > near) { pb = mix(pa, pb, (pa.w - near) / (pa.w - pb.w)); }
    let half = frame.view.xy * 0.5;
    let sa = pa.xy / pa.w * half;
    let sb = pb.xy / pb.w * half;
    var d = sb - sa;
    if (length(d) < 1e-4) { d = vec2(1.0, 0.0); }
    d = normalize(d);
    let side = vec2(-d.y, d.x) * select(-1.0, 1.0, (i & 1u) == 1u);
    let end = select(-1.0, 1.0, (i & 2u) == 2u);
    var p = select(pa, pb, (i & 2u) == 2u);
    let off = (side + d * end * 0.5) * width * 0.5 * frame.view.z;
    p = vec4(p.xy + off / half * p.w, p.z - 0.00035 * p.w, p.w);
    var o: LineOut;
    o.clip = p;
    o.color = vec4(color.rgb * color.a, color.a);
    return o;
}

@fragment
fn line_fs(i: LineOut) -> @location(0) vec4<f32> { return i.color; }

@fragment
fn ghost_fs(i: LineOut) -> @location(0) vec4<f32> { return i.color * 0.28; }

// Behind everything: a quiet vertical gradient. Item colors are top and bottom.
struct SkyOut { @builtin(position) clip: vec4<f32>, @location(0) t: f32 }
@vertex
fn sky_vs(@builtin(vertex_index) i: u32) -> SkyOut {
    let p = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    var o: SkyOut;
    o.clip = vec4(p * 2.0 - 1.0, 1.0, 1.0);
    o.t = 1.0 - p.y;
    return o;
}
@fragment
fn sky_fs(i: SkyOut) -> @location(0) vec4<f32> {
    let noise = fract(sin(dot(i.clip.xy, vec2(12.9898, 78.233))) * 43758.547) / 255.0;
    return vec4(mix(item.color.rgb, item.paint.rgb, i.t) + noise, 1.0);
}
