//! Parts have to come off in a straight line, keys and all.

use keymaster_core::cap::clearance;
use keymaster_core::cut::{cut_painted, CutFace, Pieces};
use keymaster_core::glam::{DAffine3, DVec2, DVec3};
use keymaster_core::joints::{build, place, rooted, Settings, LOOSE};
use keymaster_core::mesh::box_mesh;
use keymaster_core::recess::{recess, Recess};
use keymaster_core::seat::seat;
use keymaster_core::select::Surface;
use keymaster_core::slide::{cut, divided, eased, off, one_way, ways, Cut, Draft, Pair, Seam};
use keymaster_core::solid::combine;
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

/// A key stood beside its part once: the outline of a face that isn't level was moved to the new
/// direction as if it were.
#[test]
fn a_turned_face_keeps_its_outline() {
    let s = ball(20.0);
    let on = paint(&s, |c| c.z > 5.0 * (c.y.atan2(c.x) * 2.0).cos());
    let p = cut_painted(&s, &s.seam_moved(&on, 1, 0.0)).unwrap().0;
    let mut f = p.faces[0].clone();
    f.turn((f.frame.n + f.frame.u * 0.4).normalize());
    let rim: Vec<DVec3> = f.skin.v.clone();
    for q in &f.outline[0] {
        let off = rim.iter().map(|p| f.frame.to_2d(*p).distance(*q)).fold(f64::INFINITY, f64::min);
        assert!(off < 1e-6, "{off} mm off the rim");
    }
    // Wherever the outline says there is a face, there is one, and nowhere else.
    for x in -20..=20 {
        for y in -20..=20 {
            let q = DVec2::new(x as f64, y as f64) + 0.013;
            let edge = clearance(q, &f.outline);
            if edge.abs() > 0.05 {
                assert_eq!(edge > 0.0, f.covered(q).is_some(), "{q}");
            }
        }
    }
}

#[test]
fn a_key_its_part_cannot_hold_is_left_out() {
    let s = fine(box_mesh(DVec3::ZERO, DVec3::new(20.0, 20.0, 30.0)), 3.0);
    let on = paint(&s, |c| c.z > 15.0);
    let mut p = cut(&s, &s.seam_moved(&on, 1, 0.0)).unwrap().pieces;
    let k = Settings::default();
    let mut joints = place(&s.m, &s.tree, &p.faces, &k);
    rooted(&p, &mut joints, &k);
    assert!(!joints.is_empty() && joints.iter().all(|j| j.problem.is_none()), "good keys stay: {joints:?}");
    // The side with the pegs loses what is under them.
    let own = if joints[0].swapped(&k) { p.faces[0].b } else { p.faces[0].a };
    let mid = p.parts[own].bounds().center().z;
    let up = if mid > 15.0 { DVec3::Z } else { -DVec3::Z };
    let hole = box_mesh(DVec3::new(1.0, 1.0, 13.0), DVec3::new(19.0, 19.0, 17.0));
    p.parts[own] = combine(&p.parts[own], &[], &[hole.transformed(&DAffine3::from_translation(up * 0.5))]).unwrap();
    rooted(&p, &mut joints, &k);
    assert!(joints.iter().all(|j| j.problem == Some(LOOSE)), "{joints:?}");
    let b = build(&p, &joints, &k);
    assert!(b.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0 && m.shells(&m.neighbors()).1 == 1), "no loose pieces");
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

