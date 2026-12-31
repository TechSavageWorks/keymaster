//! The 3D view: drawing the scene, the cut plane's handles, and what the mouse does.

use crate::app::{App, BrushKind, Ready, Section, Tool};
use crate::folds::Aim;
use crate::model::{bounds, Fit, Part};
use crate::render::{rgba, Act, Item, ItemKind, Line, View};
use crate::theme::{self, PARTS};
use eframe::egui::*;
use keymaster_core::glam::{DVec2, DVec3, Vec3 as Vec3f};
use keymaster_core::layout::USUAL;
use keymaster_core::mesh::Aabb;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Drag {
    None,
    Orbit,
    Pan,
    Paint { erase: bool },
    /// Along the normal: how far along the handle was grabbed.
    Slide { grab: f64 },
    /// Round one of the plane's own axes.
    Tilt { axis: DVec3, last: f64 },
    Key(usize),
    /// The line of a planned cut, see `tug`.
    Seam,
    Slice(Pos2),
    /// A box or lasso over what to paint.
    Frame { from: Pos2, erase: bool },
    /// Shaping the cut face of one of the two parts laid open.
    Shape { side: usize },
    /// The shape that is pressed into the surface.
    Stamp,
    /// The arrow for the way off, pointing at the viewer or away.
    Way { front: bool },
    /// A key of theirs, and the side it was taken on: moving, turning, or making it wider.
    JointKey(usize, usize),
    JointTurn(usize, usize),
    JointWide(usize, usize),
    /// A point on the outline of a key or on the wall of a pocket, and the side.
    JointPoint(crate::joint::Grip, usize),
    /// The outer edge of the cut, taken on this side.
    JointEdge(usize),
}

const HANDLE: f32 = 74.0;

impl App {
    pub fn part_offset(&self, p: &Part) -> DVec3 {
        p.spread * (self.spread / USUAL)
    }

    pub fn piece_offset(&self, r: &Ready, i: usize) -> DVec3 {
        if self.pulled() { r.plan.apart.get(i).copied().unwrap_or_default() * (self.spread / USUAL) } else { DVec3::ZERO }
    }

    /// True while the planned cut is shown pulled apart.
    pub fn pulled(&self) -> bool {
        self.peek && self.spread >= 0.02 && matches!(&self.ready, Some(Ok(r)) if !r.pieces.is_empty())
    }

    /// Everything in view, with the parts where the spread puts them.
    pub fn shown_box(&self) -> Aabb {
        let mut b = Aabb::EMPTY;
        for p in self.parts.iter().filter(|p| p.visible) {
            let o = self.part_offset(p);
            b.add(p.bounds.min + o);
            b.add(p.bounds.max + o);
        }
        if let (Some(Ok(r)), Some(p)) = (&self.ready, self.current()) {
            for i in 0..r.pieces.len() {
                let o = self.part_offset(p) + self.piece_offset(r, i);
                r.plan.pieces.parts[i].v.iter().for_each(|v| b.add(*v + o));
            }
        }
        b
    }

    /// Opens the model at the side facing the viewer, through a key where there is one.
    pub fn toggle_section(&mut self) {
        if self.section.take().is_some() {
            return;
        }
        let back = self.cam.back();
        let axis = if back.x.abs() > back.y.abs() { 0 } else { 1 };
        self.section = Some(self.section_on(axis, back[axis] < 0.0));
    }

    pub fn section_on(&self, axis: usize, flip: bool) -> Section {
        let planned = || match (&self.ready, self.current()) {
            (Some(Ok(r)), Some(p)) => r.plan.joints.first().map(|j| {
                let f = &r.plan.pieces.faces[j.face];
                let own = if j.swapped(&r.plan.settings) { f.b } else { f.a };
                let split = if r.pieces.is_empty() { DVec3::ZERO } else { self.piece_offset(r, own) };
                f.frame.at(j.at, f.height(j.at)) + self.part_offset(p) + split
            }),
            _ => None,
        };
        let built = |p: &Part| p.keys.first().map(|k| k.bounds().center() + self.part_offset(p));
        let key = planned().or_else(|| self.current().and_then(built)).or_else(|| self.parts.iter().filter(|p| p.visible).find_map(built));
        Section { axis, at: key.unwrap_or_else(|| self.shown_box().center())[axis], flip }
    }

    /// Moves the start of a ray past what the section hides. `None` when all of it is hidden.
    pub fn into_view(&self, o: DVec3, d: DVec3) -> Option<DVec3> {
        into_view(self.section, o, d)
    }

    pub fn in_view(&self, p: DVec3) -> bool {
        self.section.map(|s| s.plane()).is_none_or(|(n, at)| p.dot(n) <= at + 1e-6)
    }

    /// Part under a screen point, with the ray in that part's space.
    pub fn part_at(&self, rect: Rect, p: Pos2) -> Option<(u64, DVec3, DVec3)> {
        let (o, d) = self.cam.ray(rect, p);
        let o = self.into_view(o, d)?;
        self.parts
            .iter()
            // The one pulled apart isn't where its surface says. See `split_ray`.
            .filter(|p| p.visible && !(self.pulled() && self.selected == Some(p.id)))
            .filter_map(|p| {
                let off = self.part_offset(p);
                p.surf.pick(o - off, d).filter(|h| self.in_view(h.p + off)).map(|h| (h.t, p.id, o - off))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id, o)| (id, o, d))
    }

    /// The place on a model under a screen point, as it is shown.
    fn spot(&self, rect: Rect, p: Pos2) -> Option<DVec3> {
        let (o, d) = self.cam.ray(rect, p);
        let o = self.into_view(o, d)?;
        let whole = self.part_at(rect, p).and_then(|(id, o, d)| {
            let p = self.parts.iter().find(|p| p.id == id)?;
            p.surf.pick(o, d).map(|h| h.p + self.part_offset(p))
        });
        // The pieces of a planned cut have no tree to look things up in.
        let apart = self.ready.iter().flatten().filter(|_| self.pulled()).flat_map(|r| {
            let home = self.current().map_or(DVec3::ZERO, |p| self.part_offset(p));
            r.plan.pieces.parts.iter().enumerate().filter_map(move |(i, m)| {
                let by = home + self.piece_offset(r, i);
                let hits = (0..m.t.len()).filter_map(|t| keymaster_core::bvh::ray_tri(m, t, o - by, d)).filter(|h| h.t > 0.0);
                hits.min_by(|a, b| a.t.total_cmp(&b.t)).map(|h| h.p + by)
            })
        });
        whole.into_iter().chain(apart).min_by(|a, b| a.distance_squared(o).total_cmp(&b.distance_squared(o)))
    }

    /// The ray in the current part's space.
    fn own_ray(&self, rect: Rect, p: Pos2) -> Option<(DVec3, DVec3)> {
        let part = self.current()?;
        let (o, d) = self.cam.ray(rect, p);
        Some((o - self.part_offset(part), d))
    }

    /// The same, starting where the section leaves something to see.
    pub fn seen_ray(&self, rect: Rect, p: Pos2) -> Option<(DVec3, DVec3)> {
        let off = self.part_offset(self.current()?);
        let (o, d) = self.cam.ray(rect, p);
        Some((self.into_view(o, d)? - off, d))
    }

