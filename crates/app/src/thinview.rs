//! Thin spots: walls too thin to print, shown in red over the parts.

use crate::app::App;
use crate::model::{guarded, Done, Part};
use crate::render::GpuMesh;
use crate::theme::Palette;
use eframe::egui::{pos2, vec2, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};
use keymaster_core::glam::DVec3;
use keymaster_core::mesh::{Aabb, TriMesh};
use keymaster_core::thin::{across, thin, Across};
use std::collections::HashMap;
use std::sync::Arc;

/// The thin walls of one surface, right where they are: lifted off it, they look loose in a narrow
/// groove.
pub struct Found {
    pub mesh: TriMesh,
    /// Which triangles of the surface those are.
    on: Vec<bool>,
    /// Where each of them is thinnest, the largest first. None where there is too little to matter.
    walls: Vec<Across>,
    /// Whether small detail is as thin.
    detail: bool,
}

/// How many of the walls get their thickness written beside them.
const MARKS: usize = 6;

/// A thickness in words.
fn mm(t: f64) -> String {
    match t {
        t if t < 0.095 => "under 0.1 mm".into(),
        t if t < 0.995 => format!("{t:.2} mm"),
        t => format!("{t:.1} mm"),
    }
}

#[derive(Default)]
pub struct ThinView {
    pub on: bool,
    /// By surface, for one limit. `None` where it couldn't be worked out.
    found: HashMap<usize, Option<Found>>,
    limit: f64,
    seeking: Option<usize>,
    /// The wall the view was last taken to: the part, and which of its walls.
    shown: Option<(u64, usize)>,
    pub gpu: HashMap<usize, GpuMesh>,
}

impl App {
    pub fn finding_thin(&self) -> bool {
        self.thin.seeking.is_some()
    }

