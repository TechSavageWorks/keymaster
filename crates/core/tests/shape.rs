//! Changing a cut face and its keys by hand: both parts have to follow.

mod common;
use common::*;
use keymaster_core::bvh::Bvh;
use keymaster_core::cap;
use keymaster_core::cut::{cut, cut_painted, plane_field, Pieces};
use keymaster_core::glam::{DAffine3, DVec2, DVec3};
use keymaster_core::grips::{Band, Edge, Hold};
use keymaster_core::inlay::inlay;
use keymaster_core::joints::{self, Joint, Kind, Settings, Shape, FILAMENT, RESIN};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::pocket::{self, Form};
use keymaster_core::recess::{recess, Recess};
use keymaster_core::select::Surface;
use keymaster_core::shape::{Bench, Brush, Contact, Shaped};
use keymaster_core::slide;
use keymaster_core::solid::{self, Seam};

fn materials() -> [Settings; 2] {
    [RESIN, FILAMENT].map(|m| Settings { gap: m.gap, wall: m.wall, smallest: m.smallest, thinnest: m.thinnest, recess: m.recess, ..Settings::default() })
}

fn shared(a: &TriMesh, b: &TriMesh) -> f64 {
    solid::common(a, b).map_or(0.0, |m| m.volume())
}

struct Open {
    whole: TriMesh,
    parts: Vec<TriMesh>,
    contact: Contact,
    seam: Seam,
}

/// A solid cut at a plane, finished with its keys, sunk into a pocket or not.
fn open(whole: TriMesh, o: DVec3, n: DVec3, s: &Settings, sunk: bool) -> Open {
    let from = Surface::new(whole.clone());
    let mut p = cut(&from.m, &from.nb, &plane_field(&whole, o, n), None, true).unwrap();
    assert_eq!(p.faces.len(), 1);
    if sunk {
        recess(&mut p, &from.m, &from.tree, &Recess { depth: s.recess, gap: s.gap, wall: s.thinnest });
    }
    let joints = joints::place(&from.m, &from.tree, &p.faces, s);
    let built = joints::build(&p, &joints, s);
    assert!(built.keyed);
    let f = &p.faces[0];
    let contact = Contact::new(f, joints, s);
    Open { whole, parts: vec![built.parts[f.a].clone(), built.parts[f.b].clone()], contact, seam: built.seams[0].clone() }
}

fn bench(o: &Open) -> Bench {
    Bench::open(&o.parts[0], &o.parts[1], &o.contact, &o.seam, &[]).unwrap()
}

/// Closed, apart from each other, free to slide off, and one solid again when combined.
fn right(whole: &TriMesh, s: &Shaped, what: &str) {
    s.parts.iter().for_each(|m| assert_solid(m, what));
    let over = shared(&s.parts[0], &s.parts[1]);
    assert!(over < 0.05, "{what}: they share {over} at {:?}, keys {:?}", solid::common(&s.parts[0], &s.parts[1]).unwrap().bounds(), s.contact.joints);
    let p = Pieces { parts: s.parts.to_vec(), positive: vec![false, true], faces: vec![s.contact.face.clone()], ..Pieces::default() };
    for (a, b, w) in slide::ways(&p) {
        assert!(w.free(), "{what}: stuck, {w:?} {:?} {:?}", s.contact.joints, slide::caught(&p, (a, b, w)).iter().map(|q| (s.contact.face.frame.to_2d(*q), s.contact.face.frame.height(*q))).collect::<Vec<_>>());
    }
    let again = solid::rejoin(&[&s.parts[0], &s.parts[1]], &[&s.seam]).unwrap();
    near(again.volume(), whole.volume(), whole.volume() * 2e-4 + 0.5, what);
    let shells = |m: &TriMesh| m.shells(&m.neighbors()).1;
    if shells(&again) != shells(whole) {
        let (l, n) = again.shells(&again.neighbors());
        for i in 0..n {
            let m = again.subset((0..again.t.len()).filter(|t| l[*t] == i as u32));
            println!("{} {:?}", m.volume(), m.bounds());
        }
    }
    assert_eq!(shells(&again), shells(whole), "{what}: combined");
}

fn block() -> TriMesh {
    box_mesh(DVec3::new(-15.0, -12.0, -20.0), DVec3::new(15.0, 12.0, 20.0))
}

/// Strokes over a face: a bump, a dent and some smoothing between them.
fn strokes(b: &Bench, size: f64) -> Vec<f64> {
    let mut t = b.start.t.clone();
    for i in 0..8 {
        b.dab(&mut t, Brush::Push, DVec2::new(-size * 0.5, size * 0.03 * i as f64), size * 0.4, 0.3);
        b.dab(&mut t, Brush::Push, DVec2::new(size * 0.5, -size * 0.03 * i as f64), size * 0.4, -0.3);
    }
    b.dab(&mut t, Brush::Smooth, DVec2::ZERO, size * 0.6, 0.5);
    t
}

#[test]
fn nothing_changed_gives_the_same_parts() {
    for s in materials() {
        for sunk in [false, true] {
            let o = open(block(), DVec3::ZERO, DVec3::Z, &s, sunk);
            let b = bench(&o);
            let n = b.build(&b.start.t, &o.contact.joints, &s).unwrap();
            right(&o.whole, &n, "unchanged");
            for (new, old) in n.parts.iter().zip(&o.parts) {
                near(new.volume(), old.volume(), 0.5, "unchanged");
            }
        }
    }
}