/// The way is the person's to pick: the same painted corner goes up, to the side or at a slant.
#[test]
fn a_part_goes_the_way_that_was_picked() {
    let s = fine(box_mesh(DVec3::ZERO, DVec3::new(40.0, 40.0, 40.0)), 2.0);
    let on = paint(&s, |c| c.x > 24.0 && c.z > 22.0);
    let field = s.seam_moved(&on, 1, 0.0);
    for d in [DVec3::X, DVec3::Z, DVec3::new(1.0, 0.0, 1.0), DVec3::new(1.0, 0.0, 0.3), DVec3::new(0.5, 0.0, 1.0)].map(|d| d.normalize()) {
        let (p, rings) = cut_painted(&s, &field).unwrap();
        let c = one_way(&s, &field, p, rings, d);
        let stays = c.stays.as_ref().map_or(0.0, |b| b.bits.volume());
        // Right along a side the least wave of the seam catches.
        assert!(c.stuck.is_empty() && stays < 20.0, "{d}: {stays} of the part stays, {:?}", c.stuck);
        assert!(off(&c.pieces, Some(d)).iter().all(|w| w.2.free()));
        for f in c.pieces.faces.iter().filter(|f| f.keys) {
            let n = if c.pieces.positive[f.a] { -f.frame.n } else { f.frame.n };
            assert!(n.dot(d) > 0.99, "keys along {n} instead of {d}");
        }
        assert!(check_along(&s, c, d) > 0, "no key along {d}");
    }
    // Into the block it can't go, and that is said.
    let (p, rings) = cut_painted(&s, &field).unwrap();
    assert!(!one_way(&s, &field, p, rings, -DVec3::X).stuck.is_empty());
}

fn check_along(s: &Surface, c: Cut, d: DVec3) -> usize {
    let k = Settings::default();
    let joints = place(&s.m, &s.tree, &c.pieces.faces, &k);
    let made = build(&c.pieces, &joints, &k).parts;
    assert!(made.iter().all(|m| m.health().closed() && m.volume() > 0.0));
    let a = c.pieces.positive.iter().position(|p| *p).unwrap();
    let keyed = Pair::new(&made[a], &made[1 - a], &faces(&c.pieces, a, 1 - a)).along(d);
    assert!(keyed.free(), "with keys along {d}: {keyed:?}");
    joints.iter().filter(|j| j.problem.is_none()).count()
}

/// A shelf over a block that stands on the floor: what is under it can't go up.
#[test]
fn what_is_caught_shows() {
    let m = combine(&box_mesh(DVec3::ZERO, DVec3::new(40.0, 40.0, 10.0)), &[box_mesh(DVec3::new(0.0, 0.0, 5.0), DVec3::new(5.0, 40.0, 40.0)), box_mesh(DVec3::new(0.0, 0.0, 30.0), DVec3::new(22.0, 40.0, 40.0)), box_mesh(DVec3::new(10.0, 10.0, 5.0), DVec3::new(34.0, 30.0, 25.0))], &[]).unwrap();
    let s = fine(m, 1.5);
    let on = paint(&s, |c| c.x > 9.99 && c.x < 34.01 && c.y > 9.99 && c.y < 30.01 && c.z > 10.01 && c.z < 25.01);
    let draft = Draft::new(&s.m, &on);
    let up = draft.caught(DVec3::Z);
    assert!(!up.is_empty() && up.iter().all(|&t| on[t] && s.m.centroid(t).x < 22.1));
    let top = |t: &usize| s.m.centroid(*t).z > 24.99;
    let under = (0..on.len()).filter(|t| on[*t] && top(t) && s.m.centroid(*t).x < 21.0).count();
    assert!(up.iter().filter(|t| top(t)).count() >= under);
    assert!(draft.caught(DVec3::X).is_empty());
    // What the body keeps is only worth it if the rest comes off then. Else nothing is taken away.
    let field = s.seam_moved(&on, 1, 0.0);
    for d in [DVec3::Z, DVec3::new(0.6, 0.0, 1.0).normalize()] {
        let (p, rings) = cut_painted(&s, &field).unwrap();
        let mut c = one_way(&s, &field, p, rings, d);
        assert!(c.stays.is_none() || c.stuck.is_empty());
        seat(&mut c.pieces);
        assert_eq!(c.stuck.is_empty(), off(&c.pieces, Some(d)).iter().all(|w| w.2.free()), "{d}");
    }
}
