//! Joints that move: they hold, bend as far as they say without running into anything, and the
//! model comes back whole when the parts are combined.

mod common;
use common::*;
use keymaster_core::cap::Frame;
use keymaster_core::cut::{self, Pieces};
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::hinge::{self, Moving, Style};
use keymaster_core::joints::{self, Joint, Kind, Settings, FILAMENT, RESIN};
use keymaster_core::inlay::inlay;
use keymaster_core::mesh::TriMesh;
use keymaster_core::recess::Recess;
use keymaster_core::select::Surface;
use keymaster_core::solid;

fn settings(resin: bool, style: Style, bend: f64, both: bool) -> Settings {
    let m = if resin { RESIN } else { FILAMENT };
    let moving = Moving { style, bend, both, lying: !resin, ..Moving::default() };
    Settings { kind: Kind::Moving, moving, gap: m.gap, wall: m.wall, smallest: m.smallest, thinnest: m.thinnest, recess: 0.0, ..Settings::default() }
}

fn sliced(m: TriMesh, o: DVec3, n: DVec3) -> (Surface, Pieces) {
    let s = Surface::new(m);
    let p = cut::cut_but_tips(&s, o, n, 1.0, 1.0).unwrap().unwrap();
    assert_eq!(p.parts.len(), 2);
    (s, p)
}

/// A limb that gets thinner, a hair off the middle so that no cut runs along its corners.
fn limb(r: f64) -> TriMesh {
    tube(&[(DVec3::new(0.013, 0.007, -30.0), r * 0.9), (DVec3::new(0.0, 0.0, 0.0), r), (DVec3::new(0.0, 0.0, 30.0), r * 1.15)], 56)
}

fn shared(a: &TriMesh, b: &TriMesh) -> f64 {
    solid::common(a, b).map_or(0.0, |m| m.volume())
}

/// Builds the one joint of a cut and bends it every way.
fn tried(m: &TriMesh, s: &Surface, p: &Pieces, k: &Settings, what: &str) -> Joint {
    let j = joints::place(&s.m, &s.tree, &p.faces, k);
    assert_eq!(j.len(), 1, "{what}");
    assert_eq!(j[0].problem, None, "{what}");
    let b = joints::build(p, &j, k);
    assert!(b.keyed, "{what}: {:?}", b.warnings);
    assert_eq!(b.pins.len(), 1);
    b.parts.iter().chain(&b.pins).for_each(|m| assert_solid(m, what));
    let mover = j[0].mover.clone().unwrap();
    let (socket, other) = hinge::sides(&p.faces[0], &j[0], k);
    let (fork, arm) = (&b.parts[socket], &b.parts[other]);
    let loose = mover.in_place().unwrap();
    assert_solid(&loose, what);
    // The loose piece fits into both without touching more than a hair.
    assert!(shared(&loose, fork) < 1e-3, "{what}: the loose piece is {} in the socket", shared(&loose, fork));
    assert!(shared(&loose, arm) < 1e-3, "{what}: the loose piece is {} in the other part", shared(&loose, arm));
    let reach = &hinge::reach(p, &j, k)[0];
    for (way, far) in reach.ways.iter().enumerate() {
        for by in [0.0, 0.5, 1.0] {
            let t = mover.bent(way, far * by);
            let hit = shared(&arm.transformed(&t), fork);
            assert!(hit < 0.02, "{what}: bent {} one way, they are {hit} in each other", far * by);
            if k.moving.style != Style::Hinge {
                let hit = shared(&loose.transformed(&t), fork);
                assert!(hit < 0.02, "{what}: bent {}, the ball is {hit} in the socket", far * by);
            }
        }
    }
    // It must not simply fall out: pulled off a little, the loose piece catches.
    if k.moving.style != Style::Hinge {
        let off = |by: f64| shared(&loose.transformed(&DAffine3::from_translation(mover.frame.n * -(mover.c * by))), fork);
        assert!([0.2, 0.4, 0.6, 0.8, 1.0].into_iter().map(off).fold(0.0, f64::max) > 0.2, "{what}: nothing holds the ball");
    }
    // A hinge goes together straight, before its pin holds it.
    if k.moving.style == Style::Hinge {
        for by in [0.2, 0.5, 1.0, 1.5, 2.0, 2.5] {
            let hit = shared(&arm.transformed(&DAffine3::from_translation(mover.frame.n * -(mover.c * by))), fork);
            assert!(hit < 0.02, "{what}: {hit} in the way of putting it together");
        }
    }
    let seams: Vec<&solid::Seam> = b.seams.iter().collect();
    let again = solid::rejoin(&[&b.parts[0], &b.parts[1]], &seams).unwrap();
    assert_solid(&again, what);
    near(again.volume(), m.volume(), m.volume() * 1e-4, what);
    j[0].clone()
}

#[test]
fn a_limb_gets_every_joint() {
    let m = limb(9.0);
    let (s, p) = sliced(m.clone(), DVec3::Z * 0.123, DVec3::Z);
    for resin in [true, false] {
        for (style, bend, both) in [(Style::Ball, 25.0, false), (Style::Ball, 40.0, false), (Style::Turn, 0.0, false), (Style::Hinge, 60.0, false), (Style::Hinge, 90.0, false), (Style::Hinge, 45.0, true)] {
            let k = settings(resin, style, bend, both);
            let what = format!("{style:?} {bend} {both} resin {resin}");
            tried(&m, &s, &p, &k, &what);
            let j = joints::place(&s.m, &s.tree, &p.faces, &k);
            let r = &hinge::reach(&p, &j, &k)[0];
            assert!(r.ways.iter().all(|r| (r - bend).abs() < 1e-6), "{what}: {r:?}");
            assert!(r.spent < 0.15, "{what}: {r:?}");
        }
    }
}