#[test]
fn both_parts_follow_what_is_shaped() {
    for s in materials() {
        let s = Settings { size: Some(4.0), ..s };
        for sunk in [false, true] {
            let what = format!("gap {} sunk {sunk}", s.gap);
            let o = open(block(), DVec3::ZERO, DVec3::Z, &s, sunk);
            let b = bench(&o);
            let t = strokes(&b, 12.0);
            let n = b.build(&t, &o.contact.joints, &s).unwrap();
            right(&o.whole, &n, &what);
            let up = b.settled(&t).iter().fold(0.0, |a: f64, t| a.max(*t));
            assert!(up > 1.0, "{what}: only {up}");
            // The bump is on the first part and the second one makes room for it.
            let f = &n.contact.face;
            let trees = [Bvh::new(&n.parts[0]), Bvh::new(&n.parts[1])];
            let mid = f.frame.at(DVec2::new(-6.0, 1.0), up * 0.5);
            assert_eq!([0, 1].map(|i| trees[i].winding(&n.parts[i], mid)), [1, 0], "{what}");
            let mid = f.frame.at(DVec2::new(6.0, -1.0), -1.0);
            assert_eq!([0, 1].map(|i| trees[i].winding(&n.parts[i], mid)), [0, 1], "{what}");
        }
    }
}

#[test]
fn a_joint_can_be_changed_again_and_put_back() {
    let s = &materials()[0];
    let mut o = open(block(), DVec3::ZERO, DVec3::Z, s, true);
    let first = o.parts.clone();
    for _ in 0..3 {
        let b = bench(&o);
        let n = b.build(&strokes(&b, 12.0), &o.contact.joints, s).unwrap();
        right(&o.whole, &n, "again");
        (o.parts, o.contact, o.seam) = (n.parts.to_vec(), n.contact, n.seam);
    }
    let b = bench(&o);
    let n = b.build(&vec![0.0; b.start.t.len()], &o.contact.joints, s).unwrap();
    right(&o.whole, &n, "back");
    for (new, old) in n.parts.iter().zip(&first) {
        near(new.volume(), old.volume(), 1.0, "back");
    }
}

#[test]
fn keys_can_be_moved_turned_sized_added_and_taken_away() {
    for s in materials() {
        for (kind, shape) in [(Kind::Peg, Shape::Square), (Kind::Peg, Shape::Slot), (Kind::Dowel, Shape::Round), (Kind::Magnet, Shape::Round)] {
            let what = format!("{kind:?} {shape:?} {}", s.gap);
            let k = Settings { kind, shape, count: Some(1), size: Some(5.0), ..s.clone() };
            let o = open(block(), DVec3::ZERO, DVec3::Z, &k, false);
            let b = bench(&o);
            let one = o.contact.joints[0].clone();
            let list = [
                Joint { at: DVec2::new(-7.0, 2.0), angle: 0.7, width: 4.0, long: Some(9.0), ..one.clone() },
                Joint { at: DVec2::new(7.0, -2.0), width: 6.0, long: Some(2.0), ..one.clone() },
            ];
            let n = b.build(&strokes(&b, 12.0), &list, &k).unwrap();
            right(&o.whole, &n, &what);
            assert!(n.contact.joints.iter().all(|j| j.problem.is_none()), "{what}: {:?}", n.contact.joints);
            if kind != Kind::Magnet {
                assert_eq!([0, 1].map(|i| n.contact.joints[i].length), [9.0, 2.0]);
            }
            let bare = b.build(&b.start.t, &[], &k).unwrap();
            right(&o.whole, &bare, &what);
            near(bare.parts[0].volume(), o.whole.volume() / 2.0, 0.6, &what);
            // On the other part.
            let other = Settings { swap: true, ..k.clone() };
            right(&o.whole, &b.build(&b.start.t, &list, &other).unwrap(), &what);
        }
    }
}

#[test]
fn walls_never_get_too_thin() {
    for s in materials() {
        let o = open(tube(&[(DVec3::new(0., 0., -9.), 6.0), (DVec3::new(0., 0., 9.), 6.0)], 60), DVec3::ZERO, DVec3::Z, &s, false);
        let b = bench(&o);
        let mut t = b.start.t.clone();
        for _ in 0..200 {
            b.dab(&mut t, Brush::Push, DVec2::new(3.0, 0.0), 5.0, 0.5);
        }
        let n = b.build(&t, &[], &s).unwrap();
        right(&o.whole, &n, "pushed far");
        let f = &n.contact.face;
        let r = f.relief.as_ref().unwrap();
        let tree = Bvh::new(&o.whole);
        let top = (0..r.t.len()).max_by(|a, b| r.t[*a].total_cmp(&r.t[*b])).unwrap();
        assert!(r.t[top] > 2.0, "{}", r.t[top]);
        for k in (0..r.t.len()).filter(|k| r.t[*k] > 0.3) {
            let p = f.frame.at(r.node(k), f.height(r.node(k)));
            let room = tree.nearest(&o.whole, p).unwrap().t;
            assert!(room > s.thinnest + s.gap - 0.05, "{room}");
        }
    }
}

