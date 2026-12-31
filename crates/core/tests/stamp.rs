//! Cutting with a shape: closed parts, right volumes, room between them, and keys.

use glam::DVec3;
use keymaster_core::bvh::Bvh;
use keymaster_core::joints::{self, Settings};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::solid::{combine, common, rejoin, Seam};
use keymaster_core::stamp::{cut_by, stamp, Figure, Stamp};
use std::f64::consts::PI;

fn block() -> TriMesh {
    box_mesh(DVec3::new(-30.0, -30.0, -20.0), DVec3::new(30.0, 30.0, 0.0))
}

fn at(figure: Figure, wide: f64, high: f64, deep: f64) -> Stamp {
    Stamp { o: DVec3::ZERO, n: DVec3::Z, figure, wide, high, turn: 0.0, deep, keep: true }
}

fn sound(l: &[TriMesh]) {
    for m in l {
        assert!(m.health().closed() && m.volume() > 0.0);
    }
}

#[test]
fn a_shape_comes_out_as_a_part_with_its_gap() {
    for (figure, area) in [(Figure::Round, PI * 20.0 * 14.0 / 4.0), (Figure::Square, 20.0 * 14.0), (Figure::Six, 20.0 / 3f64.sqrt() * 14.0 * 1.5 / 2.0 * 3f64.sqrt() / 2.0 * 2.0 / 3f64.sqrt() * 3f64.sqrt() / 2.0)] {
        for turn in [0.0, 33.0] {
            let s = Stamp { turn, ..at(figure, 20.0, 14.0, 6.0) };
            let hole = stamp(&block(), &Stamp { keep: false, ..s.clone() }, 0.1).unwrap();
            sound(&hole.pieces.parts);
            assert_eq!(hole.pieces.parts.len(), 1);
            let gone = block().volume() - hole.pieces.parts[0].volume();
            if figure != Figure::Six {
                assert!((gone / 6.0 / area - 1.0).abs() < 0.002, "{figure:?}: {} for {area}", gone / 6.0);
            }
            let k = Settings { gap: 0.1, ..Settings::default() };
            let cut = stamp(&block(), &s, k.gap).unwrap();
            assert!(!cut.through && cut.rings.len() == 1 && cut.pieces.faces.len() == 1);
            let p = &cut.pieces.parts;
            sound(p);
            assert_eq!(p.len(), 2);
            assert!((p[1].volume() + gone - block().volume()).abs() < 1e-3);
            // Walls and floor are a gap apart.
            let tree = Bvh::new(&p[1]);
            let near = p[0].v.iter().filter(|p| p.z < -1.0).map(|q| tree.nearest(&p[1], *q).unwrap().t).fold(f64::INFINITY, f64::min);
            assert!((near - 0.1).abs() < 0.01, "{figure:?} stands off by {near}");

            // Keys on the floor, and one solid again when it is put back.
            let m = block();
            let l = joints::place(&m, &Bvh::new(&m), &cut.pieces.faces, &k);
            assert!(l.iter().any(|j| j.problem.is_none()), "{figure:?} has no key");
            let b = joints::build(&cut.pieces, &l, &k);
            assert!(b.keyed && b.warnings.is_empty(), "{:?}", b.warnings);
            sound(&b.parts);
            assert!(common(&b.parts[0], &b.parts[1]).map_or(0.0, |m| m.volume()) < 1e-6);
            let whole = rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<&Seam>>()).unwrap();
            assert!(whole.health().closed() && (whole.volume() - m.volume()).abs() < 0.05, "{}", whole.volume() - m.volume());
        }
    }
}

#[test]
fn it_can_go_all_the_way_through() {
    let s = at(Figure::Round, 12.0, 12.0, 40.0);
    let cut = stamp(&block(), &s, 0.1).unwrap();
    assert!(cut.through && cut.pieces.parts.len() == 2 && cut.rings.len() == 2);
    sound(&cut.pieces.parts);
    assert!(cut.pieces.faces.iter().all(|f| !f.keys));
    let b = joints::build(&cut.pieces, &[], &Settings::default());
    let whole = rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<&Seam>>()).unwrap();
    assert!(whole.health().closed() && (whole.volume() - block().volume()).abs() < 0.05);
    // A bar right across leaves two halves.
    let cut = stamp(&block(), &at(Figure::Square, 80.0, 10.0, 40.0), 0.1).unwrap();
    assert_eq!(cut.pieces.parts.len(), 3);
    sound(&cut.pieces.parts);
}

/// An arm in front of the chest stays when a shape is pressed into the chest.
#[test]
fn what_is_in_front_stays() {
    let bar = |x: f64| box_mesh(DVec3::new(x - 3.0, -4.0, -1.0), DVec3::new(x + 3.0, 4.0, 20.0));
    let over = box_mesh(DVec3::new(-28.0, -4.0, 15.0), DVec3::new(28.0, 4.0, 22.0));
    let m = combine(&block(), &[bar(-25.0), bar(25.0), over], &[]).unwrap();
    let cut = stamp(&m, &at(Figure::Round, 12.0, 12.0, 5.0), 0.1).unwrap();
    sound(&cut.pieces.parts);
    assert_eq!(cut.pieces.parts.len(), 2);
    assert!(cut.pieces.parts[0].bounds().max.z < 0.01);
    assert!((m.volume() - cut.pieces.parts[1].volume() - PI * 36.0 * 5.0).abs() < 1.0);
    let miss = Stamp { o: DVec3::new(0.0, 0.0, 60.0), ..at(Figure::Round, 5.0, 5.0, 2.0) };
    assert!(stamp(&m, &miss, 0.1).is_err());
}

#[test]
fn one_model_cuts_another() {
    let by = box_mesh(DVec3::new(-10.0, -10.0, -8.0), DVec3::new(12.0, 10.0, 30.0));
    for keep in [true, false] {
        let cut = cut_by(&block(), &by, keep).unwrap();
        sound(&cut.pieces.parts);
        assert_eq!(cut.pieces.parts.len(), 1 + keep as usize);
        let rest = cut.pieces.parts.last().unwrap().volume();
        assert!((block().volume() - rest - 22.0 * 20.0 * 8.0).abs() < 1e-3);
        assert_eq!(cut.pieces.faces.is_empty(), !keep);
        if keep {
            let (m, k) = (block(), Settings::default());
            let l = joints::place(&m, &Bvh::new(&m), &cut.pieces.faces, &k);
            let b = joints::build(&cut.pieces, &l, &k);
            sound(&b.parts);
            let whole = rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<&Seam>>()).unwrap();
            assert!((whole.volume() - m.volume()).abs() < 0.05);
        }
    }
    let far = by.transformed(&glam::DAffine3::from_translation(DVec3::X * 200.0));
    assert!(cut_by(&block(), &far, true).is_err());
}
