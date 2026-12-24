mod common;
use common::*;
use keymaster_core::glam::DVec3;
use keymaster_core::io::*;
use keymaster_core::repair::{loose_pieces, repair};
use keymaster_core::fit;
use std::io::Cursor;

#[test]
fn stl_round_trip() {
    let m = figure();
    let r = parse(&stl_bytes(&m), "stl", "figure").unwrap();
    let (r, rep) = repair(r.into_iter().next().unwrap().mesh);
    assert_solid(&r, "read back");
    assert!(!rep.changed(), "{rep:?}");
    near(r.volume(), m.volume(), 0.1, "volume");
}

#[test]
fn ascii_stl_and_obj() {
    let a = b"solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1e0 0\nendloop\nendfacet\nendsolid";
    assert_eq!(parse(a, "stl", "t").unwrap()[0].mesh.t.len(), 1);
    let o = b"v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nf 1/1 2/2 3/3 4/4\nf -4 -3 -2\n";
    assert_eq!(parse(o, "obj", "t").unwrap()[0].mesh.t.len(), 3);
}

#[test]
fn threemf_keeps_names_and_places() {
    let a = cube(10.0);
    let b = ball(DVec3::new(30., 0., 0.), 5.0, 12);
    let mut w = Cursor::new(Vec::new());
    write_3mf(&mut w, &[("Body & \"soul\"".into(), &a), ("Head".into(), &b)]).unwrap();
    let r = parse(&w.into_inner(), "3mf", "x").unwrap();
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].name, "Body & \"soul\"");
    near(r[1].mesh.bounds().center().x, 30.0, 0.1, "place");
    assert_solid(&r[1].mesh, "ball");
}

#[test]
fn damaged_files_give_an_error_not_a_crash() {
    for ext in ["stl", "obj", "3mf"] {
        for b in [&b""[..], b"garbage", b"solid", b"f 1 2 3", b"v 1", &[0u8; 90], &[255u8; 200]] {
            assert!(parse(b, ext, "x").is_err(), "{ext} {b:?}");
        }
    }
    let good = stl_bytes(&cube(10.0));
    assert!(parse(&good[..300], "stl", "x").is_err());
}

#[test]
fn names_are_safe_for_windows() {
    let m = cube(1.0);
    let n = unique_names(&[("Arm: left/right".into(), &m), ("arm_ left_right".into(), &m), ("CON".into(), &m), (" . ".into(), &m)]);
    let n: Vec<_> = n.into_iter().map(|x| x.0).collect();
    assert_eq!(n, ["Arm_ left_right", "arm_ left_right (2)", "_CON", "Part"]);
}

#[test]
fn loose_pieces_keep_their_hollows() {
    let mut inner = ball(DVec3::ZERO, 3.0, 10);
    inner.flip();
    let m = joined(&[cube(10.0), inner, ball(DVec3::X * 30.0, 4.0, 10)]);
    let p = loose_pieces(&m);
    assert_eq!(p.len(), 2);
    near(p.iter().map(|p| p.volume()).sum(), m.volume(), 1e-9, "volume");
}

#[test]
fn bed_planes_make_pieces_that_fit() {
    let (min, max) = (DVec3::ZERO, DVec3::new(500., 100., 300.));
    let p = fit::planes(min, max, DVec3::splat(200.0), 5.0);
    // 190 usable across, 195 up: two cuts in X, none in Y, one in Z.
    assert_eq!(p.iter().filter(|p| p.1 == DVec3::X).count(), 2);
    assert_eq!(p.iter().filter(|p| p.1 == DVec3::Y).count(), 0);
    assert_eq!(p.iter().filter(|p| p.1 == DVec3::Z).count(), 1);
}