#[test]
fn sculpted_and_slanted_faces_work_too() {
    for s in materials() {
        let wavy: Vec<_> = (0..=60).map(|i| (DVec3::new((i as f64 * 0.1).sin() * 4.0, 0.0, i as f64 - 30.0), 9.0 + (i as f64 * 0.35).sin() * 1.5)).collect();
        let whole = tube(&wavy, 64).transformed(&DAffine3::from_rotation_y(0.4));
        for sunk in [false, true] {
            let o = open(whole.clone(), DVec3::new(0.5, 0.0, 2.0), DVec3::new(0.3, 0.2, 1.0).normalize(), &s, sunk);
            println!("{:?}", slide::ways(&Pieces { parts: o.parts.clone(), positive: vec![false, true], faces: vec![o.contact.face.clone()], ..Pieces::default() }));
            let b = bench(&o);
            let n = b.build(&strokes(&b, 7.0), &o.contact.joints, &s).unwrap();
            right(&o.whole, &n, &format!("wavy, sunk {sunk}, gap {}", s.gap));
        }
    }
}

/// Whatever was taken out or shaped, the surface is where the grid says, without grooves or
/// ridges in between, and nowhere steeper than what slides.
#[test]
fn taking_keys_out_leaves_no_traces() {
    for s in materials() {
        let k = Settings { shape: Shape::Slot, count: Some(1), size: Some(5.0), ..s };
        let o = open(block(), DVec3::ZERO, DVec3::Z, &k, true);
        let b = bench(&o);
        let n = b.build(&strokes(&b, 12.0), &[], &k).unwrap();
        right(&o.whole, &n, "no keys");
        let g = &b.start;
        let t = &n.contact.face.relief.as_ref().unwrap().t;
        for side in 0..2 {
            let level = b.level(side, t, k.gap);
            let tree = Bvh::new(&n.parts[side]);
            let free = |q: usize| b.free[q] && b.free[q + 1] && b.free[q + g.nx];
            for q in (0..t.len()).filter(|q| b.free[*q]).filter(|q| free(*q)) {
                let p = g.node(q) + DVec2::new(0.61, 0.37) * g.step;
                let h = g.read(&level, p);
                let f = &n.contact.face.frame;
                let off = tree.nearest(&n.parts[side], f.at(p, h)).unwrap().t;
                assert!(off < 0.02, "side {side}: {off} off at {p}");
                let rise = (level[q + 1] - level[q]).abs().max((level[q + g.nx] - level[q]).abs()) / g.step;
                assert!(rise < 2.3, "side {side}: rises by {rise} at {p}");
            }
        }
    }
}

/// Keys get narrower where there is less room, and only as much as they have to.
#[test]
fn keys_shrink_to_the_room_there_is() {
    let s = &materials()[0];
    let k = Settings { count: Some(1), size: Some(8.0), ..s.clone() };
    let o = open(block(), DVec3::ZERO, DVec3::Z, &k, false);
    let tree = Bvh::new(&o.whole);
    let faces = std::slice::from_ref(&o.contact.face);
    let mut j = o.contact.joints.clone();
    j[0].at = DVec2::ZERO;
    let same = joints::fitted(&o.whole, &tree, faces, &j, &k);
    assert_eq!(same[0].width, j[0].width);
    j[0].at = DVec2::new(0.0, 7.5);
    let less = joints::fitted(&o.whole, &tree, faces, &j, &k);
    assert!(less[0].problem.is_none() && less[0].width < 8.0 && less[0].width > 2.0, "{:?}", less[0]);
}

#[test]
fn a_pocket_beside_an_edge_closes_again_and_can_be_shaped_all_over() {
    // An arm on a wall, close to its edge, so the pocket leaves a ledge there and comes out at
    // the seam elsewhere, in many small triangles.
    for s in materials() {
        for (x, sides) in [(0.0, 6), (6.5, 40), (8.0, 90)] {
            let wall = box_mesh(DVec3::new(-14.0, -14.0, -10.0), DVec3::new(14.0, 14.0, 0.0));
            let arm = tube(&[(DVec3::new(x, 0.0, -2.0), 5.0), (DVec3::new(x, 0.0, 24.0), 5.0)], sides);
            let whole = solid::combine(&wall, &[arm], &[]).unwrap();
            let o = open(whole, DVec3::Z * 0.02, DVec3::Z, &s, true);
            assert!(o.contact.face.fill.is_some(), "{x}: no pocket");
            let b = bench(&o);
            near(b.whole.volume(), o.whole.volume(), 0.2, "opened");
            assert!(b.room() > 0.95, "{x}: only {} can be shaped", b.room());
            let mut l = o.contact.joints.clone();
            assert!(!l.is_empty() && l[0].problem.is_none());
            l[0].at += DVec2::new(0.7, 0.4);
            l[0].width *= 0.6;
            let n = b.build(&strokes(&b, 4.0), &l, &s).unwrap();
            right(&o.whole, &n, "beside an edge");
            // And from there once more.
            let b = Bench::open(&n.parts[0], &n.parts[1], &n.contact, &n.seam, &[]).unwrap();
            near(b.whole.volume(), o.whole.volume(), 0.2, "opened again");
            assert!(b.room() > 0.9, "{x}: only {} can be shaped again", b.room());
        }
    }
}

