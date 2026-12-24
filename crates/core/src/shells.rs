//! Models built from several closed shells: which ones touch, and how firmly.
//!
//! Figures are often made of separate blocks pushed into each other. To the person it is one
//! model, so a cut has to know which shells belong together.

use crate::bvh::Bvh;
use crate::mesh::{Aabb, TriMesh};
use rayon::prelude::*;

/// The shells of a mesh and the places where they touch.
#[derive(Debug, Default)]
pub struct Shells {
    /// Shell of each triangle.
    pub label: Vec<u32>,
    pub count: usize,
    /// Pairs of shells that touch, with the size of the place where they do.
    pub links: Vec<(u32, u32, f64)>,
}

/// Solids closer than this count as touching. Blocks that only rest against each other are
/// rarely exact in files that store single precision.
pub fn tolerance(b: &Aabb) -> f64 {
    (b.size().max_element() * 2e-4).clamp(0.002, 0.05)
}

impl Shells {
    pub fn new(m: &TriMesh, nb: &[[u32; 3]]) -> Shells {
        let (label, count) = m.shells(nb);
        if count < 2 {
            return Shells { label, count, links: vec![] };
        }
        let mut tris: Vec<Vec<[u32; 3]>> = vec![Vec::new(); count];
        for (t, &l) in m.t.iter().zip(&label) {
            tris[l as usize].push(*t);
        }
        let shells: Vec<(TriMesh, Bvh, Aabb)> = tris
            .into_par_iter()
            .map(|t| {
                let s = TriMesh::from_shared(&m.v, t);
                let (tree, b) = (Bvh::new(&s), s.bounds());
                (s, tree, b)
            })
            .collect();
        let tol = tolerance(&m.bounds());
        let links = (0..count)
            .into_par_iter()
            .flat_map_iter(|i| {
                let shells = &shells;
                let (a, ta, ba) = &shells[i];
                let near = ba.grown(tol);
                (i + 1..count).filter_map(move |j| {
                    let (b, tb, bb) = &shells[j];
                    near.overlaps(bb).then(|| contact(a, ta, b, tb, tol).map(|w| (i as u32, j as u32, w)))?
                })
            })
            .collect();
        Shells { label, count, links }
    }
}

/// Size of the place where two solids touch or overlap, or `None` when they don't.
pub fn contact(a: &TriMesh, ta: &Bvh, b: &TriMesh, tb: &Bvh, tol: f64) -> Option<f64> {
    let (ba, bb) = (a.bounds(), b.bounds());
    let (ga, gb) = (ba.grown(tol), bb.grown(tol));
    if !ga.overlaps(&gb) {
        return None;
    }
    let shared = Aabb { min: ga.min.max(gb.min), max: ga.max.min(gb.max) };
    let place = meet(a, b, tb, &shared, tol).union(meet(b, a, ta, &shared, tol));
    if !place.is_empty() {
        return Some(place.size().length().max(tol));
    }
    // Nothing crosses, so one is wholly inside the other or they are apart.
    if tb.winding(b, a.v[0]) > 0 {
        return Some(ba.size().length());
    }
    (ta.winding(a, b.v[0]) > 0).then(|| bb.size().length())
}

/// Where the edges of `m` run through or along the surface of `o`.
fn meet(m: &TriMesh, o: &TriMesh, to: &Bvh, shared: &Aabb, tol: f64) -> Aabb {
    const PLENTY: usize = 20_000;
    let edges: Vec<(u32, u32)> = m
        .t
        .par_iter()
        .flat_map_iter(|t| (0..3).map(move |k| (t[k], t[(k + 1) % 3])))
        // Every edge of a closed mesh is there once each way.
        .filter(|&(a, b)| a < b)
        .filter(|&(a, b)| {
            let (p, q) = (m.v[a as usize], m.v[b as usize]);
            p.min(q).cmple(shared.max).all() && p.max(q).cmpge(shared.min).all()
        })
        .collect();
    let look = |step: usize| {
        edges
            .par_iter()
            .step_by(step)
            .map(|&(a, b)| {
                let (p, q) = (m.v[a as usize], m.v[b as usize]);
                let mut at = Aabb::EMPTY;
                if let Some(h) = to.ray(o, p, q - p, 0.0, 1.0) {
                    at.add(h.p);
                    if let Some(h) = to.ray(o, q, p - q, 0.0, 1.0) {
                        at.add(h.p);
                    }
                }
                // Resting against it: only the stretch both boxes share can.
                if let Some((from, till)) = shared.clip(p, q) {
                    let n = if from.distance(till) > tol * 4.0 { 4 } else { 0 };
                    for i in 0..=n {
                        let s = if n == 0 { from } else { from.lerp(till, i as f64 / n as f64) };
                        if to.within(o, s, tol) {
                            at.add(s);
                        }
                    }
                }
                at
            })
            .reduce(|| Aabb::EMPTY, Aabb::union)
    };
    // On dense sculpts a sample shows how large the place is.
    let step = edges.len().div_ceil(PLENTY).max(1);
    let some = look(step);
    if some.is_empty() && step > 1 { look(1) } else { some }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::box_mesh;
    use glam::DVec3;

    fn touch(a: &TriMesh, b: &TriMesh) -> Option<f64> {
        contact(a, &Bvh::new(a), b, &Bvh::new(b), 0.01)
    }

    #[test]
    fn overlapping_resting_and_enclosed_solids_touch() {
        let v = DVec3::new;
        let a = box_mesh(v(0., 0., 0.), v(10., 10., 10.));
        assert!(touch(&a, &box_mesh(v(8., 2., 2.), v(20., 5., 5.))).is_some(), "pushed in");
        assert!(touch(&a, &box_mesh(v(10., 2., 2.), v(20., 5., 5.))).is_some(), "resting against");
        assert!(touch(&a, &box_mesh(v(3., 3., 3.), v(5., 5., 5.))).is_some(), "enclosed");
        assert!(touch(&a, &box_mesh(v(10.2, 2., 2.), v(20., 5., 5.))).is_none(), "apart");
        // Two bars laid across each other: no corner of one is near the other.
        let across = touch(&box_mesh(v(-20., 0., 0.), v(20., 2., 2.)), &box_mesh(v(0., -20., 2.), v(2., 20., 4.)));
        assert!(across.is_some_and(|w| w < 4.0), "{across:?}");
    }
}
