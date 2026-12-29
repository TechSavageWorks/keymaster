mod common;
use common::*;
use keymaster_core::bvh::Bvh;
use keymaster_core::cut::*;
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{self, Kind, Settings};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::select::Surface;
use keymaster_core::solid;

/// What the Limb tool does with a click.
fn click(s: &Surface, from: DVec3, dir: DVec3) -> Pieces {
    let hit = s.pick(from, dir).unwrap();
    let (o, n) = s.limb(&hit).unwrap();
    let f = plane_field(&s.m, o, n);
    let r = rings(&s.m, &s.nb, &f);
    let p = cut_shells(&s.m, &s.nb, s.shells(), &f, Some(&rings_at(&s.m, &r, o, n, hit.p)), true, Reach::Here).unwrap();
    sound(&p, &s.m);
    p
}

fn sound(p: &Pieces, m: &TriMesh) {
    p.parts.iter().enumerate().for_each(|(i, x)| assert_solid(x, &format!("part {i}")));
    near(p.parts.iter().map(|x| x.volume()).sum(), m.volume(), m.volume() * 1e-9, "volume kept");
}

/// Blocks of the robot whose middle is in a part.
fn blocks(m: &TriMesh) -> Vec<&'static str> {
    let t = Bvh::new(m);
    ROBOT.into_iter().filter(|b| t.winding(m, robot_block(b)) > 0).collect()
}

/// The part without the chest, and that there is just one.
fn taken_off(p: &Pieces) -> Vec<&'static str> {
    assert_eq!(p.parts.len(), 2);
    let off: Vec<_> = p.parts.iter().map(blocks).filter(|b| !b.contains(&"chest")).collect();
    assert_eq!(off.len(), 1);
    off[0].clone()
}

const HAND: [&str; 6] = ["palm", "thumb", "finger 1", "finger 2", "finger 3", "finger 4"];

#[test]
fn a_click_on_a_blocky_wrist_takes_the_hand_and_nothing_else() {
    let s = Surface::new(robot());
    let p = click(&s, DVec3::new(31., -50., 45.2), DVec3::Y);
    assert_eq!(taken_off(&p), HAND);
    // Higher up the forearm, where the palm's block reaches up inside it.
    let p = click(&s, DVec3::new(31., -50., 46.5), DVec3::Y);
    assert_eq!(p.faces.len(), 2, "both blocks are cut");
    assert_eq!(taken_off(&p), HAND);
}

#[test]
fn keys_go_through_blocks_sunk_into_each_other() {
    let s = Surface::new(robot());
    let k = Settings { largest: 5.0, ..Default::default() };
    for z in [45.2, 46.5] {
        let p = click(&s, DVec3::new(31., -50., z), DVec3::Y);
        let j = joints::place(&s.m, &s.tree, &p.faces, &k);
        assert_eq!(j.len(), 1, "one key at {z}, however many blocks are cut");
        let b = joints::build(&p, &j, &k);
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
        b.parts.iter().for_each(|x| assert_solid(x, "keyed"));
        // Combined again, it is the robot with its blocks melted together.
        let parts: Vec<&TriMesh> = b.parts.iter().collect();
        let m = solid::rejoin(&parts, &b.seams.iter().collect::<Vec<_>>()).unwrap();
        assert_solid(&m, "robot again");
        near(m.volume(), solid::unite(&s.m).unwrap().volume(), 0.01, "robot again");
    }
}

