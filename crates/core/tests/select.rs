//! Filling, growing and closing a painted area, and cutting along its edge.

mod common;
use common::*;
use keymaster_core::cut::{cut_painted, CutFace};
use keymaster_core::glam::{DVec2, DVec3};
use keymaster_core::joints::{self, Settings};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::select::Surface;
use keymaster_core::solid;

/// One mesh with triangles about this long, like a sculpt.
fn fine(m: TriMesh, long: f64) -> Surface {
    let mut none = vec![false; m.t.len()];
    let s = Surface::new(m);
    match s.refine(|_, _| long, &mut none) {
        Some(m) => Surface::new(m),
        None => s,
    }
}

/// A smooth body with an arm, a round head and a flat ear lying on its side.
fn sculpt() -> Surface {
    let body = ball(DVec3::ZERO, 20.0, 48);
    let head = ball(DVec3::Z * 27.0, 11.0, 40);
    let arm = tube(&[(DVec3::X * 14.0, 4.0), (DVec3::new(30.0, 0.0, 3.0), 4.5), (DVec3::new(46.0, 0.0, -4.0), 4.0)], 28);
    fine(solid::combine(&body, &[head, arm], &[]).unwrap(), 1.6)
}

fn at(s: &Surface, p: DVec3) -> usize {
    s.tree.nearest(&s.m, p).unwrap().tri
}

fn fill(s: &Surface, level: f64, p: DVec3) -> Vec<bool> {
    let d = s.areas().divide(level);
    let t = at(s, p);
    let mut on = vec![false; s.m.t.len()];
    s.in_areas(&d, &s.areas_under(&d, t, &[t], 1.0)).into_iter().for_each(|t| on[t] = true);
    on
}

#[test]
fn one_touch_fills_a_whole_part() {
    let s = sculpt();
    for (name, p, is_in) in [
        ("head", DVec3::Z * 38.0, (|c: DVec3| c.z > 19.5) as fn(DVec3) -> bool),
        ("arm", DVec3::new(46.0, 0.0, -4.0), |c| c.x > 21.0),
    ] {
        let on = fill(&s, 0.6, p);
        let (mut wrong, mut all) = (0.0, 0.0);
        for t in 0..on.len() {
            let a = s.m.cross(t).length() / 2.0;
            all += if is_in(s.m.centroid(t)) { a } else { 0.0 };
            wrong += if on[t] != is_in(s.m.centroid(t)) { a } else { 0.0 };
        }
        assert!(wrong < all * 0.1, "{name}: {wrong} of {all} mm2 wrong");
    }
}

#[test]
fn larger_areas_only_join_smaller_ones() {
    let s = sculpt();
    let levels: Vec<Vec<u32>> = (0..=10).map(|i| s.areas().divide(i as f64 / 10.0)).collect();
    for w in levels.windows(2) {
        let mut to = std::collections::HashMap::new();
        for (a, b) in w[0].iter().zip(&w[1]) {
            assert_eq!(to.entry(a).or_insert(b), &b, "an area was split by going up");
        }
    }
    let count = |l: &Vec<u32>| l.iter().collect::<std::collections::HashSet<_>>().len();
    assert!(count(&levels[0]) > count(&levels[10]) && count(&levels[10]) >= 3);
}

#[test]
fn areas_stay_known_when_triangles_are_divided() {
    let s = sculpt();
    s.areas();
    let mut on = fill(&s, 0.6, DVec3::Z * 38.0);
    let was: f64 = (0..on.len()).filter(|&t| on[t]).map(|t| s.m.cross(t).length()).sum();
    let finer = s.refined(|m, t| if m.centroid(t).z > 25.0 { 0.9 } else { f64::INFINITY }, &mut on).unwrap();
    assert!(finer.areas_known() && finer.m.t.len() > s.m.t.len());
    let again = fill(&finer, 0.6, DVec3::Z * 38.0);
    assert_eq!(on, again, "the same area as before");
    let now: f64 = (0..on.len()).filter(|&t| on[t]).map(|t| finer.m.cross(t).length()).sum();
    near(now, was, was * 1e-6, "its size");
    assert!(s.divided_into(finer.m.clone()).areas_known());
}

