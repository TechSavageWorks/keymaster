mod common;
use common::*;
use keymaster_core::bvh::Bvh;
use keymaster_core::cut::*;
use keymaster_core::glam::{DVec2, DVec3};
use keymaster_core::joints::{self, Kind, Settings, Shape};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::repair::{repair, separate};
use keymaster_core::select::Surface;
use keymaster_core::solid;

fn slice(m: &TriMesh, o: DVec3, n: DVec3) -> Pieces {
    let p = cut(m, &m.neighbors(), &plane_field(m, o, n), None, true).unwrap();
    for (i, x) in p.parts.iter().enumerate() {
        assert_solid(x, &format!("piece {i}"));
    }
    near(p.parts.iter().map(|x| x.volume()).sum(), m.volume(), m.volume() * 1e-9, "volume kept");
    p
}

#[test]
fn cube_in_half() {
    let m = cube(20.0);
    let p = slice(&m, DVec3::new(0., 0., 3.), DVec3::Z);
    assert_eq!(p.parts.len(), 2);
    assert!(p.positive[0] && !p.positive[1]);
    near(p.parts[0].volume(), 20. * 20. * 7., 1e-6, "top");
    let f = &p.faces[0];
    assert_eq!((f.a, f.b), (0, 1));
    assert!(f.frame.n.z < -0.99, "the face points out of the positive piece");
}

#[test]
fn plane_exactly_through_vertices_and_faces() {
    let m = cube(20.0);
    slice(&m, DVec3::ZERO, DVec3::new(1., 1., 0.).normalize());
    slice(&m, DVec3::ZERO, DVec3::new(1., 1., 1.).normalize());
    // Along a face: either misses or leaves sound pieces.
    if let Ok(p) = cut(&m, &m.neighbors(), &plane_field(&m, DVec3::Z * 10.0, DVec3::Z), None, true) {
        p.parts.iter().for_each(|x| assert!(x.health().closed()));
    }
}

#[test]
fn hollow_ball_gets_a_ring_face() {
    let mut inner = ball(DVec3::ZERO, 8.0, 24);
    inner.flip();
    let m = joined(&[ball(DVec3::ZERO, 12.0, 24), inner]);
    let p = slice(&m, DVec3::Z * 0.37, DVec3::Z);
    assert_eq!(p.parts.len(), 2);
    assert_eq!(p.faces.len(), 1);
    assert_eq!(p.faces[0].outline.len(), 2, "outline and hole");
    // Below the hollow, the hollow stays with the big piece.
    let p = slice(&m, DVec3::Z * 10.0, DVec3::Z);
    assert_eq!(p.parts.len(), 2);
    assert!(p.parts[1].volume() > p.parts[0].volume());
}

#[test]
fn many_random_cuts_through_a_figure_stay_sealed() {
    let m = figure();
    for i in 0..60 {
        let a = i as f64 * 2.399963;
        let z = 1.0 - 2.0 * (i as f64 + 0.5) / 60.0;
        let r = (1.0 - z * z).sqrt();
        slice(&m, DVec3::new(0., 0., 60. + (i % 7) as f64 * 5. - 15.), DVec3::new(r * a.cos(), r * a.sin(), z));
    }
}

#[test]
fn overlapping_shells_stay_one_part_and_legs_come_apart() {
    let p = slice(&figure(), DVec3::Z * 60.0, DVec3::Z);
    // Arms reach 56 mm, so their hands drop off below the cut too.
    assert_eq!(p.positive.iter().filter(|p| **p).count(), 1);
    let p = slice(&figure(), DVec3::Z * 20.0, DVec3::Z);
    assert_eq!(p.parts.len(), 3, "two legs and the rest");
}

#[test]
fn one_ring_of_several() {
    let m = figure();
    let nb = m.neighbors();
    let f = plane_field(&m, DVec3::Z * 20.0, DVec3::Z);
    let r = rings(&m, &nb, &f);
    assert_eq!(r.len(), 2);
    let p = cut(&m, &nb, &f, Some(&[0]), true).unwrap();
    assert_eq!(p.parts.len(), 2);
    p.parts.iter().for_each(|x| assert_solid(x, "one leg"));
    near(p.parts.iter().map(|x| x.volume()).sum(), m.volume(), 1e-6, "volume");
}

