//! Parts have to come off in a straight line, keys and all.

use keymaster_core::cut::{cut_painted, CutFace, Pieces};
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{build, place, Settings};
use keymaster_core::mesh::box_mesh;
use keymaster_core::recess::{recess, Recess};
use keymaster_core::seat::seat;
use keymaster_core::select::Surface;
use keymaster_core::slide::{cut, divided, eased, ways, Cut, Pair, Seam};
use keymaster_core::TriMesh;

fn usual() -> Seam {
    Seam { rounds: 1, shift: 0.0.into() }
}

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

fn paint(s: &Surface, on: impl Fn(DVec3) -> bool) -> Vec<bool> {
    (0..s.m.t.len()).map(|t| on(s.m.centroid(t))).collect()
}

/// A block, painted like a clamp round it: one side, the back, the other side and a lip in front
/// on both. In one part it hooks round the block, whatever its inside looks like.
fn clamp() -> (Surface, Vec<bool>) {
    let s = fine(box_mesh(DVec3::ZERO, DVec3::new(40.0, 30.0, 50.0)), 2.0);
    let on = paint(&s, |c| (12.0..38.0).contains(&c.z) && (c.y > 0.01 || !(9.0..31.0).contains(&c.x)));
    (s, on)
}

fn faces(p: &Pieces, a: usize, b: usize) -> Vec<(&CutFace, bool)> {
    p.faces.iter().filter(|f| (f.a, f.b) == (a, b) || (f.a, f.b) == (b, a)).map(|f| (f, f.a == a)).collect()
}

/// Goes on as the app does, and checks the finished parts: closed, nothing lost, and each comes off
/// the others the way it did without keys.
fn check(s: &Surface, mut c: Cut) -> usize {
    assert!(c.stuck.is_empty(), "stuck: {:?}", c.stuck);
    let total = s.m.volume();
    let sum: f64 = c.pieces.parts.iter().map(|m| m.volume()).sum();
    assert!((sum - total).abs() < total * 1e-6, "the cut keeps all of it: {sum} of {total}");
    let k = Settings::default();
    seat(&mut c.pieces);
    recess(&mut c.pieces, &s.m, &s.tree, &Recess { depth: 0.8, gap: k.gap, wall: k.wall });
    let joints = place(&s.m, &s.tree, &c.pieces.faces, &k);
    let made = build(&c.pieces, &joints, &k).parts;
    for m in &made {
        assert!(m.health().closed() && m.volume() > 0.0, "every part is a closed solid");
    }
    let sum: f64 = made.iter().map(|m| m.volume()).sum();
    assert!(sum <= total * (1.0 + 1e-5) && sum > total * 0.97, "only gaps are lost: {sum} of {total}");
    for (a, b, w) in ways(&c.pieces) {
        assert!(w.free(), "{a} off {b}: {w:?}");
        // Seen from the part with the pegs.
        let (a, b, d) = if a < b { (a, b, w.d) } else { (b, a, -w.d) };
        let keyed = Pair::new(&made[a], &made[b], &faces(&c.pieces, a, b)).along(d);
        assert!(keyed.free(), "with keys, {a} off {b}: {keyed:?}");
    }
    joints.iter().filter(|j| j.problem.is_none()).count()
}

