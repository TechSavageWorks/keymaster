//! Small keys for parts that meet in a narrow strip or a small spot.

mod common;
use common::*;
use keymaster_core::cut::{cut_painted, Pieces};
use keymaster_core::glam::{DAffine3, DVec2, DVec3};
use keymaster_core::joints::{self, Built, Joint, Kind, Settings, FILAMENT, RESIN};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::select::Surface;
use keymaster_core::solid;

fn fine(m: TriMesh, long: f64) -> Surface {
    let mut none = vec![false; m.t.len()];
    let s = Surface::new(m);
    match s.refine(|_, _| long, &mut none) {
        Some(m) => Surface::new(m),
        None => s,
    }
}

/// A pipe that lies on a block, sunk in a little, and is cut off along the block.
fn pipe() -> (Surface, Pieces) {
    let block = box_mesh(DVec3::new(-20.0, -15.0, -20.0), DVec3::new(20.0, 15.0, 0.0));
    let lies = tube(&[(DVec3::new(-10.0, 0.0, 2.5), 2.6), (DVec3::new(10.0, 0.0, 2.5), 2.6)], 40);
    let s = fine(solid::combine(&block, &[lies], &[]).unwrap(), 2.0);
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 1e-6).collect();
    let (p, _) = cut_painted(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    assert_eq!(p.parts.len(), 2);
    (s, p)
}

fn materials() -> [Settings; 2] {
    [RESIN, FILAMENT].map(|m| Settings { gap: m.gap, wall: m.wall, smallest: m.smallest, thinnest: m.thinnest, recess: m.recess, ..Settings::default() })
}

fn shared(a: &TriMesh, b: &TriMesh) -> f64 {
    a.volume() - solid::combine(a, &[], std::slice::from_ref(b)).map_or(0.0, |m| m.volume())
}

fn built(p: &Pieces, j: &[Joint], k: &Settings) -> Built {
    let b = joints::build(p, j, k);
    assert!(b.keyed, "{:?}", b.warnings);
    b.parts.iter().for_each(|m| assert_solid(m, "keyed"));
    b
}

#[test]
fn a_pipe_on_a_block_gets_two_different_rails() {
    let (s, p) = pipe();
    let up = p.parts.iter().position(|m| m.volume() < 1000.0).unwrap();
    for k in materials() {
        let j = joints::place(&s.m, &s.tree, &p.faces, &k);
        assert_eq!(j.len(), 2, "{j:?}");
        assert!(j.iter().all(|j| j.rail > j.width && j.width >= k.thinnest && j.problem.is_none()));
        assert!((j[0].rail - j[1].rail).abs() > j[0].width * 0.4, "it would fit the other way round: {j:?}");
        let b = built(&p, &j, &k);
        // The rails are on one part, and what they take from the other is that and the gap.
        assert_eq!(b.parts.iter().zip(&p.parts).filter(|(a, b)| a.volume() > b.volume()).count(), 1);
        let [a, c] = [&b.parts[0], &b.parts[1]];
        assert!(shared(a, c) < 1e-3, "they run into each other");
        // Straight up it comes off without catching, turned round it doesn't go in.
        for t in [0.3, 1.0, 2.0] {
            let lifted = b.parts[up].transformed(&DAffine3::from_translation(DVec3::Z * t));
            assert!(shared(&lifted, &b.parts[1 - up]) < 1e-3, "it catches at {t}");
        }
        let round = b.parts[up].transformed(&DAffine3::from_rotation_z(std::f64::consts::PI));
        assert!(shared(&round, &b.parts[1 - up]) > 0.5, "it goes in the wrong way round");
        // Nothing to see once they are together: beside the strip the block is whole.
        let whole = solid::rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
        assert_solid(&whole, "whole again");
        near(whole.volume(), s.m.volume(), s.m.volume() * 3e-4, "volume");
    }
}

#[test]
fn a_single_rail_fits_one_way_round() {
    let (s, p) = pipe();
    let k = Settings { count: Some(1), ..materials()[0].clone() };
    let j = joints::place(&s.m, &s.tree, &p.faces, &k);
    assert_eq!(j.len(), 1);
    let peg = joints::preview(&p.faces[j[0].face], &j[0], &k);
    let mid = p.faces[j[0].face].frame.at(j[0].at, 0.0);
    let turn = DAffine3::from_translation(mid) * DAffine3::from_rotation_z(std::f64::consts::PI) * DAffine3::from_translation(-mid);
    let wide = joints::preview(&p.faces[j[0].face], &Joint { width: j[0].width + 0.2, rail: j[0].rail + 0.2, ..j[0].clone() }, &k);
    let out = |m: &TriMesh| solid::combine(m, &[], std::slice::from_ref(&wide)).map_or(0.0, |m| m.volume());
    assert!(out(&peg.transformed(&turn)) > out(&peg) + 0.2, "both ends are alike");
}