#[test]
fn clicks_all_over_a_blocky_figure_never_scatter_it() {
    let s = Surface::new(robot());
    let v = DVec3::new;
    let mut done = 0;
    for z in 0..34 {
        for (x, d) in [(31., DVec3::Y), (-31., DVec3::Y), (9., DVec3::Y), (0., DVec3::Y), (25.5, DVec3::Y)] {
            let Some(hit) = s.pick(v(x, -50., 2.13 + 3.1 * z as f64), d) else { continue };
            let Some((o, n)) = s.limb(&hit) else { continue };
            let f = plane_field(&s.m, o, n);
            let r = rings(&s.m, &s.nb, &f);
            let on = rings_at(&s.m, &r, o, n, hit.p);
            let p = cut_shells(&s.m, &s.nb, s.shells(), &f, Some(&on), true, Reach::Here).unwrap();
            sound(&p, &s.m);
            assert_eq!(p.parts.len(), 2, "click at {}", hit.p);
            // Blocks away from the cut stay with what they are attached to.
            let all: Vec<_> = p.parts.iter().map(blocks).collect();
            let with = |a: &str, b: &str| all.iter().any(|l| l.contains(&a) && l.contains(&b));
            assert!(with("head", "eye") || hit.p.z > 88., "eye left the head, click at {}: {all:?}", hit.p);
            if x == 31. {
                assert!(with("left leg", "right leg") && with("chest", "left forearm"), "click at {}: {all:?}", hit.p);
            }
            done += 1;
        }
    }
    assert!(done > 80, "{done}");
}

#[test]
fn a_hand_resting_on_the_hip_leaves_the_hip() {
    let b = |a: [f64; 3], c: [f64; 3]| box_mesh(a.into(), c.into());
    // Body, arm out and down, and a hand that comes back to lean on the legs' block.
    let m = joined(&[
        b([-15., -10., 40.], [15., 10., 90.]),
        b([-10., -8., 29.], [10., 8., 41.]),
        b([-14., -9., 0.], [14., 9., 30.]),
        b([14., -5., 75.], [30., 5., 85.]),
        b([20., -4.9, 38.], [30., 4.9, 76.]),
        b([13.5, -3., 25.], [29., 3., 39.]),
    ]);
    let s = Surface::new(m);
    let p = click(&s, DVec3::new(25., -50., 45.), DVec3::Y);
    assert_eq!(p.parts.len(), 2);
    let small = p.parts.iter().map(|x| x.volume()).fold(f64::INFINITY, f64::min);
    near(small, 10. * 9.8 * 7. + 15.5 * 6. * 14., 100.0, "just the hand and its bit of wrist");
}

#[test]
fn a_level_cut_puts_every_block_on_its_own_side() {
    let s = Surface::new(robot());
    let f = plane_field(&s.m, DVec3::Z * 56.3, DVec3::Z);
    let p = cut_shells(&s.m, &s.nb, s.shells(), &f, None, true, Reach::Everywhere).unwrap();
    sound(&p, &s.m);
    // The rest above; hips with legs, and each lower arm, below.
    assert_eq!(p.positive, [true, false, false, false]);
    let low: Vec<_> = p.parts[1..].iter().map(blocks).collect();
    assert!(low.contains(&vec!["hips", "left leg", "right leg"]), "{low:?}");
    assert!(low.contains(&HAND.to_vec()), "{low:?}");
}

#[test]
fn painting_whole_blocks_takes_them_off_together() {
    let s = Surface::new(robot());
    let paint = |names: &[&str]| -> Vec<bool> {
        (0..s.m.t.len()).map(|t| names.contains(&ROBOT[s.m.t[t][0] as usize / 8])).collect()
    };
    let split = |names: &[&str]| {
        let f = s.seam_field(&paint(names), 14);
        let p = cut_shells(&s.m, &s.nb, s.shells(), &f, None, false, Reach::Painted).unwrap();
        sound(&p, &s.m);
        p
    };
    let p = split(&HAND);
    assert!(p.faces.is_empty(), "nothing is cut through");
    assert_eq!(taken_off(&p), HAND);
    // The nub inside can't be reached by the brush.
    let b = |a: [f64; 3], c: [f64; 3]| box_mesh(a.into(), c.into());
    let s = Surface::new(joined(&[b([0.; 3], [10.; 3]), b([9., 2., 2.], [20., 8., 8.]), b([12., 4., 4.], [14., 6., 6.])]));
    let mask: Vec<bool> = (0..s.m.t.len()).map(|t| t / 12 == 1).collect();
    let p = cut_shells(&s.m, &s.nb, s.shells(), &s.seam_field(&mask, 14), None, false, Reach::Painted).unwrap();
    assert_eq!(p.parts.len(), 2);
    near(p.parts[0].volume(), 11. * 36. + 8., 1e-6, "the hidden nub goes along");
    // All or nothing painted is no cut.
    let all = vec![true; s.m.t.len()];
    assert!(cut_shells(&s.m, &s.nb, s.shells(), &s.seam_field(&all, 14), None, false, Reach::Painted).is_err());
}

