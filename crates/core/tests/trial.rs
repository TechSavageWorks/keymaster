//! The fit test: it has to print, and its gaps have to be the ones it says.

use keymaster_core::glam::{DMat3, DVec2, DVec3};
use keymaster_core::joints::{Kind, Settings, Shape, FILAMENT, RESIN};
use keymaster_core::own::{plain, Own};
use keymaster_core::solid::common;
use keymaster_core::trial::{gaps, trial, TRIES};
use keymaster_core::TriMesh;
use std::f64::consts::TAU;

fn settings(kind: Kind, shape: Shape, resin: bool) -> Settings {
    let m = if resin { RESIN } else { FILAMENT };
    Settings { kind, shape, gap: m.gap, wall: m.wall, smallest: m.smallest, taper: 0.0, ..Settings::default() }
}

/// A star, as it comes from a file.
fn star() -> Shape {
    let l: Vec<DVec2> = (0..10).map(|i| DVec2::from_angle(TAU * i as f64 / 10.0) * if i % 2 == 0 { 7.0 } else { 3.5 }).collect();
    Shape::Own(Own::new(&plain(&l).unwrap().0))
}

/// The key turned over and put into a socket, moved sideways and held just off the bottom.
fn placed(key: &TriMesh, top: DVec3, by: DVec3) -> TriMesh {
    // The middle of the grip, and the top of it, where the key starts.
    let b = key.bounds();
    let at = DVec3::new(b.center().x, b.center().y, 5.0);
    let over = DMat3::from_diagonal(DVec3::new(1.0, -1.0, -1.0));
    let mut m = key.clone();
    m.v.iter_mut().for_each(|p| *p = over * (*p - at) + top + by + DVec3::Z * 0.01);
    m
}

fn shared(a: &TriMesh, b: &TriMesh) -> f64 {
    common(a, b).map_or(0.0, |m| m.volume())
}

#[test]
fn every_gap_is_what_it_says() {
    for resin in [true, false] {
        let gaps = gaps(resin);
        assert!(gaps.windows(2).all(|g| g[1] > g[0]));
        for (kind, shape) in [(Kind::Peg, Shape::Square), (Kind::Peg, Shape::DShape), (Kind::Dowel, Shape::Round), (Kind::Peg, Shape::Slot), (Kind::Peg, Shape::Cross), (Kind::Peg, Shape::Hex), (Kind::Peg, Shape::Cut), (Kind::Peg, star())] {
            let t = trial(&settings(kind, shape, resin), &gaps).unwrap();
            let key = t.key.unwrap();
            for m in [&t.strip, &key] {
                let h = m.health();
                assert!(h.closed() && m.volume() > 0.0, "{kind:?} {shape:?}: {h:?}");
                assert!(m.bounds().min.z.abs() < 1e-6, "stands on the bed");
            }
            for i in 0..TRIES {
                let inside = shared(&placed(&key, t.sockets[i], DVec3::ZERO), &t.strip);
                assert!(inside < 1e-3, "{kind:?} {shape:?} {i}: runs into the strip by {inside}");
                let near = shared(&placed(&key, t.sockets[i], DVec3::X * gaps[i] * 0.9), &t.strip);
                let far = shared(&placed(&key, t.sockets[i], DVec3::X * gaps[i] * 1.3), &t.strip);
                assert!(near < 1e-3 && far > 0.01, "{kind:?} {shape:?} {i}: {near} at 90% of the gap, {far} past it");
            }
        }
    }
}

#[test]
fn magnets_get_holes_only() {
    let s = settings(Kind::Magnet, Shape::Square, true);
    let g = gaps(true);
    let t = trial(&s, &g).unwrap();
    assert!(t.key.is_none() && t.strip.health().closed());
    assert!(trial(&settings(Kind::None, Shape::Square, true), &g).is_err());
}

#[test]
fn dots_number_the_sockets() {
    let s = settings(Kind::Peg, Shape::Round, true);
    let t = trial(&s, &gaps(true)).unwrap();
    let front = t.strip.bounds().min.y;
    let step = t.sockets[1].x - t.sockets[0].x;
    for (i, at) in t.sockets.iter().enumerate() {
        // Each dot has a level bottom of 20 triangles behind the front.
        let bottoms = t.strip.t.iter().filter(|t3| {
            let p = t3.map(|v| t.strip.v[v as usize]);
            p.iter().all(|p| p.y > front + 0.3 && p.y < front + 1.0 && (p.x - at.x).abs() < step / 2.0)
        });
        let area: f64 = bottoms.map(|t3| { let p = t3.map(|v| t.strip.v[v as usize]); (p[1] - p[0]).cross(p[2] - p[0]).length() / 2.0 }).sum();
        let one = 10.0 * (std::f64::consts::TAU / 20.0).sin() * 0.49;
        assert_eq!((area / one).round() as usize, i + 1);
    }
}
