//! Keys between two parts that were made apart, such as a figure and its base.

use crate::app::App;
use crate::joint::find;
use crate::model::{self, Beside, Done, Fit, Part, Plan};
use crate::theme::{hint, number, row};
use eframe::egui::Ui;
use keymaster_core::cut::Pieces;
use keymaster_core::glam::DAffine3;
use keymaster_core::joints::{self, Kind, Settings};
use keymaster_core::meet::{flatter, meet, placed, stand, Met};
use keymaster_core::recess::{recess, Recess};
use keymaster_core::seat::seat;
use keymaster_core::slide;
use std::sync::Arc;

const NO_FACE: &str = "These parts only touch at a few spots. Let them go further into each other, then try again.";

/// Moves the smaller part to the larger one where needed, lets it give way there, and puts keys
/// between them. `deep` is how far they go into each other where they only touch.
/// `on_top` sets one down on the other wherever they are now. That also happens to parts that are
/// apart, or right in each other because both files start at the same spot.
pub fn keyed(a: Part, b: Part, k: &Settings, deep: f64, on_top: bool, beside: &Beside) -> Result<Done, String> {
    if !find(&[a.clone(), b.clone()]).is_empty() {
        return Err("These two have a joint already. “Edit a joint” changes it.".into());
    }
    const FAR: &str = "These parts could not be brought together.";
    let (a, b, met) = if !on_top && placed(a.mesh(), b.mesh()) {
        // The smaller one moves.
        let (a, b) = if a.mesh().volume() > b.mesh().volume() { (b, a) } else { (a, b) };
        let met = meet(a.mesh(), b.mesh(), deep).ok_or(FAR)?;
        (a, b, met)
    } else {
        let (a, b) = if flatter(a.mesh(), b.mesh()) { (b, a) } else { (a, b) };
        let met = stand(a.mesh(), b.mesh(), deep).ok_or(FAR)?;
        (a, b, met)
    };
    let moved = if met == Met::Already { a.clone() } else { model::transformed(std::slice::from_ref(&a), DAffine3::from_translation(met.by())).remove(0) };
    let mut pieces = Pieces { parts: vec![moved.mesh().clone(), b.mesh().clone()], positive: vec![true, false], ..Pieces::default() };
    seat(&mut pieces);
    if pieces.faces.is_empty() {
        return Err(pieces.warnings.pop().unwrap_or_else(|| NO_FACE.into()));
    }
    let Done::Combined { part: whole, .. } = model::combine(vec![moved.clone(), b.clone()], beside) else { return Err(NO_FACE.into()) };
    let s = whole.surf.clone();
    let slides = |p: &Pieces| slide::ways(p).iter().all(|w| w.2.free());
    let mut free = slides(&pieces);
    if !free {
        let mut turned = pieces.clone();
        slide::aligned(&mut turned, None);
        if slides(&turned) {
            (pieces, free) = (turned, true);
        }
    }
    if k.recess > 0.0 {
        let mut sunk = pieces.clone();
        recess(&mut sunk, &s.m, &s.tree, &Recess { depth: k.recess, gap: k.gap, wall: k.wall });
        if sunk.faces.iter().any(|f| f.fill.is_some()) && slides(&sunk) == free {
            pieces = sunk;
        }
    }
    let joints = joints::place(&s.m, &s.tree, &pieces.faces, k);
    let n = joints.iter().filter(|j| j.problem.is_none()).count();
    let rings = pieces.faces.iter().flat_map(|f| f.seam()).collect();
    let mut plan = Plan::of(s, pieces, joints, k.clone(), rings, if free { Fit::Slides } else { Fit::Stuck });
    plan.lay_out(whole.spread, beside, false);
    let (mut parts, warnings) = model::finish(&whole, &plan, beside);
    for (p, was) in parts.iter_mut().zip([&a, &b]) {
        (p.id, p.name, p.color, p.visible) = (was.id, was.name.clone(), was.color, true);
    }
    parts.iter_mut().filter(|p| p.pin).enumerate().for_each(|(i, p)| p.name = format!("{} dowel {}", a.name, i + 1));
    let keys = match n {
        0 => "They have a face to glue, but it is too small for a key.".into(),
        1 => "One key holds them in line.".into(),
        n => format!("{n} keys hold them in line."),
    };
    let first = match met {
        Met::Already => "They fit into each other now.".into(),
        Met::Nudged(_) => format!("“{}” went {deep:.1} mm in.", a.name),
        Met::SetDown(_) => format!("“{}” stands on “{}” now.", a.name, b.name),
    };
    let mut warn = warnings;
    if !free {
        warn.push("One of them wraps around the other, so they may catch when you put them together.".into());
    }
    Ok(Done::Met { ids: [a.id, b.id], parts, said: format!("{first} {keys}"), warn })
}

impl App {
    /// The two chosen parts, when it is just two that don't share a joint yet.
    pub fn pair(&self) -> Option<[&Part; 2]> {
        let l = self.to_combine();
        let joined = |a: &Part, b: &Part| a.links.iter().any(|x| b.links.iter().any(|y| x.contact.id == y.contact.id));
        (l.len() == 2 && self.also.len() == 1 && !joined(l[0], l[1])).then(|| [l[0], l[1]])
    }

    pub fn key_pair(&mut self) {
        if self.busy.is_some() {
            return;
        }
        let Some([a, b]) = self.pair().map(|l| l.map(|p| p.clone())) else { return };
        let (mut k, deep, on_top) = (self.prefs.settings(self.swap), self.prefs.meet, self.on_top);
        if k.kind == Kind::Moving {
            // Those need a level cut through one solid.
            k.kind = Kind::Peg;
        }
        let beside = Beside::new(&self.parts, &[a.id, b.id]);
        self.work("Fitting both parts together", move || keyed(a, b, &k, deep, on_top, &beside).unwrap_or_else(Done::Failed));
    }

