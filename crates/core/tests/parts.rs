mod common;
use common::*;
use keymaster_core::cut::*;
use keymaster_core::glam::DVec3;
use keymaster_core::io::{parse, write_3mf_apart};
use keymaster_core::joints::{self, Settings, FILAMENT, RESIN};
use keymaster_core::mesh::{box_mesh, Aabb};
use keymaster_core::parts::{Natural, Place, Was};
use keymaster_core::repair::repair;
use keymaster_core::select::Surface;
use keymaster_core::TriMesh;

fn natural(m: TriMesh) -> (Surface, Natural) {
    let s = Surface::new(repair(m).0);
    let n = Natural::new(&s);
    (s, n)
}

/// What clicking on the model from the front takes off, smallest first.
fn click(s: &Surface, n: &Natural, x: f64, z: f64) -> Vec<usize> {
    let h = s.pick(DVec3::new(x, -500.0, z), DVec3::Y).expect("the click hits the model");
    n.at(h.p, s.m.normal(h.tri))
}

#[test]
fn a_click_takes_the_whole_part() {
    let (s, n) = natural(trooper());
    let cut = |x: f64, z: f64, i: usize| &n.all()[click(&s, &n, x, z)[i]];
    let all = |x: f64, z: f64| click(&s, &n, x, z).len();
    assert_eq!(all(0.0, 98.0), 0, "the chest is the body");
    let head = cut(0.0, 130.0, 0);
    assert!((100.0..122.0).contains(&head.at().z) && head.n.z > 0.99, "the head comes off at the neck, level");
    let arm = cut(31.0, 74.0, 0);
    assert!((80.0..95.0).contains(&arm.at().z), "the forearm comes off below the shoulder: {}", arm.at());
    assert!(all(31.0, 74.0) > 1, "and the shoulder with it, one step up");
    // Left and right match.
    for k in n.all().iter().filter(|k| k.at().x.abs() > 3.0) {
        let other = n.all().iter().any(|o| (o.at() * DVec3::new(-1.0, 1.0, 1.0)).distance(k.at()) < 2.0);
        assert!(other, "nothing like {} on the other side", k.at());
    }
}

#[test]
fn smooth_shapes_come_apart_at_the_neck() {
    let mut m = ball(DVec3::ZERO, 30.0, 40);
    m.append(&tube(&[(DVec3::Z * 20.0, 8.0), (DVec3::Z * 50.0, 8.0)], 32));
    m.append(&ball(DVec3::Z * 60.0, 18.0, 40));
    let (s, n) = natural(m);
    let on = click(&s, &n, 0.0, 65.0);
    assert!(!on.is_empty(), "the head is found");
    let k = &n.all()[on[0]];
    assert!((28.0..46.0).contains(&k.at().z) && k.n.z > 0.97, "{} {}", k.at(), k.n);
    assert!(click(&s, &n, 0.0, 0.0).is_empty(), "the body stays");
}

/// Nothing to take off a plain ball or box.
#[test]
fn plain_shapes_have_no_parts() {
    for m in [ball(DVec3::ZERO, 30.0, 40), cube(40.0)] {
        assert!(natural(m).1.all().is_empty());
    }
}

/// Takes models apart at every part found, one after the other, for resin and for filament.
#[test]
fn every_part_can_be_printed() {
    for kind in [RESIN, FILAMENT] {
        let k = Settings { gap: kind.gap, wall: kind.wall, smallest: kind.smallest, thinnest: kind.thinnest, ..Settings::default() };
        for (name, m) in [("robot", robot()), ("trooper", trooper()), ("figure", figure())] {
            let (s, n) = natural(m);
            assert!(n.all().len() > 5, "{name}: {} parts", n.all().len());
            let mut pieces = vec![s];
            let mut keys = 0;
            for c in n.all().iter().filter(|c| !c.rest) {
                let at = pieces.iter().position(|p| p.tree.winding(&p.m, c.at()) > 0).expect("the place is still there");
                let s = pieces.swap_remove(at);
                let f = plane_field(&s.m, c.at(), c.n);
                let on = rings_near(&s.m, &rings(&s.m, &s.nb, &f), c.at(), c.n, &c.spots);
                let p = cut_shells(&s.m, &s.nb, s.shells(), &f, Some(&on), true, Reach::Here).unwrap();
                near(p.parts.iter().map(|m| m.volume()).sum(), s.m.volume(), s.m.volume() * 1e-6, "volume kept");
                let j = joints::place(&s.m, &s.tree, &p.faces, &k);
                for j in j.iter().filter(|j| j.problem.is_none()) {
                    let least = if j.rail > 0.0 { kind.thinnest } else { kind.smallest };
                    assert!(j.width >= least - 1e-9, "{name}: a key of {} mm", j.width);
                    keys += 1;
                }
                for m in joints::build(&p, &j, &k).parts {
                    assert_solid(&m, name);
                    let b = m.bounds().size();
                    assert!(b.min_element() > 0.3, "{name}: a crumb of {b} at {}", c.at());
                    pieces.push(Surface::new(m));
                }
            }
            assert!(keys >= n.all().len() / 4, "{name}: only {keys} keys");
        }
    }
}

