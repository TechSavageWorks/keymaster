//! Filling, growing and closing a painted area, and cutting along its edge.

mod common;
use common::*;
use keymaster_core::cut::{cut_painted, CutFace};
use keymaster_core::bvh::Bvh;
use keymaster_core::cap;
use keymaster_core::glam::{DAffine3, DVec2, DVec3};
use keymaster_core::joints::{self, Settings};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::recess::{recess, Recess};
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

/// How much of a spot is found missing beside what is painted. Nothing else may be.
fn found(m: &TriMesh, painted: &dyn Fn(DVec3) -> bool, spot: &dyn Fn(DVec3) -> bool) -> f64 {
    let s = Surface::new(m.clone());
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| painted(s.m.centroid(t))).collect();
    let gaps = s.gaps(&on, 4.0, true);
    let area = |t: usize| s.m.cross(t).length() / 2.0;
    assert!(gaps.iter().all(|&t| !on[t] && spot(s.m.centroid(t))), "something else was found too");
    gaps.iter().map(|&t| area(t)).sum::<f64>() / (0..on.len()).filter(|&t| spot(s.m.centroid(t))).map(area).sum::<f64>()
}

/// A helmet's shell: its walls are painted, the ledge between them and the dome isn't.
#[test]
fn a_ledge_beside_the_paint_is_missed_and_the_dome_is_not() {
    let shell = box_mesh(DVec3::new(-20., -15., 0.), DVec3::new(20., 15., 20.));
    let hollow = box_mesh(DVec3::new(-17., -12., 15.), DVec3::new(17., 12., 25.));
    let dome = box_mesh(DVec3::new(-14., -9., 10.), DVec3::new(14., 9., 40.));
    let m = solid::combine(&solid::combine(&shell, &[], &[hollow]).unwrap(), &[dome], &[]).unwrap();
    let inside = |c: DVec3| c.x.abs() < 16.9 && c.y.abs() < 11.9 && c.z > 14.9;
    let ledge = |c: DVec3| inside(c) && c.z < 15.1;
    near(found(&m, &|c| !inside(c), &ledge), 1.0, 1e-6, "the whole ledge");
    // The other way round it lies along the whole edge of the paint, so it isn't a gap.
    near(found(&m, &|c| inside(c) && !ledge(c), &ledge), 0.0, 1e-9, "beside the dome");
}

/// A groove between an arm and the body, with the arm painted: its floor is open on one side.
#[test]
fn the_floor_of_a_groove_is_missed() {
    let body = box_mesh(DVec3::new(10.6, -10., -10.), DVec3::new(40., 24., 30.));
    let arm = box_mesh(DVec3::ZERO, DVec3::new(11., 14., 10.));
    let groove = box_mesh(DVec3::new(10., 1., 7.), DVec3::new(10.6, 13., 12.));
    let m = solid::combine(&solid::combine(&arm, &[], &[groove]).unwrap(), &[body], &[]).unwrap();
    let floor = |c: DVec3| c.x > 10.01 && c.x < 10.59 && c.y > 1.01 && c.y < 12.99 && (c.z - 7.0).abs() < 0.01;
    near(found(&m, &|c| c.x < 10.59 && !floor(c), &floor), 1.0, 1e-6, "the floor");
}

/// An arm hangs under a body. On its flat side a long, low wedge is left bare between the body and
/// a block that sticks out. With it the seam gets longer, but it runs in the corners.
#[test]
fn the_last_wedge_of_a_painted_side_is_missed() {
    let arm = box_mesh(DVec3::ZERO, DVec3::new(30., 14., 31.));
    let body = box_mesh(DVec3::new(-20., -20., 30.), DVec3::new(50., 30., 60.));
    let block = box_mesh(DVec3::new(11., -12., 15.), DVec3::new(19., 1., 29.5));
    let mut m = solid::combine(&arm, &[body, block], &[]).unwrap();
    // The paint ends on both slopes of the wedge, from the body down to the block.
    let slopes = [(DVec3::new(9., 0., 30.), DVec3::new(0.5, 0., 2.)), (DVec3::new(21., 0., 30.), DVec3::new(-0.5, 0., 2.))];
    for (o, n) in slopes {
        let none = vec![false; m.t.len()];
        m = Surface::new(m).divided(o, n, &none).0;
    }
    let wedge = |c: DVec3| c.y.abs() < 1e-6 && c.z > 29.5 && c.z < 30. && slopes.iter().all(|(o, n)| (c - *o).dot(*n) > 0.0);
    near(found(&m, &|c| c.y > -1e-6 && c.z < 29.999 && !wedge(c), &wedge), 1.0, 1e-6, "the wedge");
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
    assert_eq!(s.separate_areas(&on).len(), 1);
    s.tree.in_sphere(&s.m, DVec3::Z * -20.0, 3.0).into_iter().for_each(|t| on[t] = true);
    let mut largest = s.separate_areas(&on).swap_remove(0);
    largest.sort_unstable();
    assert_eq!(largest, (0..head.len()).filter(|&t| head[t]).collect::<Vec<_>>());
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
        assert!(arm > was + 25.0, "{by} mm gives {arm} mm3 after {was}");
        was = arm;
    }
}