/// No edge of a face may come out of the model, and what is cut keeps all of the volume.
fn assert_clean(s: &Surface, on: &[bool], what: &str) -> Vec<CutFace> {
    let (p, _) = cut_painted(s, &s.seam_field(on, 14)).unwrap();
    p.parts.iter().for_each(|m| assert_solid(m, what));
    near(p.parts.iter().map(|m| m.volume()).sum(), s.m.volume(), s.m.volume() * 1e-6, what);
    for f in &p.faces {
        let far = (0..f.skin.t.len())
            .map(|t| f.skin.centroid(t))
            .filter(|c| s.tree.winding(&s.m, *c) == 0)
            .map(|c| s.tree.nearest(&s.m, c).unwrap().p.distance(c))
            .fold(0.0, f64::max);
        // A quarter of a triangle at most.
        assert!(far < 0.3, "{what}: the face comes out by {far} mm");
    }
    let k = Settings::default();
    let j = joints::place(&s.m, &s.tree, &p.faces, &k);
    let b = joints::build(&p, &j, &k);
    b.parts.iter().for_each(|m| assert_solid(m, what));
    p.faces
}

#[test]
fn filled_parts_come_off_whole() {
    let s = sculpt();
    for (what, p) in [("head", DVec3::Z * 38.0), ("arm", DVec3::new(46.0, 0.0, -4.0))] {
        assert_eq!(assert_clean(&s, &fill(&s, 0.6, p), what).len(), 1);
    }
}

#[test]
fn a_seam_that_dips_gets_a_smooth_face() {
    // A block whose seam runs down into two slots and up again, so it covers itself from above.
    let post = box_mesh(DVec3::new(-10., -10., 0.), DVec3::new(10., 10., 60.));
    let slot = box_mesh(DVec3::new(-3., -12., 20.), DVec3::new(3., -6., 40.));
    let s = fine(solid::combine(&post, &[], &[slot]).unwrap(), 1.2);
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t)).map(|c| c.z > 30.0 + 8.0 * (c.x * 0.4).sin()).collect();
    let (p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    p.parts.iter().for_each(|m| assert_solid(m, "post"));
    assert_clean(&s, &on, "post");
}

#[test]
fn missed_spots_are_found_and_nothing_else() {
    let s = sculpt();
    let whole = fill(&s, 0.6, DVec3::Z * 38.0);
    let mut on = whole.clone();
    // A strip, a speck, and a spot at the open edge.
    for t in 0..on.len() {
        let c = s.m.centroid(t);
        if (c.x.abs() < 0.8 && c.z > 30.0) || c.distance(DVec3::new(8.0, 7.0, 30.0)) < 3.0 {
            on[t] = false;
        }
    }
    let gaps = s.gaps(&on, 4.0, true);
    assert!(s.spots(&gaps) >= 1);
    let mut full = on.clone();
    gaps.iter().for_each(|&t| full[t] = true);
    let area = |f: &dyn Fn(usize) -> bool| (0..on.len()).filter(|&t| f(t)).map(|t| s.m.cross(t).length() / 2.0).sum::<f64>();
    let head = area(&|t| whole[t]);
    assert!(area(&|t| whole[t] && !full[t]) < head * 0.002, "all of it is filled");
    assert!(area(&|t| !whole[t] && full[t]) < head * 0.02, "and nothing beside it");
    assert_eq!(s.gaps(&vec![false; on.len()], 4.0, true), Vec::<usize>::new());
}