fn keyed(m: &TriMesh, field: &[f64], flat: bool, k: &Settings) -> joints::Built {
    let nb = m.neighbors();
    let p = cut(m, &nb, field, None, flat).unwrap();
    let j = joints::place(m, &Bvh::new(m), &p.faces, k);
    let b = joints::build(&p, &j, k);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    assert!(k.kind == Kind::None || b.seams.iter().any(|s| !s.keys.is_empty()));
    b
}

fn again(b: &joints::Built, whole: &TriMesh, what: &str) -> TriMesh {
    let parts: Vec<&TriMesh> = b.parts.iter().collect();
    let m = solid::rejoin(&parts, &b.seams.iter().collect::<Vec<_>>()).unwrap();
    assert_solid(&m, what);
    near(m.volume(), whole.volume(), whole.volume() * 1e-6, what);
    assert_eq!(m.shells(&m.neighbors()).1, whole.shells(&whole.neighbors()).1, "{what}: nothing left inside");
    // A crack with no thickness would show as extra surface.
    let area = |m: &TriMesh| (0..m.t.len()).map(|i| m.cross(i).length()).sum::<f64>();
    near(area(&m), area(whole), area(whole) * 1e-6, what);
    m
}

#[test]
fn combining_parts_closes_the_cut_and_its_keys() {
    let m = ball(DVec3::ZERO, 20.0, 30);
    let tilted = plane_field(&m, DVec3::new(0.3, 0.2, 2.0), DVec3::new(0.2, 0.3, 1.0).normalize());
    let wavy: Vec<f64> = m.v.iter().map(|p| p.z - 3.0 * (p.x * 0.3).sin()).collect();
    for kind in [Kind::None, Kind::Peg, Kind::Dowel, Kind::Magnet] {
        for swap in [false, true] {
            let k = Settings { kind, swap, ..Default::default() };
            again(&keyed(&m, &tilted, true, &k), &m, &format!("flat, {kind:?}"));
            again(&keyed(&m, &wavy, false, &k), &m, &format!("curved, {kind:?}"));
        }
    }
}

#[test]
fn combining_keeps_real_hollows() {
    let mut inner = ball(DVec3::ZERO, 8.0, 24);
    inner.flip();
    let m = joined(&[ball(DVec3::ZERO, 20.0, 30), inner]);
    let f = plane_field(&m, DVec3::Z * 0.37, DVec3::Z);
    again(&keyed(&m, &f, true, &Settings::default()), &m, "hollow ball");
}

#[test]
fn a_seam_with_one_side_missing_adds_nothing() {
    // Cut in two, then the lower half in two again beside the key.
    let m = ball(DVec3::ZERO, 20.0, 30);
    let b = keyed(&m, &plane_field(&m, DVec3::Z * 2.0, DVec3::Z), true, &Settings::default());
    let f = plane_field(&b.parts[1], DVec3::X * 9.0, DVec3::X);
    let c = keyed(&b.parts[1], &f, true, &Settings { kind: Kind::None, ..Default::default() });
    let seams: Vec<_> = b.seams.iter().chain(&c.seams).collect();
    // The upper half and the slice that has no part of the key.
    let part = |i: usize| if c.parts[0].volume() < c.parts[1].volume() { &c.parts[i] } else { &c.parts[1 - i] };
    let two = solid::rejoin(&[&b.parts[0], part(0)], &seams).unwrap();
    assert_solid(&two, "two of three");
    near(two.volume(), b.parts[0].volume() + part(0).volume(), 0.5, "nothing added");
    let three = solid::rejoin(&[&b.parts[0], part(0), part(1)], &seams).unwrap();
    assert_solid(&three, "all three");
    near(three.volume(), m.volume(), 0.1, "whole again");
}