/// A block with a step cut out of one corner, in small triangles everywhere but the step.
fn stepped() -> TriMesh {
    let block = box_mesh(DVec3::ZERO, DVec3::new(40.0, 30.0, 60.0));
    let step = box_mesh(DVec3::new(30.0, -1.0, 26.0), DVec3::new(41.0, 9.0, 34.0));
    solid::combine(&block, &[], &[step]).unwrap()
}

/// At the lowest setting a click takes the one flat side it hits, whole and nothing round the
/// corner, however its triangles lie.
#[test]
fn the_smallest_area_is_one_flat_side() {
    // The floor of the step, its back wall and a large side.
    let sides = [(DVec3::new(36.0, 4.0, 26.0), DVec3::Z), (DVec3::new(30.0, 4.0, 30.0), DVec3::X), (DVec3::new(0.0, 15.0, 30.0), -DVec3::X)];
    for (s, sides) in [(Surface::new(stepped()), &sides[..]), (fine(stepped(), 1.5), &sides[..2])] {
        for &(p, n) in sides {
            let on = fill(&s, 0.0, p);
            let flat = |t: usize| s.m.normal(t).dot(n) > 0.99 && (s.m.centroid(t) - p).dot(n).abs() < 1e-3;
            assert!((0..on.len()).all(|t| on[t] == flat(t)), "the side at {p}, {} triangles", s.m.t.len());
        }
    }
}

/// Slivers of a fine round shape next to a large wall belong to the round one.
#[test]
fn an_area_has_no_teeth_beside_a_large_wall() {
    let dome = ball(DVec3::ZERO, 20.0, 96);
    let fin = box_mesh(DVec3::new(-4.0, -30.0, 0.0), DVec3::new(4.0, 30.0, 32.0));
    let s = Surface::new(solid::combine(&dome, &[fin], &[]).unwrap());
    let on = fill(&s, 0.2, DVec3::new(4.0, 0.0, 28.0));
    let round = |t: usize| s.m.normal(t).dot(s.m.centroid(t).normalize()) > 0.99 && s.m.centroid(t).x.abs() > 4.0 + 1e-6;
    assert!(on.iter().any(|x| *x));
    assert_eq!((0..on.len()).filter(|&t| on[t] && round(t)).count(), 0, "teeth");
}

/// Without smoothing the cut runs along the edge of the paint, and on flat panels it does so with
/// smoothing too.
#[test]
fn the_seam_follows_the_paint() {
    let s = fine(stepped(), 1.5);
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > if s.m.centroid(t).x > 29.9 && s.m.centroid(t).y < 9.1 { 26.1 } else { 30.0 }).collect();
    let mut edge = Vec::new();
    for t in 0..on.len() {
        for k in (0..3).filter(|&k| on[t] && !on[s.nb[t][k] as usize]) {
            edge.push([s.m.v[s.m.t[t][k] as usize], s.m.v[s.m.t[t][(k + 1) % 3] as usize]]);
        }
    }
    let off = |p: DVec3| {
        let to = |[a, b]: &[DVec3; 2]| p.distance(a.lerp(*b, ((p - *a).dot(*b - *a) / a.distance_squared(*b)).clamp(0.0, 1.0)));
        edge.iter().map(to).fold(f64::INFINITY, f64::min)
    };
    let furthest = |rounds: usize| {
        let r = keymaster_core::cut::rings(&s.m, &s.nb, &s.seam_field(&on, rounds));
        r.iter().flat_map(|r| &r.p).map(|p| off(*p)).fold(0.0, f64::max)
    };
    assert!(furthest(1) < 0.01, "{} mm off", furthest(1));
    assert!(furthest(29) < 1.5, "{} mm off", furthest(29));
}