    pub fn viewport(&mut self, ui: &mut Ui) {
        let rect = ui.available_rect_before_wrap();
        let resp = ui.allocate_rect(rect, Sense::click_and_drag());
        resp.widget_info(|| WidgetInfo::labeled(Role::Canvas, true, "3D view"));
        let dt = ui.input(|i| i.stable_dt).min(0.1) as f64;
        if self.cam.step(dt) {
            ui.ctx().request_repaint();
        }
        self.view = rect;
        self.mouse(ui, &resp, rect);
        let idle = self.drag == Drag::None && self.busy.is_none() && !self.placing_key;
        self.point_at_part(rect, idle);
        self.find_thin();
        let tex = self.scene(ui, rect);
        ui.painter().image(tex, rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        let paint = ui.painter().with_clip_rect(rect);
        self.overlay(&paint, rect);
        if self.tool == Tool::Joint && self.joinery.open.is_none() {
            self.joint_marks(&paint, rect);
        }
        self.view_buttons(ui, rect);
    }

    // ---- Scene

    fn scene(&mut self, ui: &Ui, rect: Rect) -> TextureId {
        if let Some(t) = self.joint_scene(ui, rect) {
            return t;
        }
        let pal = theme::of(ui);
        for i in 0..self.parts.len() {
            let s = self.parts[i].surf.clone();
            let key = Arc::as_ptr(&s) as usize;
            if self.parts[i].visible && !self.gpu.contains_key(&key) {
                let g = self.render.upload(&s.m, Some(&s.nb));
                self.gpu.insert(key, g);
                if self.paint.as_ref().is_some_and(|p| Arc::ptr_eq(&p.surf, &s)) {
                    self.repaint_mask();
                }
            }
        }
        for p in &self.parts {
            let Some(g) = self.gpu.get_mut(&(Arc::as_ptr(&p.surf) as usize)) else { continue };
            if p.coat.as_ref().map(Arc::as_ptr) != g.coat.as_ref().map(Arc::as_ptr) {
                match &p.coat {
                    Some(c) => self.render.tint(g, &c.now),
                    None => self.render.tint(g, &vec![keymaster_core::color::BARE; p.surf.m.t.len()]),
                }
                g.coat = p.coat.clone();
            }
        }
        self.show_flat_colors();
        let inside = self.see_through || self.section.is_some();
        if inside {
            for k in self.parts.iter().filter(|p| p.visible).flat_map(|p| &p.keys) {
                self.gpu.entry(Arc::as_ptr(k) as usize).or_insert_with(|| self.render.upload(k, None));
            }
        }
        let mut items = Vec::new();
        let mut lines = Vec::new();
        let mut seams = Vec::new();
        let accent = rgba(pal.accent);
        let quiet = self.parts.len() > 1 && self.selected.is_some();
        let ready = match &self.ready {
            Some(Ok(r)) if self.current().is_some_and(|p| Arc::ptr_eq(&p.surf, &r.plan.surf)) => Some(r),
            _ => None,
        };
        // While painting, what is painted counts. The seam shows where it would be cut.
        let split = ready.is_some_and(|r| !r.pieces.is_empty()) && (self.pulled() || !self.tool.painting());
        let paint = self.paint_color();
        let tint = self.tint_plane();
        // Paler while something is selected, which has to stand out from them.
        let strength = match self.colors {
            false => 0.0,
            true if self.tool == Tool::Flatten || self.tool != Tool::Color && (self.paint_shown() && self.paint.as_ref().is_some_and(|p| p.any()) || tint.is_some()) => 0.35,
            true => 1.0,
        };
        let drawn = self.flat_drawn();
        let flat = self.flat.meshes(drawn);
        for p in self.parts.iter().filter(|p| p.visible) {
            for g in p.keys.iter().filter(|_| inside).filter_map(|k| self.gpu.get(&(Arc::as_ptr(k) as usize))) {
                items.push(Item { mesh: g, offset: self.part_offset(p), color: accent, paint: accent, glow: 0.0, kind: ItemKind::Inner, until: None, act: Act::Still, tint: 0.0 });
            }
            let on = self.is_chosen(p.id);
            if self.selected == Some(p.id) && split {
                continue;
            }
            let Some(g) = self.gpu.get(&(Arc::as_ptr(&p.surf) as usize)) else { continue };
            let below = self.flat_until(p.id);
            items.push(Item {
                mesh: flat.0.filter(|_| below.is_some()).unwrap_or(g),
                offset: self.part_offset(p),
                color: rgba(PARTS[p.color % PARTS.len()]),
                // With the Part tool that is what the pointer is over, unless paint came along.
                paint: if below.is_some() { rgba(pal.bad) } else if self.tool.painting() || self.paint_shown() || self.natural.hover.is_none() { paint } else { accent },
                act: if matches!(self.drag, Drag::Frame { .. }) && self.selected == Some(p.id) { Act::Framed } else { Act::Still },
                glow: if on && !self.also.is_empty() { 0.3 } else if on && quiet { 0.10 } else { 0.0 },
                kind: ItemKind::Part,
                tint: strength,
                until: match tint {
                    _ if below.is_some() => below,
                    Some((o, n)) if self.selected == Some(p.id) && !self.paint_shown() => Some((n, n.dot(o + self.part_offset(p)))),
                    // Paint from another tool would look like a part being pointed at.
                    _ if self.tool == Tool::Part && !self.paint_shown() && (self.natural.hover.is_none() || self.selected != Some(p.id)) => Some((DVec3::ZERO, 1.0)),
                    _ => None,
                },
            });
        }
        // Not while a planned cut shows the part pulled apart: they are where it was.
        for p in self.parts.iter().filter(|p| self.thin.on && p.visible && !(self.selected == Some(p.id) && self.pulled())) {
            if let Some(g) = self.thin.gpu.get(&(Arc::as_ptr(&p.surf) as usize)) {
                items.push(Item { mesh: g, offset: self.part_offset(p), color: rgba(pal.bad), paint: accent, glow: 0.0, kind: ItemKind::Key, until: None, act: Act::Faces, tint: 0.0 });
            }
        }
        let home = self.current().map_or(DVec3::ZERO, |p| self.part_offset(p));
        if let Some(g) = flat.1 {
            items.push(Item { mesh: g, offset: home, color: rgba(pal.good), paint: accent, glow: -0.7, kind: ItemKind::Key, until: None, act: Act::Faces, tint: 0.0 });
        }
        seams.extend(self.flat_rim(pal.good));
        // The part under the pointer, over the pieces and over what is picked already.
        if let Some(g) = self.natural.over.as_ref().filter(|_| (split || self.paint_shown()) && !self.pulled() && !self.pointed_is_taken()) {
            items.push(Item { mesh: g, offset: home, color: accent, paint: accent, glow: 0.0, kind: ItemKind::Key, until: tint.map(|(o, n)| (n, n.dot(o + home))), act: Act::Over, tint: 0.0 });
        }
        if let Some(r) = ready {
            let main = r.plan.apart.iter().position(|by| *by == DVec3::ZERO).unwrap_or(0);
            let colors = self.current().map_or(vec![], |p| self.piece_colors(p, r.plan.pieces.parts.len(), main));
            if split {
                for (i, g) in r.pieces.iter().enumerate() {
                    items.push(Item {
                        mesh: g,
                        offset: home + self.piece_offset(r, i),
                        color: rgba(PARTS[colors.get(i).map_or(i, |c| *c) % PARTS.len()]),
                        paint: accent,
                        glow: 0.0,
                        kind: ItemKind::Part,
                        until: None,
                        act: Act::Still,
                        // Which piece is which matters more here.
                        tint: if self.colors { 0.4 } else { 0.0 },
                    });
                }
            }
            if let Some(g) = r.left.as_ref().filter(|_| split && !self.pulled()) {
                items.push(Item { mesh: g, offset: home, color: rgba(pal.bad), paint: accent, glow: 0.0, kind: ItemKind::Key, until: None, act: Act::Faces, tint: 0.0 });
            }
            if !self.pulled() {
                // The second of two pieces gets a color of its own, and what stays on the model that of
                // the model.
                let more = r.pieces.iter().enumerate().filter(|(i, _)| !split && r.plan.fit == Fit::InTwo && r.plan.pieces.positive[*i]).skip(1);
                let more = more.map(|(i, g)| (g, colors.get(i).copied().unwrap_or(i)));
                let stays = r.stays.iter().filter(|_| !split).zip(self.current().map(|p| p.color));
                items.extend(more.chain(stays).map(|(g, c)| Item { mesh: g, offset: home, color: rgba(PARTS[c % PARTS.len()]), paint: accent, glow: 0.0, kind: ItemKind::Key, until: None, act: Act::Faces, tint: 0.0 }));
            }
            for (g, j) in r.keys.iter().zip(&r.plan.joints) {
                let f = &r.plan.pieces.faces[j.face];
                let own = if j.swapped(&r.plan.settings) { f.b } else { f.a };
                let c = if j.problem.is_some() { pal.bad } else { pal.key };
                items.push(Item {
                    mesh: g,
                    offset: home + if split { self.piece_offset(r, own) } else { DVec3::ZERO },
                    color: rgba(c),
                    paint: accent,
                    glow: 0.0,
                    kind: ItemKind::Key,
                    until: None,
                    act: Act::Still,
                    tint: 0.0,
                });
            }
            // What is cut away so that a joint can bend lies between these two lines.
            for (j, m) in r.plan.joints.iter().filter(|j| j.problem.is_none()).filter_map(|j| Some((j, j.mover.as_ref()?))) {
                let (a, b) = keymaster_core::hinge::sides(&r.plan.pieces.faces[j.face], j, &r.plan.settings);
                for (l, part) in m.rims().iter().zip([a, b]) {
                    let off = home + if split { self.piece_offset(r, part) } else { DVec3::ZERO };
                    seams.extend((0..l.len()).map(|i| Line::new(off + l[i], off + l[(i + 1) % l.len()], pal.key, 2.6)));
                }
            }
            if self.tug_line().is_none() && (!split || !self.pulled()) {
                for ring in &r.plan.rings {
                    for i in 0..ring.len() {
                        seams.push(Line::new(home + ring[i], home + ring[(i + 1) % ring.len()], pal.accent, if self.tugging { 3.4 } else { 2.6 }));
                    }
                }
            }
        }

        for ring in self.tug_line().into_iter().flatten() {
            seams.extend((0..ring.len()).map(|i| Line::new(home + ring[i], home + ring[(i + 1) % ring.len()], pal.accent, 3.4)));
        }

        // Outline of the part under the pointer, on the piece it is on.
        if let (Some(p), Some((o, n))) = (self.current(), self.pointed_rings().first().and_then(|_| self.plane.or(Some((DVec3::ZERO, DVec3::Z))))) {
            for ring in self.pointed_rings() {
                let mid = ring.iter().sum::<DVec3>() / ring.len() as f64;
                let by = match ready.filter(|_| split && self.pulled()) {
                    Some(r) => (0..r.pieces.len()).map(|i| self.piece_offset(r, i)).find(|b| (b.dot(n) > 0.0) == ((mid - o).dot(n) > 0.0)).unwrap_or_default(),
                    None => DVec3::ZERO,
                };
                let at = |i: usize| self.part_offset(p) + by + ring[i % ring.len()];
                seams.extend((0..ring.len()).map(|i| Line::new(at(i), at(i + 1), pal.text, 2.2)));
            }
        }

        let all = bounds(self.parts.iter().filter(|p| p.visible));
        let bed = self.flat_floor().map_or(all, |z| Aabb { min: all.min.with_z(z), ..all });
        self.floor(&bed, pal, &mut lines);
        if let (Some(b), Some(p)) = (self.current().map(|p| p.bounds), self.current()) {
            if self.tool == Tool::Printer {
                for (o, n) in self.grid_planes() {
                    plane_frame(&b, o, n, self.part_offset(p), pal.accent, &mut seams);
                }
            }
            if let Some((o, n)) = self.plane.filter(|_| self.tool.planar() && self.also.is_empty() && self.only.is_empty() && !split) {
                plane_frame(&b, o, n, home, pal.accent, &mut lines);
            }
        }
        if let Some(p) = self.paint.as_ref().filter(|_| self.tool == Tool::Outline) {
            for w in p.line.windows(2) {
                let v = |k: u32| home + p.surf.m.v[k as usize];
                seams.push(Line::new(v(w[0]), v(w[1]), pal.accent, 3.0));
            }
        }

        // Round what a press of Fill would change.
        let change = if self.folds.aim == Aim::Erase || self.taking_off() { pal.bad } else { pal.text };
        seams.extend(self.folds.rim.iter().filter(|_| self.brushing()).map(|[a, b]| Line::new(home + *a, home + *b, change, 2.4)));

        // Seams on the hidden side would float in the air.
        let there = |l: &Line| self.in_view((Vec3f::from(l.a) + Vec3f::from(l.b)).as_dvec3() * 0.5);
        seams.retain(there);

        let ppp = ui.ctx().pixels_per_point();
        let size = [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32];
        let far = self.parts.iter().map(|p| self.part_offset(p).length()).fold(0.0, f64::max) + ready.map_or(0.0, |r| (0..r.pieces.len()).map(|i| self.piece_offset(r, i).length()).fold(0.0, f64::max));
        let span = all.size().length().max(300.0) + far * 2.0;
        let view = View {
            clip: self.cam.matrix(rect.aspect_ratio() as f64, span),
            eye: self.cam.eye(),
            right: self.cam.right(),
            up: self.cam.up(),
            size,
            scale: ppp,
            sky: pal.sky.map(rgba),
            see_through: self.see_through,
            // Round a painted part they cross each other all over it.
            behind: self.see_through || !self.paint_shown(),
            wire: self.wire,
            cut: self.section.map(|s| s.plane()),
            mid: (all.center(), all.size().length() + far * 2.0),
            // What would be painted has the color it gets then.
            aim: ([if self.taking_off() { rgba(pal.erase) } else if self.brushing() { paint } else { accent }, rgba(pal.erase)], match self.drag {
                Drag::Frame { erase, .. } | Drag::Paint { erase } => erase,
                _ => self.erasing(),
            }),
            lasso: self.frame.iter().map(|p| [(p.x - rect.min.x) * ppp, (p.y - rect.min.y) * ppp]).collect(),
        };
        self.render.draw(&view, &items, &lines, &seams)
    }

    fn floor(&self, all: &Aabb, pal: &theme::Palette, out: &mut Vec<Line>) {
        let (c, z, size) = if all.is_empty() { (DVec3::ZERO, 0.0, 100.0) } else { (all.center(), all.min.z, all.size().max_element()) };
        let step = [1.0, 5.0, 10.0, 50.0, 100.0, 500.0].into_iter().find(|s| size / s < 24.0).unwrap_or(1000.0);
        let at = DVec3::new((c.x / step).round() * step, (c.y / step).round() * step, z);
        let n = 16;
        for i in -n..=n {
            // Fade toward the edge by drawing each line in pieces.
            for j in -n..n {
                let r = (((i * i) as f64 + (j as f64 + 0.5).powi(2)).sqrt() / n as f64).min(1.0);
                let col = pal.grid.gamma_multiply((0.42 * (1.0 - r)) as f32);
                if col.a() < 3 {
                    continue;
                }
                let (a, b) = (i as f64 * step, j as f64 * step);
                out.push(Line::new(at + DVec3::new(a, b, 0.0), at + DVec3::new(a, b + step, 0.0), col, 1.0));
                out.push(Line::new(at + DVec3::new(b, a, 0.0), at + DVec3::new(b + step, a, 0.0), col, 1.0));
            }
        }
        if self.prefs.show_bed || self.tool == Tool::Printer {
            let b = DVec3::from(self.prefs.bed);
            let lo = DVec3::new(c.x - b.x / 2.0, c.y - b.y / 2.0, z);
            box_lines(&Aabb { min: lo, max: lo + b }, pal.muted.gamma_multiply(0.7), 1.4, out);
        }
    }

    // ---- Overlay

    fn center(&self) -> Option<(DVec3, DVec3)> {
        let (o, n) = self.plane.filter(|_| self.tool.planar() && self.also.is_empty() && !self.pulled())?;
        let p = self.current()?;
        // Handles sit where the plane meets the middle of what is cut.
        let mid = match (&self.ready, self.only.first()) {
            (Some(Ok(r)), _) if !r.plan.pieces.faces.is_empty() && self.drag == Drag::None => r.plan.pieces.faces[0].frame.o,
            (_, Some(a)) => (*a + o) * 0.5,
            _ => p.bounds.center(),
        };
        Some((mid - n * (mid - o).dot(n) + self.part_offset(p), n))
    }

    fn overlay(&mut self, paint: &Painter, rect: Rect) {
        let pal = theme::palette(self.dark);
        if self.parts.is_empty() {
            return;
        }
        if self.joinery.open.is_some() {
            return self.joint_overlay(paint, rect);
        }
        if let Some((c, n)) = self.center() {
            if !matches!(self.drag, Drag::Slice(_)) {
                let s = self.cam.pixel(rect, c);
                for (axis, r) in tilt_axes(n) {
                    let hot = matches!(self.drag, Drag::Tilt { axis: a, .. } if a == axis)
                        || self.drag == Drag::None && self.hover.is_some_and(|h| self.on_ring(rect, h, c, axis));
                    let col = if hot { pal.accent } else { r };
                    let pts: Vec<Pos2> = ring(axis, c, HANDLE as f64 * s).iter().filter_map(|p| self.cam.project(rect, *p)).collect();
                    // The far half is fainter, which shows the way it turns.
                    let world = ring(axis, c, HANDLE as f64 * s);
                    for i in 0..pts.len().saturating_sub(1) {
                        let near = (world[i] - c).dot(self.cam.back()) > 0.0;
                        paint.line_segment([pts[i], pts[i + 1]], Stroke::new(if hot { 4.0 } else { 2.5 }, if near { col } else { col.gamma_multiply(0.35) }));
                    }
                }
                let hot = matches!(self.drag, Drag::Slide { .. }) || self.drag == Drag::None && self.hover.is_some_and(|h| self.on_arrow(rect, h, c, n));
                let col = if hot { pal.text } else { pal.accent };
                for sign in [1.0, -1.0] {
                    let tip = c + n * (sign * HANDLE as f64 * 0.95 * s);
                    if let (Some(a), Some(b)) = (self.cam.project(rect, c), self.cam.project(rect, tip)) {
                        paint.line_segment([a, b], Stroke::new(3.0, col));
                        let d = (b - a).normalized();
                        if (b - a).length() > 6.0 {
                            let w = vec2(-d.y, d.x) * 7.0;
                            paint.add(Shape::convex_polygon(vec![b + d * 9.0, b - d * 7.0 + w, b - d * 7.0 - w], col, Stroke::new(1.0, pal.bg)));
                        } else {
                            paint.circle(b, 7.0, col, Stroke::new(1.0, pal.bg));
                        }
                    }
                }
            }
        }
        self.shape_marks(paint, rect, pal);
        self.explain(paint, rect, pal);
        self.way_marks(paint, rect, self.hover.filter(|h| rect.contains(*h)), matches!(self.drag, Drag::Way { .. }), pal);
        self.explain_joint(paint, rect, pal);
        self.flat_legend(paint, rect, pal);
        for (i, p) in self.key_dots(rect).into_iter().enumerate() {
            let hot = self.drag == Drag::Key(i) || self.hover.is_some_and(|h| h.distance(p) < 10.0);
            paint.circle(p, if hot { 7.0 } else { 5.0 }, pal.text, Stroke::new(2.0, pal.bg));
        }
        if let Some(c) = self.pivot.filter(|_| self.drag == Drag::Orbit).and_then(|p| self.cam.project(rect, p)) {
            paint.circle_stroke(c, 8.0, Stroke::new(4.0, pal.bg.gamma_multiply(0.7)));
            paint.circle_stroke(c, 8.0, Stroke::new(2.0, pal.accent));
            paint.circle(c, 2.5, pal.accent, Stroke::new(1.0, pal.bg));
        }
        if let Drag::Frame { erase, .. } = self.drag {
            let col = if erase { pal.erase } else { pal.accent };
            let mut line = self.frame.clone();
            line.extend(self.frame.first().copied());
            if self.prefs.brush == BrushKind::Box && self.frame.len() == 4 {
                paint.rect_filled(Rect::from_two_pos(self.frame[0], self.frame[2]), 0.0, col.gamma_multiply(0.12));
            }
            if self.prefs.behind {
                paint.extend(Shape::dashed_line(&line, Stroke::new(2.0, col), 7.0, 5.0));
            } else {
                paint.add(Shape::line(line, Stroke::new(2.0, col)));
            }
        }
        if let Drag::Slice(from) = self.drag {
            if let Some(to) = self.hover {
                paint.line_segment([from, to], Stroke::new(2.5, pal.accent));
                paint.circle_filled(from, 4.0, pal.accent);
                paint.circle_filled(to, 4.0, pal.accent);
            }
        }
        let pointer = self.hover.filter(|h| rect.contains(*h) && !matches!(self.drag, Drag::Orbit | Drag::Pan));
        self.thin_marks(paint, rect, pointer.filter(|_| self.drag == Drag::None), pal);
        self.tug_marks(paint, rect, pointer, pal);
        let tugs = |h: Pos2| self.tugging || matches!(self.drag, Drag::Seam | Drag::Way { .. }) || self.line_under(rect, h).is_some() || self.on_way(rect, h);
        if let Some(h) = pointer.filter(|h| !tugs(*h)) {
            if self.brushing() && self.also.is_empty() {
                if !self.prefs.brush.frame() {
                    self.brush_shape(paint, rect, h, pal);
                }
                let col = if self.erasing() && self.drag == Drag::None || matches!(self.drag, Drag::Paint { erase: true } | Drag::Frame { erase: true, .. }) || self.taking_off() { pal.erase } else if self.tool == Tool::Color { crate::ink::shown(self.ink_now()) } else { PARTS[self.current().map_or(1, |p| self.piece_colors(p, 2, 0)[1]) % PARTS.len()] };
                if let Some(t) = if self.tool == Tool::Color { self.color_words() } else { self.brush_words() } {
                    tag(paint, h, t, col, pal);
                }
            } else if let Some(t) = self.click_words(rect, h, paint.ctx().input(|i| i.modifiers)) {
                tag(paint, h, t, pal.accent, pal);
            }
        }
        if self.tool == Tool::Outline && !self.tugging {
            // Where a click would put the next point.
            let free = |h: &Pos2| self.drag == Drag::None && !self.on_way(rect, *h) && !self.key_dots(rect).iter().any(|d| d.distance(*h) < 10.0);
            if let Some(q) = pointer.filter(free).and_then(|h| self.next_stop(rect, h)) {
                paint.circle(q, 5.0, pal.accent.gamma_multiply(0.45), Stroke::new(2.0, pal.accent));
            }
            for (i, p) in self.stop_dots(rect).into_iter().enumerate() {
                let hot = i == 0 && self.hover.is_some_and(|h| h.distance(p) < 12.0);
                paint.circle(p, if hot { 8.0 } else { 5.0 }, if i == 0 { pal.accent } else { pal.text }, Stroke::new(2.0, pal.bg));
            }
        }
    }

    /// Says beside a joint that moves what the two lines round it mean.
    fn explain_joint(&self, paint: &Painter, rect: Rect, pal: &theme::Palette) {
        let (Some(Ok(r)), Some(p)) = (&self.ready, self.current()) else { return };
        if !matches!(self.drag, Drag::None | Drag::Orbit | Drag::Pan) || self.pulled() || !Arc::ptr_eq(&p.surf, &r.plan.surf) {
            return;
        }
        let rims: Vec<Vec<DVec3>> = r.plan.joints.iter().filter(|j| j.problem.is_none()).filter_map(|j| j.mover.as_ref()).flat_map(|m| m.rims()).collect();
        let home = self.part_offset(p);
        let dots = rims.iter().take(2).flatten().filter_map(|q| self.cam.project(rect, home + *q));
        let dots: Vec<Pos2> = dots.collect();
        let end = |by: f32| dots.iter().copied().max_by(|a, b| (a.x * by).total_cmp(&(b.x * by)));
        let (Some(left), Some(right)) = (end(-1.0), end(1.0)) else { return };
        let g = paint.layout_no_wrap("Cut away between the lines, so it can bend".into(), FontId::proportional(12.5), pal.text);
        let size = g.size() + vec2(14.0, 8.0);
        // Beside the joint, on the other side where the view ends, and never over it.
        let at = if right.x + 20.0 + size.x < rect.right() - 6.0 { right } else { left };
        let from = if at == right { at.x + 20.0 } else { at.x - 20.0 - size.x };
        let b = Rect::from_min_size(pos2(from.max(rect.left() + 6.0), at.y - size.y / 2.0), size);
        paint.line_segment([at, pos2(if at == right { b.left() } else { b.right() }, b.center().y)], Stroke::new(1.5, pal.key));
        paint.rect(b, 6.0, pal.panel.gamma_multiply(0.92), Stroke::new(1.0, pal.line), StrokeKind::Inside);
        paint.galley(b.min + vec2(7.0, 4.0), g, pal.text);
    }

    /// Says on the model what the planned cut does: which way the part comes off and where it would
    /// get stuck, and what the colors mean.
    fn explain(&self, paint: &Painter, rect: Rect, pal: &theme::Palette) {
        let (Some(Ok(r)), Some(p)) = (&self.ready, self.current()) else { return };
        if !matches!(self.drag, Drag::None | Drag::Orbit | Drag::Pan) || r.plan.peel.is_some() || !Arc::ptr_eq(&p.surf, &r.plan.surf) || !self.paint_shown() {
            return;
        }
        let home = self.part_offset(p);
        let words = |at: Pos2, text: &str| {
            let g = paint.layout_no_wrap(text.into(), FontId::proportional(12.5), pal.text);
            let b = Rect::from_min_size(at, g.size()).expand2(vec2(7.0, 4.0));
            let b = b.translate(vec2((rect.right() - 6.0 - b.right()).min(0.0) + (rect.left() + 6.0 - b.left()).max(0.0), (rect.top() + 6.0 - b.top()).max(0.0)));
            paint.rect(b, 6.0, pal.panel.gamma_multiply(0.92), Stroke::new(1.0, pal.line), StrokeKind::Inside);
            paint.galley(b.min + vec2(7.0, 4.0), g, pal.text);
        };
        // With a way of one's own the model itself is red there too, which can be out of sight.
        let red = self.way().is_some() && self.paint.as_ref().and_then(|p| p.way.as_ref()).is_some_and(|w| !w.caught.is_empty());
        if r.plan.fit == Fit::Stuck {
            for (i, q) in r.plan.caught.iter().filter_map(|q| self.cam.project(rect, home + *q)).enumerate() {
                paint.circle(q, 8.0, pal.bad.gamma_multiply(0.25), Stroke::new(2.5, pal.bad));
                // The arrow is in the middle of it then, and the line above Cut says so.
                if i == 0 && !red {
                    words(q + vec2(16.0, -10.0), "Gets stuck here");
                }
            }
        } else if self.prefs.slide && (self.way().is_none() || self.pulled()) {
            for (i, m) in r.plan.pieces.parts.iter().enumerate().filter(|(i, _)| r.plan.pieces.positive[*i]) {
                let d = crate::model::way_out(&r.plan.pieces, i);
                let b = m.bounds();
                // From where the part ends that way.
                let c = b.center();
                let out = b.size().dot(d.abs()) / 2.0;
                let from = home + self.piece_offset(r, i) + c + d * out * 0.9;
                let long = self.cam.pixel(rect, from) * 74.0;
                let (Some(a), Some(z)) = (self.cam.project(rect, from), self.cam.project(rect, from + d * long)) else { continue };
                if !rect.contains(a) && !rect.contains(z) {
                    continue;
                }
                let way = (z - a).normalized();
                if d == DVec3::ZERO || (z - a).length() < 12.0 {
                    // It points at the viewer or straight away.
                    paint.circle(a, 9.0, Color32::TRANSPARENT, Stroke::new(3.0, pal.good));
                    paint.circle_filled(a, 3.5, pal.good);
                    if d != DVec3::ZERO {
                        words(a + vec2(20.0, -9.0), "Slides off this way");
                    }
                    continue;
                }
                let w = vec2(-way.y, way.x);
                let head = |grow: f32| vec![z + way * (10.0 + grow), z - way * (9.0 + grow) + w * (10.0 + grow), z - way * (9.0 + grow) - w * (10.0 + grow)];
                paint.line_segment([a, z - way * 6.0], Stroke::new(8.0, pal.bg));
                paint.add(Shape::convex_polygon(head(3.0), pal.bg, Stroke::NONE));
                paint.line_segment([a, z - way * 6.0], Stroke::new(4.5, pal.good));
                paint.add(Shape::convex_polygon(head(0.0), pal.good, Stroke::NONE));
                // Over the arrow, never on it.
                let g = paint.layout_no_wrap("Slides off this way".into(), FontId::proportional(12.5), pal.text).size();
                let top = a.y.min(z.y - 12.0);
                words(pos2((a.x + z.x - g.x) / 2.0, top - g.y - 14.0), "Slides off this way");
            }
        }
        // What the colors mean.
        let own = r.plan.pieces.positive.iter().filter(|x| **x).count();
        let colors = self.piece_colors(p, r.plan.pieces.parts.len(), r.plan.apart.iter().position(|by| *by == DVec3::ZERO).unwrap_or(0));
        let part = |i: usize| PARTS[i % PARTS.len()];
        let mut rows: Vec<(Color32, &str)> = Vec::new();
        if r.plan.fit == Fit::InTwo && own == 2 {
            let l: Vec<usize> = (0..colors.len()).filter(|&i| r.plan.pieces.positive[i]).map(|i| colors[i]).collect();
            rows.extend([(part(l[0]), "First piece"), (part(l[1]), "Second piece")]);
        } else {
            rows.push((part(self.piece_colors(p, 2, 0)[1]), "Comes off"));
        }
        rows.push((part(p.color), "Stays"));
        if r.plan.joints.iter().any(|j| j.problem.is_none()) {
            rows.push((pal.key, "Key inside"));
        }
        if red {
            rows.push((pal.bad, "Caught that way"));
        }
        rows.push((pal.accent, "Where it is cut"));
        let b = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(142.0, 12.0 + rows.len() as f32 * 21.0));
        paint.rect(b, 8.0, pal.panel.gamma_multiply(0.92), Stroke::new(1.0, pal.line), StrokeKind::Inside);
        for (i, (col, text)) in rows.into_iter().enumerate() {
            let at = b.min + vec2(18.0, 17.0 + i as f32 * 21.0);
            if col == pal.accent {
                paint.line_segment([at - vec2(6.0, 0.0), at + vec2(6.0, 0.0)], Stroke::new(3.0, col));
            } else {
                paint.rect_filled(Rect::from_center_size(at, vec2(12.0, 12.0)), 3.0, col);
            }
            paint.text(at + vec2(14.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.5), pal.text);
        }
    }