#[test]
fn a_face_that_tilted_a_little_closes_again() {
    for s in materials() {
        let o = open(box_mesh(DVec3::splat(-12.0), DVec3::splat(12.0)), DVec3::Z * 0.02, DVec3::new(0.0, 0.7, 1.0).normalize(), &s, false);
        let mut far = o.parts[1].clone();
        // One end by a hundredth, the other not at all.
        far.v.iter_mut().for_each(|p| p.z += (p.x + 12.0) / 24.0 * 0.01);
        let b = Bench::open(&o.parts[0], &far, &o.contact, &o.seam, &[]).unwrap();
        near(b.whole.volume(), o.whole.volume(), 24.0 * 30.0 * 0.01, "opened");
        assert!(b.room() > 0.95, "only {} can be shaped", b.room());
    }
}

/// Two legs of one body, cut off together and joined by a bar below, meet it in two places.
#[test]
fn the_other_joint_of_two_parts_is_closed_while_one_is_open() {
    let b3 = |a: [f64; 3], b: [f64; 3]| box_mesh(DVec3::from(a), DVec3::from(b));
    let body = b3([-20.0, -8.0, 8.0], [20.0, 8.0, 20.0]);
    let whole = solid::combine(&body, &[b3([-20.0, -8.0, -10.0], [-6.0, 8.0, 9.0]), b3([6.0, -8.0, -10.0], [20.0, 8.0, 9.0]), b3([-20.0, -8.0, -20.0], [20.0, 8.0, -9.0])], &[]).unwrap();
    for s in materials() {
        let from = Surface::new(whole.clone());
        let p = cut(&from.m, &from.nb, &plane_field(&whole, DVec3::Z * 0.02, DVec3::Z), None, true).unwrap();
        assert_eq!((p.parts.len(), p.faces.len()), (2, 2));
        let joints = joints::place(&from.m, &from.tree, &p.faces, &s);
        let built = joints::build(&p, &joints, &s);
        for i in 0..2 {
            let f = &p.faces[i];
            let contact = Contact::new(f, joints.iter().filter(|j| j.face == i).cloned().collect(), &s);
            let b = Bench::open(&built.parts[f.a], &built.parts[f.b], &contact, &built.seams[i], &[&built.seams[1 - i]]).unwrap();
            near(b.whole.volume(), whole.volume(), 0.2, "opened");
            assert_eq!(b.whole.shells(&b.whole.neighbors()).1, 1);
            assert!(b.room() > 0.95, "only {} can be shaped", b.room());
        }
    }
}

/// Every key shape can be pulled at every point, and both parts still match.
#[test]
fn keys_can_be_reshaped_by_their_points() {
    for kind in [Kind::Peg, Kind::Dowel] {
        for shape in [Shape::Square, Shape::Round, Shape::Hex, Shape::DShape, Shape::Slot, Shape::Cross, Shape::Cut] {
            let s = Settings { kind, shape, ..Settings::default() };
            let o = open(box_mesh(DVec3::splat(-15.0), DVec3::new(15.0, 11.0, 15.0)), DVec3::Z * 0.02, DVec3::new(0.0, 0.2, 1.0).normalize(), &s, false);
            let b = bench(&o);
            let mut j = o.contact.joints[0].clone();
            j.angle = 0.4;
            let first = j.line(&s).unwrap();
            for (i, (hold, at)) in first.holds().into_iter().enumerate() {
                let by = at.normalize_or_zero() * if i % 3 == 0 { -0.8 } else { 1.1 };
                let Some(n) = j.with_line(&first.pulled(hold, by), &s) else { continue };
                // Its corners are where they were pulled to.
                let l = n.line(&s).unwrap();
                let there = n.at + DVec2::from_angle(n.angle).rotate(l.at.iter().copied().min_by(|p, q| {
                    let d = |p: DVec2| (n.at + DVec2::from_angle(n.angle).rotate(p)).distance(j.at + DVec2::from_angle(j.angle).rotate(at + by));
                    d(*p).total_cmp(&d(*q))
                }).unwrap());
                assert!(there.distance(j.at + DVec2::from_angle(j.angle).rotate(at + by)) < 1e-6, "{shape:?} {hold:?}");
                if i % 7 != 0 || kind == Kind::Dowel && shape != Shape::Hex {
                    continue;
                }
                let made = b.build(&b.start.t, &[n.clone()], &s).unwrap();
                right(&o.whole, &made, &format!("{kind:?} {shape:?} {hold:?}"));
                if made.contact.joints[0].problem.is_none() {
                    // And once more from the parts as they are now.
                    let b = Bench::open(&made.parts[0], &made.parts[1], &made.contact, &made.seam, &[]).unwrap();
                    near(b.whole.volume(), o.whole.volume(), 0.3, "opened again");
                    let l = made.contact.joints[0].line(&s).unwrap();
                    let again = made.contact.joints[0].with_line(&l.pulled(Hold::Point(0), l.at[l.grips[0]] * 0.1), &s).unwrap();
                    right(&o.whole, &b.build(&b.start.t, &[again], &s).unwrap(), "pulled again");
                }
            }
        }
    }
}

