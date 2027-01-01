//! Cutting with a shape that is pressed into the surface, or with another model.

use crate::app::{App, Tool};
use crate::joint::find;
use crate::meet::names;
use crate::model::{self, Beside, Done, Fit, Part, Plan, Spec};
use crate::theme::{self, bold, hint, number, row, segmented};
use crate::viewport::ring_line;
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{self, Kind, Settings};
use keymaster_core::select::Surface;
use keymaster_core::slide;
use keymaster_core::stamp::{cut_by, stamp, Figure, Stamp};
use std::sync::Arc;

/// The shape in hand. It keeps its size from one spot to the next.
pub struct Shaping {
    /// Where it stands on the part, and which way is out.
    pub at: Option<(DVec3, DVec3)>,
    pub figure: Figure,
    /// 0 until it is first put down, when the model says what is a good size.
    pub wide: f64,
    pub high: f64,
    pub deep: f64,
    pub turn: f64,
    pub keep: bool,
    /// Straight in as the view looks, rather than square to the surface.
    pub as_seen: bool,
}

impl Default for Shaping {
    fn default() -> Self {
        Shaping { at: None, figure: Figure::Round, wide: 0.0, high: 0.0, deep: 0.0, turn: 0.0, keep: true, as_seen: false }
    }
}

impl Shaping {
    pub fn stamp(&self) -> Option<Stamp> {
        self.at.map(|(o, n)| Stamp { o, n, figure: self.figure, wide: self.wide, high: self.high, turn: self.turn, deep: self.deep, keep: self.keep })
    }
}

/// Which way the surface faces round a spot, over the size of the shape.
fn faces(s: &Surface, p: DVec3, own: DVec3, r: f64) -> DVec3 {
    let l = s.tree.in_sphere(&s.m, p, r);
    l.into_iter().filter(|&t| s.m.normal(t).dot(own) > 0.3).map(|t| s.m.cross(t)).sum::<DVec3>().try_normalize().unwrap_or(own)
}

/// The plan for a shape.
pub fn plan(s: &Arc<Surface>, by: &Stamp, k: &Settings) -> Result<Plan, String> {
    // Those need a level cut through one solid.
    let k = Settings { kind: if k.kind == Kind::Moving { Kind::Peg } else { k.kind }, ..k.clone() };
    let c = stamp(&s.m, by, k.gap)?;
    let joints = joints::place(&s.m, &s.tree, &c.pieces.faces, &k);
    Ok(Plan::of(s.clone(), c.pieces, joints, k, c.rings, Fit::Slides))
}

/// Cuts one part with another. What was inside is a part of its own or gone, and so is the one
/// that cut unless it stays.
pub fn cut_with(a: Part, b: Part, k: &Settings, keep: bool, stays: bool, beside: &Beside) -> Result<Done, String> {
    if !find(&[a.clone(), b.clone()]).is_empty() {
        return Err("These two have a joint already. Combine them first.".into());
    }
    let c = cut_by(a.mesh(), b.mesh(), keep)?;
    let free = slide::ways(&c.pieces).iter().all(|w| w.2.free());
    let joints = joints::place(&a.surf.m, &a.surf.tree, &c.pieces.faces, k);
    let keys = joints.iter().filter(|j| j.problem.is_none()).count();
    let mut plan = Plan::of(a.surf.clone(), c.pieces, joints, k.clone(), c.rings, if free { Fit::Slides } else { Fit::Stuck });
    plan.lay_out(a.spread, beside, false);
    let n = plan.pieces.parts.len();
    // The part that stays where it is keeps its name.
    let main = plan.pieces.positive.iter().position(|p| !p).unwrap_or(0);
    let (mut parts, mut warn) = model::finish(&a, &plan, beside);
    (parts[main].id, parts[main].name, parts[main].color) = (a.id, a.name.clone(), a.color);
    // What came out takes the color of what cut it.
    (0..parts.len()).filter(|&i| i != main).for_each(|i| parts[i].color = b.color + stays as usize);
    parts.swap(0, main);
    if stays {
        parts.push(b.clone());
    }
    if !free {
        warn.push("One part wraps around another, so they may catch when you put them together.".into());
    }
    let said = match (n, keep) {
        (1, _) => format!("“{}” left its shape in “{}”.", b.name, a.name),
        (_, false) => format!("“{}” cut “{}” into {n} parts.", b.name, a.name),
        _ => format!("“{}” cut “{}” into {n} parts, with {keys} {}.", b.name, a.name, if keys == 1 { "key" } else { "keys" }),
    };
    Ok(Done::Met { ids: [a.id, b.id], parts, said, warn })
}