    pub fn brush(&self) -> f64 {
        if self.prefs.brush == BrushKind::Fill { self.prefs.fill_size } else { self.prefs.brush_size }
    }

    /// What the brush covers: a ring lying on the surface, or a ball that reaches through it.
    fn brush_shape(&self, paint: &Painter, rect: Rect, at: Pos2, pal: &theme::Palette) {
        let Some((o, d)) = self.seen_ray(rect, at) else { return };
        let Some(p) = self.current() else { return };
        let Some(h) = p.surf.pick(o, d) else { return };
        let (c, n, r) = (h.p + self.part_offset(p), p.surf.m.normal(h.tri), self.brush());
        let erase = if let Drag::Paint { erase } = self.drag { erase } else { self.erasing() };
        let own = if erase || self.taking_off() { pal.erase } else if self.tool == Tool::Color { crate::ink::shown(self.ink_now()) } else { PARTS[self.piece_colors(p, 2, 0)[1] % PARTS.len()] };
        let round = |axis: DVec3, r: f64| -> Vec<Pos2> { ring(axis, c, r).iter().filter_map(|q| self.cam.project(rect, *q)).collect() };
        let draw = |l: Vec<Pos2>, w: f32, col: Color32| {
            paint.add(Shape::line(l.clone(), Stroke::new(w + 1.6, pal.bg.gamma_multiply(0.7))));
            paint.add(Shape::line(l, Stroke::new(w, col)));
        };
        match self.prefs.brush {
            BrushKind::Ball => {
                let back = (self.cam.eye() - c).normalize_or(self.cam.back());
                let side = round(back, r);
                paint.add(Shape::convex_polygon(side.clone(), own.gamma_multiply(0.16), Stroke::NONE));
                // Lines round it make it a ball rather than a disc.
                let u = (self.cam.up() + back * 0.35).normalize();
                for axis in [u, u.cross(back).normalize_or(self.cam.right())] {
                    paint.extend(Shape::dashed_line(&round(axis, r), Stroke::new(1.2, own), 5.0, 4.0));
                }
                draw(side, 1.8, own);
            }
            _ => {
                draw(round(n, r), 2.0, own);
                // A pin standing on the surface shows which way it faces.
                let pin: Vec<Pos2> = [c, c + n * r.max(self.cam.pixel(rect, c) * 14.0) * 0.6].iter().filter_map(|q| self.cam.project(rect, *q)).collect();
                draw(pin, 1.6, own);
            }
        }
    }

