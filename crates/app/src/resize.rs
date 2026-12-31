//! Resizing all parts together. The gaps round keys and pockets are for the printer, not for the
//! model, so they stay as wide as they were.

use crate::joint::{find, refit};
use crate::model::{self, bounds, Beside, Done, Part};
use keymaster_core::glam::{DAffine3, DMat3, DVec3};
use keymaster_core::joints::Kind;
use std::sync::Arc;

/// All parts in another size, still in place around each other and on the floor.
pub fn resized(parts: Vec<Part>, by: f64) -> Done {
    let b = bounds(&parts);
    let c = b.center().with_z(b.min.z);
    let m = DAffine3 { matrix3: DMat3::from_diagonal(DVec3::splat(by)), translation: c - c * by };
    let mut new = model::transformed(&parts, m);
    new.iter_mut().zip(&parts).for_each(|(q, p)| q.id = p.id);

    let (mut redone, mut lost, mut left) = (0, 0, 0);
    for s in find(&new) {
        let c = &s.link.contact;
        if s.why.is_some() {
            left += (!c.joints.is_empty() || c.face.fill.is_some() || c.settings.kind == Kind::Moving) as usize;
            continue;
        }
        let [a, b] = s.parts.map(|id| new.iter().find(|p| p.id == id).unwrap().clone());
        match refit(a, b, &s.link, by) {
            Ok(None) => {}
            Ok(Some(r)) => {
                redone += 1;
                lost += r.lost;
                for p in r.parts {
                    if let Some(at) = new.iter_mut().find(|q| q.id == p.id) {
                        *at = p;
                    }
                }
                // Other pieces of the same cut close it again with the same seam.
                for q in new.iter_mut().flat_map(|p| &mut p.seams) {
                    if Arc::ptr_eq(q, &s.link.seam) {
                        *q = r.link.seam.clone();
                    }
                }
                for q in new.iter_mut().flat_map(|p| &mut p.links).filter(|l| l.contact.id == c.id) {
                    *q = r.link.clone();
                }
                if c.settings.kind == Kind::Dowel {
                    new.retain(|p| !(p.pin && p.of == c.id));
                    let from = new.iter().find(|p| p.id == s.parts[0]).unwrap().clone();
                    let mut row = model::dowels(&from, r.pins, &[], &Beside::new(&new, &[]));
                    row.iter_mut().for_each(|p| p.of = c.id);
                    new.extend(row);
                }
            }
            Err(_) => left += 1,
        }
    }
    let size = bounds(new.iter().filter(|p| !p.pin)).size().max_element();
    let mut said = format!("All parts are resized. The longest side is {size:.1} mm now.");
    if redone > 0 {
        said += " The gaps are as wide as before.";
    }
    let mut warn = Vec::new();
    if lost > 0 {
        warn.push(format!("{} no longer {} at this size and {} left out.", if lost == 1 { "A key".into() } else { format!("{lost} keys") }, if lost == 1 { "fits" } else { "fit" }, if lost == 1 { "was" } else { "were" }));
    }
    if left > 0 {
        let what = if left == 1 { "At one joint" } else { "At some joints" };
        warn.push(format!("{what} the gap changed with the size. To set it right, combine those parts and cut them again."));
    }
    Done::Resized { parts: new, said, warn: (!warn.is_empty()).then(|| warn.join(" ")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{finish, plan, Spec};
    use keymaster_core::joints::{Settings, Shape};
    use keymaster_core::mesh::box_mesh;
    use keymaster_core::solid::common;

    fn cut(p: &Part, z: f64, s: &Settings) -> Vec<Part> {
        let plan = plan(&p.surf, &Spec::Plane { o: DVec3::Z * z, n: DVec3::Z, only: vec![] }, s).unwrap();
        finish(p, &plan, &Beside::default()).0
    }

    fn bar() -> Part {
        Part::new("Bar".into(), 0, box_mesh(DVec3::new(-15.0, -15.0, -40.0), DVec3::new(15.0, 15.0, 40.0)))
    }

    /// Cuts a bar in three, resizes it, and gives the parts from the bottom up.
    fn three(s: &Settings, by: f64) -> (Vec<Part>, Vec<Part>, Option<String>) {
        let mut parts = cut(&bar(), 15.0, s);
        let i = parts.iter().position(|p| !p.pin && p.bounds.min.z < -39.0).unwrap();
        let low = parts.remove(i);
        parts.extend(cut(&low, -15.0, s));
        let ids: Vec<u64> = parts.iter().filter(|p| !p.pin).map(|p| p.id).collect();
        let Done::Resized { parts, warn, .. } = resized(parts, by) else { panic!() };
        let (pins, mut own): (Vec<Part>, Vec<Part>) = parts.into_iter().partition(|p| p.pin);
        assert_eq!(own.iter().map(|p| p.id).collect::<Vec<_>>(), ids);
        own.sort_by(|a, b| a.bounds.center().z.total_cmp(&b.bounds.center().z));
        (own, pins, warn)
    }

    /// The room round the keys and pockets is as wide as before at every size: moved sideways by
    /// a little less than the gap nothing touches, and by a little more it does.
    #[test]
    fn gaps_stay_as_wide() {
        for (kind, shape) in [(Kind::Peg, Shape::Square), (Kind::Peg, Shape::Cut), (Kind::Peg, crate::own::star())] {
            for by in [0.5, 2.0] {
                let s = Settings { kind, shape, ..Settings::default() };
                let (own, _, warn) = three(&s, by);
                assert!(warn.is_none(), "{warn:?}");
                assert_eq!(own.len(), 3);
                for p in &own {
                    assert!(p.mesh().health().closed() && p.mesh().volume() > 0.0);
                }
                assert!((bounds(&own).size().z - 80.0 * by).abs() < 1e-6);
                for w in own.windows(2) {
                    let l = &w[1].links.iter().find(|l| w[0].links.iter().any(|k| Arc::ptr_eq(k, l))).expect("they share the joint");
                    assert!((l.contact.settings.gap - s.gap).abs() < 1e-9);
                    // Lifted a hair, so that only the sides count.
                    let shared = |x: f64| common(w[0].mesh(), &w[1].mesh().transformed(&DAffine3::from_translation(DVec3::new(x, 0.0, 0.01)))).map_or(0.0, |m| m.volume());
                    let (free, stuck) = (shared(s.gap * 0.8), shared(s.gap * 1.5));
                    assert!(free < 0.01 * by && stuck > 0.02, "{shape:?} at {by}: {free} and {stuck}");
                }
                let Done::Combined { part, .. } = model::combine(own, &Beside::default()) else { panic!("not combined") };
                let whole = 72000.0 * by.powi(3);
                assert!((part.mesh().volume() - whole).abs() < whole * 1e-3, "{} of {whole}", part.mesh().volume());
            }
        }
    }

    /// Loose dowels are made again for their holes, and magnets don't shrink with the model.
    #[test]
    fn dowels_and_magnets() {
        let s = Settings { kind: Kind::Dowel, ..Settings::default() };
        let (own, pins, warn) = three(&s, 0.5);
        assert!(warn.is_none() && !pins.is_empty());
        for p in &pins {
            let l = own.iter().flat_map(|q| &q.links).find(|l| l.contact.id == p.of).expect("belongs to a joint");
            let j = &l.contact.joints[0];
            assert!(p.mesh().health().closed());
            assert!(p.bounds.size().x.max(p.bounds.size().y) > j.width * 0.9);
        }
        let s = Settings { kind: Kind::Magnet, ..Settings::default() };
        let (own, _, _) = three(&s, 0.6);
        let l = &own[0].links[0];
        assert!((l.contact.settings.magnet_width - s.magnet_width).abs() < 1e-9);
        assert!(l.contact.joints.iter().filter(|j| j.problem.is_none()).all(|j| (j.width - s.magnet_width).abs() < 1e-9));
    }

    /// What doesn't fit any more is left out and said, never made too thin to print.
    #[test]
    fn far_too_small_says_so() {
        let (own, _, warn) = three(&Settings::default(), 0.03);
        assert!(own.iter().all(|p| p.mesh().health().closed()));
        assert!(warn.is_some_and(|w| w.contains("fit")));
    }
}