/// A seam that is flat but for one step gets a flat face, not a warped one: hardly larger than it
/// has to be, on both parts.
#[test]
fn a_stepped_seam_gets_a_plain_face() {
    let s = fine(stepped(), 1.5);
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t)).map(|c| c.z > 30.0 && !(c.x > 38.0 && c.y > 20.0 && c.z < 34.0)).collect();
    let faces = assert_clean(&s, &on, "stepped");
    assert_eq!(faces.len(), 1);
    let f = &faces[0].skin;
    let area = |t: usize| f.cross(t).length() / 2.0;
    let (all, level): (f64, f64) = (0..f.t.len()).fold((0.0, 0.0), |a, t| (a.0 + area(t), a.1 + if f.normal(t).z.abs() > 0.99 { area(t) } else { 0.0 }));
    assert!(level > all * 0.75, "{level:.0} of {all:.0} mm2 are flat");
}

/// A leg with a strap on its front, taken off a hip it goes up into. `block` hangs beside it, so
/// the painted edge has steps and a dip on an otherwise level line.
fn leg_off(block: TriMesh) -> keymaster_core::cut::Pieces {
    let lean = DAffine3::from_rotation_y(0.12) * DAffine3::from_rotation_x(-0.08);
    let leg = box_mesh(DVec3::new(-8.0, -6.0, -50.0), DVec3::new(8.0, 6.0, 6.0)).transformed(&lean);
    let strap = box_mesh(DVec3::new(-4.0, -6.8, -50.0), DVec3::new(3.0, -5.0, -0.6)).transformed(&lean);
    let hip = box_mesh(DVec3::new(-22.0, -16.0, 0.0), DVec3::new(22.0, 16.0, 24.0));
    let s = Surface::new(solid::combine(&hip, &[block, leg.clone(), strap.clone()], &[]).unwrap());
    let own = [leg, strap].map(|m| (Bvh::new(&m), m));
    let mut on: Vec<bool> =
        (0..s.m.t.len()).map(|t| s.m.centroid(t)).map(|c| c.z < -1e-6 && own.iter().any(|(b, m)| b.nearest(m, c).unwrap().p.distance(c) < 1e-6)).collect();
    let held = s.held(&mut on, true);
    let s = held.as_ref().map_or(&s, |h| &h.0);
    let (mut p, _) = cut_painted(s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    recess(&mut p, &s.m, &s.tree, &Recess { depth: 1.2, gap: 0.1, wall: 0.8 });
    p.parts.iter().for_each(|m| assert_solid(m, "leg"));
    // Nothing is missing but the gap round the leg.
    let gap = p.faces.iter().filter(|f| f.fill.is_some()).map(|_| (16.0 * 14.0 + 60.0 * 1.2) * 0.11).sum::<f64>();
    let lost = s.m.volume() - p.parts.iter().map(|m| m.volume()).sum::<f64>();
    assert!(lost > -1e-6 * s.m.volume() && lost < gap + 1e-6 * s.m.volume(), "{lost} is missing");
    p
}

#[test]
fn a_leg_gets_one_level_face() {
    let p = leg_off(box_mesh(DVec3::new(6.0, -9.0, -3.2), DVec3::new(16.0, -2.0, 6.0)));
    let f = &p.faces[0];
    assert!(p.faces.len() == 1 && f.fill.is_none(), "one corner lies too deep for a level floor");
    let bends = cap::unrest(&f.skin);
    assert!(bends < 2.0, "the face bends by {bends:.2}");
}

/// Where the corner of a leg only just sinks into a block, the edge drops nearly straight down. A
/// small wall there leaves the leg its corner, instead of a wide slope.
#[test]
fn a_sunk_corner_gets_a_small_wall() {
    let p = leg_off(box_mesh(DVec3::new(7.4, -9.0, -2.6), DVec3::new(16.0, -1.0, 6.0)));
    let f = &p.faces[0];
    let area = |up: f64| (0..f.skin.t.len()).filter(|&t| f.skin.normal(t).dot(f.frame.n) >= up).map(|t| f.skin.cross(t).dot(f.frame.n) / 2.0).sum::<f64>();
    let level = area(0.9999) / area(-1.0);
    let worst = cap::worst_spot(&f.skin);
    assert!(level > 0.93 && worst < 3.5, "{:.0} % of the face is level, worst spot {worst:.1}", level * 100.0);
}

#[test]
fn an_outline_stays_in_the_fold() {
    // A pipe that lies on a block.
    let block = box_mesh(DVec3::new(-20.0, -15.0, -20.0), DVec3::new(20.0, 15.0, 0.0));
    let lies = tube(&[(DVec3::new(-10.0, 0.0, 2.5), 2.6), (DVec3::new(10.0, 0.0, 2.5), 2.6)], 40);
    let s = fine(solid::combine(&block, &[lies], &[]).unwrap(), 0.8);
    let on_fold = |k: u32| s.m.v[k as usize].z.abs() < 1e-6;
    // Clicked a little beside it, a point lands on it.
    let beside = |x: f64, z: f64| s.pick(DVec3::new(x, 12.0, z), -DVec3::Y).unwrap();
    let h = beside(2.0, 0.4);
    let q = s.crease_near(&h, 1.0).unwrap();
    assert!(q.z.abs() < 1e-6 && q.distance(h.p) <= 1.0, "{q}");
    assert!(on_fold(s.creased_corner(q, h.tri, 1.0).unwrap()));
    assert!(s.crease_near(&beside(2.0, 2.5), 1.0).is_none(), "nothing folds halfway up the pipe");
    // A point left on the side of the pipe makes no spur there.
    let [a, c] = [-4.0, 4.0].map(|x| s.creased_corner(DVec3::new(x, 0.7, 0.0), beside(x, 0.1).tri, 1.0).unwrap());
    let b = s.nearest_corner(&beside(0.0, 1.2));
    let mut line = s.path(a, b, true).unwrap();
    line.pop();
    line.extend(s.path(b, c, true).unwrap());
    assert!(line.contains(&b) && !on_fold(b));
    let tidy = s.without_spurs(&line, &[a, b, c], false, 2.0);
    assert!((tidy[0], *tidy.last().unwrap()) == (a, c) && !tidy.contains(&b));
    assert!(tidy.iter().all(|&k| on_fold(k)));
    assert_eq!(s.without_spurs(&line, &[a, b, c], false, 0.5), line, "so far up it is meant");
    assert_eq!(s.without_spurs(&line, &line, false, 2.0), line, "so many points are meant");
}

#[test]
fn a_needle_is_no_fold() {
    // The top of a cube, with a triangle a few thousandths high along its diagonal.
    let mut m = cube(20.0);
    let t = (0..m.t.len()).find(|&t| m.normal(t).z > 0.9).unwrap();
    let k = (0..3).max_by(|&a, &b| {
        let side = |k: usize| m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize]);
        side(a).total_cmp(&side(b))
    });
    let [a, b, c] = [0, 1, 2].map(|i| m.t[t][(k.unwrap() + i) % 3]);
    let mid = (m.v[a as usize] + m.v[b as usize]) / 2.0;
    let v = m.v.len() as u32;
    m.v.push(mid + (m.v[c as usize] - mid).normalize() * 0.002 + DVec3::Z * 0.003);
    m.t[t] = [a, b, v];
    m.t.extend([[b, c, v], [c, a, v]]);
    assert!(m.health().closed() && m.normal(t).z < 0.7);
    let s = Surface::new(m);
    let h = s.pick(DVec3::new(0.3, 0.1, 50.0), -DVec3::Z).unwrap();
    assert!(s.crease_near(&h, 2.0).is_none());
    assert!(s.crease_near(&s.pick(DVec3::new(9.0, 0.0, 50.0), -DVec3::Z).unwrap(), 2.0).is_some_and(|q| (q.x - 10.0).abs() < 1e-6), "the edge is still there");
}