    /// Takes the place of the tools while two parts are chosen.
    pub fn pair_settings(&mut self, ui: &mut Ui) {
        crate::shape::heading(ui, &mut self.cut_pair);
        if self.cut_pair {
            return self.cutter_settings(ui);
        }
        hint(ui, "For parts that were made apart, such as a figure and its base. Where they meet, the smaller one gets a face that fits, and keys go in between.");
        ui.checkbox(&mut self.on_top, "Set one on top of the other first").on_hover_text("Lowers the taller part onto the flatter one until it touches. That also happens by itself when they are far apart or right inside each other.");
        row(ui, "Goes in", "How far they go into each other where they only touch. More gives a larger face to glue on bumpy ground.", |ui| number(ui, &mut self.prefs.meet, 0.1..=20.0, 0.1, "mm"));
    }
}

/// Names the parts of a pair, short enough for the line above the button.
pub fn names([a, b]: [&Part; 2]) -> String {
    let short = |s: &str| if s.chars().count() > 18 { format!("{}…", s.chars().take(17).collect::<String>()) } else { s.to_string() };
    format!("“{}” and “{}”", short(&a.name), short(&b.name))
}

impl Plan {
    /// One that didn't come from a cut.
    pub fn of(surf: Arc<keymaster_core::select::Surface>, pieces: Pieces, joints: Vec<joints::Joint>, settings: Settings, rings: Vec<Vec<keymaster_core::glam::DVec3>>, fit: Fit) -> Plan {
        let reach = keymaster_core::hinge::reach(&pieces, &joints, &settings);
        Plan { surf, pieces, joints, settings, by_hand: false, reach, room: Default::default(), rings, peel: None, sunk: None, filled: 0, layer: None, stray: false, left: vec![], fit, stays: None, caught: vec![], edge: vec![], apart: vec![], inks: vec![] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keymaster_core::glam::DVec3;
    use keymaster_core::mesh::{box_mesh, TriMesh};
    use keymaster_core::solid::{combine, common};

    /// A figure of blocks on two feet.
    fn figure() -> TriMesh {
        let leg = |x: f64| box_mesh(DVec3::new(x - 5.0, -7.0, 0.0), DVec3::new(x + 5.0, 7.0, 31.0));
        combine(&box_mesh(DVec3::new(-14.0, -6.0, 30.0), DVec3::new(14.0, 6.0, 60.0)), &[leg(-8.0), leg(8.0)], &[]).unwrap()
    }

    fn base() -> TriMesh {
        box_mesh(DVec3::new(-40.0, -40.0, -14.0), DVec3::new(40.0, 40.0, 0.0))
    }

    fn at(m: TriMesh, by: DVec3) -> Part {
        Part::new("Figure".into(), 0, m.transformed(&DAffine3::from_translation(by)))
    }

    /// Standing on it, a little into it, above it or beside it, on a flat or a bumpy base: both
    /// feet end up on the base with a key each, the parts are closed, don't share room and slide.
    #[test]
    fn a_figure_gets_keys_to_its_base() {
        let bump = combine(&base(), &[box_mesh(DVec3::new(2.0, -20.0, -1.0), DVec3::new(20.0, 20.0, 1.0))], &[]).unwrap();
        let places = [("on it", DVec3::ZERO, base()), ("into it", DVec3::Z * -1.0, base()), ("above", DVec3::new(3.0, 2.0, 25.0), base()), ("in its middle", DVec3::Z * -14.0, base()), ("beside", DVec3::new(120.0, 0.0, -14.0), base()), ("a bump", DVec3::Z * 1.0, bump)];
        for (what, by, b) in places {
            for kind in [Kind::Peg, Kind::Dowel, Kind::Magnet] {
                let k = Settings { kind, magnet_width: 4.0, ..Settings::default() };
                let (a, b) = (at(figure(), by), Part::new("Base".into(), 1, b.clone()));
                let Done::Met { ids, parts, said, warn } = keyed(a.clone(), b.clone(), &k, 0.5, false, &Beside::default()).unwrap() else { panic!() };
                assert!(warn.is_empty(), "{what}: {warn:?}");
                assert_eq!((parts[0].id, parts[1].id), (ids[0], ids[1]));
                assert_eq!((parts[0].name.as_str(), parts[1].name.as_str()), ("Figure", "Base"));
                for p in &parts {
                    assert!(p.mesh().health().closed() && p.mesh().volume() > 0.0, "{what} {kind:?} {}", p.name);
                }
                let lap = common(parts[0].mesh(), parts[1].mesh()).map_or(0.0, |m| m.volume());
                assert!(lap < 0.01, "{what} {kind:?}: they share {lap}");
                let keys: usize = parts[0].links.iter().map(|l| l.contact.joints.iter().filter(|j| j.problem.is_none()).count()).sum();
                assert!(if what == "a bump" { keys >= 1 } else { keys >= 2 }, "{what} {kind:?}: {keys} keys, {said}");
                // Its feet stand on the base, wherever it was.
                let feet = parts[0].mesh().v.iter().filter(|p| p.z > -0.01).count();
                assert!(feet > 0 && parts[0].bounds.center().x.abs() < 41.0);
                let top = parts[0].bounds.max.z;
                assert!((57.0..61.5).contains(&top), "{what}: top at {top}");
                // They can be opened by hand later, and don't get a second joint.
                assert!(find(&parts).iter().any(|s| s.why.is_none()), "{what} {kind:?}");
                assert!(keyed(parts[0].clone(), parts[1].clone(), &k, 0.5, false, &Beside::default()).is_err());
            }
        }
    }
}
