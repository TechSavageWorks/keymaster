//! Cut faces that fit: smooth seams, faces that stay in the model, recesses and seats.

mod common;
use common::*;
use keymaster_core::cut::{cut_painted, rings, Pieces};
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{self, Built, Settings};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::recess::{recess, Recess};
use keymaster_core::seat::seat;
use keymaster_core::select::Surface;
use keymaster_core::solid;
use std::collections::HashSet;

fn fine(m: TriMesh, long: f64) -> Surface {
    let mut none = vec![false; m.t.len()];
    let s = Surface::new(m);
    match s.refine(|_, _| long, &mut none) {
        Some(m) => Surface::new(m),
        None => s,
    }
}

fn mask(s: &Surface, on: impl Fn(DVec3) -> bool) -> Vec<bool> {
    (0..s.m.t.len()).map(|t| on(s.m.centroid(t))).collect()
}

/// A pad that lies almost flat on a ball, like a chest plate.
fn plated() -> (Surface, Vec<bool>) {
    let s = fine(solid::combine(&ball(DVec3::ZERO, 20.0, 60), &[ball(DVec3::Z * 9.0, 13.0, 60)], &[]).unwrap(), 1.2);
    let on = mask(&s, |c| c.length() > 20.01 && c.z > 0.0);
    (s, on)
}

/// Room both parts claim.
fn shared(a: &TriMesh, b: &TriMesh) -> f64 {
    a.volume() - solid::combine(a, &[], std::slice::from_ref(b)).map_or(0.0, |m| m.volume())
}

/// How much of the edge of a part, where the model was cut, is sharper than so many degrees.
fn sharp(part: &TriMesh, m: &Surface, degrees: f64) -> f64 {
    let key = |p: DVec3| p.to_array().map(|x| (x * 1e6).round() as i64);
    let own = |t: usize| m.tree.nearest(&m.m, part.centroid(t)).is_some_and(|h| h.p.distance(part.centroid(t)) < 1e-6);
    let skin: Vec<bool> = (0..part.t.len()).map(own).collect();
    let was: HashSet<_> = m.m.v.iter().map(|p| key(*p)).collect();
    let nb = part.neighbors();
    let (mut thin, mut all) = (0.0, 0.0);
    for t in (0..part.t.len()).filter(|&t| skin[t]) {
        for k in 0..3 {
            let u = nb[t][k] as usize;
            let [a, b] = [part.t[t][k], part.t[t][(k + 1) % 3]].map(|i| part.v[i as usize]);
            if skin[u] || was.contains(&key(a)) && was.contains(&key(b)) {
                continue;
            }
            let (n, o) = (part.normal(t), part.normal(u));
            let inside = std::f64::consts::PI - n.cross(o).dot((b - a).normalize()).atan2(n.dot(o));
            all += a.distance(b);
            thin += if inside.to_degrees() < degrees { a.distance(b) } else { 0.0 };
        }
    }
    assert!(all > 10.0, "no edge found");
    thin / all
}

fn keyed(p: &Pieces, s: &Surface, k: &Settings) -> Built {
    let j = joints::place(&s.m, &s.tree, &p.faces, k);
    assert!(!j.is_empty(), "no key fits");
    let b = joints::build(p, &j, k);
    assert!(b.keyed);
    b.parts.iter().for_each(|m| assert_solid(m, "keyed"));
    b
}