#[test]
fn it_works_with_the_parts_swapped_and_on_a_slant() {
    let m = limb(9.0);
    let (s, p) = sliced(m.clone(), DVec3::Z * 0.123, DVec3::new(0.3, 0.2, 1.0).normalize());
    for style in [Style::Ball, Style::Hinge] {
        let k = settings(true, style, 40.0, false);
        let a = tried(&m, &s, &p, &k, "slanted");
        let b = tried(&m, &s, &p, &Settings { swap: true, ..k.clone() }, "swapped");
        assert_ne!(a.swapped(&k), b.swapped(&Settings { swap: true, ..k.clone() }));
    }
}

#[test]
fn an_arm_keeps_the_body_whole() {
    // An arm that sticks out of a chest: the chest has the socket, and only a rim round the arm is
    // beveled there.
    let chest = keymaster_core::mesh::box_mesh(DVec3::new(-20.0, -14.0, -30.0), DVec3::new(20.0, 14.0, 30.0));
    let arm = tube(&[(DVec3::new(10.0, 0.0, 10.0), 8.0), (DVec3::new(60.0, 0.0, 10.0), 7.0)], 48);
    let m = solid::combine(&chest, &[arm], &[]).unwrap();
    let (s, p) = sliced(m.clone(), DVec3::new(20.6, 0.0, 0.0), DVec3::X);
    let k = settings(true, Style::Ball, 30.0, false);
    let j = tried(&m, &s, &p, &k, "arm");
    let (socket, other) = hinge::sides(&p.faces[0], &j, &k);
    assert!(p.parts[socket].volume() > p.parts[other].volume(), "the chest should carry the arm");
}

#[test]
fn a_wide_cut_says_what_the_bend_costs() {
    // Two flat halves of a slab: a bevel right across takes most of them, however it is cut.
    let m = keymaster_core::mesh::box_mesh(DVec3::new(-30.0, -30.0, -7.0), DVec3::new(30.0, 30.0, 7.0));
    let (s, p) = sliced(m, DVec3::Z * 0.123, DVec3::Z);
    let k = settings(true, Style::Ball, 20.0, false);
    let j = joints::place(&s.m, &s.tree, &p.faces, &k);
    assert!(j[0].problem.is_none(), "{:?}", j[0].problem);
    let said = hinge::reach(&p, &j, &k)[0].spent;
    let b = joints::build(&p, &j, &k);
    let real = (0..2).map(|i| 1.0 - b.parts[i].volume() / p.parts[i].volume()).fold(0.0, f64::max);
    assert!(said > 0.3 && (said - real).abs() < 0.1, "said {said:.3}, real {real:.3}");
}

#[test]
fn what_is_too_thin_says_so() {
    let (s, p) = sliced(limb(2.5), DVec3::Z * 0.123, DVec3::Z);
    for style in [Style::Ball, Style::Hinge, Style::Turn] {
        let j = joints::place(&s.m, &s.tree, &p.faces, &settings(true, style, 30.0, false));
        assert!(j[0].problem.is_some() && j[0].mover.is_none());
        let b = joints::build(&p, &j, &settings(true, style, 30.0, false));
        assert!(b.pins.is_empty());
        b.parts.iter().for_each(|m| assert_solid(m, "without a joint"));
    }
}

#[test]
fn a_part_let_into_the_model_gets_none() {
    // A painted patch becomes a solid part that sits in a hole, which nothing could turn in.
    let cube = Surface::new(keymaster_core::mesh::box_mesh(DVec3::splat(-1.0), DVec3::splat(1.0)));
    let mut m = cube.refine(|_, _| 0.09, &mut vec![false; cube.m.t.len()]).unwrap();
    m.v.iter_mut().for_each(|p| *p = p.normalize() * 30.0);
    let s = Surface::new(m);
    let mask: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 24.0).collect();
    let (mut p, _) = cut::cut_painted(&s, &s.seam_moved(&mask, 1, 0.0)).unwrap();
    p.faces.iter_mut().for_each(|f| f.flat = true);
    let small = usize::from(p.parts[1].volume() < p.parts[0].volume());
    let r = Recess { depth: 8.0, gap: 0.1, wall: 1.2 };
    assert!(inlay(&mut p, small, &s.m, &s.tree, &r).is_some());
    for style in [Style::Ball, Style::Hinge, Style::Turn] {
        let j = joints::place(&s.m, &s.tree, &p.faces, &settings(true, style, 30.0, false));
        assert!(j[0].problem.is_some_and(|w| w.contains("inside the model")), "{:?}", j[0].problem);
    }
}

#[test]
fn a_part_that_comes_off_at_a_slant_gets_none() {
    // Keys follow the way off, and then the frame of the face no longer lies on the cut.
    let (s, mut p) = sliced(limb(9.0), DVec3::Z * 0.123, DVec3::Z);
    let f = &mut p.faces[0];
    let turned = Frame::new(f.frame.o, (f.frame.n + DVec3::X * 0.4).normalize());
    f.outline.iter_mut().flatten().for_each(|q| *q = turned.to_2d(f.frame.at(*q, 0.0)));
    f.frame = turned;
    for style in [Style::Ball, Style::Hinge, Style::Turn] {
        let j = joints::place(&s.m, &s.tree, &p.faces, &settings(true, style, 30.0, false));
        assert!(j[0].problem.is_some_and(|w| w.contains("slant")), "{:?}", j[0].problem);
    }
}
