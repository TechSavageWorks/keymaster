//! What was found on the whole model, kept for every piece cut from it.
//!
//! What a click takes is weighed against the rest of the model: how large it is, how narrow its
//! joint is next to others. On what is left after a cut those weights come out differently, and a leg
//! that came off at the hip a moment ago would bring half the hip along once the other leg was gone.
//! So the whole model is read once, and a click on a piece of it asks what the same spot took there.

use crate::mesh::NONE;
use crate::picks::Picks;
use crate::select::Surface;
use crate::shells::tolerance;
use glam::{DAffine3, DVec3};
use rayon::prelude::*;
use std::sync::Arc;

/// A model as it was before the first cut, and everything a click could take there.
pub struct Root {
    pub s: Arc<Surface>,
    pub picks: Arc<Picks>,
    /// Triangles each joint takes off, as from `Natural::triangles`.
    pub joints: Arc<Vec<Vec<u32>>>,
}

/// The model a piece was cut from, and how the piece was moved or resized since.
#[derive(Clone)]
pub struct Origin {
    pub root: Arc<Root>,
    /// From the piece to the model.
    pub to: DAffine3,
    /// This close to the model's surface a spot lies on it, mm.
    near: f64,
}

/// Something the model had that is still there on the piece, whole, along with the rest of the
/// border around it.
pub(crate) struct Still {
    /// Which of the model's picks.
    pub was: usize,
    /// Its triangles on the piece.
    pub on: Vec<bool>,
}

/// This share of the border has to be there still, or the cut went through it.
const BORDER: f64 = 0.9;
/// This much is enough for something that is there as a whole.
const PART: f64 = 0.15;
const WHOLE: f64 = 0.95;
/// At least this share of the piece has to be left without it.
const REST: f64 = 0.03;

impl Origin {
    pub fn new(root: Arc<Root>) -> Origin {
        Origin { near: tolerance(&root.s.m.bounds()), root, to: DAffine3::IDENTITY }
    }

    /// The same for the piece after it was moved by `m`.
    pub fn transformed(&self, m: &DAffine3) -> Origin {
        Origin { to: self.to * m.inverse(), ..self.clone() }
    }

    /// Whether these are two pieces of one model that still lie as they did there.
    pub fn same(&self, o: &Origin) -> bool {
        Arc::ptr_eq(&self.root, &o.root) && self.to.abs_diff_eq(o.to, 1e-6)
    }

    /// The spot of the model that a spot of the piece is, `n` pointing out of it. `None` where the
    /// piece has a surface of its own: on the face of a cut.
    pub fn spot(&self, p: DVec3, n: DVec3) -> Option<(DVec3, DVec3, usize)> {
        let s = &self.root.s;
        let (p, n) = (self.to.transform_point3(p), self.to.transform_vector3(n).normalize_or(n));
        let h = s.tree.nearest_within(&s.m, p, self.near)?;
        let on = s.m.normal(h.tri);
        (on.dot(n) > 0.9).then_some((h.p, on, h.tri))
    }

    /// The same for a spot on a triangle of the piece. A needle points anywhere, so where it lies
    /// has to do.
    pub fn spot_on(&self, s: &Surface, p: DVec3, t: usize) -> Option<(DVec3, DVec3, usize)> {
        self.spot(p, s.m.normal(t)).or_else(|| {
            let root = &self.root.s;
            let size = self.to.matrix3.determinant().abs().cbrt().max(1e-12);
            let [a, b, c] = s.m.tri(t);
            let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
            let thin = s.m.cross(t).length() * size < long * self.near;
            let h = root.tree.nearest_within(&root.m, self.to.transform_point3(p), self.near).filter(|_| thin)?;
            Some((h.p, root.m.normal(h.tri), h.tri))
        })
    }