#[test]
fn says_so_when_a_cut_cannot_separate() {
    let ringed: Vec<_> = (0..=40)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / 40.0;
            (DVec3::new(a.cos(), a.sin(), 0.0) * 20.0, 4.0)
        })
        .collect();
    // A torus from a tube whose ends are welded together.
    let n = 24u32;
    let mut m = TriMesh::default();
    for (i, (c, r)) in ringed[..40].iter().enumerate() {
        let _ = i;
        let out = c.normalize();
        for k in 0..n {
            let a = std::f64::consts::TAU * k as f64 / n as f64;
            m.v.push(*c + (out * a.cos() + DVec3::Z * a.sin()) * *r);
        }
    }
    for i in 0..40u32 {
        for k in 0..n {
            let (a, b) = (i * n, (i + 1) % 40 * n);
            let j = (k + 1) % n;
            m.t.push([a + k, b + k, b + j]);
            m.t.push([a + k, b + j, a + j]);
        }
    }
    assert_solid(&m, "torus");
    let f = plane_field(&m, DVec3::ZERO, DVec3::new(0.02, 1.0, 0.0).normalize());
    let nb = m.neighbors();
    assert_eq!(cut(&m, &nb, &f, Some(&[0]), true).unwrap_err(), CutError::StillJoined);
    assert_eq!(cut(&m, &nb, &f, None, true).unwrap().parts.len(), 2);
    assert_eq!(cut(&m, &nb, &plane_field(&m, DVec3::Z * 50., DVec3::Z), None, true).unwrap_err(), CutError::Misses);
}

#[test]
fn repair_mends_holes_flips_and_repeats() {
    let mut m = ball(DVec3::ZERO, 10.0, 20);
    let whole = m.volume();
    m.t.drain(200..230);
    m.t[5].swap(0, 1);
    m.t[77].swap(0, 1);
    let dup = m.t[300];
    m.t.push(dup);
    let (r, rep) = repair(m);
    assert_solid(&r, "repaired");
    near(r.volume(), whole, whole * 0.02, "volume");
    assert!(rep.holes_filled >= 1 && rep.flipped == 2 && rep.duplicates == 1, "{rep:?}");

    let mut inside_out = cube(10.0);
    inside_out.flip();
    assert_solid(&repair(inside_out).0, "turned right side out");

    // Two cubes sharing one edge: four triangles on it.
    let mut m = joined(&[cube(10.0), cube(10.0).transformed(&keymaster_core::glam::DAffine3::from_translation(DVec3::new(10., 10., 0.)))]);
    m.weld();
    assert!(!m.neighbors().iter().any(|n| n.contains(&u32::MAX)));
    separate(&mut m);
    assert_solid(&m, "touching cubes");
    near(slice(&m, DVec3::Z, DVec3::Z).parts.iter().map(|p| p.volume()).sum(), 2000.0, 1e-6, "both cubes");
}

fn keyed(m: &TriMesh, o: DVec3, n: DVec3, s: &Settings) -> (Pieces, Vec<joints::Joint>, joints::Built) {
    let p = slice(m, o, n);
    let tree = Bvh::new(m);
    let j = joints::place(m, &tree, &p.faces, s);
    let b = joints::build(&p, &j, s);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    b.parts.iter().chain(&b.pins).for_each(|x| assert_solid(x, "keyed part"));
    (p, j, b)
}