#[test]
fn a_recess_makes_thin_edges_sturdy() {
    let (s, on) = plated();
    let (mut p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    let pad = p.positive.iter().position(|x| *x).unwrap();
    let before = sharp(&p.parts[pad], &s, 75.0);
    recess(&mut p, &s.m, &s.tree, &Recess { depth: 1.2, gap: 0.1, wall: 1.0 });
    assert!(p.faces[0].fill.is_some(), "it goes in");
    p.parts.iter().for_each(|m| assert_solid(m, "recessed"));
    let after = sharp(&p.parts[pad], &s, 75.0);
    assert!(before > 0.5 && after < before * 0.4, "sharp edge: {before:.2} before, {after:.2} after");
    // They come apart by the gap and no more.
    let left = s.m.volume() - p.parts.iter().map(|m| m.volume()).sum::<f64>();
    let face: f64 = (0..p.faces[0].skin.t.len()).map(|t| p.faces[0].skin.cross(t).length() / 2.0).sum();
    assert!(left > 0.0 && left < face * 0.15, "{left} mm3 for {face} mm2");
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-3, "they run into each other");
    // Keys go on from the floor of it, and the cut can be closed again.
    let b = keyed(&p, &s, &Settings::default());
    assert!(shared(&b.parts[0], &b.parts[1]) < 1e-3, "keys run into the socket");
    let whole = solid::rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
    assert_solid(&whole, "whole again");
    near(whole.volume(), s.m.volume(), s.m.volume() * 2e-4, "volume");
}

/// A knob on a panel. The triangles beside a seam are often needles that point anywhere, and they
/// must not make the recess deep in one place and shallow in the next.
#[test]
fn a_recess_is_the_same_all_round() {
    let panel = box_mesh(DVec3::new(-20.0, -20.0, -10.0), DVec3::new(20.0, 20.0, 0.0));
    let mut m = solid::combine(&panel, &[ball(DVec3::Z * -0.6, 7.0, 40)], &[]).unwrap();
    // Every other triangle of the knob along the seam gets a needle beside it, folded over.
    let round = |t: usize, m: &TriMesh| m.normal(t).dot((m.centroid(t) + DVec3::Z * 0.6).normalize()) > 0.99;
    let mut needles = 0;
    for t in 0..m.t.len() {
        let Some(k) = (0..3).find(|&k| [k, (k + 1) % 3].iter().all(|&k| m.v[m.t[t][k] as usize].z.abs() < 1e-6)) else { continue };
        let [a, b, c] = [0, 1, 2].map(|i| m.t[t][(k + i) % 3]);
        let [p, q, r] = [a, b, c].map(|i| m.v[i as usize]);
        if !round(t, &m) || (p + q).x < 0.0 {
            continue;
        }
        let n = m.v.len() as u32;
        m.v.push((p + q) / 2.0 + (r - (p + q) / 2.0) * 1e-5 + m.normal(t) * 3e-5);
        m.t[t] = [a, b, n];
        m.t.extend([[b, c, n], [c, a, n]]);
        needles += 1;
    }
    assert!(needles > 5 && m.health().closed(), "{needles} needles");
    let s = Surface::new(m);
    let on = mask(&s, |c| c.z > 1e-7 && c.truncate().length() < 7.1);
    let (mut p, _) = cut_painted(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    recess(&mut p, &s.m, &s.tree, &Recess { depth: 1.2, gap: 0.1, wall: 1.0 });
    p.parts.iter().for_each(|m| assert_solid(m, "knob"));
    let f = &p.faces[0];
    assert!(p.faces.len() == 1 && f.fill.is_some(), "it goes in");
    let area = |on: &dyn Fn(usize) -> bool| (0..f.skin.t.len()).filter(|&t| on(t)).map(|t| f.skin.cross(t).length() / 2.0).sum::<f64>();
    let floor = area(&|t| f.skin.normal(t).z.abs() > 0.999 && (f.skin.centroid(t).z + 1.2).abs() < 0.01);
    let wall = area(&|t| f.skin.normal(t).z.abs() < 0.2);
    let r2 = 48.64;
    near(floor, std::f64::consts::PI * r2, 8.0, "floor");
    near(wall, std::f64::consts::TAU * f64::sqrt(r2) * 1.2, 2.0, "wall");
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-3, "they run into each other");
}