#[test]
fn files_for_the_slicer_have_the_parts_side_by_side() {
    let list: Vec<TriMesh> = (0..7).map(|i| ball(DVec3::new(i as f64, 3.0, 40.0), 4.0 + i as f64, 12)).collect();
    let named: Vec<(String, &TriMesh)> = list.iter().enumerate().map(|(i, m)| (format!("part {i}"), m)).collect();
    let mut w = std::io::Cursor::new(Vec::new());
    write_3mf_apart(&mut w, &named).unwrap();
    let got = parse(&w.into_inner(), "3mf", "x").unwrap();
    let boxes: Vec<Aabb> = got.iter().map(|l| l.mesh.bounds()).collect();
    assert_eq!(boxes.len(), 7);
    for (i, a) in boxes.iter().enumerate() {
        near(a.min.z, 0.0, 1e-3, "on the floor");
        for b in &boxes[..i] {
            let gap = (a.min - b.max).max(b.min - a.max).truncate().max_element();
            assert!(gap > 4.9, "{gap} mm between two parts");
        }
    }
}

/// A short thigh gets thinner all the way to the knee, where the shin starts thicker again. The cut
/// belongs at the knee, not halfway down the thigh.
#[test]
fn a_leg_comes_off_at_the_knee() {
    let v = DVec3::new;
    let mut m = keymaster_core::mesh::box_mesh(v(-25., -12., 68.), v(25., 12., 120.));
    for x in [-14.0, 14.0] {
        let at = |z: f64, r: f64| (v(x, 0.4, z), r);
        m.append(&tube(&[at(6., 8.4), at(42., 8.4), at(48., 7.2), at(50., 6.1), at(59., 6.9), at(68., 7.4), at(80., 7.4)], 40));
    }
    let (s, n) = natural(m);
    for x in [-14.0, 14.0] {
        let on = click(&s, &n, x, 25.0);
        assert!(!on.is_empty(), "the shin is found");
        let k = &n.all()[on[0]];
        assert!((47.0..54.0).contains(&k.at().z) && k.n.z < -0.97, "{} {}", k.at(), k.n);
    }
}

/// With the rest of a figure gone, what was a small part can be most of what is left. It must
/// still come off at the same place, and a key is never taken for a part.
#[test]
fn a_leftover_keeps_its_joints() {
    let (s, n) = natural(trooper());
    let k = Settings { gap: RESIN.gap, wall: RESIN.wall, smallest: RESIN.smallest, ..Settings::default() };
    let mut known = n.places();
    // The largest part there, but for what comes off at the waist with both legs.
    let waist = |n: &Natural, i: usize| n.all()[i].at().x.abs() < 1.0 && n.all()[i].at().z < 100.0;
    let find = |x: f64, z: f64| n.all()[*click(&s, &n, x, z).iter().rfind(|i| !waist(&n, **i)).unwrap()].clone();
    let (leg, other) = (find(16.0, 50.0), find(-16.0, 50.0));
    // The other leg, both arms and the head go first, so little but the hips is left.
    let mut now = Surface::new(s.m.clone());
    for c in [find(0.0, 130.0), find(31.0, 74.0), find(-31.0, 74.0), other] {
        let f = plane_field(&now.m, c.at(), c.n);
        let on = rings_near(&now.m, &rings(&now.m, &now.nb, &f), c.at(), c.n, &c.spots);
        let p = cut_shells(&now.m, &now.nb, now.shells(), &f, Some(&on), true, Reach::Here).unwrap();
        known.extend(p.faces.iter().map(Place::of_cut));
        let j = joints::place(&now.m, &now.tree, &p.faces, &k);
        let b = joints::build(&p, &j, &k);
        now = b.parts.into_iter().map(Surface::new).find(|p| p.tree.winding(&p.m, leg.at()) > 0).unwrap();
    }
    let left = Natural::of_piece(&now, &known);
    for z in [15.0, 50.0] {
        let on = click(&now, &left, 16.0, z);
        let k = &left.all()[*on.iter().rfind(|i| !waist(&left, **i)).expect("the leg is still a part")];
        assert!(k.at().distance(leg.at()) < 2.0 && k.n.dot(leg.n) > 0.99, "{} instead of {}", k.at(), leg.at());
    }
    let size = now.m.volume();
    assert!(left.all().iter().all(|k| k.share * size > 30.0), "a key is no part");
}

