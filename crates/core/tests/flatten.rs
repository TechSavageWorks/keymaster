mod common;
use common::*;
use keymaster_core::flatten::{flatten, trimmed, TOUCH};
use keymaster_core::glam::DVec3;
use keymaster_core::mesh::box_mesh;
use keymaster_core::select::Surface;
use keymaster_core::TriMesh;

fn v(x: f64, y: f64, z: f64) -> DVec3 {
    DVec3::new(x, y, z)
}

/// A round bottom gets the flat side it should, and nothing above it changes.
#[test]
fn a_ball_gets_a_flat_side() {
    let s = Surface::new(ball(DVec3::ZERO, 20.0, 96));
    let was = flatten(&s, 0.0, 0.4).unwrap();
    assert!(was.foot.spots == 1 && was.foot.area < 10.0, "it touches in a point: {:.2}", was.foot.area);
    assert_eq!(was.mesh, s.m, "nothing is taken off yet");
    let f = flatten(&s, 2.0, 0.4).unwrap();
    assert_solid(&f.mesh, "ball");
    let pi = std::f64::consts::PI;
    near(s.m.volume() - f.mesh.volume(), pi * 4.0 * (60.0 - 2.0) / 3.0, 5.0, "what comes off");
    let h = 2.0 + TOUCH;
    near(f.foot.area, pi * (40.0 * h - h * h), 2.0, "what touches, as wide as one layer up");
    assert!(f.foot.spots == 1 && f.foot.stands && f.layer.is_none() && !f.opened);
    let b = f.mesh.bounds();
    assert!((b.min.z - f.floor).abs() < 1e-9 && b.max.z == s.m.bounds().max.z);
}

/// Every foot counts, and what two overlapping shells share counts once.
#[test]
fn spots_are_counted_and_overlaps_are_not_counted_twice() {
    let legs = [v(0.0, 0.0, 0.0), v(20.0, 0.0, 0.5), v(0.0, 20.0, 1.0)].map(|o| box_mesh(o, v(o.x + 5.0, o.y + 5.0, 12.0)));
    let mut all = legs.to_vec();
    all.push(box_mesh(v(0.0, 0.0, 10.0), v(25.0, 25.0, 15.0)));
    all.push(box_mesh(v(3.0, 0.0, 0.0), v(8.0, 5.0, 12.0)));
    let s = Surface::new(joined(&all));
    let at = |by: f64| flatten(&s, by, 0.4).unwrap();
    near(at(0.0).foot.area, 40.0, 0.5, "two blocks that overlap by two");
    assert_eq!((at(0.0).foot.spots, at(0.7).foot.spots, at(1.2).foot.spots), (1, 2, 3));
    assert!(!at(0.0).foot.stands && at(1.2).foot.stands, "it tips over until all three touch");
    near(at(1.2).foot.area, 90.0, 0.5, "all of them");
    assert_solid(&at(1.2).mesh, "table");
    near(s.m.volume() - at(1.2).mesh.volume(), 2.0 * 25.0 * 1.201 + 25.0 * 0.701 + 25.0 * 0.201, 1e-6, "what comes off");
}

/// Cutting right at the top of a base leaves no film of it, and cutting close to it says so.
#[test]
fn no_film_of_a_base_stays() {
    let s = Surface::new(keymaster_core::solid::combine(&box_mesh(DVec3::ZERO, v(40.0, 40.0, 2.0)), &[box_mesh(v(10.0, 10.0, 1.0), v(30.0, 30.0, 40.0))], &[]).unwrap());
    let f = flatten(&s, 2.0, 0.4).unwrap();
    assert_solid(&f.mesh, "without its base");
    near(f.foot.area, 400.0, 0.1, "only the column stands there");
    assert!(f.layer.is_none());
    let f = flatten(&s, 1.7, 0.4).unwrap();
    assert!(f.layer.is_some_and(|t| (t - 0.299).abs() < 1e-3), "{:?}", f.layer);
    let more = flatten(&s, 1.7 + f.layer.unwrap(), 0.4).unwrap();
    assert!(more.layer.is_none(), "that much more takes it off: {:?}", more.layer);
    near(more.foot.area, 400.0, 0.1, "and the base is gone");
    assert!(flatten(&s, 1.0, 0.4).unwrap().layer.is_none(), "a millimeter prints");
}