impl App {
    pub fn shape_spec(&self) -> Option<Spec> {
        self.shaping.stamp().map(Spec::Stamp)
    }

    /// Puts the shape where a ray meets the part.
    pub fn put_shape(&mut self, o: DVec3, d: DVec3) -> bool {
        let Some(p) = self.current() else { return false };
        let s = p.surf.clone();
        let Some(h) = s.pick(o, d) else { return false };
        let z = &mut self.shaping;
        if z.wide == 0.0 {
            let size = p_size(&s);
            z.wide = (size * 0.12).round().clamp(4.0, 40.0);
            (z.high, z.deep) = (z.wide, (z.wide * 0.4).round().max(2.0));
        }
        let own = s.m.normal(h.tri);
        let n = if z.as_seen { -d } else { faces(&s, h.p, own, z.wide.max(z.high) / 2.0) };
        self.shaping.at = Some((h.p, n));
        true
    }

    /// Whether the shape is under a ray, to be dragged along.
    pub fn on_shape(&self, o: DVec3, d: DVec3) -> bool {
        let Some((at, _)) = self.shaping.at.filter(|_| self.tool == Tool::Shape && !self.pulled()) else { return false };
        self.current().and_then(|p| p.surf.pick(o, d)).is_some_and(|h| h.p.distance(at) < self.shaping.wide.max(self.shaping.high) / 2.0)
    }

    pub fn shape_settings(&mut self, ui: &mut Ui) {
        hint(ui, "Click the model to put a shape there, and drag it to move it. What is inside comes out as a part, or leaves a hole.");
        let was = self.shaping.stamp();
        let z = &mut self.shaping;
        let mut anew = false;
        segmented(ui, "figure", &mut z.figure, &[(Figure::Round, "Round"), (Figure::Square, "Square"), (Figure::Six, "Six-sided")]);
        segmented(ui, "inside", &mut z.keep, &[(true, "Make it a part"), (false, "Make a hole")]);
        if z.wide > 0.0 {
            row(ui, "Width", "Size across", |ui| number(ui, &mut z.wide, 1.0..=500.0, 0.1, "mm"));
            row(ui, "Height", "Size up and down", |ui| number(ui, &mut z.high, 1.0..=500.0, 0.1, "mm"));
            row(ui, "Goes in", "How deep it goes, from the spot you clicked. Deeper than the model is thick cuts right through.", |ui| number(ui, &mut z.deep, 0.5..=1000.0, 0.1, "mm"));
            row(ui, "Turn", "Turns the shape on the surface", |ui| number(ui, &mut z.turn, -180.0..=180.0, 1.0, "°"));
        }
        ui.label("Goes straight in");
        anew |= segmented(ui, "way", &mut z.as_seen, &[(false, "From the surface"), (true, "As I look")]);
        if anew {
            // From where it stands now, the other way.
            if let (Some((o, _)), Some(s)) = (z.at, self.current().map(|p| p.surf.clone())) {
                let own = s.tree.nearest(&s.m, o).map_or(DVec3::Z, |h| s.m.normal(h.tri));
                let r = self.shaping.wide.max(self.shaping.high) / 2.0;
                let n = if self.shaping.as_seen { self.cam.back() } else { faces(&s, o, own, r) };
                self.shaping.at = Some((o, n));
            }
        }
        let close = |a: &Stamp, b: &Stamp| {
            // Showing a value rounds it, which isn't a change.
            [(a.wide, b.wide), (a.high, b.high), (a.deep, b.deep), (a.turn, b.turn)].iter().all(|(x, y)| (x - y).abs() < 0.051) && a.n == b.n && a.figure == b.figure && a.keep == b.keep
        };
        match (was, self.shaping.stamp()) {
            (Some(a), Some(b)) if !close(&a, &b) => self.preview(),
            (Some(a), Some(_)) => (self.shaping.wide, self.shaping.high, self.shaping.deep, self.shaping.turn) = (a.wide, a.high, a.deep, a.turn),
            _ => {}
        }
    }