#[test]
fn every_shape_and_kind_seals_and_fits() {
    let m = cube(40.0);
    for shape in [Shape::Square, Shape::Round, Shape::Hex, Shape::DShape, Shape::Slot, Shape::Cross, Shape::Cut] {
        for kind in [Kind::Peg, Kind::Dowel, Kind::Magnet] {
            for swap in [false, true] {
                let s = Settings { shape, kind, swap, ..Default::default() };
                let (p, j, b) = keyed(&m, DVec3::Z * 2.0, DVec3::Z, &s);
                assert!(!j.is_empty(), "{shape:?} {kind:?} found no place");
                assert!(j.iter().all(|j| j.problem.is_none()));
                let (up, down) = (b.parts[0].volume() - p.parts[0].volume(), b.parts[1].volume() - p.parts[1].volume());
                match (kind, swap) {
                    (Kind::Peg, false) => assert!(up > 1.0 && down < -up, "{shape:?}: peg {up}, socket {down}"),
                    (Kind::Peg, true) => assert!(down > 1.0 && up < -down, "{shape:?}: peg {down}, socket {up}"),
                    _ => assert!(up < -1.0 && down < -1.0, "{shape:?} {kind:?}: {up} {down}"),
                }
                assert_eq!(b.pins.len(), if kind == Kind::Dowel { j.len() } else { 0 });
                // Assembled, the parts never overlap.
                let both = solid::combine(&b.parts[0], &[], &[b.parts[1].clone()]).unwrap();
                near(both.volume(), b.parts[0].volume(), 0.02, "no overlap");
            }
        }
    }
}

#[test]
fn the_gap_is_kept_all_round() {
    for shape in [Shape::Square, Shape::Round, Shape::Hex, Shape::DShape, Shape::Slot, Shape::Cross] {
        let a = joints::outline(shape, 5.0, 0.0);
        let b = joints::outline(shape, 5.0, 0.3);
        assert_eq!(a.len(), b.len());
        for p in &a {
            let d = keymaster_core::cap::clearance(*p, &[b.clone()]);
            assert!(d > 0.28, "{shape:?} gap {d}");
        }
        for i in 0..b.len() {
            assert!(b[i].perp_dot(b[(i + 1) % b.len()]) > 0.0, "{shape:?} must be star shaped");
        }
    }
}

#[test]
fn keys_on_a_thin_wrist_shrink_and_never_break_out() {
    let m = figure();
    let nb = m.neighbors();
    let tree = Bvh::new(&m);
    let n = DVec3::new(31., 4., -18.).normalize();
    let f = plane_field(&m, DVec3::new(30., 2.5, 63.), n);
    let r = rings(&m, &nb, &f);
    let wrist = r.iter().position(|r| r.p[0].distance(DVec3::new(30., 2.5, 63.)) < 8.0).unwrap();
    let p = cut(&m, &nb, &f, Some(&[wrist]), true).unwrap();
    let s = Settings { size: None, largest: 12.0, ..Default::default() };
    let j = joints::place(&m, &tree, &p.faces, &s);
    assert_eq!(j.len(), 1);
    assert!(j[0].width < 6.0, "{}", j[0].width);
    let b = joints::build(&p, &j, &s);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    b.parts.iter().for_each(|x| assert_solid(x, "wrist"));
    // A spot by the rim is refused with a reason.
    let mut bad = j.clone();
    bad[0].at = p.faces[0].outline[0][0] * 0.95;
    joints::check_all(&m, &tree, &p.faces, &mut bad, &s);
    assert!(bad[0].problem.is_some());
}

#[test]
fn painted_seam_is_smooth_and_curved_cut_seals() {
    let s = Surface::new(ball(DVec3::ZERO, 20.0, 60));
    // A wavy painted edge round the ball.
    let paint: Vec<bool> = (0..s.m.t.len())
        .map(|i| {
            let c = s.m.centroid(i);
            c.z > 4.0 * (c.y.atan2(c.x) * 3.0).sin()
        })
        .collect();
    let f = s.seam_field(&paint, 12);
    let p = cut(&s.m, &s.nb, &f, None, false).unwrap();
    assert_eq!(p.parts.len(), 2);
    p.parts.iter().for_each(|x| assert_solid(x, "curved piece"));
    near(p.parts.iter().map(|x| x.volume()).sum(), s.m.volume(), 1e-6, "volume");
    let k = Settings::default();
    let j = joints::place(&s.m, &s.tree, &p.faces, &k);
    assert!(!j.is_empty());
    let b = joints::build(&p, &j, &k);
    assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    b.parts.iter().for_each(|x| assert_solid(x, "curved keyed"));
    let overlap = solid::combine(&b.parts[0], &[], &[b.parts[1].clone()]).unwrap();
    near(overlap.volume(), b.parts[0].volume(), 0.05, "no overlap");
}