/// The brush works right up to the wall of a pocket, which has solid all round it.
#[test]
fn the_floor_of_a_pocket_can_be_shaped_up_to_its_wall() {
    for s in materials() {
        let wall = box_mesh(DVec3::new(-14.0, -14.0, -10.0), DVec3::new(14.0, 14.0, 0.0));
        let whole = solid::combine(&wall, &[box_mesh(DVec3::new(-6.0, -5.0, -2.0), DVec3::new(6.0, 5.0, 24.0))], &[]).unwrap();
        let o = open(whole, DVec3::Z * 0.02, DVec3::Z, &s, true);
        let b = bench(&o);
        let walls = o.contact.face.sunk.as_ref().expect("no pocket").form.walls[0].top.clone();
        for by in [0.3, -0.3] {
            let mut t = b.start.t.clone();
            for i in 0..12 {
                b.dab(&mut t, Brush::Push, DVec2::new(4.6, i as f64 * 0.5 - 3.0), 2.0, by);
            }
            // Digging follows the brush up to the wall. Raising stops below the ledge, but nothing
            // stays flat there.
            let moved = |x: f64| {
                let i = (0..b.start.t.len()).min_by(|p, q| b.start.node(*p).distance(DVec2::new(x, 0.0)).total_cmp(&b.start.node(*q).distance(DVec2::new(x, 0.0)))).unwrap();
                (b.settled(&t)[i] - b.settled(&b.start.t)[i]).abs()
            };
            let side = walls.iter().map(|p| p.x).fold(f64::MIN, f64::max);
            let least = if by > 0.0 { moved(4.6) * 0.4 } else { 0.15 };
            assert!(moved(side - 0.4) > least && moved(4.6) > 0.5, "{by}: {} of {}", moved(side - 0.4), moved(4.6));
            let n = b.build(&t, &o.contact.joints, &s).unwrap();
            right(&o.whole, &n, "up to the wall");
            let again = Bench::open(&n.parts[0], &n.parts[1], &n.contact, &n.seam, &[]).unwrap();
            near(again.whole.volume(), o.whole.volume(), 0.2, "opened again");
        }
    }
}

/// The walls of a pocket move, whatever was shaped on its floor and whichever keys stand there.
#[test]
fn the_walls_of_a_pocket_can_be_moved() {
    for s in materials() {
        for (x, sides, tilt) in [(0.0, 4, 0.0), (6.5, 40, 0.0), (0.0, 6, 0.4)] {
            let wall = box_mesh(DVec3::new(-14.0, -14.0, -10.0), DVec3::new(14.0, 14.0, 0.0));
            let arm = tube(&[(DVec3::new(x, 0.0, -2.0), 6.0), (DVec3::new(x, 0.0, 24.0), 6.0)], sides);
            let whole = solid::combine(&wall, &[arm], &[]).unwrap();
            // The last one lies askew, and is cut from the other side.
            let turn = DAffine3::from_rotation_x(tilt) * DAffine3::from_rotation_y(tilt);
            let up = if tilt > 0.0 { -DVec3::Z } else { DVec3::Z };
            let o = open(whole.transformed(&turn), turn.transform_point3(DVec3::Z * 0.02), turn.transform_vector3(up), &s, true);
            let b = bench(&o);
            let limits = b.limits().expect("no pocket");
            let was = o.contact.face.sunk.as_ref().unwrap().form.clone();
            assert!(limits.allow(&was).is_ok());
            let area = |l: &[DVec2]| cap::signed_area(l).abs();
            let with = |b: Band| Form { walls: vec![b], ..was.clone() };
            for shaped in [false, true] {
                let t = if shaped { b.settled(&strokes(&b, 3.0)) } else { b.start.t.clone() };
                let mut done = 0;
                for (i, (hold, at)) in was.walls[0].holds(Edge::Base).into_iter().enumerate() {
                    let in_or_out = if i % 2 == 0 { -1.2 } else { 0.5 };
                    let new = with(was.walls[0].pulled(Edge::Base, hold, at.normalize_or_zero() * in_or_out, false).unwrap());
                    if limits.allow(&new).is_err() || shaped && i > 2 {
                        continue;
                    }
                    let (next, t) = b.walled(&new, &t, &[]).unwrap();
                    near(next.whole.volume(), o.whole.volume(), 0.3, "opened");
                    assert!(next.room() > 0.9, "{}", next.room());
                    let n = next.build(&t, &o.contact.joints, &s).unwrap();
                    right(&o.whole, &n, &format!("{x} {tilt} {shaped} {hold:?}"));
                    let now = &n.contact.face.sunk.as_ref().unwrap().form.walls[0].base.at;
                    assert!(area(now) < area(&was.walls[0].base.at) || in_or_out > 0.0);
                    assert_eq!(n.contact.joints.len(), o.contact.joints.len());
                    done += 1;
                }
                assert!(done > 0, "nothing could be moved");
            }
            // Not out of the cut, and not through itself.
            let pulled = |by: DVec2| was.walls[0].pulled(Edge::Base, Hold::Point(0), by, false).unwrap();
            let far = was.walls[0].base.at[was.walls[0].base.grips[0]];
            assert_eq!(limits.allow(&with(pulled(far.normalize() * 3.0))), Err(pocket::OUT));
            assert_eq!(limits.allow(&with(pulled(far * -2.0))), Err(pocket::NARROW));
        }
    }
}