    /// What Cut will do, for the line above it.
    pub fn shape_words(&self, p: &Plan, keys: usize) -> Option<String> {
        let z = self.shaping.at.map(|_| &self.shaping).filter(|_| self.tool == Tool::Shape)?;
        let n = p.pieces.parts.len();
        Some(match (z.keep, keys) {
            (false, _) if n == 1 => "Press Cut to take this shape out. It leaves a hole.".into(),
            (false, _) => format!("Press Cut to take this shape out. {n} parts are left."),
            (true, 0) if p.pieces.faces.iter().all(|f| !f.keys) => format!("Goes right through. Press Cut to make {n} parts; the walls line them up."),
            (true, 0) => format!("Press Cut to make {n} parts. The walls line them up, without keys."),
            (true, 1) => format!("Press Cut to make {n} parts, held by a key and the walls."),
            _ => format!("Press Cut to make {n} parts, held by {keys} keys and the walls."),
        })
    }

    /// The outline of the shape at the surface and on its floor.
    pub fn shape_marks(&self, paint: &Painter, rect: Rect, pal: &theme::Palette) {
        let Some(s) = self.shaping.stamp().filter(|_| self.tool == Tool::Shape && self.also.is_empty() && !self.pulled()) else { return };
        let Some(off) = self.current().map(|p| self.part_offset(p)) else { return };
        let (f, l) = (s.frame(), s.outline());
        for (h, col) in [(-s.deep, pal.accent.gamma_multiply(0.45)), (0.0, pal.accent)] {
            let line: Vec<DVec3> = l.iter().chain(&l[..1]).map(|p| f.at(*p, h) + off).collect();
            ring_line(&self.cam, paint, rect, &line, Stroke::new(2.0, col));
        }
    }

    /// Settings for cutting one chosen part with the other.
    pub fn cutter_settings(&mut self, ui: &mut Ui) {
        let Some([a, b]) = self.cutter_pair().map(|l| l.map(|p| p.name.clone())) else { return };
        hint(ui, &format!("“{b}” works like a cutter: what of “{a}” lies inside it comes out."));
        if ui.button(format!("{}  Swap them", icon::ARROWS_LEFT_RIGHT)).on_hover_text("The other one cuts").clicked() {
            self.swap_pair ^= true;
        }
        segmented(ui, "inside", &mut self.shaping.keep, &[(true, "Make it a part"), (false, "Take it away")]);
        ui.checkbox(&mut self.cutter_stays, "Keep the cutter too").on_hover_text("Otherwise it is gone after the cut. Undo brings it back.");
    }

    /// The part that is cut, and the one that cuts it: the one chosen last.
    fn cutter_pair(&self) -> Option<[&Part; 2]> {
        let [a, b] = self.pair()?;
        Some(if (self.selected == Some(a.id)) != self.swap_pair { [a, b] } else { [b, a] })
    }

    pub fn cutter_words(&self) -> Option<String> {
        let [a, b] = self.cutter_pair()?;
        let [a, b] = [names([b, b]), names([a, a])];
        let one = |s: &str| s.split(" and ").next().unwrap_or_default().to_string();
        Some(format!("Cuts {} with {}.", one(&b), one(&a)))
    }