#[test]
fn brush_refines_coarse_models_and_cuts() {
    let mut s = Surface::new(cube(30.0));
    let mut paint = vec![false; s.m.t.len()];
    let hit = s.pick(DVec3::new(0., 0., 100.), -DVec3::Z).unwrap();
    let near_brush = |m: &TriMesh, i: usize| {
        keymaster_core::bvh::closest_on_tri(hit.p, m.tri(i)).distance(hit.p) < 9.0
    };
    let m = s.refine(|m, i| if near_brush(m, i) { 1.0 } else { f64::INFINITY }, &mut paint).unwrap();
    assert_solid(&m, "refined");
    near(m.volume(), 27000.0, 1e-6, "same shape");
    assert_eq!(paint.len(), m.t.len());
    s = Surface::new(m);
    let hit = s.pick(DVec3::new(0., 0., 100.), -DVec3::Z).unwrap();
    for t in s.brush(&hit, 8.0, true) {
        paint[t] = true;
    }
    let p = cut(&s.m, &s.nb, &s.seam_field(&paint, 6), None, false);
    // Painted on a flat face, the piece has no thickness, but nothing may break.
    p.unwrap().parts.iter().for_each(|x| assert!(x.health().closed()));
}

#[test]
fn a_drawn_outline_encloses_an_area() {
    let s = Surface::new(ball(DVec3::ZERO, 20.0, 40));
    let corner = |a: f64| {
        let d = DVec3::new(a.cos() * 0.8, a.sin() * 0.8, 0.6).normalize();
        s.nearest_corner(&s.pick(d * 100.0, -d).unwrap())
    };
    let stops: Vec<u32> = (0..7).map(|i| corner(i as f64 * 0.8976)).collect();
    let mut line = Vec::new();
    for i in 0..7 {
        let p = s.path(stops[i], stops[(i + 1) % 7], false).unwrap();
        line.extend(&p[..p.len() - 1]);
    }
    let area = s.area(&s.enclosed(&line).unwrap());
    // Cap of a sphere above z = 12.
    near(area, std::f64::consts::TAU * 20.0 * 8.0, 160.0, "enclosed area");
    assert!(s.enclosed(&line[..5]).is_none(), "an open line encloses nothing");
}

#[test]
fn click_a_limb_finds_a_square_cut() {
    let axis = DVec3::new(1.0, 0.3, 0.5).normalize();
    let path: Vec<_> = (0..=60).map(|i| (axis * (i as f64 - 30.0), 6.0)).collect();
    let s = Surface::new(tube(&path, 48));
    let side = axis.any_orthonormal_vector();
    let hit = s.pick(side * 50.0 + axis * 3.3, -side).unwrap();
    let (_, n) = s.limb(&hit).unwrap();
    assert!(n.dot(axis).abs() > 0.995, "{}", n.dot(axis));
}

#[test]
fn joints_can_be_put_by_hand() {
    let m = cube(40.0);
    let p = slice(&m, DVec3::ZERO, DVec3::Z);
    let tree = Bvh::new(&m);
    let s = Settings::default();
    let a = joints::at_spot(&m, &tree, &p.faces, 0, DVec2::new(8., 8.), &[], &s);
    assert_eq!(a.problem, None);
    let b = joints::at_spot(&m, &tree, &p.faces, 0, DVec2::new(8.5, 8.), &[a], &s);
    assert_eq!(b.problem, Some("Overlaps another key"));
}

#[test]
fn a_socket_is_carved_where_shells_overlap() {
    use keymaster_core::mesh::box_mesh;
    let m = joined(&[
        box_mesh(DVec3::new(-15., -15., -20.), DVec3::new(15., 15., 20.)),
        box_mesh(DVec3::new(-10., -10., -18.), DVec3::new(10., 10., 25.)),
    ]);
    let s = Settings::default();
    let (p, j, b) = keyed(&m, DVec3::ZERO, DVec3::Z, &s);
    // Two overlapping outlines: keys sit on one of them or both, and each socket is empty.
    for j in &j {
        let f = &p.faces[j.face];
        let inside = f.frame.at(j.at, j.length * 0.5);
        let w = Bvh::new(&b.parts[f.b]).winding(&b.parts[f.b], inside);
        assert_eq!(w, 0, "material left in the socket");
    }
}