    /// What pressing the mouse does with the brush in hand, said next to the pointer.
    fn brush_words(&self) -> Option<&'static str> {
        let k = self.prefs.brush;
        Some(match (self.drag, self.erasing()) {
            (Drag::Paint { erase: true }, _) => "Erasing",
            (Drag::Paint { .. }, _) => "Painting",
            (Drag::Frame { erase: true, .. }, _) => "Erase what is striped",
            (Drag::Frame { .. }, _) => "Paint what is striped",
            (Drag::None, false) if k == BrushKind::Box => "Drag a box to paint",
            (Drag::None, true) if k == BrushKind::Box => "Drag a box to erase",
            (Drag::None, false) if k == BrushKind::Lasso => "Draw round it to paint",
            (Drag::None, true) if k == BrushKind::Lasso => "Draw round it to erase",
            (Drag::None, e) if k == BrushKind::Fill => match self.folds.aim {
                _ if self.reading_folds() => "Reading the model…",
                Aim::Nowhere => return None,
                Aim::Paint => "Click to paint this area",
                Aim::Erase => "Click to erase this area",
                Aim::Painted if !e => "Painted already. Hold Shift to erase",
                _ => "Nothing to erase here",
            },
            (Drag::None, e) => {
                self.seen_ray(self.view, self.hover?).and_then(|(o, d)| self.current()?.surf.pick(o, d))?;
                if e { "Erase" } else { "Paint" }
            }
            _ => return None,
        })
    }

    /// What a click with the Part tool does, and what a held key changes about it.
    fn click_words(&self, rect: Rect, at: Pos2, mods: Modifiers) -> Option<&'static str> {
        if self.drag != Drag::None || self.placing_key {
            return None;
        }
        let (id, ..) = self.part_at(rect, at)?;
        if mods.command && self.parts.len() > 1 && !self.adds(id, mods) {
            return Some(if self.is_chosen(id) { "Leave this part out" } else { "Choose this part too" });
        }
        if self.tool == Tool::Shape {
            let on = self.own_ray(rect, at).is_some_and(|(o, d)| self.on_shape(o, d));
            return Some(if on { "Drag to move it" } else { "Click to put the shape here" });
        }
        if self.tool != Tool::Part || !self.prefs.whole || self.selected != Some(id) || self.natural.hover.is_none() {
            return None;
        }
        if !(self.plane.is_some() || self.paint_shown()) {
            return Some("Click to pick this part");
        }
        let painted = || {
            let (o, d) = self.split_ray(rect, at).or_else(|| self.part_at(rect, at).map(|h| (h.1, h.2)))?;
            let p = self.paint.as_ref()?;
            p.surf.pick(o, d).map(|h| p.mask[h.tri])
        };
        let taken = if self.plane.is_some() { self.pointed_is_taken() } else { painted() == Some(true) };
        Some(match (self.adds(id, mods), taken) {
            (true, true) => "Click to take this one out",
            (true, false) => "Click to add this one",
            (false, true) => "Picked. Hold Ctrl or Shift to take it out",
            (false, false) => "Click to pick this instead. Hold Ctrl or Shift to add it",
        })
    }

    /// Whether a click with the Part tool adds to what is picked or takes out of it. On a part that
    /// isn't being cut, Ctrl chooses that part as well.
    fn adds(&self, id: u64, mods: Modifiers) -> bool {
        self.tool == Tool::Part && self.prefs.whole && self.selected == Some(id) && self.also.is_empty() && (mods.shift || mods.command)
    }

    fn next_stop(&self, rect: Rect, at: Pos2) -> Option<Pos2> {
        let (o, d) = self.own_ray(rect, at)?;
        let p = self.current()?;
        let h = self.paint.as_ref().map_or(&p.surf, |p| &p.surf).pick(o, d)?;
        self.cam.project(rect, self.part_offset(p) + self.fold_near(&h).unwrap_or(h.p))
    }

    fn stop_dots(&self, rect: Rect) -> Vec<Pos2> {
        let Some(p) = &self.paint else { return vec![] };
        let off = self.current().map_or(DVec3::ZERO, |p| self.part_offset(p));
        p.stops.iter().filter_map(|&k| self.cam.project(rect, off + p.surf.m.v[k as usize])).collect()
    }

    pub fn key_dots(&self, rect: Rect) -> Vec<Pos2> {
        let Some(Ok(r)) = &self.ready else { return vec![] };
        let off = self.current().map_or(DVec3::ZERO, |p| self.part_offset(p));
        r.plan
            .joints
            .iter()
            .filter_map(|j| {
                let f = &r.plan.pieces.faces[j.face];
                let own = if j.swapped(&r.plan.settings) { f.b } else { f.a };
                let up = if j.swapped(&r.plan.settings) { -j.length } else { j.length };
                let at = f.frame.at(j.at, f.height(j.at) + up);
                self.cam.project(rect, off + self.piece_offset(r, own) + at)
            })
            .collect()
    }

    fn on_ring(&self, rect: Rect, p: Pos2, c: DVec3, axis: DVec3) -> bool {
        let s = self.cam.pixel(rect, c) * HANDLE as f64;
        let pts: Vec<Pos2> = ring(axis, c, s).iter().filter_map(|q| self.cam.project(rect, *q)).collect();
        pts.windows(2).any(|w| seg(p, w[0], w[1]) < 7.0)
    }

    fn on_arrow(&self, rect: Rect, p: Pos2, c: DVec3, n: DVec3) -> bool {
        let s = self.cam.pixel(rect, c) * HANDLE as f64;
        match (self.cam.project(rect, c + n * s), self.cam.project(rect, c - n * s)) {
            (Some(a), Some(b)) => seg(p, a, b) < 10.0,
            _ => false,
        }
    }

    /// Where the pointer is along the plane's normal.
    fn along(&self, rect: Rect, p: Pos2, c: DVec3, n: DVec3) -> Option<f64> {
        let (o, d) = self.cam.ray(rect, p);
        let k = d.dot(n);
        let den = 1.0 - k * k;
        (den > 1e-3).then(|| {
            let w = o - c;
            (w.dot(n) - k * w.dot(d)) / den
        })
    }

    fn turn_angle(&self, rect: Rect, p: Pos2, c: DVec3, axis: DVec3) -> Option<f64> {
        let (o, d) = self.cam.ray(rect, p);
        let u = axis.any_orthonormal_vector();
        let v = axis.cross(u);
        let k = d.dot(axis);
        if k.abs() > 0.15 {
            let q = o + d * ((c - o).dot(axis) / k) - c;
            return Some(q.dot(v).atan2(q.dot(u)));
        }
        // Seen edge on, the ring turns by how far the pointer goes along it.
        let q = self.cam.project(rect, c)?;
        let side = self.cam.right() * (p.x - q.x) as f64 - self.cam.up() * (p.y - q.y) as f64;
        let run = axis.cross(self.cam.back()).normalize_or(self.cam.right());
        Some(side.dot(run) / HANDLE as f64)
    }

    // ---- Mouse

    fn mouse(&mut self, ui: &Ui, resp: &Response, rect: Rect) {
        self.hover = self.pointer.or_else(|| resp.hover_pos()).or_else(|| resp.interact_pointer_pos());
        let (mods, delta) = ui.input(|i| (i.modifiers, i.pointer.delta()));
        if resp.hovered() {
            let z = ui.input(|i| (i.smooth_scroll_delta.y as f64 * 0.0035).exp() * i.zoom_delta() as f64);
            if (z - 1.0).abs() > 1e-6 {
                self.cam.zoom(z, self.hover, rect);
            }
        }
        // A seam in hand is what it is busy with then.
        if self.busy.is_some() && self.drag != Drag::Seam {
            self.drag = Drag::None;
        }
        if self.joinery.open.is_some() {
            return self.joint_mouse(ui, resp, rect);
        }
        self.read_folds();
        let over = self.hover.filter(|h| rect.contains(*h) && self.drag == Drag::None).and_then(|h| self.seen_ray(rect, h));
        let arrow = matches!(self.drag, Drag::Way { .. }) || self.hover.is_some_and(|h| self.on_way(rect, h));
        self.show_fill(over.filter(|_| !self.tugging && !arrow), self.erasing());
        let Some(pos) = resp.interact_pointer_pos().or(self.hover) else { return };
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);

        // Painting starts on the press itself, everything else once the pointer moves.
        if self.brushing() && !self.tugging && self.busy.is_none() && !self.prefs.brush.frame() && !mods.command && self.also.is_empty() && resp.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) && self.drag == Drag::None && !self.on_way(rect, pos) {
            if let Some((o, d)) = self.seen_ray(rect, pos) {
                if self.current().is_some_and(|p| !p.pin && p.surf.pick(o, d).is_some()) && self.part_at(rect, pos).is_some_and(|h| Some(h.0) == self.selected) {
                    if self.tool == Tool::Color {
                        self.begin_ink();
                    } else {
                        self.begin_paint();
                    }
                    let erase = self.erasing();
                    self.drag = Drag::Paint { erase };
                    self.dab(o, d, erase);
                }
            }
        }
        if resp.drag_started() && self.drag == Drag::None {
            self.drag = self.start_drag(ui, rect, origin, mods);
            if self.drag == Drag::Seam {
                if let Some(p) = self.line_under(rect, origin) {
                    self.start_tug(p);
                }
            }
            if self.drag == Drag::Orbit {
                // Beside the model it goes on turning round the last spot.
                self.pivot = self.spot(rect, origin).or(self.pivot);
                if let Some(p) = self.pivot {
                    self.cam.attend(p);
                }
            }
        }
        match self.drag {
            Drag::None => {}
            Drag::Orbit => match self.pivot {
                Some(p) => self.cam.orbit_round(p, delta),
                None => self.cam.orbit(delta),
            },
            Drag::Pan => self.cam.pan(delta, rect),
            Drag::Paint { erase } => {
                if delta != Vec2::ZERO {
                    // Fill the gaps of a quick stroke.
                    let from = pos - delta;
                    let step = self
                        .current()
                        .map_or(8.0, |p| (self.brush() / self.cam.pixel(rect, p.bounds.center())) as f32 * 0.4)
                        .max(3.0);
                    let n = ((delta.length() / step).ceil() as usize).clamp(1, 24);
                    for i in 1..=n {
                        if let Some((o, d)) = self.seen_ray(rect, from + delta * (i as f32 / n as f32)) {
                            self.dab(o, d, erase);
                        }
                    }
                }
            }
            Drag::Slide { grab } => {
                if let (Some((c, n)), Some((o, _))) = (self.center(), self.plane) {
                    if let Some(t) = self.along(rect, pos, c, n) {
                        let by = n * (t - grab);
                        if by.length() > 1e-9 {
                            self.plane = Some((o + by, n));
                            for a in &mut self.only {
                                *a += by;
                            }
                            self.preview();
                        }
                    }
                }
            }
            Drag::Tilt { axis, last } => {
                if let (Some((c, n)), Some(a)) = (self.center(), self.center().and_then(|(c, _)| self.turn_angle(rect, pos, c, axis))) {
                    let mut by = a - last;
                    by -= (by / std::f64::consts::TAU).round() * std::f64::consts::TAU;
                    if by.abs() > 1e-5 {
                        let q = keymaster_core::glam::DQuat::from_axis_angle(axis, by);
                        let off = self.current().map_or(DVec3::ZERO, |p| self.part_offset(p));
                        self.plane = Some((c - off, (q * n).normalize()));
                        self.drag = Drag::Tilt { axis, last: a };
                        self.preview();
                    }
                }
            }
            Drag::Key(i) => {
                if delta != Vec2::ZERO {
                    if let Some((face, at)) = self.on_face(rect, pos, Some(i)) {
                        self.drag_key(i, face, at);
                    }
                }
            }
            Drag::Seam => {
                if delta != Vec2::ZERO {
                    self.move_tug(rect, pos);
                }
            }
            Drag::Way { front } => {
                if delta != Vec2::ZERO {
                    self.turn_way(rect, pos, front);
                }
            }
            Drag::Stamp => {
                if delta != Vec2::ZERO {
                    if let Some((o, d)) = self.own_ray(rect, pos) {
                        self.put_shape(o, d);
                    }
                }
            }
            Drag::Slice(_) | Drag::Shape { .. } | Drag::JointKey(..) | Drag::JointTurn(..) | Drag::JointWide(..) | Drag::JointPoint(..) | Drag::JointEdge(_) => {}
            Drag::Frame { from, .. } => match self.prefs.brush {
                BrushKind::Box => {
                    let r = Rect::from_two_pos(from, pos);
                    self.frame = vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()];
                }
                _ if self.frame.last().is_none_or(|l| l.distance(pos) > 3.0) => self.frame.push(pos),
                _ => {}
            },
        }
        if self.drag != Drag::None && !ui.input(|i| i.pointer.any_down()) {
            let was = std::mem::replace(&mut self.drag, Drag::None);
            match was {
                Drag::Slice(from) => self.slice(rect, from, pos),
                Drag::Paint { .. } if self.tool == Tool::Color => self.color_painted(),
                Drag::Seam => self.release_tug(),
                Drag::Paint { erase } => {
                    self.look_over(!erase);
                    self.preview();
                }
                Drag::Slide { .. } | Drag::Tilt { .. } | Drag::Stamp | Drag::Way { .. } => self.preview(),
                // How far a joint bends at its new spot is worked out in the background.
                Drag::Key(_) if self.prefs.moving().is_some() => self.wish(0.0),
                Drag::Frame { erase, .. } => {
                    let line = std::mem::take(&mut self.frame);
                    self.paint_frame(rect, line, erase);
                }
                _ => {}
            }
        }
        let press = self.press.take();
        if (press.is_some() || resp.clicked()) && self.busy.is_none() && !self.on_way(rect, pos) {
            let shift = press.unwrap_or(mods.shift);
            self.click(rect, pos, Modifiers { shift, ..mods });
        }
        if resp.double_clicked() && self.tool == Tool::Plane && self.busy.is_none() {
            // Bring the plane to the spot.
            if let (Some((o, d)), Some((_, n))) = (self.seen_ray(rect, pos), self.plane) {
                if let Some(h) = self.current().and_then(|p| p.surf.pick(o, d)) {
                    self.plane = Some((h.p, n));
                    self.preview();
                }
            }
        }
        if resp.secondary_clicked() {
            if let Some(i) = self.key_dots(rect).iter().position(|k| k.distance(pos) < 12.0) {
                if let Some(Ok(r)) = &mut self.ready {
                    r.plan.joints.remove(i);
                    self.recheck_keys();
                }
            } else if self.tool == Tool::Outline {
                self.outline_back();
            }
        }
        let c = match self.drag {
            Drag::Orbit | Drag::Pan => Some(CursorIcon::Grabbing),
            Drag::Slide { .. } | Drag::Tilt { .. } | Drag::Key(_) | Drag::Seam | Drag::Stamp | Drag::Way { .. } => Some(CursorIcon::Grabbing),
            Drag::None if self.on_way(rect, pos) => Some(CursorIcon::Grab),
            Drag::None if self.own_ray(rect, pos).is_some_and(|(o, d)| self.on_shape(o, d)) => Some(CursorIcon::Grab),
            Drag::None if self.line_under(rect, pos).is_some() => Some(CursorIcon::Grab),
            _ if self.tugging => None,
            _ if self.tool == Tool::Slice || self.placing_key || self.tool == Tool::Outline || self.tool == Tool::Part || self.tool == Tool::Shape || (self.brushing() && self.prefs.brush.frame()) => Some(CursorIcon::Crosshair),
            _ => None,
        };
        if let Some(c) = c.filter(|_| resp.hovered()) {
            ui.ctx().set_cursor_icon(c);
        }
    }

    pub fn start_drag(&self, ui: &Ui, rect: Rect, p: Pos2, mods: Modifiers) -> Drag {
        let (first, middle) = ui.input(|i| (i.pointer.primary_down(), i.pointer.middle_down()));
        if middle || (!first && mods.shift) {
            return Drag::Pan;
        }
        if !first || mods.alt || self.busy.is_some() {
            return Drag::Orbit;
        }
        if self.on_way(rect, p) {
            return Drag::Way { front: self.way_in_front() };
        }
        if let Some(i) = self.key_dots(rect).iter().position(|k| k.distance(p) < 12.0) {
            return Drag::Key(i);
        }
        if self.line_under(rect, p).is_some() {
            return Drag::Seam;
        }
        if self.tugging {
            return Drag::Orbit;
        }
        if let Some((c, n)) = self.center() {
            if self.on_arrow(rect, p, c, n) {
                if let Some(grab) = self.along(rect, p, c, n) {
                    return Drag::Slide { grab };
                }
            }
            for (axis, _) in tilt_axes(n) {
                if self.on_ring(rect, p, c, axis) {
                    if let Some(last) = self.turn_angle(rect, p, c, axis) {
                        return Drag::Tilt { axis, last };
                    }
                }
            }
        }
        if self.own_ray(rect, p).is_some_and(|(o, d)| self.on_shape(o, d)) {
            return Drag::Stamp;
        }
        if self.tool == Tool::Slice {
            return Drag::Slice(p);
        }
        if self.brushing() && self.prefs.brush.frame() && !mods.command && self.also.is_empty() && self.current().is_some_and(|p| !p.pin) {
            return Drag::Frame { from: p, erase: self.erasing() };
        }
        Drag::Orbit
    }

    fn click(&mut self, rect: Rect, p: Pos2, mods: Modifiers) {
        if self.tool == Tool::Joint {
            return self.joint_click(rect, p);
        }
        // A click that didn't move the line changes nothing.
        if self.tugging || self.line_under(rect, p).is_some() {
            return;
        }
        // A planned cut shows the chosen part pulled apart, so clicks go to where it is seen.
        let apart = self.split_ray(rect, p).filter(|_| self.tool == Tool::Part && self.also.is_empty()).zip(self.selected).map(|((o, d), id)| (id, o, d));
        let on = apart.or_else(|| self.part_at(rect, p));
        if let (true, Tool::Color, Some((id, o, d))) = (mods.command, self.tool, on) {
            return self.pick_ink(id, o, d);
        }
        if mods.command && !on.is_some_and(|(id, ..)| self.adds(id, mods)) {
            if let Some((id, ..)) = on {
                self.choose_also(id);
            }
            return;
        }
        if self.placing_key {
            if let Some((face, at)) = self.on_face(rect, p, None) {
                self.placing_key = false;
                self.add_key(face, at);
            }
            return;
        }
        if self.pulled() && self.paint_shown() {
            // Back together first: there is nothing to draw on while it is apart.
            self.peek = false;
            return;
        }
        if self.tool == Tool::Outline {
            if self.stop_dots(rect).first().is_some_and(|d| d.distance(p) < 12.0) {
                if let Some((o, d)) = self.own_ray(rect, p) {
                    self.outline_click(o, d, true);
                }
                return;
            }
        }
        let Some((id, o, d)) = on else { return };
        let same = self.selected == Some(id) && self.also.is_empty();
        if !same {
            self.select(Some(id));
        }
        match self.tool {
            Tool::Part if self.adds(id, mods) => self.take_part_too(o, d),
            Tool::Part => self.take_part(o, d),
            Tool::Outline if same => self.outline_click(o, d, false),
            Tool::Shape => {
                if self.put_shape(o, d) {
                    self.preview();
                }
            }
            Tool::Paint | Tool::Color if same && self.prefs.brush.frame() => self.say("Hold the mouse button and drag to draw round what you want.", false),
            _ => {}
        }
    }

    /// Cut face and place on it under the pointer. A key being dragged stays on its face.
    fn on_face(&self, rect: Rect, p: Pos2, key: Option<usize>) -> Option<(usize, DVec2)> {
        let Some(Ok(r)) = &self.ready else { return None };
        let (o, d) = self.own_ray(rect, p)?;
        let swap = key.map_or(r.plan.settings.swap, |k| r.plan.joints[k].swapped(&r.plan.settings));
        let hit = |i: usize| {
            let f = &r.plan.pieces.faces[i];
            let o = o - self.piece_offset(r, if swap { f.b } else { f.a });
            let k = d.dot(f.frame.n);
            (k.abs() > 1e-6).then(|| {
                let mut h = key.map_or(0.0, |k| r.plan.joints[k].length * if swap { -1.0 } else { 1.0 });
                let mut at = DVec2::ZERO;
                for _ in 0..3 {
                    at = f.frame.to_2d(o + d * ((h - f.frame.height(o)) / k));
                    h = f.height(at) + key.map_or(0.0, |k| r.plan.joints[k].length * if swap { -1.0 } else { 1.0 });
                }
                at
            })
        };
        if let Some(k) = key {
            let i = r.plan.joints[k].face;
            return hit(i).map(|a| (i, a));
        }
        (0..r.plan.pieces.faces.len()).find_map(|i| {
            let a = hit(i)?;
            (keymaster_core::cap::clearance(a, &r.plan.pieces.faces[i].outline) > 0.0).then_some((i, a))
        })
    }

    /// A line drawn on the screen becomes a plane seen edge on.
    fn slice(&mut self, rect: Rect, a: Pos2, b: Pos2) {
        if a.distance(b) < 12.0 {
            return;
        }
        let Some((o, d1)) = self.own_ray(rect, a) else { return };
        let Some((_, d2)) = self.own_ray(rect, b) else { return };
        let n = d1.cross(d2).normalize_or(DVec3::Z);
        // Point it up, so the first piece is the upper one.
        let n = if n.z < -1e-6 { -n } else { n };
        let c = self.current().map_or(DVec3::ZERO, |p| p.bounds.center());
        self.drop_paint();
        self.plane = Some((c - n * (c - o).dot(n), n));
        self.only.clear();
        self.preview();
    }

    fn view_buttons(&mut self, ui: &mut Ui, rect: Rect) {
        // Axis widget, top right: click a ball to look from that side.
        let c = rect.right_top() + vec2(-54.0, 54.0);
        let pal = theme::of(ui);
        let axes = [
            (DVec3::X, "X", Color32::from_rgb(232, 84, 84)),
            (DVec3::Y, "Y", Color32::from_rgb(92, 178, 92)),
            (DVec3::Z, "Z", Color32::from_rgb(78, 136, 236)),
        ];
        let mut balls: Vec<(f64, Pos2, DVec3, &str, Color32, bool)> = axes
            .iter()
            .flat_map(|&(a, l, col)| [(a, l, col, true), (-a, l, col, false)])
            .map(|(a, l, col, plus)| {
                let p = c + vec2(a.dot(self.cam.right()) as f32, -a.dot(self.cam.up()) as f32) * 32.0;
                (a.dot(self.cam.back()), p, a, l, col, plus)
            })
            .collect();
        balls.sort_by(|a, b| a.0.total_cmp(&b.0));
        for (_, p, a, l, col, plus) in balls {
            let r = ui.interact(Rect::from_center_size(p, vec2(20.0, 20.0)), ui.scope_id().with(("axis", l, plus)), Sense::click());
            let name = match (l, plus) {
                ("X", true) => "Look from the right",
                ("X", _) => "Look from the left",
                ("Y", true) => "Look from the back",
                ("Y", _) => "Look from the front",
                (_, true) => "Look from above",
                _ => "Look from below",
            };
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, name));
            if plus {
                ui.painter().line_segment([c, p], Stroke::new(2.0, col));
                ui.painter().circle_filled(p, 9.0, col);
                ui.painter().text(p, Align2::CENTER_CENTER, l, FontId::proportional(11.0), Color32::WHITE);
            } else {
                ui.painter().circle(p, 6.0, col.gamma_multiply(0.35), Stroke::new(1.5, col));
            }
            if r.hovered() {
                ui.painter().circle_stroke(p, 11.0, Stroke::new(1.5, pal.text));
            }
            if r.on_hover_text(name).clicked() {
                let half = std::f64::consts::FRAC_PI_2;
                let (yaw, pitch) = if a.z.abs() > 0.5 {
                    (0.0, a.z * 1.55)
                } else if a.x.abs() > 0.5 {
                    (a.x * half, 0.0)
                } else {
                    (if a.y > 0.0 { half * 2.0 } else { 0.0 }, 0.0)
                };
                self.cam.look(yaw, pitch);
            }
        }
    }
}