/// A pocket gets deeper, slanted, rounder, larger or looser, and either edge of its wall moves by
/// itself. Whatever is allowed fits, slides and closes again.
#[test]
fn everything_about_a_pocket_can_be_changed() {
    let [resin, filament] = materials();
    for (s, l) in [(resin, &[(4, 0.0), (6, 0.4)][..]), (filament, &[(40, 0.0)][..])] {
        for &(sides, tilt) in l {
            let wall = box_mesh(DVec3::new(-14.0, -14.0, -10.0), DVec3::new(14.0, 14.0, 0.0));
            let arm = tube(&[(DVec3::new(0.0, 0.0, -2.0), 6.0), (DVec3::new(0.0, 0.0, 24.0), 6.0)], sides);
            let whole = solid::combine(&wall, &[arm], &[]).unwrap();
            let turn = DAffine3::from_rotation_x(tilt) * DAffine3::from_rotation_y(tilt);
            let up = if tilt > 0.0 { -DVec3::Z } else { DVec3::Z };
            let o = open(whole.transformed(&turn), turn.transform_point3(DVec3::Z * 0.02), turn.transform_vector3(up), &s, true);
            let b = bench(&o);
            let limits = b.limits().unwrap();
            let was = o.contact.face.sunk.as_ref().unwrap().form.clone();
            let (long, wide) = was.size();
            let first = &was.walls[0];
            let at = |k: usize| first.base.at[first.base.grips[k]];
            let top = |k: usize, by: f64| Form { walls: vec![first.pulled(Edge::Top, Hold::Point(k), at(k).normalize() * by, false).unwrap()], ..was.clone() };
            let base = first.pulled(Edge::Base, Hold::After(1), at(1).lerp(at(2), 0.5).normalize() * -1.0, true).unwrap();
            let deep = was.as_deep(4.0);
            let forms = [
                ("deeper", deep.clone()),
                ("shallower", was.as_deep(0.7)),
                ("slanted", deep.leaning(20.0)),
                ("round", Form { corner: 1.5, ..was.clone() }),
                ("round and slanted", Form { corner: 1.5, ..deep.leaning(12.0) }),
                ("smaller", was.sized(long * 0.7, wide * 0.8)),
                ("loose", Form { gap: 0.4, ..deep.leaning(8.0) }),
                ("floor in", top(0, -1.5)),
                ("rim in alone", Form { walls: vec![base], ..was.clone() }),
            ];
            for (i, (what, f)) in forms.iter().enumerate() {
                let what = format!("{what}, {sides} sides, gap {}", s.gap);
                assert_eq!(limits.allow(f), Ok(()), "{what}");
                assert!(f.walls[0].slides());
                let t = if i % 2 == 0 { b.settled(&strokes(&b, 2.0)) } else { b.start.t.clone() };
                let (next, t) = b.walled(f, &t, &[]).unwrap_or_else(|e| panic!("{what}: {e}"));
                near(next.whole.volume(), o.whole.volume(), 0.3, &what);
                let n = next.build(&t, &o.contact.joints, &s).unwrap();
                right(&o.whole, &n, &what);
                // And once more from the parts as they are now, all the way back.
                let again = Bench::open(&n.parts[0], &n.parts[1], &n.contact, &n.seam, &[]).unwrap();
                near(again.whole.volume(), o.whole.volume(), 0.4, &what);
                let (back, t) = again.walled(&was, &vec![0.0; again.start.t.len()], &[]).unwrap_or_else(|e| panic!("{what}, back: {e}"));
                right(&o.whole, &back.build(&t, &o.contact.joints, &s).unwrap(), &format!("{what}, back"));
            }
            assert!((deep.leaning(20.0).lean() - 20.0).abs() < 1.5, "{}", deep.leaning(20.0).lean());
            let (l, w) = forms[5].1.size();
            assert!((l - long * 0.7).abs() < 1e-6 && (w - wide * 0.8).abs() < 1e-6);
            // It ends before the other side of the wall.
            assert_eq!(limits.allow(&was.as_deep(9.9)), Err(pocket::THIN));
            assert_eq!(limits.allow(&was.as_deep(0.1)), Err(pocket::LOW));
            assert_eq!(limits.allow(&was.sized(long * 1.3, wide * 1.3)), Err(pocket::OUT));
            // A pocket all of whose walls would have to move a lot stays as it is.
            assert!(limits.eased(&was.as_deep(9.9)).is_none() && limits.eased(&was.as_deep(4.0)).as_ref() == Some(&was.as_deep(4.0)));
            // The floor can't get past the rim: that comes along.
            let out = first.pulled(Edge::Top, Hold::Point(0), at(0).normalize() * 0.02, false).unwrap();
            assert!(out.slides() && out.base.at[out.base.grips[0]].length() > at(0).length());
        }
    }
}

/// Beside a notch in the model only the wall there moves in, and the pocket gets as deep as asked.
#[test]
fn a_wall_moves_in_where_a_deeper_pocket_would_leave_it_thin() {
    let s = materials()[0].clone();
    let wall = box_mesh(DVec3::new(-14.0, -14.0, -10.0), DVec3::new(14.0, 14.0, 0.0));
    let arm = box_mesh(DVec3::new(-6.0, -5.0, -2.0), DVec3::new(6.0, 5.0, 24.0));
    let notch = box_mesh(DVec3::new(6.0, -15.0, -20.0), DVec3::new(15.0, 15.0, -2.0));
    let whole = solid::combine(&wall, &[arm], &[notch]).unwrap();
    let o = open(whole, DVec3::Z * 0.02, DVec3::Z, &s, true);
    let b = bench(&o);
    let (limits, was) = (b.limits().unwrap(), o.contact.face.sunk.as_ref().unwrap().form.clone());
    let to = was.as_deep(4.0);
    assert_eq!(limits.allow(&to), Err(pocket::THIN));
    let f = limits.eased(&to).expect("not eased");
    let ((a, b0), (c, d)) = (was.size(), f.size());
    assert!(f.deep == 4.0 && a - c > 0.2 && a - c < 1.0 && (b0 - d).abs() < 1e-6, "{a} {b0} to {c} {d}");
    let (next, t) = b.walled(&f, &b.start.t, &[]).unwrap();
    right(&o.whole, &next.build(&t, &o.contact.joints, &s).unwrap(), "eased");
}