#[test]
fn a_sturdy_edge_gets_no_recess() {
    // An arm comes off at a right angle.
    let s = fine(tube(&[(DVec3::ZERO, 6.0), (DVec3::X * 40.0, 6.0)], 40), 1.2);
    let (mut p, _) = cut_painted(&s, &s.seam_field(&mask(&s, |c| c.x > 20.0), 14)).unwrap();
    let was: Vec<f64> = p.parts.iter().map(|m| m.volume()).collect();
    recess(&mut p, &s.m, &s.tree, &Recess { depth: 1.2, gap: 0.1, wall: 1.0 });
    assert!(p.faces.iter().all(|f| f.fill.is_none()));
    assert_eq!(was, p.parts.iter().map(|m| m.volume()).collect::<Vec<_>>());
}

/// Cuts a post off a block it stands on, with a pocket.
fn posted(m: TriMesh, top: impl Fn(DVec3) -> bool) -> (Surface, Pieces) {
    let s = Surface::new(m);
    let mut on = mask(&s, top);
    let s = s.held(&mut on, true).map_or(s, |(finer, _)| finer);
    let (mut p, _) = cut_painted(&s, &s.seam_moved(&on, 1, 0.0)).unwrap();
    recess(&mut p, &s.m, &s.tree, &Recess { depth: 1.2, gap: 0.1, wall: 1.0 });
    p.parts.iter().for_each(|m| assert_solid(m, "part"));
    (s, p)
}

fn block(a: [f64; 3], b: [f64; 3]) -> TriMesh {
    box_mesh(DVec3::from_array(a), DVec3::from_array(b))
}

/// An arm that stands on a flat wall: a seam with four corners, and a right angle all round.
#[test]
fn a_part_on_a_flat_wall_gets_a_pocket() {
    let whole = solid::combine(&block([-20.0, -20.0, -15.0], [20.0, 20.0, 0.0]), &[block([-5.0, -4.0, -1.0], [5.0, 4.0, 20.0])], &[]).unwrap();
    let (s, p) = posted(whole, |c| c.z > 0.01 && c.truncate().abs().max_element() < 5.01);
    let f = &p.faces[0];
    assert!(p.faces.len() == 1 && f.fill.is_some(), "it goes in");
    // It is the post that goes in, all of it at one depth.
    let post = if p.parts[0].volume() < p.parts[1].volume() { &p.parts[0] } else { &p.parts[1] };
    near(post.bounds().min.z, -1.1, 0.02, "end of the post");
    let at = |z: f64| (0..post.t.len()).filter(|&t| post.normal(t).z < -0.99 && (post.centroid(t).z - z).abs() < 0.02).map(|t| post.cross(t).length() / 2.0).sum::<f64>();
    near(at(-1.1), 9.7 * 7.7, 0.3, "level end");
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-3, "they run into each other");
    // The room between them is only the gap.
    let room = s.m.volume() - p.parts.iter().map(|m| m.volume()).sum::<f64>();
    assert!(room > 0.0 && room < (80.0 + 36.0 * 1.2) * 0.12, "{room} between them");

    let k = Settings::default();
    let b = keyed(&p, &s, &k);
    // It comes straight off with its key.
    let own = |i: usize| b.parts[i].volume() == b.parts[0].volume().min(b.parts[1].volume());
    let i = if own(0) { 0 } else { 1 };
    for up in [0.05, 0.6, 1.3, 4.0] {
        let moved = b.parts[i].transformed(&keymaster_core::glam::DAffine3::from_translation(DVec3::Z * up));
        assert!(shared(&moved, &b.parts[1 - i]) < 1e-3, "it catches {up} mm up");
    }
    // And joining them again gives back the model.
    let back = solid::rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
    near(back.volume(), s.m.volume(), 0.01, "joined");
}