fn tilt_axes(n: DVec3) -> [(DVec3, Color32); 2] {
    let u = DVec3::Z.cross(n);
    let u = if u.length() > 1e-3 { u.normalize() } else { DVec3::X };
    [(u, Color32::from_rgb(96, 158, 240)), (n.cross(u), Color32::from_rgb(120, 200, 150))]
}

/// A few words next to the pointer, with a dot in the color of what they are about.
pub fn tag(paint: &Painter, at: Pos2, text: &str, col: Color32, pal: &theme::Palette) {
    let own = paint.layout_no_wrap(text.into(), FontId::proportional(13.0), pal.text);
    let size = own.size() + vec2(30.0, 10.0);
    let all = paint.clip_rect();
    // On the other side of the pointer where there is no room.
    let x = if at.x + 18.0 + size.x > all.max.x { at.x - 14.0 - size.x } else { at.x + 18.0 };
    let x = x.max(all.min.x + 6.0);
    let r = Rect::from_min_size(pos2(x, (at.y + 18.0).min(all.max.y - size.y)), size);
    paint.rect(r, 7.0, pal.panel, Stroke::new(1.0, col), StrokeKind::Inside);
    paint.circle_filled(pos2(r.min.x + 12.0, r.center().y), 4.0, col);
    paint.galley(r.min + vec2(22.0, 5.0), own, pal.text);
}