/// The tip of a key is moved by itself, leans by its own angle and has rounder corners.
#[test]
fn the_tip_of_a_key_can_be_shaped() {
    for shape in [Shape::Square, Shape::Round, Shape::Hex, Shape::DShape, Shape::Slot, Shape::Cross, Shape::Cut] {
        for swap in [[Shape::Hex, Shape::Cross, Shape::Cut].contains(&shape)] {
            let s = Settings { shape, swap, ..Settings::default() };
            let o = open(box_mesh(DVec3::splat(-15.0), DVec3::new(15.0, 11.0, 15.0)), DVec3::Z * 0.02, DVec3::new(0.0, 0.2, 1.0).normalize(), &s, false);
            let b = bench(&o);
            let mut j = o.contact.joints[0].clone();
            j.angle = if shape == Shape::Cut { j.angle } else { 0.4 };
            let first = j.band(&s).unwrap();
            let holds = first.holds(Edge::Top);
            let mut keys = vec![
                ("leans", Joint { lean: Some(15.0), ..j.clone() }),
                ("round", Joint { corner: 1.0, ..j.clone() }),
                ("round and leans", Joint { corner: 1.0, lean: Some(10.0), ..j.clone() }),
            ];
            // A long key ends with some of its tip left, so it may lean less than that.
            let lean = |a: f64| Joint { lean: Some(a), ..j.clone() }.leans(&s);
            assert!((lean(4.0) - 4.0).abs() < 1e-6 && lean(15.0) > lean(4.0) && lean(15.0) < 15.0 + 1e-6, "{shape:?} {}", lean(4.0));
            for (i, by) in [(0, -0.6), (1, 0.9)] {
                let (hold, at) = holds[i];
                let to = first.pulled(Edge::Top, hold, at.normalize() * by, false).unwrap();
                assert!(to.slides());
                let k = j.with_band(&to, &s).unwrap_or_else(|| panic!("{shape:?} {hold:?} {by}"));
                // It is where it was pulled to, and stays there when only the foot moves.
                let l = k.band(&s).unwrap();
                let world = |j: &Joint, p: DVec2| j.at + DVec2::from_angle(j.angle).rotate(p);
                let near = |l: &[DVec2], p: DVec2| l.iter().map(|q| world(&k, *q).distance(p)).fold(f64::MAX, f64::min);
                assert!(near(&l.top, world(&j, at + at.normalize() * by)) < 1e-6, "{shape:?} {hold:?}");
                keys.push(("tip", Joint { corner: if i == 1 { 0.5 } else { 0.0 }, ..k }));
            }
            for (what, k) in keys {
                let made = b.build(&b.start.t, &[k], &s).unwrap();
                let what = format!("{shape:?} {what} {swap}");
                assert_eq!(made.contact.joints[0].problem, None, "{what}");
                right(&o.whole, &made, &what);
                let again = Bench::open(&made.parts[0], &made.parts[1], &made.contact, &made.seam, &[]).unwrap();
                near(again.whole.volume(), o.whole.volume(), 0.3, &what);
            }
        }
    }
}

/// Something painted and let into the rest behind a wall that follows the seam: a pad on a ball, a
/// knob on a panel, a pad on a pipe, and a patch of a ball that gets a level floor.
fn curved(s: &Settings, which: &str) -> Open {
    let pipe = || tube(&[(DVec3::X * -30.0, 12.0), (DVec3::X * 30.0, 12.0)], 60);
    let with = |m: TriMesh, z: f64, r: f64, n: usize| solid::combine(&m, &[ball(DVec3::Z * z, r, n)], &[]).unwrap();
    type On = fn(DVec3) -> bool;
    let (m, on): (TriMesh, On) = match which {
        "ball" => (with(ball(DVec3::ZERO, 20.0, 60), 9.0, 13.0, 60), |c| c.length() > 20.01 && c.z > 0.0),
        "knob" => (with(box_mesh(DVec3::new(-20.0, -20.0, -10.0), DVec3::new(20.0, 20.0, 0.0)), -0.6, 7.0, 40), |c| c.z > 1e-7 && c.truncate().length() < 7.1),
        "pipe" => (with(pipe(), 3.0, 11.0, 60), |c| c.z > 0.0 && c.y.hypot(c.z) > 12.01),
        _ => (ball(DVec3::ZERO, 20.0, 60), |c| c.normalize().z > 0.9),
    };
    let from = Surface::new(m);
    let from = from.refine(|_, _| 2.0, &mut vec![false; from.m.t.len()]).map_or(from, Surface::new);
    let mask: Vec<bool> = (0..from.m.t.len()).map(|t| on(from.m.centroid(t))).collect();
    let (mut p, _) = cut_painted(&from, &from.seam_moved(&mask, 3, 0.0)).unwrap();
    assert_eq!(p.faces.len(), 1, "{which}");
    let r = Recess { depth: s.recess, gap: s.gap, wall: s.thinnest };
    if which == "patch" {
        let piece = p.positive.iter().position(|p| *p).unwrap();
        inlay(&mut p, piece, &from.m, &from.tree, &Recess { depth: 3.0, ..r }).unwrap();
    } else {
        recess(&mut p, &from.m, &from.tree, &r);
    }
    assert!(p.faces[0].fill.is_some(), "{which}: no recess");
    let joints = joints::place(&from.m, &from.tree, &p.faces, s);
    let built = joints::build(&p, &joints, s);
    let f = &p.faces[0];
    let contact = Contact::new(f, joints, s);
    Open { whole: from.m, parts: vec![built.parts[f.a].clone(), built.parts[f.b].clone()], contact, seam: built.seams[0].clone() }
}