/// A joint found right where a limb stands on a block is found again at the very same spot, as
/// after an undo. It once moved over, and the same click gave another cut than the first time.
#[test]
fn a_joint_right_at_a_block_stays_where_it_was() {
    let v = DVec3::new;
    // The joint is narrower than what the cut goes through, as where its edges are beveled.
    for off in [0.1, 0.5] {
        let s = Surface::new(joined(&[box_mesh(v(-40., -20., -20.), v(0., 20., 20.)), box_mesh(v(-1., -5., -5.), v(30., 5., 5.)), box_mesh(v(29., -9., -9.), v(60., 9., 9.))]));
        let at = v(off, 0., 0.);
        let known = [Place { at, n: DVec3::X, width: 6.5, clear: 4.0, kind: Was::Joint }];
        let n = Natural::of_piece(&s, &known);
        assert!(n.all().iter().any(|k| k.at().distance(at) < 1e-9 && k.n.x > 0.99), "{off}: {:?}", n.all().iter().map(|k| k.at()).collect::<Vec<_>>());
    }
}

/// A helmet with flat ear discs and thin fins on them, made from separate blocks.
fn helmet() -> TriMesh {
    let v = DVec3::new;
    let mut l = vec![
        box_mesh(v(-20., -12., 0.), v(20., 12., 30.)),   // chest
        tube(&[(v(0., 0., 28.), 6.), (v(0., 0., 38.), 6.)], 32),
        ball(v(0., 0., 52.), 16., 32),
        box_mesh(v(-15., -14., 38.), v(15., 10., 52.)), // face
    ];
    for k in [-1.0, 1.0] {
        l.push(tube(&[(v(k * 13., 0., 50.), 6.), (v(k * 18.5, 0., 50.), 6.)], 40));
        l.push(tube(&[(v(k * 18., 0., 50.), 2.5), (v(k * 20., 0., 50.), 2.5)], 24));
        l.push(box_mesh(v(k * 17. - 1., -1.5, 53.), v(k * 17. + 1., 1.5, 78.)));
    }
    joined(&l)
}

#[test]
fn ears_come_before_the_head() {
    let one = keymaster_core::solid::combine(&helmet(), &[], &[]).unwrap();
    for m in [helmet(), one] {
        let (s, n) = natural(m);
        let from = |x: f64, z: f64| {
            let h = s.pick(DVec3::new(x * 500.0, 0.0, z), DVec3::X * -x).unwrap();
            let l = n.at(h.p, s.m.normal(h.tri));
            l[n.first(&l)..].iter().map(|&i| &n.all()[i]).collect::<Vec<_>>()
        };
        for x in [-1.0, 1.0] {
            for z in [47.0, 50.0, 65.0] {
                let l = from(x, z);
                assert!(!l.is_empty() && l[0].n.x * x > 0.95 && l[0].share < 0.06, "ear, {x} {z}: {}", l.len());
                assert!(l.iter().any(|k| k.n.z > 0.95 && k.at().z < 40.0), "then the head");
            }
        }
        let face = click(&s, &n, 0.0, 45.0);
        assert!(n.all()[face[0]].n.z > 0.95, "the face still takes the whole head");
    }
}