/// A line in space, drawn over everything.
pub fn ring_line(cam: &crate::camera::Camera, paint: &Painter, rect: Rect, l: &[DVec3], s: Stroke) {
    for w in l.windows(2) {
        if let (Some(a), Some(b)) = (cam.project(rect, w[0]), cam.project(rect, w[1])) {
            paint.line_segment([a, b], s);
        }
    }
}

pub fn ring(axis: DVec3, c: DVec3, r: f64) -> Vec<DVec3> {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    (0..=72)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / 72.0;
            c + (u * a.cos() + v * a.sin()) * r
        })
        .collect()
}

fn seg(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let d = b - a;
    let t = if d.length_sq() > 0.0 { ((p - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + d * t)
}

fn box_lines(b: &Aabb, c: Color32, w: f32, out: &mut Vec<Line>) {
    let p = |i: usize| {
        DVec3::new(
            if i & 1 == 0 { b.min.x } else { b.max.x },
            if i & 2 == 0 { b.min.y } else { b.max.y },
            if i & 4 == 0 { b.min.z } else { b.max.z },
        )
    };
    for i in 0..8 {
        for k in [1, 2, 4] {
            if i & k == 0 {
                out.push(Line::new(p(i), p(i | k), c, w));
            }
        }
    }
}

/// Outline of a cut plane where it passes the part's box, a little larger than the part.
fn plane_frame(b: &Aabb, o: DVec3, n: DVec3, off: DVec3, c: Color32, out: &mut Vec<Line>) {
    let pad = b.size().max_element() * 0.06;
    let b = Aabb { min: b.min - pad, max: b.max + pad };
    let f = keymaster_core::cap::Frame::new(o, n);
    let corner = |i: usize| {
        DVec3::new(
            if i & 1 == 0 { b.min.x } else { b.max.x },
            if i & 2 == 0 { b.min.y } else { b.max.y },
            if i & 4 == 0 { b.min.z } else { b.max.z },
        )
    };
    let mut pts = Vec::new();
    for i in 0..8 {
        for k in [1, 2, 4] {
            if i & k == 0 {
                let (p, q) = (corner(i), corner(i | k));
                let (hp, hq) = ((p - o).dot(n), (q - o).dot(n));
                if (hp < 0.0) != (hq < 0.0) {
                    pts.push(p.lerp(q, hp / (hp - hq)));
                }
            }
        }
    }
    if pts.len() < 3 {
        return;
    }
    let mid = pts.iter().sum::<DVec3>() / pts.len() as f64;
    let m = f.to_2d(mid);
    pts.sort_by(|a, b| {
        let g = |p: &DVec3| {
            let d = f.to_2d(*p) - m;
            d.y.atan2(d.x)
        };
        g(a).total_cmp(&g(b))
    });
    for i in 0..pts.len() {
        out.push(Line::new(off + pts[i], off + pts[(i + 1) % pts.len()], c.gamma_multiply(0.8), 1.8));
    }
}


/// Moves the start of a ray to where the section leaves something to see.
pub fn into_view(section: Option<Section>, o: DVec3, d: DVec3) -> Option<DVec3> {
    let Some((n, at)) = section.map(|s| s.plane()) else { return Some(o) };
    let (out, toward) = (o.dot(n) - at, -d.dot(n));
    if out <= 0.0 {
        Some(o)
    } else if toward > 1e-9 {
        Some(o + d * (out / toward))
    } else {
        None
    }
}