/// The same with its recess made a pocket that can be changed.
fn worked(o: &Open) -> Bench {
    let b = bench(o).worked(&[]);
    assert!(!b.contact.face.sunk.as_ref().unwrap().raw());
    b
}

/// The brush reaches the wall of such a pocket.
fn shapes_up_to_the_wall(name: &str, s: &Settings) {
    let o = curved(s, name);
    let b = worked(&o);
    near(b.whole.volume(), o.whole.volume(), 0.3, name);
    let edge = b.contact.face.outline[0].iter().copied().max_by(|a, b| a.x.total_cmp(&b.x)).unwrap();
    let (at, near_wall) = (edge - DVec2::X * 1.5, edge - DVec2::X * 0.4);
    for by in [0.3, -0.3] {
        let mut t = b.start.t.clone();
        for i in 0..10 {
            b.dab(&mut t, Brush::Push, at + DVec2::Y * (i as f64 * 0.4 - 2.0), 2.0, by);
        }
        let now = b.settled(&t);
        let spot = (0..now.len()).min_by(|p, q| b.start.node(*p).distance(near_wall).total_cmp(&b.start.node(*q).distance(near_wall))).unwrap();
        println!("{name} {} {by}: {} of {}", s.gap, now[spot], now.iter().map(|t| t.abs()).fold(0.0, f64::max));
        // Under the ends of the pad on the pipe the floor is too steep.
        assert!(now[spot].abs() > 0.1 || name == "pipe", "{name} {by}: a flat rim stays");
        let n = b.build(&t, &o.contact.joints, s).unwrap();
        right(&o.whole, &n, &format!("{name} {by}"));
        let again = Bench::open(&n.parts[0], &n.parts[1], &n.contact, &n.seam, &[]).unwrap();
        near(again.whole.volume(), o.whole.volume(), 0.5, name);
    }
}

/// Its size, depth, walls and gap can be changed like those of any other pocket, and back. Half of
/// it is tried in resin and the rest in filament, which takes half as long.
fn changes_like_any_pocket(name: &str) {
    let of = |s: &Settings, half: usize| {
        let o = curved(s, name);
        let b = worked(&o);
        let limits = b.limits().unwrap();
        let was = b.contact.face.sunk.as_ref().unwrap().form.clone();
        println!("{name} {}: deep {:.2} lean {:.1} size {:?}", s.gap, was.deep, was.lean(), was.size());
        assert_eq!(limits.allow(&was), Ok(()), "{name}");
        let (long, wide) = was.size();
        let small = was.sized(long - 2.0, wide - 2.0);
        let all = [
            ("deeper", small.as_deep(was.deep * 1.2)),
            ("shallower", was.as_deep(was.deep * 0.7)),
            ("upright", small.leaning(0.0)),
            ("leaning", Form { gap: was.gap + 0.1, ..small.leaning(20.0) }),
        ];
        for (what, form) in all.iter().skip(half).step_by(2) {
            assert_eq!(limits.allow(form), Ok(()), "{name} {what}");
            let what = format!("{name} {} {what}", s.gap);
            let t = b.settled(&strokes(&b, 3.0));
            let (next, t) = b.walled(form, &t, &[]).unwrap_or_else(|e| panic!("{what}: {e}"));
            near(next.whole.volume(), o.whole.volume(), 0.4, &what);
            let n = next.build(&t, &o.contact.joints, s).unwrap();
            right(&o.whole, &n, &what);
            // And back where it was.
            let next = Bench::open(&n.parts[0], &n.parts[1], &n.contact, &n.seam, &[]).unwrap();
            let (next, t) = next.walled(&was, &next.start.t, &[]).unwrap_or_else(|e| panic!("{what}, back: {e}"));
            right(&o.whole, &next.build(&t, &o.contact.joints, s).unwrap(), &what);
        }
    };
    let [a, b] = materials();
    rayon::join(|| of(&a, 0), || of(&b, 1));
}

#[test]
fn a_curved_pocket_on_a_ball_can_be_shaped() {
    shapes_up_to_the_wall("ball", &materials()[0]);
}

#[test]
fn a_curved_pocket_on_a_panel_can_be_shaped() {
    shapes_up_to_the_wall("knob", &materials()[1]);
}

#[test]
fn a_curved_pocket_on_a_pipe_can_be_shaped() {
    shapes_up_to_the_wall("pipe", &materials()[0]);
}

#[test]
fn an_inlay_can_be_shaped() {
    shapes_up_to_the_wall("patch", &materials()[1]);
}

#[test]
fn a_curved_pocket_on_a_ball_can_be_changed() {
    changes_like_any_pocket("ball");
}

#[test]
fn a_curved_pocket_on_a_panel_can_be_changed() {
    changes_like_any_pocket("knob");
}

#[test]
fn an_inlay_can_be_changed() {
    changes_like_any_pocket("patch");
}