#[test]
fn growing_takes_the_next_area() {
    let s = sculpt();
    let d = s.areas().divide(1.0);
    let arm = fill(&s, 0.6, DVec3::new(46.0, 0.0, -4.0));
    let area = |m: &TriMesh, on: &[bool]| (0..on.len()).filter(|&t| on[t]).map(|t| m.cross(t).length() / 2.0).sum::<f64>();
    let mut on = arm.clone();
    let mut steps = 0;
    // The body is next to the arm; the head is not.
    while !on[at(&s, DVec3::new(12.0, 0.0, -16.0))] {
        let more = s.next_area(&d, &on).unwrap();
        let was = area(&s.m, &on);
        more.iter().for_each(|&t| assert!(!std::mem::replace(&mut on[t], true)));
        assert!(area(&s.m, &on) > was * 1.09, "every step shows");
        assert!(!on[at(&s, DVec3::Z * 38.0)], "the head comes after the body");
        steps += 1;
        assert!(steps < 6, "{} of {}", area(&s.m, &on), area(&s.m, &vec![true; on.len()]));
    }
    // Along a plain surface the edge moves by the distance asked for.
    let (finer, wide) = s.grow(&arm, 1.0);
    let m = finer.as_ref().unwrap_or(&s.m);
    let by = area(m, &wide) - area(&s.m, &arm);
    assert!(by > 8.0 && by < 80.0, "{by} mm2 round an arm 28 mm about");
}

#[test]
fn a_frame_takes_what_is_seen_or_everything_behind() {
    let s = sculpt();
    let flat = |p: DVec3| Some(DVec2::new(p.x, p.z));
    let frame = [DVec2::new(-15., 24.), DVec2::new(15., 24.), DVec2::new(15., 45.), DVec2::new(-15., 45.)];
    let all = s.framed(&frame, flat, None);
    let ray = |p: DVec3| Some((DVec3::new(p.x, -200.0, p.z), DVec3::Y));
    let seen = s.framed(&frame, flat, Some(&ray));
    let back = |l: &[usize]| l.iter().filter(|&&t| s.m.centroid(t).y > 1.0).count();
    assert!(back(&all) > 100 && back(&seen) == 0 && seen.len() * 3 > all.len());
}

#[test]
fn a_stray_patch_is_told_from_the_part() {
    let s = sculpt();
    let mut on = fill(&s, 0.6, DVec3::Z * 38.0);
    let head = on.clone();
    assert!(s.largest_area(&on).is_none());
    s.tree.in_sphere(&s.m, DVec3::Z * -20.0, 3.0).into_iter().for_each(|t| on[t] = true);
    assert_eq!(s.largest_area(&on).unwrap(), head);
}

#[test]
fn a_flat_cut_becomes_paint() {
    let s = sculpt();
    let none = vec![false; s.m.t.len()];
    let (m, _, taken) = s.cut_area(DVec3::X * 28.0, DVec3::X, &[], &none).unwrap();
    assert_eq!(taken.len(), m.t.len());
    assert!((0..m.t.len()).all(|t| taken[t] == (m.centroid(t).x > 28.0)));
}

/// The seam goes out onto the body or back up the arm, and the cut stays whole.
#[test]
fn a_seam_can_be_moved() {
    let s = sculpt();
    let on = fill(&s, 0.6, DVec3::new(46.0, 0.0, -4.0));
    let mut was = 0.0;
    for by in [-6.0, -3.0, 0.0, 2.0] {
        let (p, _) = cut_painted(&s, &s.seam_moved(&on, 14, by)).unwrap();
        p.parts.iter().for_each(|m| assert_solid(m, "moved"));
        near(p.parts.iter().map(|m| m.volume()).sum(), s.m.volume(), s.m.volume() * 1e-6, "volume");
        let arm = p.parts.iter().map(|m| m.volume()).fold(f64::INFINITY, f64::min);
        assert!(arm > was + 40.0, "{by} mm gives {arm} mm3 after {was}");
        was = arm;
    }
}