/// Close to an edge the pocket leaves a ledge, so there is no thin wall beside it.
#[test]
fn a_pocket_keeps_clear_of_an_edge() {
    let whole = solid::combine(&block([-20.0, -20.0, -15.0], [5.3, 20.0, 0.0]), &[block([-5.0, -4.0, -1.0], [5.0, 4.0, 20.0])], &[]).unwrap();
    let (_, p) = posted(whole, |c| c.z > 0.01 && c.truncate().abs().max_element() < 5.01);
    assert!(p.faces[0].fill.is_some(), "it goes in");
    let base = if p.parts[0].volume() > p.parts[1].volume() { &p.parts[0] } else { &p.parts[1] };
    let floor = (0..base.t.len()).filter(|&t| (base.centroid(t).z + 1.2).abs() < 0.02 && base.normal(t).z > 0.99);
    let far = floor.flat_map(|t| base.tri(t)).map(|p| p.x).fold(f64::MIN, f64::max);
    assert!(far < 4.4 && far > 2.5, "the pocket ends at {far}, the edge is at 5.3");
}

/// The seam of a post in a corner climbs a slope beside it. The face gets level first, so nothing
/// thin stays standing round the pocket.
#[test]
fn a_pocket_in_an_uneven_face_leaves_no_rim() {
    let bump = block([-9.0, -9.0, -1.0], [0.0, 9.0, 0.4]);
    let whole = solid::combine(&block([-20.0, -20.0, -15.0], [20.0, 20.0, 0.0]), &[bump, block([-5.0, -4.0, -1.0], [5.0, 4.0, 20.0])], &[]).unwrap();
    let (_, p) = posted(whole, |c| c.z > 0.01 && c.x.abs() < 5.01 && c.y.abs() < 4.01 && (c.z > 0.41 || c.x > 0.01));
    assert!(p.faces.iter().any(|f| f.fill.is_some()), "it goes in");
    let base = if p.parts[0].volume() > p.parts[1].volume() { &p.parts[0] } else { &p.parts[1] };
    // Seen from above, between the pocket and the seam.
    let tree = keymaster_core::bvh::Bvh::new(base);
    let top = |x: f64, y: f64| 30.0 - tree.ray(base, DVec3::new(x, y, 30.0), -DVec3::Z, 0.0, 60.0).unwrap().t;
    for y in [-3.98, 3.98] {
        for x in [-4.0, -2.0, 1.0, 3.0] {
            assert!(top(x, y) < 0.41, "a rim at {x} {y}: {}", top(x, y));
        }
    }
    // `solid::bridge` leaves its film of a thousandth on the ledge beside the pocket, in both parts.
    // Anything thicker than that is a part running into the other one.
    let both = solid::common(&p.parts[0], &p.parts[1]).unwrap();
    let area = (0..both.t.len()).map(|t| both.cross(t).length() / 2.0).sum::<f64>();
    assert!(both.volume() < 3e-3 && both.volume() * 2.0 < area * 2e-3, "they run into each other: {} over {area}", both.volume());
}

/// Something small in the way near a corner takes that corner off the pocket, or moves a whole side
/// in. A bite round it would look like damage on both parts.
#[test]
fn a_pocket_has_straight_sides() {
    let hollow = block([3.2, 3.55, -6.0], [4.4, 5.0, -0.3]);
    let whole = solid::combine(&block([-20.0, -20.0, -15.0], [20.0, 20.0, 0.0]), &[block([-5.0, -4.0, -1.0], [5.0, 4.0, 20.0])], &[hollow]).unwrap();
    let (_, p) = posted(whole, |c| c.z > 0.01);
    let l = &p.faces[0].outline;
    assert!(p.faces[0].fill.is_some() && l.len() == 1 && l[0].len() <= 5, "{l:?}");
    assert!((0..l[0].len()).all(|i| l[0][i].distance(l[0][(i + 1) % l[0].len()]) > 2.0), "{l:?}");
    for m in &p.parts {
        assert!(m.health().closed() && m.volume() > 0.0);
    }
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-3, "they run into each other");
}

