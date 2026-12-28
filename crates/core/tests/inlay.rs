//! Paint that only covers the surface still gives a solid part.

use keymaster_core::cut::{cut_painted, Pieces};
use keymaster_core::glam::DVec3;
use keymaster_core::inlay::inlay;
use keymaster_core::joints::{build, place, Settings};
use keymaster_core::mesh::box_mesh;
use keymaster_core::recess::Recess;
use keymaster_core::select::Surface;
use keymaster_core::slide::ways;
use keymaster_core::solid::rejoin;
use keymaster_core::TriMesh;

fn fine(m: TriMesh, long: f64) -> Surface {
    let s = Surface::new(m);
    let n = s.m.t.len();
    Surface::new(s.refine(|_, _| long, &mut vec![false; n]).unwrap())
}

fn ball(r: f64) -> Surface {
    let mut m = fine(box_mesh(DVec3::splat(-1.0), DVec3::splat(1.0)), 0.09).m;
    m.v.iter_mut().for_each(|p| *p = p.normalize() * r);
    Surface::new(m)
}

/// Cuts off what is painted and lets it in. Returns how deep.
fn let_in(s: &Surface, on: impl Fn(DVec3) -> bool, depth: f64) -> (Option<f64>, Pieces) {
    let mask: Vec<bool> = (0..s.m.t.len()).map(|t| on(s.m.centroid(t))).collect();
    let (mut p, _) = cut_painted(s, &s.seam_moved(&mask, 1, 0.0)).unwrap();
    let k = Settings::default();
    let thin = (0..p.parts.len()).min_by(|a, b| p.parts[*a].volume().total_cmp(&p.parts[*b].volume())).unwrap();
    let deep = inlay(&mut p, thin, &s.m, &s.tree, &Recess { depth, gap: k.gap, wall: k.wall });
    (deep, p)
}

fn check(s: &Surface, p: &Pieces) {
    let k = Settings::default();
    let b = build(p, &place(&s.m, &s.tree, &p.faces, &k), &k);
    for q in &b.parts {
        assert!(q.health().closed() && q.volume() > 1.0, "every part is a closed solid");
    }
    for (_, _, w) in ways(p) {
        assert!(w.free(), "it lifts straight out");
    }
    let whole = rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
    assert!(whole.health().closed() && (whole.volume() / s.m.volume() - 1.0).abs() < 1e-3, "and it goes back together: {} of {}", whole.volume(), s.m.volume());
}

#[test]
fn a_flat_patch_becomes_a_plate() {
    let s = fine(box_mesh(DVec3::ZERO, DVec3::new(40.0, 40.0, 20.0)), 1.5);
    let (deep, p) = let_in(&s, |c| c.z > 19.99 && (c.truncate() - glam::DVec2::splat(20.0)).length() < 12.0, 3.0);
    assert!((deep.unwrap() - 3.0).abs() < 0.3, "{deep:?}");
    check(&s, &p);
}

#[test]
fn a_patch_of_a_ball_becomes_a_part() {
    let s = ball(20.0);
    let (deep, p) = let_in(&s, |c| c.z > 16.0, 3.0);
    assert!(deep.unwrap() > 1.0, "{deep:?}");
    check(&s, &p);
}

#[test]
fn a_whole_side_of_a_block_comes_off_as_a_plate() {
    let s = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(40.0, 40.0, 20.0)));
    let (deep, p) = let_in(&s, |c| c.z > 19.99, 3.0);
    assert!(deep.unwrap() > 1.0, "{deep:?}");
    check(&s, &p);
}

#[test]
fn a_seam_with_many_points_at_a_corner_goes_in_too() {
    // Its sides draw in below, so the walls have to lean, and points at a corner must not cross.
    let mut m = box_mesh(DVec3::ZERO, DVec3::new(30.0, 12.0, 20.0));
    m.v.iter_mut().filter(|p| p.z < 1.0).for_each(|p| (p.x, p.y) = (15.0 + (p.x - 15.0) * 0.7, 6.0 + (p.y - 6.0) * 0.7));
    let s = Surface::new(m);
    let mut mask: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).z > 19.99).collect();
    let s = s.held(&mut mask, true).map_or(s, |(on, _)| on);
    let (mut p, _) = cut_painted(&s, &s.seam_moved(&mask, 14, 0.0)).unwrap();
    let thin = (0..2).min_by(|a, b| p.parts[*a].volume().total_cmp(&p.parts[*b].volume())).unwrap();
    let k = Settings::default();
    let deep = inlay(&mut p, thin, &s.m, &s.tree, &Recess { depth: 3.0, gap: k.gap, wall: 0.6 });
    assert!(deep.is_some_and(|d| d > 1.0), "{deep:?}");
    check(&s, &p);
}