#[test]
fn tiny_tips_stay_on_their_neighbor() {
    // A hook whose short end pokes 2 mm through the plane and whose long end goes far past it.
    let v = DVec3::new;
    let m = tube(&[(v(-20., 0., 40.), 4.), (v(-20., 0., 0.), 4.), (v(20., 0., 0.), 4.), (v(20., 0., 12.), 3.)], 24);
    let s = Surface::new(m.clone());
    let (o, n) = (v(0., 0., 10.), DVec3::Z);
    let count = |volume: f64, reach: f64| {
        let p = cut_but_tips(&s, o, n, volume, reach).unwrap().unwrap();
        assert!(p.parts.iter().all(|p| p.health().closed() && p.volume() > 0.0));
        let sum: f64 = p.parts.iter().map(|p| p.volume()).sum();
        assert!((sum - m.volume()).abs() < m.volume() * 1e-6);
        p.parts.len()
    };
    assert_eq!(count(200.0, 5.0), 2, "the tip stays");
    assert_eq!(count(200.0, 1.0), 3, "no room for it");
    assert_eq!(count(10.0, 5.0), 3, "too big to be a tip");
    // Only a tip above the plane: nothing worth cutting.
    let o = v(0., 0., 39.);
    assert!(cut_but_tips(&s, o, n, 200.0, 5.0).unwrap().is_none());
}

/// A slot lies along the face, so what counts is its own outline, not a circle round it.
#[test]
fn a_slot_fits_a_narrow_face_lengthwise() {
    let m = keymaster_core::mesh::box_mesh(DVec3::ZERO, DVec3::new(4.2, 9.0, 40.0));
    let s = Settings { shape: Shape::Slot, wall: 1.0, gap: 0.1, smallest: 1.5, largest: 8.0, ..Settings::default() };
    let (p, j, b) = keyed(&m, DVec3::new(0.0, 0.0, 20.0), DVec3::Z, &s);
    assert_eq!(j.len(), 1);
    assert!(j[0].width >= 1.5 && j[0].problem.is_none());
    b.parts.iter().for_each(|m| assert_solid(m, "keyed"));
    assert!(b.keyed);
    // The wall is still there: 1 mm from the socket to the side of the box.
    let f = &p.faces[j[0].face];
    let turn = DVec2::from_angle(j[0].angle);
    for q in joints::outline(Shape::Slot, j[0].width, s.gap) {
        let at = f.frame.at(j[0].at + turn.rotate(q), 0.0);
        assert!(at.x > 0.999 && at.x < 3.201 && at.y > 0.999 && at.y < 8.001, "{at}");
    }
    // Turned across the face, the same slot would break out.
    let mut across = j.clone();
    across[0].angle += std::f64::consts::FRAC_PI_2;
    joints::check_all(&m, &Bvh::new(&m), &p.faces, &mut across, &s);
    assert!(across[0].problem.is_some());
}

/// A post on a block, painted by hand: the seam stays in the crease, and the cut can be flat and
/// flush with the block, also when the edge was drawn a little above it.
#[test]
fn a_drawn_seam_is_clean() {
    let block = box_mesh(DVec3::new(-20., -20., -10.), DVec3::new(20., 20., 0.));
    let post = tube(&[(DVec3::Z * -5.0, 6.0), (DVec3::Z * 12.0, 6.0)], 48);
    let one = solid::combine(&block, &[post], &[]).unwrap();
    let mut none = vec![false; one.t.len()];
    let fine = Surface::new(one).refine(|_, _| 0.9, &mut none).unwrap();
    let s = Surface::new(fine);
    let seam = |low: &dyn Fn(DVec3) -> f64| {
        let paint: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t)).map(|c| c.z > low(c)).collect();
        let r = rings(&s.m, &s.nb, &s.seam_field(&paint, 14));
        (r[0].p.clone(), paint)
    };
    let crease = seam(&|_| 1e-6).0;
    assert!(crease.iter().all(|p| p.z.abs() < 1e-3 && (p.truncate().length() - 6.0).abs() < 0.05), "it stays in the crease");
    // A ragged edge about half a millimeter up.
    let (rough, paint) = seam(&|c| 0.5 + 0.35 * (c.y.atan2(c.x) * 40.0).sin());
    let mean = rough.iter().map(|p| p.z).sum::<f64>() / rough.len() as f64;
    let off = rough.iter().map(|p| (p.z - mean).abs()).fold(0.0, f64::max);
    assert!(off < 0.25, "smoothed: {off}");
    let (o, n) = keymaster_core::parts::level(&s, &rough, &paint).expect("it is nearly flat");
    assert!(n.z > 0.9999 && o.z > 0.0 && o.z < 0.05, "flush with the block: {o} {n}");
}

