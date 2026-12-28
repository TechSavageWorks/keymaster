//! Parts that are sunk into each other: one gives way, so they fit together with a face to glue.
//!
//! Figures are often made of closed shells pushed into each other. Take one of them off and there
//! may be nothing to cut, but both solids still claim the same room, so the prints would never go
//! together.

use crate::bvh::Bvh;
use crate::cap::Frame;
use crate::cut::{CutFace, Pieces};
use crate::mesh::TriMesh;
use crate::recess::rims;
use crate::shells::tolerance;
use crate::solid;
use glam::DVec3;
use rayon::prelude::*;

/// Contact areas smaller than this share of the largest are left without a face of their own.
const SLIVER: f64 = 0.02;
/// A part that loses more than this share of itself is too far in: the other one makes room.
const DEEP: f64 = 0.4;

/// Lets parts on different sides of a cut that run through each other fit together. The part taken
/// off gets the shape of the other pressed into it; one that sits deep in the other leaves its own
/// shape there instead. Each contact becomes a cut face, so it can hold keys.
pub fn seat(p: &mut Pieces) {
    let n = p.parts.len();
    if n < 2 || p.positive.len() != n {
        return;
    }
    let boxes: Vec<_> = p.parts.iter().map(|m| m.bounds()).collect();
    let mut trees: Vec<Option<Bvh>> = (0..n).map(|_| None).collect();
    for a in (0..n).filter(|&i| p.positive[i]).collect::<Vec<_>>() {
        for b in (0..n).filter(|&i| !p.positive[i]).collect::<Vec<_>>() {
            if !boxes[a].overlaps(&boxes[b]) {
                continue;
            }
            for i in [a, b] {
                trees[i].get_or_insert_with(|| Bvh::new(&p.parts[i]));
            }
            let (ta, tb) = (trees[a].as_ref().unwrap(), trees[b].as_ref().unwrap());
            let (ma, mb) = (&p.parts[a], &p.parts[b]);
            if !sunk(ma, mb, tb) && !sunk(mb, ma, ta) {
                continue;
            }
            // The smaller side is quicker to measure, and says how much is in the way.
            let old: Vec<&TriMesh> = p.faces.iter().filter(|f| f.a == a && f.b == b).map(|f| &f.skin).collect();
            let own = solid::unite(ma).map_or(ma.volume(), |m| m.volume());
            let first = give(ma, mb, tb, &old).filter(|m| m.0.volume() > own * (1.0 - DEEP));
            let (mesh, skins, gave, kept) = match first {
                Some((m, s)) => (m, s, a, b),
                None => match give(mb, ma, ta, &old) {
                    Some((m, s)) => (m, s, b, a),
                    None => {
                        p.warnings.push("Two parts still overlap where they touch. Merge shells first, then cut.".into());
                        continue;
                    }
                },
            };
            p.parts[gave] = mesh;
            trees[gave] = None;
            // Both parts go together in one direction, that of the keys already there if any.
            let n = p
                .faces
                .iter()
                .filter(|f| f.a.min(f.b) == a.min(b) && f.a.max(f.b) == a.max(b))
                .max_by(|f, g| area(&f.skin).total_cmp(&area(&g.skin)))
                .map(|f| if f.a == gave { f.frame.n } else { -f.frame.n })
                .unwrap_or_else(|| into(&skins));
            p.faces.extend(skins.into_iter().filter_map(|s| face(s, n, gave, kept)));
        }
    }
}

/// Whether parts on different sides of a cut run through each other, so that one has to give way.
pub fn overlap(p: &Pieces) -> bool {
    let trees: Vec<Bvh> = p.parts.iter().map(Bvh::new).collect();
    let sides = |a: usize| (0..p.parts.len()).filter(move |&b| p.positive[a] != p.positive[b]);
    (0..p.parts.len()).any(|a| sides(a).any(|b| p.parts[a].bounds().overlaps(&p.parts[b].bounds()) && sunk(&p.parts[a], &p.parts[b], &trees[b])))
}

/// Parts that overlap by no more than this fit as they are, with a little sanding.
const SNUG: f64 = 0.1;

/// Whether a corner of `a` lies inside `b`, and not just under its surface.
fn sunk(a: &TriMesh, b: &TriMesh, tb: &Bvh) -> bool {
    let (room, tol) = (b.bounds(), tolerance(&a.bounds().union(b.bounds())).max(SNUG));
    let within = |p: &DVec3| p.cmpge(room.min).all() && p.cmple(room.max).all();
    a.v.par_iter().any(|p| within(p) && tb.winding(b, *p) > 0 && !tb.within(b, *p, tol))
}