/// On a finely sculpted fold the painted edge goes up and down the triangles. The seam doesn't.
#[test]
fn a_seam_in_a_fine_fold_has_no_teeth() {
    let (s, on) = plated();
    let line = |f: &[f64]| rings(&s.m, &s.nb, f)[0].length;
    // Where both balls meet.
    let z: f64 = (400.0 - 169.0 + 81.0) / 18.0;
    let round = std::f64::consts::TAU * (400.0 - z * z).sqrt();
    let long = line(&s.seam_field(&on, 14));
    assert!(long < round * 1.02 && long > round * 0.95, "{long} mm for {round}");
}

/// A narrow slot reaches down past the seam. All of it goes with the upper part, so the face has
/// to pass below it instead of coming out in it.
#[test]
fn a_face_goes_round_a_deep_fold() {
    let bar = tube(&[(DVec3::Z * -30.0, 12.0), (DVec3::Z * 30.0, 12.0)], 64);
    let slot = tube(&[(DVec3::new(20.0, 0.0, 14.0), 1.5), (DVec3::new(0.0, 0.0, -2.5), 1.5)], 24);
    let s = fine(solid::combine(&bar, &[], &[slot]).unwrap(), 1.2);
    let on = mask(&s, |c| c.z > 0.0 || c.truncate().length() < 11.5 && c.z.abs() < 29.0);
    let (p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    p.parts.iter().for_each(|m| assert_solid(m, "part"));
    near(p.parts.iter().map(|m| m.volume()).sum(), s.m.volume(), s.m.volume() * 1e-6, "volume");
    let face = &p.faces[0].skin;
    // Along the rim a flat triangle can lie on a round surface.
    let open = |c: DVec3| s.tree.winding(&s.m, c) <= 0 && s.tree.nearest(&s.m, c).unwrap().p.distance(c) > 0.02;
    let out = (0..face.t.len()).filter(|&t| open(face.centroid(t))).count();
    assert_eq!(out, 0, "of {} triangles in the open", face.t.len());
    let low = (0..face.v.len()).map(|k| face.v[k].z).fold(f64::INFINITY, f64::min);
    assert!(low < -3.0, "it passes under the slot, lowest at {low}");
}

/// Two blocks pushed into each other: one gives way, and both keep a face to glue.
#[test]
fn overlapping_blocks_fit_after_a_cut() {
    let body = box_mesh(DVec3::splat(0.0), DVec3::splat(30.0));
    let post = box_mesh(DVec3::new(10.0, 10.0, 25.0), DVec3::new(20.0, 20.0, 60.0));
    let s = Surface::new(joined(&[body, post]));
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| t >= 12).collect();
    let (mut p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    assert!(p.faces.is_empty());
    near(shared(&p.parts[0], &p.parts[1]), 500.0, 1e-3, "before");
    seat(&mut p);
    p.parts.iter().for_each(|m| assert_solid(m, "seated"));
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-3, "they still overlap");
    near(p.parts.iter().map(|m| m.volume()).sum(), 27000.0 + 3000.0, 1e-3, "volume");
    let k = Settings::default();
    let b = keyed(&p, &s, &k);
    // Keys that point different ways would lock the parts.
    let j = joints::place(&s.m, &s.tree, &p.faces, &k);
    let n = p.faces[j[0].face].frame.n;
    assert!(j.iter().all(|j| p.faces[j.face].frame.n.dot(n).abs() > 0.99));
    let whole = solid::rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
    near(whole.volume(), 30000.0, 6.0, "whole again");
}

/// A bar through a plate: neither has a corner inside the other, only edges that run through.
#[test]
fn a_bar_through_a_plate_fits_after_a_cut() {
    let plate = box_mesh(DVec3::new(-20.0, -20.0, -3.0), DVec3::new(20.0, 20.0, 3.0));
    let bar = box_mesh(DVec3::new(-5.0, -5.0, -30.0), DVec3::new(5.0, 5.0, 30.0));
    let s = Surface::new(joined(&[plate, bar]));
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| t >= 12).collect();
    let (mut p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    assert!(keymaster_core::seat::overlap(&p));
    seat(&mut p);
    p.parts.iter().for_each(|m| assert_solid(m, "seated"));
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-3, "they still overlap");
    near(p.parts.iter().map(|m| m.volume()).sum(), 9600.0 + 6000.0 - 600.0, 1e-3, "volume");
}