#[test]
fn a_flat_cut_slides_straight_off() {
    let s = fine(box_mesh(DVec3::ZERO, DVec3::new(20.0, 20.0, 40.0)), 2.0);
    let on = paint(&s, |c| c.z > 24.0);
    let c = cut(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    let w = ways(&c.pieces);
    assert_eq!(w.len(), 1);
    assert!(w[0].2.share < 1e-9 && w[0].2.d.z.abs() > 0.99, "{w:?}");
    assert!(check(&s, c) > 0);
}

/// The seam of a tennis ball: high on two sides and low on the others.
#[test]
fn a_seam_that_goes_up_and_down_slides_off() {
    let s = ball(20.0);
    for high in [4.0, 8.0, 11.0] {
        let on = paint(&s, |c| c.z > high * (c.y.atan2(c.x) * 2.0).cos());
        let c = cut(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
        assert!(check(&s, c) > 0, "and has a key, {high}");
    }
}

#[test]
fn what_hooks_round_the_rest_comes_off_in_two() {
    let (s, on) = clamp();
    let field = s.seam_moved(&on, 1, 0.0);
    let (plain, _) = cut_painted(&s, &field).unwrap();
    assert!(ways(&plain).iter().any(|w| !w.2.free()), "in one part it can't come off");
    let one = cut(&s, &field).unwrap();
    assert_eq!(one.stuck.len(), 1, "with no other face either");
    let two = divided(&s, &on, &one, &usual(), true).expect("two parts that come off");
    assert_eq!(two.pieces.parts.len(), 3);
    assert_eq!(two.pieces.positive, [true, true, false]);
    assert!(two.less.is_none());
    check(&s, two);
}

/// A small hook isn't worth a part of its own. It stays on the block, here one that gets narrower
/// toward the back. The side right behind the hook belongs to the block, so nothing else frees it.
#[test]
fn a_small_hook_stays_behind() {
    let mut m = fine(box_mesh(DVec3::ZERO, DVec3::new(40.0, 30.0, 50.0)), 1.5).m;
    m.v.iter_mut().for_each(|p| *p = DVec3::new(20.0, p.y, 25.0) + DVec3::new(p.x - 20.0, 0.0, p.z - 25.0) * (1.0 - p.y / 150.0));
    let s = Surface::new(m);
    let on = paint(&s, |c| {
        let kept = c.x > 34.0 && c.y < 20.0 && c.z < 30.0 && (c.y > 5.0 || c.z < 20.0);
        (12.0..38.0).contains(&c.z) && if c.y > 0.01 { !kept } else { (20.0..30.0).contains(&c.z) && c.x > 37.0 }
    });
    let one = cut(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    assert_eq!(one.stuck.len(), 1);
    let got = divided(&s, &on, &one, &usual(), true).expect("a cut that comes off");
    let less = got.less.clone().expect("less than what was painted");
    assert!(less.iter().zip(&on).all(|(l, o)| *o || !*l));
    check(&s, got);
}

/// A block standing in a niche, with a small catch of the body that hangs down behind it.
#[test]
fn a_part_that_hooks_a_little_stays_one_piece() {
    let b = |lo: [f64; 3], hi: [f64; 3]| box_mesh(DVec3::from(lo), DVec3::from(hi));
    let body = b([-14.0, -10.0, -10.0], [14.0, 10.0, 30.0]);
    let around = [
        b([-10.0, 9.0, 0.0], [10.0, 20.0, 20.0]),
        // The niche: both sides and the floor.
        b([-14.0, 9.0, -10.0], [-10.5, 21.0, 30.0]),
        b([10.5, 9.0, -10.0], [14.0, 21.0, 30.0]),
        b([-14.0, 9.0, -10.0], [14.0, 21.0, -0.5]),
        // The catch.
        b([-2.0, 9.0, 21.0], [2.0, 23.0, 24.0]),
        b([-2.0, 20.6, 18.5], [2.0, 23.0, 24.0]),
    ];
    let m = keymaster_core::solid::combine(&body, &around, &[]).unwrap();
    let whole = m.volume();
    let s = fine(m, 2.0);
    let on = paint(&s, |c| c.x.abs() < 10.0 + 1e-6 && c.y > 10.0 + 1e-6 && c.y < 20.0 + 1e-6 && c.z > -1e-6 && c.z < 20.0 + 1e-6);
    let field = s.seam_moved(&on, 1, 0.0);
    let c = cut(&s, &field).unwrap();
    assert!(!c.stuck.is_empty(), "nothing gets stuck here, so there is nothing to test");
    let c = eased(&s, &field, &c).expect("one piece should work");
    assert_eq!(c.pieces.parts.len(), 2);
    for p in &c.pieces.parts {
        assert!(p.health().closed() && p.volume() > 0.0);
    }
    let sum: f64 = c.pieces.parts.iter().map(|p| p.volume()).sum();
    assert!((sum - whole).abs() < whole * 1e-4, "{sum} of {whole}");
    let w = ways(&c.pieces);
    assert!(w.iter().all(|w| w.2.free()), "{w:?}");
    assert!(c.pieces.faces.iter().any(|f| f.keys));
    let stays = c.stays.unwrap();
    assert!(stays.bits.volume() > 1.0 && !stays.line.is_empty());
}