#[test]
fn a_hollow_that_is_opened_is_told() {
    let mut inside = box_mesh(DVec3::splat(3.0), DVec3::splat(17.0));
    inside.flip();
    let s = Surface::new(joined(&[box_mesh(DVec3::ZERO, DVec3::splat(20.0)), inside]));
    let f = flatten(&s, 1.0, 0.4).unwrap();
    assert!(!f.opened && f.layer.is_none());
    near(f.foot.area, 400.0, 1e-6, "still closed");
    let f = flatten(&s, 2.8, 0.4).unwrap();
    assert!(!f.opened && f.layer.is_some_and(|t| t < 0.2), "the floor of the hollow gets too thin");
    let f = flatten(&s, 5.0, 0.4).unwrap();
    assert_solid(&f.mesh, "open box");
    assert!(f.opened);
    near(f.foot.area, 400.0 - 196.0, 1e-6, "only its walls stand there");
}

/// Sculpts and piles of blocks at many depths: always solid, and never larger than before.
#[test]
fn any_depth_gives_a_solid() {
    for (name, m) in [("figure", figure()), ("robot", robot()), ("trooper", trooper())] {
        let s = Surface::new(m);
        let high = s.m.bounds().size().z;
        let mut last = s.m.volume();
        for i in 1..=24 {
            let by = high * 0.5 * (i as f64 / 24.0).powi(2);
            let f = flatten(&s, by, 0.4).unwrap();
            assert_solid(&f.mesh, name);
            let now = f.mesh.volume();
            assert!(now <= last + 1e-6, "{name} at {by:.2}");
            assert!(f.foot.spots > 0 && f.foot.area > 0.0, "{name} at {by:.2} touches the bed");
            assert!((f.mesh.bounds().min.z - f.floor).abs() < 1e-6);
            last = now;
        }
    }
}

/// Keys at the bottom are trimmed with the part, those above stay as they are.
#[test]
fn keys_are_trimmed_too() {
    let key: TriMesh = box_mesh(DVec3::ZERO, DVec3::splat(4.0));
    assert_eq!(trimmed(&key, -1.0).unwrap(), key);
    let cut = trimmed(&key, 1.0).unwrap();
    assert_solid(&cut, "key");
    near(cut.volume(), 48.0, 1e-6, "what is left of it");
    assert!(trimmed(&key, 5.0).is_none());
}

/// Legs that only the base held together come apart, and that is told.
#[test]
fn what_falls_apart_is_told() {
    let base = box_mesh(DVec3::ZERO, v(40.0, 20.0, 3.0));
    let legs = [box_mesh(v(2.0, 2.0, 1.0), v(12.0, 18.0, 30.0)), box_mesh(v(28.0, 2.0, 1.0), v(38.0, 18.0, 30.0))];
    let whole = keymaster_core::solid::combine(&base, &legs, &[]).unwrap();
    for m in [whole, joined(&[base, legs[0].clone(), legs[1].clone()])] {
        let s = Surface::new(m);
        assert_eq!(flatten(&s, 1.0, 0.4).unwrap().pieces, 1);
        assert_eq!(flatten(&s, 5.0, 0.4).unwrap().pieces, 2);
    }
}

/// Where a slope meets the floor it is thin right there, but no layer.
#[test]
fn a_slope_is_no_layer() {
    let mut m = box_mesh(DVec3::ZERO, v(60.0, 30.0, 20.0));
    m.v.iter_mut().filter(|p| p.x > 50.0 && p.z > 10.0).for_each(|p| p.z = 1.0);
    let s = Surface::new(m);
    assert!(flatten(&s, 3.0, 0.8).unwrap().layer.is_none());
}