/// A column with a cross section that is given, standing on `z = 0`.
fn column(l: &[DVec2], high: f64) -> TriMesh {
    let n = l.len() as u32;
    let mut m = TriMesh { v: [0.0, high].iter().flat_map(|z| l.iter().map(move |p| p.extend(*z))).collect(), t: vec![] };
    let mid = l.iter().sum::<DVec2>() / n as f64;
    m.v.extend([mid.extend(0.0), mid.extend(high)]);
    for i in 0..n {
        let j = (i + 1) % n;
        m.t.extend([[i, j, j + n], [i, j + n, i + n], [j, i, 2 * n], [i + n, j + n, 2 * n + 1]]);
    }
    m
}

/// A square with corners rounded by `r`, in steps of 18 degrees.
fn rounded(half: f64, r: f64) -> Vec<DVec2> {
    let corner = |k: i32| (0..=5).map(move |i| {
        let a = (k as f64 * 90.0 + i as f64 * 18.0).to_radians();
        DVec2::from_angle((k as f64 * 90.0 + 45.0).to_radians()) * (half - r) * 2f64.sqrt() + DVec2::from_angle(a) * r
    });
    (0..4).flat_map(corner).collect()
}

/// An edge is an edge however finely it is rounded, on large triangles and on small ones. What is
/// round for real stays one area.
#[test]
fn a_finely_rounded_edge_ends_the_smallest_area() {
    let block = |r: f64| column(&rounded(20.0, r), 50.0);
    let round: Vec<DVec2> = (0..40).map(|i| DVec2::from_angle((i as f64 * 9.0).to_radians()) * 20.0).collect();
    for (name, s) in [("large", Surface::new(block(0.15))), ("small", fine(block(0.15), 1.5))] {
        let area = |on: &[bool], is_in: &dyn Fn(DVec3) -> bool| (0..on.len()).filter(|&t| on[t] && is_in(s.m.centroid(t))).map(|t| s.m.cross(t).length() / 2.0).sum::<f64>();
        for side in [DVec3::X, DVec3::Y, -DVec3::X, -DVec3::Y] {
            let on = fill(&s, 0.0, side * 20.0 + DVec3::Z * 25.0);
            let own = area(&on, &|c| c.dot(side) > 19.8);
            let other = area(&on, &|c| c.dot(side) < 19.8);
            assert!(own > 1950.0 && other < 20.0, "{name} {side}: {own} of its own and {other} of others");
        }
    }
    let s = fine(column(&round, 50.0), 1.5);
    let on = fill(&s, 0.0, DVec3::new(20.0, 0.0, 25.0));
    let got: f64 = (0..on.len()).filter(|&t| on[t]).map(|t| s.m.cross(t).length() / 2.0).sum();
    assert!(got > 6000.0, "{got} mm2 of a round side");
}