/// The cross section of blocks that run into each other without being joined crosses itself.
/// Its face is made of the loops it crosses into, not of a fan over all of it.
#[test]
fn a_face_whose_outline_crosses_itself_is_filled_loop_by_loop() {
    use keymaster_core::cap::{fill, Frame};
    let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (4.0, 10.0), (4.0, 4.0), (12.0, 4.0), (12.0, 14.0), (0.0, 14.0)];
    // Short sides, as a model has them.
    let mut l: Vec<DVec3> = Vec::new();
    for i in 0..corners.len() {
        let (a, b) = (corners[i], corners[(i + 1) % corners.len()]);
        let (a, b) = (DVec3::new(a.0, a.1, 0.0), DVec3::new(b.0, b.1, 0.0));
        let n = (a.distance(b) / 0.37).ceil() as usize;
        l.extend((0..n).map(|k| a + (b - a) * (k as f64 / n as f64)));
    }
    let f = fill(&[l.clone()], &Frame::new(DVec3::ZERO, DVec3::Z), false);
    assert!(!f.rough, "both loops are the right way round");
    assert!(f.extra.is_empty());
    let area: f64 = f.t.iter().map(|t| (l[t[1] as usize] - l[t[0] as usize]).cross(l[t[2] as usize] - l[t[0] as usize]).z / 2.0).sum();
    // The square of 6 by 6 in the corner, and the rest of both blocks, which cover it again.
    near(area, 36.0 + (12.0 * 14.0 - 2.0 * 4.0), 1.0, "area of the face");
    assert!(f.t.iter().all(|t| (l[t[1] as usize] - l[t[0] as usize]).cross(l[t[2] as usize] - l[t[0] as usize]).z > -0.2), "nothing but the slivers at the crossing faces the wrong way");
    // Every side of the outline has one triangle, and every other edge two.
    let mut edges = std::collections::HashMap::new();
    for t in &f.t {
        for k in 0..3 {
            *edges.entry((t[k], t[(k + 1) % 3])).or_insert(0) += 1;
        }
    }
    let n = l.len() as u32;
    assert!((0..n).all(|i| edges.get(&(i, (i + 1) % n)) == Some(&1) && !edges.contains_key(&((i + 1) % n, i))));
    assert!(edges.iter().all(|(&(a, b), &c)| c == 1 && ((b + n - a) % n == 1 || edges.contains_key(&(b, a)))));
}

/// Loose shells smaller than anything that prints go, whether solid or a bubble, and nothing else.
#[test]
fn specks_are_dropped_and_parts_kept() {
    let mut m = cube(20.0);
    assert!(m.without_specks(0.4).is_none(), "one shell is never a speck");
    let mut bubble = box_mesh(DVec3::splat(1.0), DVec3::splat(1.05));
    bubble.flip();
    m.append(&bubble);
    m.append(&box_mesh(DVec3::splat(30.0), DVec3::splat(30.2)));
    m.append(&box_mesh(DVec3::splat(40.0), DVec3::new(40.1, 40.1, 43.0)));
    // A flake a little longer than the limit, with next to no volume.
    m.append(&box_mesh(DVec3::splat(50.0), DVec3::new(50.22, 50.05, 50.44)));
    // A film: both sides on top of each other.
    m.append(&box_mesh(DVec3::splat(70.0), DVec3::new(75.0, 75.0, 70.000_1)));
    // A small bead that is detail of the model.
    m.append(&box_mesh(DVec3::splat(60.0), DVec3::splat(60.9)));
    let clean = m.without_specks(0.4).expect("four specks and a film");
    assert_eq!(clean.shells(&clean.neighbors()).1, 3, "the cube, the thin pin and the bead stay");
    near(clean.volume(), 8000.0 + 0.03 + 0.729, 1e-6, "volume");
    assert!(box_mesh(DVec3::ZERO, DVec3::splat(0.1)).without_specks(0.4).is_none(), "never all of it");
}