    pub fn cut_pair(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let Some([a, b]) = self.cutter_pair().map(|l| l.map(|p| p.clone())) else { return };
        let mut k = self.prefs.settings(self.swap);
        if k.kind == Kind::Moving {
            k.kind = Kind::Peg;
        }
        let (keep, stays) = (self.shaping.keep, self.cutter_stays);
        let beside = Beside::new(&self.parts, &[a.id, b.id]);
        self.work("Cutting one with the other", move || cut_with(a, b, &k, keep, stays, &beside).unwrap_or_else(Done::Failed));
    }
}

fn p_size(s: &Surface) -> f64 {
    s.m.bounds().size().max_element()
}

/// The heading of the panel for two parts.
pub fn heading(ui: &mut Ui, cutting: &mut bool) {
    ui.label(bold("Two parts chosen").size(15.0));
    segmented(ui, "pair", cutting, &[(false, "Key together"), (true, "Cut with the other")]);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{finish, plan as any};
    use keymaster_core::glam::DAffine3;
    use keymaster_core::mesh::box_mesh;

    fn cube() -> Part {
        Part::new("Body".into(), 0, box_mesh(DVec3::splat(-20.0), DVec3::splat(20.0)))
    }

    fn sound(l: &[Part]) {
        l.iter().for_each(|p| assert!(p.mesh().health().closed() && p.mesh().volume() > 0.0, "{}", p.name));
    }

    /// Pressed into the side of a cube: a part with keys that goes back in, or just a hole.
    #[test]
    fn a_shape_makes_a_part_or_a_hole() {
        let p = cube();
        for figure in [Figure::Round, Figure::Square, Figure::Six] {
            for kind in [Kind::Peg, Kind::Dowel, Kind::Magnet, Kind::Moving, Kind::None] {
                let k = Settings { kind, magnet_width: 4.0, ..Settings::default() };
                let s = Stamp { o: DVec3::X * 20.0, n: DVec3::X, figure, wide: 16.0, high: 20.0, turn: 10.0, deep: 8.0, keep: true };
                let plan = any(&p.surf, &Spec::Stamp(s.clone()), &k).unwrap();
                assert_eq!(plan.joints.iter().any(|j| j.problem.is_none()), kind != Kind::None, "{figure:?} {kind:?}");
                let (parts, warn) = finish(&p, &plan, &Beside::default());
                assert!(warn.is_empty(), "{warn:?}");
                sound(&parts);
                assert!(find(&parts).len() == 1);
                let two: Vec<Part> = parts.into_iter().filter(|p| !p.pin).collect();
                let Done::Combined { part, .. } = model::combine(two, &Beside::default()) else { panic!("{figure:?} {kind:?}") };
                assert!((part.mesh().volume() - 64000.0).abs() < 1.0, "{figure:?} {kind:?}: {}", part.mesh().volume());
                let hole = finish(&p, &any(&p.surf, &Spec::Stamp(Stamp { keep: false, ..s }), &k).unwrap(), &Beside::default()).0;
                sound(&hole);
                assert!(hole.len() == 1 && hole[0].mesh().volume() < 64000.0);
            }
        }
    }

    #[test]
    fn a_part_cuts_another() {
        let by = Part::new("Cutter".into(), 1, cube().mesh().transformed(&DAffine3::from_translation(DVec3::new(25.0, 3.0, 4.0))));
        for (keep, stays) in [(true, false), (false, true)] {
            let a = cube();
            let Done::Met { parts, ids, .. } = cut_with(a.clone(), by.clone(), &Settings::default(), keep, stays, &Beside::default()).unwrap() else { panic!() };
            sound(&parts);
            assert!(parts[0].id == a.id && parts[0].name == "Body" && ids == [a.id, by.id]);
            assert_eq!(parts.iter().filter(|p| !p.pin).count(), 1 + keep as usize + stays as usize);
            assert_eq!(parts.iter().any(|p| p.id == by.id), stays);
            assert_eq!(!find(&parts).is_empty(), keep);
        }
    }
}