/// A second block of the body stands in the middle of the cut face. The part makes room for it,
/// and no key may stand where that was.
#[test]
fn no_key_stands_where_a_part_gave_way() {
    let bar = box_mesh(DVec3::new(-20.0, -20.0, -30.0), DVec3::new(20.0, 20.0, 30.0));
    let post = box_mesh(DVec3::new(-9.0, -9.0, -12.0), DVec3::new(19.0, 9.0, 12.0));
    let s = fine(joined(&[bar, post]), 4.0);
    let post: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.t[t].iter().all(|&k| s.m.v[k as usize].z.abs() < 12.1 && s.m.v[k as usize].truncate().abs().max_element() < 19.1)).collect();
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| !post[t] && s.m.centroid(t).z < 0.0).collect();
    let (mut p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    assert_eq!(p.parts.len(), 2);
    seat(&mut p);
    assert!(shared(&p.parts[0], &p.parts[1]) < 1e-2, "they still overlap");
    let b = keyed(&p, &s, &Settings::default());
    for m in &b.parts {
        assert_solid(m, "keyed");
        assert_eq!(m.shells(&m.neighbors()).1, 1, "nothing is loose");
    }
    assert!(shared(&b.parts[0], &b.parts[1]) < 1e-2, "a key stands in the other part");
}

/// Blocks that only touch, or overlap by a hair, are left alone.
#[test]
fn a_hair_of_overlap_is_left_alone() {
    let s = Surface::new(joined(&[
        box_mesh(DVec3::splat(0.0), DVec3::splat(30.0)),
        box_mesh(DVec3::new(10.0, 10.0, 29.95), DVec3::new(20.0, 20.0, 60.0)),
    ]));
    let on: Vec<bool> = (0..s.m.t.len()).map(|t| t >= 12).collect();
    let (mut p, _) = cut_painted(&s, &s.seam_field(&on, 14)).unwrap();
    seat(&mut p);
    assert!(p.faces.is_empty());
}

/// Where only half of a face has room, a pocket ends in the middle of it with a step. Next to a spot
/// where the same parts already sit in each other that one is left out, and on its own it stays.
#[test]
fn no_half_pocket_beside_a_whole_one() {
    let body = block([-20.0, -20.0, -15.0], [20.0, 20.0, 0.0]);
    let (post, plate, over) = (block([-5.0, -4.0, -1.0], [5.0, 4.0, 9.0]), block([8.0, -6.0, -1.0], [12.0, 6.0, 9.0]), block([-5.0, -6.0, 8.0], [12.0, 6.0, 20.0]));
    // Below one end of the plate the body is hollow.
    let hollow = block([6.0, 1.5, -6.0], [14.0, 12.0, -0.6]);
    let sunk = |legs: &[TriMesh]| {
        let whole = solid::combine(&solid::combine(&body, legs, &[]).unwrap(), &[], std::slice::from_ref(&hollow)).unwrap();
        let (_, p) = posted(whole, |c| c.z > 0.01);
        assert!(p.parts.len() == 2 && shared(&p.parts[0], &p.parts[1]) < 1e-3, "they run into each other");
        let mut l: Vec<(bool, bool)> = p.faces.iter().map(|f| (f.frame.at(f.outline[0][0], 0.0).x > 7.0, f.fill.is_some())).collect();
        l.sort();
        l
    };
    assert_eq!(sunk(&[post, plate.clone(), over]), [(false, true), (true, false)]);
    assert_eq!(sunk(&[plate]), [(true, true)]);
}