#[test]
fn booleans_on_many_shells_leave_the_ones_they_miss_alone() {
    // A block with a field of loose beads beside it, as supports or scales are.
    let mut m = box_mesh(DVec3::ZERO, DVec3::splat(20.0));
    let beads = 80;
    for i in 0..beads {
        let at = DVec3::new(30.0 + (i % 10) as f64 * 3.0, (i / 10) as f64 * 3.0, 0.0);
        m.append(&box_mesh(at, at + DVec3::splat(2.0)));
    }
    let hole = box_mesh(DVec3::new(8.0, 8.0, 15.0), DVec3::new(12.0, 12.0, 25.0));
    let cut = solid::combine(&m, &[], &[hole.clone()]).unwrap();
    assert!(cut.health().closed());
    assert_eq!(cut.shells(&cut.neighbors()).1, beads + 1, "every bead is still there");
    near(cut.volume(), 8000.0 - 4.0 * 4.0 * 5.0 + beads as f64 * 8.0, 1e-6, "volume");
    // A tool that reaches a bead takes from that bead only.
    let bite = box_mesh(DVec3::new(29.0, -1.0, -1.0), DVec3::new(31.0, 1.0, 1.0));
    let bitten = solid::combine(&m, &[], &[bite]).unwrap();
    assert!(bitten.health().closed());
    near(bitten.volume(), m.volume() - 1.0, 1e-6, "one corner of one bead");
    // What a tool has in common with it comes from the shells it reaches.
    near(solid::common(&hole, &m).unwrap().volume(), 4.0 * 4.0 * 5.0, 1e-6, "in common");
    assert!(solid::common(&box_mesh(DVec3::splat(100.0), DVec3::splat(101.0)), &m).is_err(), "nothing in common");
    // Something added where nothing is stands by itself.
    let added = solid::combine(&m, &[box_mesh(DVec3::splat(100.0), DVec3::splat(101.0))], &[]).unwrap();
    assert!(added.health().closed());
    near(added.volume(), m.volume() + 1.0, 1e-6, "added");
}

/// Two fingers on one palm are cut in the same plane, one after the other. The face the first cut
/// left is a hair off that plane, and the second must not shave a film off it.
#[test]
fn a_second_cut_in_the_same_plane_leaves_the_first_face_alone() {
    let palm = box_mesh(DVec3::new(-10.0, -6.0, 0.0), DVec3::new(10.0, 6.0, 8.0));
    for off in [-3e-7, -1e-9, 0.0, 1e-9, 3e-7] {
        // The stump of the first finger ends that far off the plane.
        let stump = box_mesh(DVec3::new(-7.0, -3.0, -1.0 + off), DVec3::new(-2.0, 3.0, 1.0));
        let finger = box_mesh(DVec3::new(2.0, -3.0, -20.0), DVec3::new(7.0, 3.0, 1.0));
        let s = Surface::new(solid::combine(&palm, &[stump, finger], &[]).unwrap());
        let p = cut_shells(&s.m, &s.nb, s.shells(), &plane_field(&s.m, DVec3::Z * -1.0, DVec3::Z), None, true, Reach::Everywhere).unwrap();
        assert_eq!(p.parts.len(), 2, "{off}: the finger and the palm");
        p.parts.iter().for_each(|m| assert_solid(m, "finger or palm"));
        near(p.parts.iter().map(|m| m.volume()).fold(f64::INFINITY, f64::min), 30.0 * 19.0, 1e-2, "the finger");
    }
}
