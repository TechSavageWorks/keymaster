//! Keys in a shape of one's own.

use glam::{DVec2, DVec3};
use keymaster_core::bvh::Bvh;
use keymaster_core::cap::{inside, signed_area};
use keymaster_core::cut::{cut, plane_field};
use keymaster_core::joints::{self, outline, Kind, Settings, Shape};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::own::{outline_of, plain, Own};
use keymaster_core::solid::{combine, common, rejoin, Seam};
use std::f64::consts::TAU;

/// A solid over an outline, seen from the middle.
fn tall(l: &[DVec2]) -> TriMesh {
    let n = l.len() as u32;
    let mut v: Vec<DVec3> = [0.0, 9.0].iter().flat_map(|z| l.iter().map(|p| p.extend(*z))).collect();
    v.extend([DVec3::ZERO, DVec3::Z * 9.0]);
    let t = (0..n).flat_map(|i| {
        let j = (i + 1) % n;
        [[2 * n, j, i], [2 * n + 1, n + i, n + j], [i, j, n + j], [i, n + j, n + i]]
    });
    let t = t.collect();
    TriMesh { v, t }
}

fn star() -> Vec<DVec2> {
    (0..10).map(|i| DVec2::from_angle(TAU * i as f64 / 10.0) * if i % 2 == 0 { 7.0 } else { 3.5 }).collect()
}

fn heart() -> Vec<DVec2> {
    (0..120)
        .map(|i| {
            let t = TAU * i as f64 / 120.0;
            DVec2::new(16.0 * t.sin().powi(3), 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos())
        })
        .collect()
}

#[test]
fn an_outline_comes_out_as_it_was() {
    let (l, filled) = outline_of(&tall(&star())).unwrap();
    let sharp = |l: &[DVec2]| (0..l.len()).filter(|&i| (l[i] - l[(i + l.len() - 1) % l.len()]).angle_to(l[(i + 1) % l.len()] - l[i]).abs() > 0.1).count();
    assert!(!filled && sharp(&l) == 10, "{} corners", sharp(&l));
    let (lo, hi) = l.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
    assert!(((hi - lo).min_element() - 1.0).abs() < 1e-9 && (hi - lo).x >= (hi - lo).y);
    let (l, filled) = plain(&heart()).unwrap();
    assert!(!filled && signed_area(&l) > 0.0);
    // The same shape is the same setting.
    assert_eq!(Shape::Own(Own::new(&l)), Shape::Own(Own::new(&l.clone())));
}

/// A hook and a ring have places that no middle sees. Those are filled.
#[test]
fn what_hides_is_filled() {
    let bar = |a: [f64; 2], b: [f64; 2]| box_mesh(DVec3::new(a[0], a[1], 0.0), DVec3::new(b[0], b[1], 8.0));
    let c = combine(&bar([0.0, 0.0], [20.0, 5.0]), &[bar([0.0, 0.0], [5.0, 20.0]), bar([0.0, 15.0], [20.0, 20.0])], &[]).unwrap();
    let (l, filled) = outline_of(&c).unwrap();
    assert!(filled);
    assert!(inside(DVec2::ZERO, &l) && signed_area(&l) > 0.0);
    // A stick is no key.
    assert!(outline_of(&bar([0.0, 0.0], [60.0, 4.0])).is_err());
}

#[test]
fn keys_of_that_shape_hold_and_close_again() {
    let m = box_mesh(DVec3::ZERO, DVec3::new(30.0, 30.0, 60.0));
    let nb = m.neighbors();
    let field = plane_field(&m, DVec3::Z * 30.0, DVec3::Z);
    let pieces = cut(&m, &nb, &field, None, true).unwrap();
    for l in [star(), heart()] {
        let own = Own::new(&plain(&l).unwrap().0);
        for (kind, taper) in [(Kind::Peg, 10.0), (Kind::Peg, 0.0), (Kind::Dowel, 0.0)] {
            let k = Settings { kind, taper, shape: Shape::Own(own), ..Settings::default() };
            let j = joints::place(&m, &Bvh::new(&m), &pieces.faces, &k);
            assert!(!j.is_empty() && j.iter().all(|j| j.problem.is_none()), "{kind:?}");
            let b = joints::build(&pieces, &j, &k);
            assert!(b.keyed && b.warnings.is_empty(), "{:?}", b.warnings);
            for p in b.parts.iter().chain(&b.pins) {
                assert!(p.health().closed() && p.volume() > 0.0);
            }
            assert!(common(&b.parts[0], &b.parts[1]).map_or(0.0, |m| m.volume()) < 1e-6);
            // The hole is as much wider as it says, all round.
            let (small, large) = (outline(k.shape, 6.0, 0.0), outline(k.shape, 6.0, k.gap));
            let near = small.iter().map(|p| keymaster_core::cap::clearance(*p, std::slice::from_ref(&large))).fold(f64::INFINITY, f64::min);
            assert!((near - k.gap).abs() < 0.02, "gap of {near}");
            if kind == Kind::Peg {
                let whole = rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<&Seam>>()).unwrap();
                assert!((whole.volume() - m.volume()).abs() < 0.05);
            }
        }
    }
}