/// `a` without the room `b` takes, and the surfaces where they meet now, facing out of `a`. None
/// when that breaks it.
fn give(a: &TriMesh, b: &TriMesh, tb: &Bvh, old: &[&TriMesh]) -> Option<(TriMesh, Vec<TriMesh>)> {
    let mesh = solid::combine(a, &[], std::slice::from_ref(b)).ok()?;
    let mesh = largest(mesh)?;
    if !mesh.health().closed() || mesh.volume() <= 0.0 {
        return None;
    }
    let eps = tolerance(&mesh.bounds()) * 0.05;
    let old: Vec<(&TriMesh, Bvh)> = old.iter().map(|m| (*m, Bvh::new(m))).collect();
    let on: Vec<usize> = (0..mesh.t.len())
        .into_par_iter()
        .filter(|&t| {
            let (c, n) = (mesh.centroid(t), mesh.normal(t));
            tb.nearest(b, c).is_some_and(|h| h.p.distance(c) < eps && b.normal(h.tri).dot(n) < -0.9)
                && !old.iter().any(|(m, t)| t.within(m, c, eps))
        })
        .collect();
    let skin = mesh.subset(on);
    let (label, n) = skin.shells(&skin.neighbors());
    let mut tris = vec![Vec::new(); n];
    label.iter().enumerate().for_each(|(t, l)| tris[*l as usize].push(t));
    let area = |l: &[usize]| l.iter().map(|&t| skin.cross(t).length()).sum::<f64>();
    let most = tris.iter().map(|l| area(l)).fold(0.0, f64::max);
    Some((mesh, tris.iter().filter(|l| area(l) > most * SLIVER).map(|l| skin.subset(l.iter().copied())).collect()))
}

/// Drops the crumbs a part falls into. None when it falls apart for real.
fn largest(m: TriMesh) -> Option<TriMesh> {
    /// Share of the part that may go.
    const CRUMB: f64 = 0.01;
    let (label, n) = m.shells(&m.neighbors());
    if n < 2 {
        return Some(m);
    }
    let mut size = vec![0.0; n];
    for (t, l) in label.iter().enumerate() {
        let [a, b, c] = m.tri(t);
        size[*l as usize] += a.dot(b.cross(c)) / 6.0;
    }
    let total: f64 = size.iter().sum();
    let most = size.iter().copied().fold(0.0, f64::max);
    if size.iter().any(|s| *s > total * CRUMB && *s < most) {
        return None;
    }
    // Hollows have a volume below zero and belong to what is left.
    Some(m.subset((0..m.t.len()).filter(|&t| size[label[t] as usize] == most || size[label[t] as usize] < 0.0)))
}

fn area(m: &TriMesh) -> f64 {
    (0..m.t.len()).map(|t| m.cross(t).length() / 2.0).sum()
}

/// Share of a surface that faces a direction.
fn facing(m: &TriMesh, n: DVec3) -> f64 {
    (0..m.t.len()).filter(|&t| m.normal(t).dot(n) > 0.0).map(|t| m.cross(t).length() / 2.0).sum::<f64>() / area(m).max(1e-300)
}

/// The direction a part goes in, from the surfaces it touches with: most of them face there, and
/// little is in the way.
fn into(skins: &[TriMesh]) -> DVec3 {
    const TRIES: usize = 600;
    /// How much worse a surface in the way is than one that only doesn't face there.
    const HOOKED: f64 = 20.0;
    let all: Vec<DVec3> = skins.iter().flat_map(|m| (0..m.t.len()).map(|t| m.cross(t))).collect();
    let turn = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    let ball = (0..TRIES).map(|i| {
        let z = 1.0 - (2 * i + 1) as f64 / TRIES as f64;
        let (r, a) = ((1.0 - z * z).sqrt(), turn * i as f64);
        DVec3::new(r * a.cos(), r * a.sin(), z)
    });
    let mean = all.iter().sum::<DVec3>().normalize_or(DVec3::Z);
    let good = |d: DVec3| all.iter().map(|n| n.dot(d)).map(|x| if x < 0.0 { x * HOOKED } else { x }).sum::<f64>();
    let tries: Vec<DVec3> = std::iter::once(mean).chain(ball).collect();
    tries.into_par_iter().map(|d| (good(d), d)).max_by(|a, b| a.0.total_cmp(&b.0)).unwrap().1
}

/// A contact as a cut face, with keys along `way` where it faces there.
pub(crate) fn face(skin: TriMesh, way: DVec3, a: usize, b: usize) -> Option<CutFace> {
    let own = (0..skin.t.len()).map(|t| skin.cross(t)).sum::<DVec3>().normalize_or_zero();
    let keys = own.dot(way) > 0.5 && facing(&skin, way) > 0.85;
    let n = if keys { way } else { own };
    let mut loops = rims(&skin);
    let length = |l: &[u32]| (0..l.len()).map(|i| skin.v[l[i] as usize].distance(skin.v[l[(i + 1) % l.len()] as usize])).sum::<f64>();
    loops.sort_by(|x, y| length(y).total_cmp(&length(x)));
    let outer = loops.first().filter(|_| n != DVec3::ZERO)?;
    let c = outer.iter().map(|&k| skin.v[k as usize]).sum::<DVec3>() / outer.len() as f64;
    let frame = Frame::new(c, n);
    let outline = loops.iter().map(|l| l.iter().map(|&k| frame.to_2d(skin.v[k as usize])).collect()).collect();
    Some(CutFace { frame, outline, skin, a, b, flat: false, keys, fill: None })
}