    /// What of the model's picks is still there on a piece.
    pub(crate) fn still(&self, s: &Surface) -> Vec<Still> {
        let root = &self.root;
        let count = s.m.t.len();
        let size = self.to.matrix3.determinant().abs().cbrt().max(1e-12);
        let from: Vec<u32> = (0..count).into_par_iter().map(|t| self.spot_on(s, s.m.centroid(t), t).map_or(NONE, |h| h.2 as u32)).collect();
        let area: Vec<f64> = (0..count).into_par_iter().map(|t| s.m.cross(t).length() / 2.0).collect();
        let all: f64 = area.iter().sum();
        // Surface of the piece's own, each connected stretch of it.
        let mut own = vec![NONE; count];
        let mut stretches: Vec<Vec<u32>> = Vec::new();
        for t in 0..count {
            if from[t] != NONE || own[t] != NONE {
                continue;
            }
            own[t] = stretches.len() as u32;
            let (mut l, mut i) = (vec![t as u32], 0);
            while i < l.len() {
                for &o in s.nb[l[i] as usize].iter().filter(|o| **o != NONE) {
                    if from[o as usize] == NONE && own[o as usize] == NONE {
                        own[o as usize] = stretches.len() as u32;
                        l.push(o);
                    }
                }
                i += 1;
            }
            stretches.push(l);
        }
        let long = |m: &crate::mesh::TriMesh, t: usize, k: usize| m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize]);
        // Every edge once.
        let border = |s: &Surface, on: &[bool], old: &dyn Fn(usize) -> bool| -> f64 {
            let mut sum = 0.0;
            for t in 0..s.m.t.len() {
                for (k, &o) in s.nb[t].iter().enumerate() {
                    if o != NONE && (o as usize) > t && on[t] != on[o as usize] && old(t) && old(o as usize) {
                        sum += long(&s.m, t, k);
                    }
                }
            }
            sum
        };
        let full: f64 = (0..root.s.m.t.len()).map(|t| root.s.m.cross(t).length() / 2.0).sum();
        (0..root.picks.all().len())
            .into_par_iter()
            .filter_map(|was| {
                let pick = &root.picks.all()[was];
                let mut there = vec![false; root.s.m.t.len()];
                match pick.neck {
                    Some(k) => root.joints[k].iter().for_each(|&t| there[t as usize] = true),
                    None => there = root.picks.triangles(&root.s, was),
                }
                let mut on: Vec<bool> = from.iter().map(|&f| f != NONE && there[f as usize]).collect();
                let share = |on: &[bool]| on.iter().zip(&area).filter(|(on, _)| **on).map(|(_, a)| a).sum::<f64>() / all.max(1e-300);
                if !(1e-4..1.0 - 1e-4).contains(&share(&on)) {
                    return None;
                }
                // A new face goes with what most of its rim is on.
                for l in &stretches {
                    let mut sum = [0.0; 2];
                    for &t in l {
                        for (k, &o) in s.nb[t as usize].iter().enumerate() {
                            if o != NONE && from[o as usize] != NONE {
                                sum[on[o as usize] as usize] += long(&s.m, t as usize, k);
                            }
                        }
                    }
                    if sum[1] > sum[0] {
                        l.iter().for_each(|&t| on[t as usize] = true);
                    }
                }
                if share(&on) > 1.0 - REST {
                    return None;
                }
                // A joint's triangles reach across it, so its border says little. Whether the joint is
                // still there is asked elsewhere.
                if pick.neck.is_none() {
                    let was = border(&root.s, &there, &|_| true);
                    let now = border(s, &on, &|t| from[t] != NONE) * size;
                    // With a neighbor gone, a thing that is all there has less of a border, and is
                    // still that thing.
                    let all_there = share(&on) * all * size * size > pick.share * full * WHOLE;
                    if now < was * BORDER && !(all_there && now > was * PART) || was == 0.0 && !all_there {
                        return None;
                    }
                }
                Some(Still { was, on })
            })
            .collect()
    }
}