#[test]
fn rails_can_be_moved_by_hand() {
    let (s, p) = pipe();
    let [k, other] = materials();
    let k = Settings { count: Some(1), ..k };
    let mut j = joints::place(&s.m, &s.tree, &p.faces, &k);
    let mut room = joints::Measured::default();
    let f = &p.faces[j[0].face];
    // Pulled along the strip with a pointer that slips off it.
    let to = f.frame.to_2d(DVec3::new(-3.0, 1.2, 0.0));
    joints::drag(&s.m, &s.tree, &p.faces, &mut j, 0, to, &k, &mut room);
    assert_eq!(j[0].problem, None);
    assert!(j[0].at.distance(to) < 1.5 && f.frame.at(j[0].at, 0.0).y.abs() < 0.4);
    built(&p, &j, &k);
    // Far off it there is nothing to hold on to.
    let mut lost = j.clone();
    joints::drag(&s.m, &s.tree, &p.faces, &mut lost, 0, to + DVec2::splat(8.0), &k, &mut room);
    assert!(lost[0].problem.is_some());
    // Added by hand next to it, and kept with other settings.
    j.push(joints::at_spot(&s.m, &s.tree, &p.faces, j[0].face, f.frame.to_2d(DVec3::new(7.0, 0.0, 0.0)), &j, &k));
    assert!(j[1].problem.is_none() && j[1].rail > 0.0, "{:?}", j[1]);
    let kept = joints::again(&s.m, &s.tree, &p.faces, &j, &other);
    assert!(kept.len() == 2 && kept.iter().zip(&j).all(|(a, b)| a.problem.is_none() && a.at.distance(b.at) < 2.0), "{kept:?}");
    built(&p, &kept, &other);
}

#[test]
fn a_thin_rod_gets_a_rail_inside() {
    for (k, r) in materials().into_iter().zip([1.0, 1.4]) {
        let s = fine(tube(&[(DVec3::ZERO, r), (DVec3::X * 30.0, r)], 32), 0.8);
        let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).x > 15.0).collect();
        let (p, _) = cut_painted(&s, &s.seam_moved(&on, 14, 0.0)).unwrap();
        let j = joints::place(&s.m, &s.tree, &p.faces, &k);
        assert!(j.len() == 1 && j[0].rail > 0.0, "{j:?}");
        let b = built(&p, &j, &k);
        assert!(shared(&b.parts[0], &b.parts[1]) < 1e-3);
        let none = Settings { kind: Kind::None, ..k };
        assert!(joints::place(&s.m, &s.tree, &p.faces, &none).is_empty(), "nobody asked for one");
    }
}

#[test]
fn a_roomy_face_gets_no_rail() {
    let s = fine(cube(30.0), 3.0);
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 0.0).collect();
    let (p, _) = cut_painted(&s, &s.seam_moved(&on, 14, 0.0)).unwrap();
    for k in materials() {
        let j = joints::place(&s.m, &s.tree, &p.faces, &k);
        assert!(!j.is_empty() && j.iter().all(|j| j.rail == 0.0));
    }
}

/// A hip: the leg meets the body at a small block and at a long thin plate beside it. The plate is
/// the larger face, but the block has more room round the rail.
#[test]
fn a_rail_goes_where_there_is_the_most_room() {
    let b = |a: [f64; 3], b: [f64; 3]| box_mesh(DVec3::from_array(a), DVec3::from_array(b));
    let body = b([-20.0, -20.0, -15.0], [20.0, 20.0, 0.0]);
    let leg = [b([-1.7, -1.7, -1.0], [1.7, 1.7, 9.0]), b([3.0, -9.0, -1.0], [4.9, 9.0, 9.0]), b([-1.7, -9.0, 8.0], [4.9, 9.0, 20.0])];
    let s = fine(solid::combine(&body, &leg, &[]).unwrap(), 2.0);
    let mut on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 1e-6).collect();
    let s = s.held(&mut on, true).map_or(s, |(finer, _)| finer);
    let (p, _) = cut_painted(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    assert!(p.parts.len() == 2 && p.faces.len() == 2);
    for k in materials() {
        let j = joints::place(&s.m, &s.tree, &p.faces, &k);
        assert!(!j.is_empty() && j.iter().all(|j| j.rail > 0.0), "{j:?}");
        for j in &j {
            let at = p.faces[j.face].frame.at(j.at, 0.0);
            assert!(at.x.abs() < 1.7 && at.y.abs() < 1.7, "it is on the plate: {at}");
        }
        let b = built(&p, &j, &k);
        assert!(shared(&b.parts[0], &b.parts[1]) < 1e-3, "they run into each other");
        let whole = solid::rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
        near(whole.volume(), s.m.volume(), s.m.volume() * 3e-4, "volume");
    }
}