    /// Checks the parts that are shown, one after the other.
    pub fn find_thin(&mut self) {
        let limit = self.prefs.material().thinnest;
        if limit != self.thin.limit {
            self.thin.limit = limit;
            self.thin.found.clear();
            self.thin.gpu.clear();
            self.thin.shown = None;
        }
        if !self.thin.on || self.thin.seeking.is_some() {
            return;
        }
        let new = |s: usize| !self.thin.found.contains_key(&s);
        let Some(s) = self.parts.iter().filter(|p| p.visible && new(Arc::as_ptr(&p.surf) as usize)).map(|p| p.surf.clone()).next() else { return };
        self.thin.seeking = Some(Arc::as_ptr(&s) as usize);
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let found = guarded(|| {
                let t = thin(&s.m, &s.tree, limit);
                let mut mesh = TriMesh::default();
                for i in (0..t.on.len()).filter(|&i| t.any() && t.on[i]) {
                    let k = mesh.v.len() as u32;
                    mesh.v.extend(s.m.tri(i));
                    mesh.t.push([k, k + 1, k + 2]);
                }
                let detail = t.only_detail();
                Found { walls: if t.any() { t.walls } else { Vec::new() }, on: t.on, mesh, detail }
            })
            .ok();
            let _ = tx.send(Done::Thin(s, limit, found));
            ctx.request_repaint();
        });
    }

    pub fn thin_found(&mut self, key: usize, limit: f64, found: Option<Found>) {
        self.thin.seeking = None;
        if limit == self.thin.limit && self.parts.iter().any(|p| Arc::as_ptr(&p.surf) as usize == key) {
            if let Some(f) = found.as_ref().filter(|f| !f.mesh.t.is_empty()) {
                self.thin.gpu.insert(key, self.render.upload(&f.mesh, None));
            }
            self.thin.found.insert(key, found);
        }
    }

    /// Forgets surfaces that are gone.
    pub fn trim_thin(&mut self, live: &[usize]) {
        self.thin.found.retain(|k, _| live.contains(k));
        self.thin.gpu.retain(|k, _| live.contains(k));
    }

    fn found_on(&self, p: &Part) -> Option<&Found> {
        self.thin.found.get(&(Arc::as_ptr(&p.surf) as usize))?.as_ref()
    }

    /// Every thin wall of the parts that are shown, as the part and which of its walls.
    fn thin_walls(&self) -> Vec<(u64, usize)> {
        self.parts.iter().filter(|p| p.visible).flat_map(|p| (0..self.found_on(p).map_or(0, |f| f.walls.len())).map(|i| (p.id, i))).collect()
    }

    /// Which of how many walls the view was last taken to, counted from 1, or 0 before that.
    pub fn thin_place(&self) -> (usize, usize) {
        let all = self.thin_walls();
        (all.iter().position(|w| Some(*w) == self.thin.shown).map_or(0, |i| i + 1), all.len())
    }

    /// Takes the view to the next thin wall, from a side where it can be seen.
    pub fn show_thin(&mut self) {
        let all = self.thin_walls();
        let Some(&(id, i)) = all.get(self.thin_place().0 % all.len().max(1)) else { return };
        self.thin.shown = Some((id, i));
        let Some((p, w)) = self.parts.iter().find(|p| p.id == id).and_then(|p| Some((p, self.found_on(p)?.walls[i]))) else { return };
        let off = self.part_offset(p);
        let n = (w.from - w.to).normalize();
        let now = self.cam.back();
        // Slanted, so its face and how thin it is both show, and as little turning as possible.
        const WAYS: usize = 24;
        let mut best: Option<(f64, f64, f64)> = None;
        for k in 0..WAYS {
            for pitch in [-0.6, -0.25, 0.1, 0.45, 0.8] {
                let mut c = self.cam;
                (c.yaw, c.pitch) = (std::f64::consts::TAU * k as f64 / WAYS as f64, pitch);
                let back = c.back();
                let (near, out) = if back.dot(n) > 0.0 { (w.from, n) } else { (w.to, -n) };
                let free = self.seen_from(near + out * 1e-3 + off, back);
                let score = (back.dot(n).abs() - 0.5).abs() * 1.5 - back.dot(now) * 0.4 + if free { 0.0 } else { 10.0 };
                if best.is_none_or(|b| score < b.0) {
                    best = Some((score, c.yaw, pitch));
                }
            }
        }
        let mid = (w.from + w.to) / 2.0 + off;
        let half = DVec3::splat((p.bounds.size().length() * 0.1).max(w.thick() * 6.0));
        self.cam.frame(Aabb { min: mid - half, max: mid + half }, false);
        if let Some((_, yaw, pitch)) = best {
            self.cam.look(yaw, pitch);
        }
    }

    /// Whether nothing that is shown lies between a place and the eye in that direction.
    fn seen_from(&self, at: DVec3, back: DVec3) -> bool {
        self.in_view(at) && !self.parts.iter().filter(|p| p.visible).any(|p| p.surf.tree.ray(&p.surf.m, at - self.part_offset(p), back, 1e-3, 1e9).is_some_and(|h| self.in_view(at + back * h.t)))
    }

    /// Two arrows on every thin wall that can be seen, from one side and the other, with how thick
    /// it is there. Under the pointer it is measured right there.
    pub fn thin_marks(&self, paint: &Painter, rect: Rect, pointer: Option<Pos2>, pal: &Palette) {
        if !self.thin.on {
            return;
        }
        let mut taken: Vec<Pos2> = Vec::new();
        if let Some((h, w)) = pointer.and_then(|h| Some((h, self.thin_at(rect, h)?))) {
            self.caliper(paint, rect, w, true, pal);
            taken.push(h);
        }
        let mut l = self.thin_walls();
        l.sort_by_key(|w| (Some(*w) != self.thin.shown, w.1));
        for (id, i) in l.into_iter().take(MARKS * 8) {
            let Some(p) = self.parts.iter().find(|p| p.id == id && !(self.pulled() && self.selected == Some(id))) else { continue };
            let Some(f) = self.found_on(p) else { continue };
            let off = self.part_offset(p);
            let w = Across { from: f.walls[i].from + off, to: f.walls[i].to + off };
            let Some(at) = self.cam.project(rect, w.from).filter(|at| rect.contains(*at) && taken.iter().all(|t| t.distance(*at) > 90.0)) else { continue };
            let (n, back) = ((w.from - w.to).normalize(), self.cam.back());
            if [(w.from, n), (w.to, -n)].iter().any(|(p, n)| n.dot(back) > -0.05 && self.seen_from(*p + *n * 1e-3, (self.cam.eye() - *p).normalize())) {
                self.caliper(paint, rect, w, false, pal);
                taken.push(at);
                if taken.len() >= MARKS {
                    break;
                }
            }
        }
    }

    /// The thin wall under the pointer, as it is shown.
    fn thin_at(&self, rect: Rect, h: Pos2) -> Option<Across> {
        let (id, o, d) = self.part_at(rect, h)?;
        let p = self.parts.iter().find(|p| p.id == id)?;
        let hit = p.surf.pick(o, d)?;
        self.found_on(p).filter(|f| !f.walls.is_empty() && f.on[hit.tri])?;
        let (w, off) = (across(&p.surf.m, &p.surf.tree, hit.tri, hit.p, self.thin.limit)?, self.part_offset(p));
        Some(Across { from: w.from + off, to: w.to + off })
    }

    fn caliper(&self, paint: &Painter, rect: Rect, w: Across, hot: bool, pal: &Palette) {
        let n = (w.from - w.to).normalize();
        let long = self.cam.pixel(rect, w.from) * 32.0;
        let ends: Vec<Option<[Pos2; 2]>> = [(w.from, n), (w.to, -n)].map(|(p, n)| Some([self.cam.project(rect, p + n * long)?, self.cam.project(rect, p)?])).to_vec();
        for (width, col) in [(6.0, pal.bg), (2.5, pal.bad)] {
            for [a, b] in ends.iter().flatten().copied() {
                let d = b - a;
                if d.length() > 7.0 {
                    let d = d.normalized();
                    let side = vec2(-d.y, d.x) * 6.0;
                    paint.line_segment([a, b - d * 8.0], Stroke::new(width, col));
                    paint.add(Shape::convex_polygon(vec![b, b - d * 11.0 + side, b - d * 11.0 - side], col, Stroke::new(width - 2.5, col)));
                } else {
                    // Seen straight on there is no room for an arrow.
                    paint.circle_stroke(b, 5.0, Stroke::new(width, col));
                }
            }
        }
        let Some(at) = self.cam.project(rect, w.from) else { return };
        let own = paint.layout_no_wrap(mm(w.thick()), FontId::proportional(13.0), pal.text);
        let size = own.size() + vec2(14.0, 8.0);
        let top = ends.iter().flatten().flatten().map(|p| p.y).fold(at.y, f32::min);
        let r = Rect::from_min_size(pos2(at.x - size.x / 2.0, top - size.y - if hot { 14.0 } else { 8.0 }), size);
        paint.rect(r, 7.0, pal.panel, Stroke::new(if hot { 2.0 } else { 1.0 }, pal.bad), StrokeKind::Inside);
        paint.galley(r.min + vec2(7.0, 4.0), own, pal.text);
    }

    /// What was found on the parts that are shown, and whether it is bad news.
    pub fn thin_words(&self) -> (String, bool) {
        let limit = self.prefs.material().thinnest;
        if self.finding_thin() {
            return (format!("Looking for walls under {limit:.1} mm…"), false);
        }
        let shown: Vec<&Part> = self.parts.iter().filter(|p| p.visible).collect();
        let bad: Vec<&Part> = shown.iter().filter(|p| self.found_on(p).is_some_and(|f| !f.walls.is_empty())).copied().collect();
        if let Some(l) = self.thin_least() {
            let on = match bad[..] {
                _ if shown.len() == 1 => String::new(),
                [one] => format!(" on {}", one.name),
                _ => format!(" on {} parts", bad.len()),
            };
            return (format!("The red walls{on} may not print: under {limit:.1} mm, down to {}.", mm(l).trim_start_matches("under ")), true);
        }
        if shown.iter().any(|p| self.found_on(p).is_none()) {
            return ("Some parts couldn't be checked for thin walls.".into(), true);
        }
        let detail = shown.iter().any(|p| self.found_on(p).is_some_and(|f| f.detail));
        (format!("No walls under {limit:.1} mm.{}", if detail { " Some small detail is finer and may print a little soft." } else { "" }), false)
    }

    fn thin_least(&self) -> Option<f64> {
        let shown = self.parts.iter().filter(|p| p.visible).filter_map(|p| self.found_on(p));
        shown.flat_map(|f| f.walls.iter().map(|w| w.thick())).reduce(f64::min)
    }

    /// What red means and what helps against it.
    pub fn thin_help(&self) -> String {
        let limit = self.prefs.material().thinnest;
        let mut t = format!("Red walls have less than {limit:.1} mm between their two sides. The arrows show which sides, and point at red to measure there. ");
        t += if self.prefs.resin { "In resin they can warp or break. " } else { "Your nozzle can't lay them down properly. " };
        match self.thin_least().map(|l| (limit / l * 100.0 / 5.0).ceil() * 5.0) {
            Some(by) if by <= 200.0 => t += &format!("Scaling the part to {by:.0} % makes all of them thick enough. Otherwise thicken them in the program the model comes from."),
            _ => t += "Make the part larger, or thicken them in the program the model comes from.",
        }
        t
    }
}
