//! Keys in the shape of the cut.

mod common;
use common::*;
use keymaster_core::bvh::Bvh;
use keymaster_core::cut::{cut, plane_field, Pieces};
use keymaster_core::glam::{DVec2, DVec3};
use keymaster_core::joints::{self, Joint, Kind, Settings, Shape};
use keymaster_core::select::Surface;
use keymaster_core::{cap, solid, TriMesh};
use std::f64::consts::TAU;

fn cuts() -> Settings {
    Settings { shape: Shape::Cut, ..Default::default() }
}

/// An outline from `z0` to `z1`, `by` times as large at the top.
fn prism(l: &[DVec2], z0: f64, z1: f64, by: f64) -> TriMesh {
    let n = l.len() as u32;
    let f = cap::Frame::new(DVec3::ZERO, DVec3::Z);
    let t = cap::fill(&[l.iter().map(|p| p.extend(0.0)).collect()], &f, false).t;
    let mut m = TriMesh { v: l.iter().map(|p| p.extend(z0)).chain(l.iter().map(|p| (*p * by).extend(z1))).collect(), t: vec![] };
    for t in t {
        m.t.extend([[t[0], t[2], t[1]], [t[0] + n, t[1] + n, t[2] + n]]);
    }
    for i in 0..n {
        let k = (i + 1) % n;
        m.t.extend([[i, k, k + n], [i, k + n, i + n]]);
    }
    if m.volume() < 0.0 {
        m.flip();
    }
    assert_solid(&m, "made up");
    m
}

fn round(r: impl Fn(f64) -> f64) -> Vec<DVec2> {
    (0..90).map(|i| TAU * i as f64 / 90.0).map(|a| DVec2::from_angle(a) * r(a)).collect()
}

fn flat(m: &TriMesh, z: f64) -> Pieces {
    cut(m, &m.neighbors(), &plane_field(m, DVec3::Z * z, DVec3::Z), None, true).unwrap()
}

/// Builds the keys, and checks that both parts are solid, don't overlap and slide apart.
fn built(m: &TriMesh, p: &Pieces, s: &Settings) -> Vec<Joint> {
    let tree = Bvh::new(m);
    let j = joints::place(m, &tree, &p.faces, s);
    let b = joints::build(p, &j, s);
    assert!(b.keyed && b.warnings.is_empty(), "{:?}", b.warnings);
    b.parts.iter().chain(&b.pins).for_each(|x| assert_solid(x, "keyed part"));
    let n = p.faces[0].frame.n;
    let (lower, upper) = (&b.parts[p.faces[0].a], &b.parts[p.faces[0].b]);
    for up in [0.0, 0.5, 1.5, 3.0] {
        let moved = upper.transformed(&keymaster_core::glam::DAffine3::from_translation(n * up));
        let both = solid::common(lower, &moved).map_or(0.0, |m| m.volume());
        assert!(both < 0.05, "{both} mm3 in the way after {up} mm");
    }
    // The key is there, and the hole is larger than it.
    if s.kind == Kind::Peg && !j.is_empty() {
        let more: Vec<f64> = (0..2).map(|i| b.parts[i].volume() - p.parts[i].volume()).collect();
        assert!(more.iter().copied().fold(0.0, f64::max) > 1.0 && more[0] + more[1] < 1e-6, "{more:?}");
    }
    let whole = solid::rejoin(&[&b.parts[0], &b.parts[1]], &[&b.seams[0]]).unwrap();
    assert_solid(&whole, "joined again");
    near(whole.volume(), m.volume(), 2e-3, "joined again");
    j
}

fn shapes() -> Vec<(&'static str, TriMesh)> {
    let l = |v: &[(f64, f64)]| v.iter().map(|p| DVec2::new(p.0, p.1)).collect::<Vec<_>>();
    vec![
        ("round", prism(&round(|_| 12.0), -20.0, 20.0, 1.0)),
        ("cone", prism(&round(|a| 14.0 + 2.0 * (a * 2.0).cos()), -20.0, 20.0, 0.4)),
        ("square", prism(&l(&[(-12., -12.), (12., -12.), (12., 12.), (-12., 12.)]), -20.0, 20.0, 1.0)),
        ("strip", prism(&l(&[(-30., -4.), (30., -4.), (30., 4.), (-30., 4.)]), -20.0, 20.0, 1.0)),
        ("corner", prism(&l(&[(-15., -15.), (15., -15.), (15., 0.), (0., 0.), (0., 15.), (-15., 15.)]), -20.0, 20.0, 1.0)),
        ("star", prism(&round(|a| 14.0 + 5.0 * (a * 5.0).cos()), -20.0, 20.0, 1.0)),
        ("small", prism(&round(|_| 3.4), -8.0, 8.0, 1.0)),
    ]
}

#[test]
fn it_follows_the_cut_and_fits_one_way_only() {
    for (name, m) in shapes() {
        let p = flat(&m, 1.0);
        for swap in [false, true] {
            let s = Settings { swap, ..cuts() };
            let j = built(&m, &p, &s);
            assert_eq!(j.len(), 1, "{name}");
            let own = j[0].plug.as_ref().unwrap_or_else(|| panic!("{name}: an ordinary key"));
            let own: Vec<DVec2> = own.iter().map(|q| *q * j[0].width).collect();
            let share = cap::signed_area(&own) / cap::signed_area(&p.faces[0].outline[0]).abs();
            assert!(share > if name == "small" { 0.1 } else { 0.25 }, "{name}: only {share:.2} of the face");
            // Turned round, it stays out.
            let c = own.iter().sum::<DVec2>() / own.len() as f64;
            let hole = joints::hole_of(&j[0], &s);
            let back = own.iter().map(|q| cap::clearance(c * 2.0 - *q, &[hole.clone()])).fold(f64::INFINITY, f64::min);
            assert!(back < -0.1, "{name}: goes in the other way round too, {back:.2}");
        }
    }
}