#[test]
fn a_combined_part_can_be_cut_again_and_again() {
    let mut m = ball(DVec3::ZERO, 20.0, 30);
    for i in 0..15 {
        let a = i as f64 * 2.399963;
        let n = DVec3::new(a.cos(), a.sin(), (i % 7) as f64 * 0.3 - 0.9).normalize();
        let f = plane_field(&m, n * ((i % 5) as f64 * 2.0 - 3.9), n);
        m = again(&keyed(&m, &f, true, &Settings::default()), &m, &format!("round {i}"));
    }
    near(m.volume(), ball(DVec3::ZERO, 20.0, 30).volume(), 0.01, "still the same ball");
}

#[test]
fn parts_that_do_not_touch_still_combine() {
    let (a, b) = (cube(10.0), ball(DVec3::X * 30.0, 5.0, 12));
    let m = solid::rejoin(&[&a, &b], &[]).unwrap();
    assert_solid(&m, "two in one");
    near(m.volume(), a.volume() + b.volume(), 1e-6, "volume");
}

/// A block of slabs that leaves a small room in the middle, 6 x 6 x 2.
fn block_with_a_gap() -> TriMesh {
    let v = DVec3::new;
    let mut m = box_mesh(v(0., 0., 0.), v(30., 30., 20.));
    for (a, b) in [
        (v(0., 0., 22.), v(30., 30., 60.)),
        (v(0., 0., 19.), v(12., 30., 23.)),
        (v(18., 0., 18.), v(30., 30., 24.)),
        (v(11., 0., 17.), v(19., 12., 25.)),
        (v(10., 18., 17.5), v(20., 30., 24.5)),
    ] {
        m.append(&box_mesh(a, b));
    }
    m
}

#[test]
fn gaps_between_blocks_do_not_trap_resin() {
    let m = block_with_a_gap();
    let gap = DVec3::new(15., 15., 21.);
    let filled = |m: &TriMesh, what: &str| {
        assert!(m.health().closed() && m.volume() > 0.0, "{what}: {:?}", m.health());
        assert!(keymaster_core::bvh::Bvh::new(m).winding(m, gap) > 0, "{what} still has a gap inside");
    };
    let f = plane_field(&m, DVec3::new(0., 0., 40.), DVec3::Z);
    let b = keyed(&m, &f, true, &Settings::default());
    assert!(b.keyed);
    let low = b.parts.iter().min_by(|a, b| a.bounds().min.z.total_cmp(&b.bounds().min.z)).unwrap();
    filled(low, "the keyed part");
    let u = solid::unite(&m).unwrap();
    filled(&u, "the merged block");
    assert!((u.volume() - 54000.0).abs() < 1.0, "{}", u.volume());
}

/// Many tools go through a model a few at a time. Those that touch each other must still count one
/// after another, and none may count twice.
#[test]
fn tools_beside_and_in_each_other_all_count() {
    let block = |x: f64, w: f64, z: (f64, f64)| box_mesh(DVec3::new(x, 2.0, z.0), DVec3::new(x + w, 4.0, z.1));
    let base = box_mesh(DVec3::ZERO, DVec3::new(40.0, 6.0, 10.0));
    // Two clear of each other, one across both, one more by itself.
    let tools = [block(2.0, 2.0, (8.0, 12.0)), block(8.0, 2.0, (8.0, 12.0)), block(3.0, 6.0, (9.0, 11.0)), block(20.0, 4.0, (8.0, 12.0))];
    let more = solid::combine(&base, &tools, &[]).unwrap();
    let less = solid::combine(&base, &[], &tools).unwrap();
    assert_solid(&more, "with all of them");
    assert_solid(&less, "without them");
    // Above the top: 2x2x2 twice, 4x2x1 between them, 4x2x2.
    near(more.volume(), 2400.0 + 8.0 + 8.0 + 8.0 + 16.0, 1e-6, "with all of them");
    near(less.volume(), 2400.0 - 8.0 - 8.0 - 8.0 - 16.0, 1e-6, "without them");
}