/// A painted strip nobody can see must not lead the seam across a bare face, but one that can be
/// seen is there on purpose.
#[test]
fn slivers_do_not_lead_the_seam_astray() {
    for (wide, stays) in [(0.005, false), (1.0, true)] {
        let mut m = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(20.0, 10.0, 20.0))).m;
        for (o, n) in [(DVec3::X * 5.0, DVec3::X), (DVec3::X * (5.0 + wide), DVec3::X), (DVec3::Z * 10.0, DVec3::Z)] {
            let s = Surface::new(m);
            let none = vec![false; s.m.t.len()];
            m = s.divided(o, n, &none).0;
        }
        let s = Surface::new(m);
        let strip = |c: DVec3| c.z > 10.0 && c.y < 1e-9 && c.x > 5.0 && c.x < 5.0 + wide;
        let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t)).map(|c| c.z < 10.0 || strip(c)).collect();
        assert!((0..on.len()).any(|t| strip(s.m.centroid(t))));
        let now = s.without_slivers(&on, 0.04);
        assert_eq!(now.is_none(), stays);
        if let Some(now) = now {
            assert!((0..on.len()).all(|t| now[t] == (s.m.centroid(t).z < 10.0)), "just the sliver goes");
        }
    }
}

/// A dragged seam runs through the spot it was dragged to, stays where it was further away and on
/// the other side of a thin wall, and both parts are solid.
#[test]
fn dragging_a_seam_over_a_spike_leaves_no_crumbs() {
    use keymaster_core::cut::rings;
    // A post with a spike beside the seam, and the pointer on all kinds of spots of it.
    let r = |z: f64| if (z - 4.0).abs() < 1.0 { 1.0 } else { 0.0 };
    let n = 64u32;
    let rows = 81u32;
    let at = |i: u32, k: u32| {
        let (a, z) = (std::f64::consts::TAU * i as f64 / n as f64, k as f64 * 0.5 - 20.0);
        let spike = r(z) * (1.0 - (z - 4.0).abs()) * (1.0 - (i as f64 - 32.0).abs() / 3.0).max(0.0) * 9.0;
        DVec3::new(a.cos() * (6.0 + spike), a.sin() * (6.0 + spike), z)
    };
    let mut m = TriMesh::default();
    (0..rows).for_each(|k| (0..n).for_each(|i| m.v.push(at(i, k))));
    m.v.extend([DVec3::Z * -20.0, DVec3::Z * 20.0]);
    for i in 0..n {
        let j = (i + 1) % n;
        for k in 0..rows - 1 {
            let (a, b, c, d) = (k * n + i, k * n + j, (k + 1) * n + j, (k + 1) * n + i);
            m.t.extend([[a, b, c], [a, c, d]]);
        }
        m.t.extend([[j, i, rows * n], [(rows - 1) * n + i, (rows - 1) * n + j, rows * n + 1]]);
    }
    assert_solid(&m, "post");
    let coarse = Surface::new(m);
    let s = Surface::new(coarse.refine(|_, _| 0.6, &mut vec![false; coarse.m.t.len()]).unwrap());
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 0.0).collect();
    let now = s.seam_moved(&on, 14, 0.0);
    let away = s.away(&now, 15.0);
    for out in [0.0, 2.0, 4.0, 6.0, 7.5, 8.8] {
        for z in [3.0, 4.0, 5.0] {
            let Some(p) = s.pull_to(&away, DVec3::new(-6.0 - out, 0.0, z), 3.0) else { continue };
            let mut f = now.clone();
            s.pull(&mut f, &away, &p);
            assert_eq!(rings(&s.m, &s.nb, &f).len(), 1, "{out} mm out at {z}");
        }
    }
}