#[test]
fn every_setting_makes_parts_that_fit() {
    let all = shapes();
    let some = |s: Settings| {
        for (name, m) in [&all[1], &all[4]] {
            let j = built(m, &flat(m, 1.0), &s);
            assert!(j[0].plug.is_some(), "{name}");
        }
    };
    for (height, lean, share, gap) in [(1.0, 0.0, 1.0, 0.1), (2.2, 10.0, 0.5, 0.2), (8.0, 30.0, 1.0, 0.4), (30.0, 45.0, 0.9, 0.0)] {
        some(Settings { plug_height: height, plug_lean: lean, plug_share: share, gap, ..cuts() });
    }
    some(Settings { kind: Kind::Dowel, ..cuts() });
    some(Settings { kind: Kind::Dowel, swap: true, ..cuts() });
}

#[test]
fn size_height_and_lean_do_what_they_say() {
    let (_, m) = &shapes()[0];
    let p = flat(m, 0.0);
    let one = |s: Settings| built(m, &p, &s)[0].clone();
    let j = one(cuts());
    near(j.length, 4.0, 1e-6, "as high as asked");
    assert!(one(Settings { plug_share: 0.5, ..cuts() }).width < j.width * 0.7);
    let top = |s: Settings| joints::preview(&p.faces[0], &one(s.clone()), &s);
    let wide = |m: &TriMesh, z: f64| m.v.iter().filter(|v| v.z.abs() > z).map(|v| v.x).fold(0.0, f64::max);
    let steep = Settings { plug_lean: 0.0, ..cuts() };
    let sloped = Settings { plug_lean: 20.0, ..cuts() };
    let by = wide(&top(steep), 3.0) - wide(&top(sloped), 3.0);
    assert!((by - 4.0 * 20f64.to_radians().tan()).abs() < 0.2, "{by}");
}

#[test]
fn a_ring_gets_ordinary_keys() {
    let tube = solid::combine(&prism(&round(|_| 20.0), -20.0, 20.0, 1.0), &[], &[prism(&round(|_| 13.0), -30.0, 30.0, 1.0)]).unwrap();
    let j = built(&tube, &flat(&tube, 0.0), &cuts());
    assert!(!j.is_empty() && j.iter().all(|j| j.plug.is_none()));
}

#[test]
fn thin_places_are_kept_clear() {
    // Above the cut one half ends after 2 mm.
    let l = |v: &[(f64, f64)]| v.iter().map(|p| DVec2::new(p.0, p.1)).collect::<Vec<_>>();
    let low = prism(&l(&[(-20., -10.), (20., -10.), (20., 10.), (-20., 10.)]), -15.0, 2.0, 1.0);
    let high = prism(&l(&[(-20., -10.), (0., -10.), (0., 10.), (-20., 10.)]), 1.0, 15.0, 1.0);
    let m = solid::combine(&low, &[high], &[]).unwrap();
    let s = Settings { swap: true, ..cuts() };
    let j = built(&m, &flat(&m, 0.01), &s);
    let own = joints::footprint(&flat(&m, 0.01).faces[0], &j[0], &s);
    assert!(j[0].plug.is_some() && own.iter().all(|p| p.x < -0.9), "{:?}", own.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max));
}

#[test]
fn curved_faces_take_one_too() {
    let s = Surface::new(ball(DVec3::ZERO, 20.0, 60));
    let paint: Vec<bool> = (0..s.m.t.len())
        .map(|i| {
            let c = s.m.centroid(i);
            c.z > 6.0 + 2.0 * (c.y.atan2(c.x) * 2.0).sin()
        })
        .collect();
    let p = cut(&s.m, &s.nb, &s.seam_field(&paint, 12), None, false).unwrap();
    for swap in [false, true] {
        let j = built(&s.m, &p, &Settings { swap, ..cuts() });
        assert!(j[0].plug.is_some());
    }
}

#[test]
fn it_can_be_moved_resized_and_turned_by_hand() {
    let (_, m) = &shapes()[2];
    let (p, tree, s) = (flat(m, 0.0), Bvh::new(m), cuts());
    let mut j = joints::place(m, &tree, &p.faces, &s);
    let first = j[0].clone();
    j[0].width *= 0.6;
    j[0].angle = 0.4;
    joints::drag(m, &tree, &p.faces, &mut j, 0, first.at + DVec2::new(2.0, 1.0), &s, &mut Default::default());
    assert_eq!(j[0].problem, None);
    let b = joints::build(&p, &j, &s);
    b.parts.iter().for_each(|x| assert_solid(x, "moved"));
    j[0].at = p.faces[0].outline[0][0] * 0.9;
    joints::check_all(m, &tree, &p.faces, &mut j, &s);
    assert!(j[0].problem.is_some());
    // Another shape for it, and back.
    let square = joints::again(m, &tree, &p.faces, &[first.clone()], &Settings::default());
    assert!(square[0].plug.is_none() && square[0].problem.is_none());
    let back = joints::again(m, &tree, &p.faces, &square, &s);
    assert!(back[0].plug.is_some() && back.len() == 1);
}