#[test]
fn a_seam_can_be_dragged() {
    use keymaster_core::cut::rings;
    use keymaster_core::select::Shift;
    let coarse = Surface::new(keymaster_core::mesh::box_mesh(DVec3::new(-20.0, -1.0, -20.0), DVec3::new(20.0, 1.0, 20.0)));
    let s = Surface::new(coarse.refine(|_, _| 1.0, &mut vec![false; coarse.m.t.len()]).unwrap());
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 0.0).collect();
    let far = |f: &[f64], p: DVec3| rings(&s.m, &s.nb, f).iter().flat_map(|r| &r.p).map(|q| q.distance(p)).fold(f64::INFINITY, f64::min);
    let mut shift = Shift::default();
    let mut now = s.seam_moved(&on, 14, 0.0);
    for (x, z, reach) in [(0.0, -4.0, 6.0), (0.0, 3.0, 6.0), (12.0, 7.0, 4.0)] {
        let to = DVec3::new(x, -1.0, z);
        let away = s.away(&now, 15.0);
        let p = s.pull_to(&away, to, reach).unwrap();
        s.pull(&mut now, &away, &p);
        shift.pulls.push(p);
        assert!(far(&now, to) < 0.3, "{to}: the line is {:.2} away", far(&now, to));
        let whole = s.seam_moved(&on, 14, &shift);
        assert!(far(&whole, to) < 0.3, "{to}: the cut is {:.2} away", far(&whole, to));
        assert_eq!(rings(&s.m, &s.nb, &whole).len(), 1, "still one seam");
        let (p, _) = cut_painted(&s, &whole).unwrap();
        assert_eq!(p.parts.len(), 2);
        p.parts.iter().for_each(|m| assert_solid(m, "dragged"));
        near(p.parts.iter().map(|m| m.volume()).sum(), s.m.volume(), 1e-6, "volume");
    }
    let end = s.seam_moved(&on, 14, &shift);
    assert!(far(&end, DVec3::new(-15.0, -1.0, 0.0)) < 0.3 && far(&end, DVec3::new(0.0, 1.0, 0.0)) < 0.3, "the rest stays");
}

/// Two posts so close that only slivers of the base lie between them. Taken off together, they
/// must not hang together there by a hair.
#[test]
fn slivers_between_two_posts_do_not_join_them() {
    for gap in [0.1, 0.01, 0.003] {
        let base = box_mesh(DVec3::new(-30.0, -15.0, 0.0), DVec3::new(30.0, 15.0, 12.0));
        let post = |side: f64| {
            let x = side * (9.0 + gap / 2.0);
            tube(&[(DVec3::new(x, 0.0, 6.0), 9.0), (DVec3::new(x, 0.0, 45.0), 9.0)], 90)
        };
        let s = Surface::new(solid::combine(&base, &[post(-1.0), post(1.0)], &[]).unwrap());
        for smooth in [1, 14] {
            let mut on: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 12.0 + 1e-6).collect();
            let (held, _) = s.held(&mut on, smooth < 2).unwrap();
            let (cut, _) = cut_painted(&held, &held.seam_moved(&on, smooth, 0.0)).unwrap();
            assert_eq!((cut.parts.len(), cut.faces.len()), (3, 2), "{gap} apart, smooth {smooth}");
            cut.parts.iter().for_each(|m| assert_solid(m, "post or base"));
            near(cut.parts.iter().map(|m| m.volume()).sum(), s.m.volume(), 1e-3, "volume");
        }
    }
}
