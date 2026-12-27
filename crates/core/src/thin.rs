//! Places too thin to print.

use crate::bvh::Bvh;
use crate::cut::CutFace;
use crate::mesh::{TriMesh, NONE};
use crate::shells::tolerance;
use glam::DVec3;
use rayon::prelude::*;
use std::collections::BTreeMap;

/// How closely the far side has to face the other way. A sharp edge gets thin too, but it only
/// prints a little rounder; a wall may not print at all.
const FACING: f64 = 0.85;

/// Spots spread over a triangle, no further apart than about `step`.
fn spots(t: [DVec3; 3], step: f64) -> impl Iterator<Item = DVec3> {
    let [a, b, c] = t;
    let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
    let k = ((longest / step).ceil() as usize).clamp(1, 24);
    (0..k).flat_map(move |i| {
        (0..k - i).map(move |j| {
            let (u, v) = ((i as f64 + 1.0 / 3.0) / k as f64, (j as f64 + 1.0 / 3.0) / k as f64);
            a + (b - a) * u + (c - a) * v
        })
    })
}

/// Way from a spot on the surface, or on a cut, along `d` to the open, where that is less than
/// `limit` and the far side is a wall's other face, and the triangle there.
fn wall(m: &TriMesh, tree: &Bvh, p: DVec3, d: DVec3, limit: f64, tol: f64) -> Option<(f64, usize)> {
    let h = tree.ray(m, p, d, 1e-5, limit)?;
    // Only where something is close is it worth asking whether that is the outside: shells may
    // overlap, and files often hold the same face twice.
    let t = tree.way_out(m, p + d * 1e-5, d, tol).filter(|t| *t < limit)?.max(h.t);
    let far = tree.ray(m, p, d, t - 1e-4, t + 1e-3)?;
    (t > tol && m.normal(far.tri).dot(d) > FACING).then_some((t, far.tri))
}

/// Where a thin wall is measured: straight across from one of its faces to the other.
#[derive(Clone, Copy, Debug)]
pub struct Across {
    pub from: DVec3,
    pub to: DVec3,
}

impl Across {
    pub fn thick(&self) -> f64 {
        self.from.distance(self.to)
    }
}

pub struct Thin {
    /// Triangles on walls thinner than asked for.
    pub on: Vec<bool>,
    /// Their area, mm².
    pub area: f64,
    /// Where every one of these walls is thinnest, the largest wall first.
    pub walls: Vec<Across>,
    /// Area of what is as thin but no wall: detail that sits low on something solid, and tips, mm².
    pub detail: f64,
}

impl Thin {
    /// Whether there is enough of it to tell anyone.
    pub fn any(&self) -> bool {
        self.area > ENOUGH
    }

    /// The thinnest of the walls.
    pub fn least(&self) -> Option<Across> {
        self.walls.iter().copied().min_by(|a, b| a.thick().total_cmp(&b.thick()))
    }

    /// Whether some detail is thinner than asked for, but no wall is.
    pub fn only_detail(&self) -> bool {
        !self.any() && self.detail > ENOUGH
    }
}

/// Less than this isn't worth telling, mm².
const ENOUGH: f64 = 1.0;

/// How much of one wall has to be thin, as many times the limit squared. The tip of a horn or a
/// spike has less: it is thin because it ends there.
const TIP: f64 = 20.0;

/// How far a thin wall may stand out of something solid, as many times its own thickness, and
/// still count as raised detail: an emblem or a rivet can't break off, it only prints a bit softer.
const LOW: f64 = 2.0;

/// How far the middle of a wall `thick` along `d` is from something solid, up to `most`.
fn stands(m: &TriMesh, tree: &Bvh, p: DVec3, d: DVec3, thick: f64, limit: f64, most: f64, tol: f64) -> f64 {
    const WAYS: usize = 12;
    let (mid, x) = (p + d * (thick / 2.0), d.any_orthonormal_vector());
    let y = d.cross(x);
    let step = thick / 4.0;
    let mut near = most;
    for k in 0..WAYS {
        let (sin, cos) = (k as f64 / WAYS as f64 * std::f64::consts::TAU).sin_cos();
        let way = x * cos + y * sin;
        for i in 1.. {
            let far = step * i as f64;
            if far >= near {
                break;
            }
            let q = mid + way * far;
            if tree.winding(m, q) <= 0 {
                break;
            }
            let there = |d| tree.way_out(m, q, d, tol).unwrap_or(f64::INFINITY);
            if there(d) + there(-d) > limit * 1.5 {
                near = far;
            }
        }
    }
    near
}

/// The wall at a spot `p` of triangle `t`, where it is thinner than `limit`.
pub fn across(m: &TriMesh, tree: &Bvh, t: usize, p: DVec3, limit: f64) -> Option<Across> {
    let d = -m.normal(t);
    wall(m, tree, p, d, limit, tolerance(&m.bounds())).map(|w| Across { from: p, to: p + d * w.0 })
}

/// Finds walls thinner than `limit`.
pub fn thin(m: &TriMesh, tree: &Bvh, limit: f64) -> Thin {
    /// Spots looked at to tell a wall from raised detail, and how many of them have to stand high.
    const LOOKS: usize = 24;
    const MANY: f64 = 0.15;
    let tol = tolerance(&m.bounds());
    // For every triangle its thin area, and the thin spots on it with their thickness.
    type Spots = Vec<(DVec3, f64, usize)>;
    let found: Vec<(f64, Spots)> = (0..m.t.len())
        .into_par_iter()
        .map(|t| {
            let n = m.normal(t);
            let mut all = 0;
            let mut l: Spots = Vec::new();
            for p in spots(m.tri(t), limit.max(0.2) * 2.0) {
                all += 1;
                // A face buried in another shell is no wall.
                if let Some((w, far)) = wall(m, tree, p, -n, limit, tol).filter(|_| tree.winding(m, p + n * (tol + 1e-4)) <= 0) {
                    l.push((p, w, far));
                }
            }
            (m.cross(t).length() / 2.0 * l.len() as f64 / all as f64, l)
        })
        .collect();
    let hit = |t: usize| found[t].0 > 0.0;
    // Triangles beside each other and across from each other are one wall.
    let mut root: Vec<u32> = (0..m.t.len() as u32).collect();
    fn top(root: &mut [u32], mut i: u32) -> u32 {
        while root[i as usize] != i {
            root[i as usize] = root[root[i as usize] as usize];
            i = root[i as usize];
        }
        i
    }
    let nb = m.neighbors();
    for t in (0..m.t.len()).filter(|&t| hit(t)) {
        let beside = nb[t].iter().filter(|&&o| o != NONE).map(|&o| o as usize);
        for o in beside.chain(found[t].1.iter().map(|s| s.2)).filter(|&o| hit(o)) {
            let (a, b) = (top(&mut root, t as u32), top(&mut root, o as u32));
            root[a.max(b) as usize] = a.min(b);
        }
    }
    let mut groups: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for t in (0..m.t.len()).filter(|&t| hit(t)) {
        groups.entry(top(&mut root, t as u32)).or_default().push(t);
    }
    let groups: Vec<(f64, Vec<usize>, Option<Across>)> = groups
        .into_par_iter()
        .map(|(_, own)| {
            let area: f64 = own.iter().map(|&t| found[t].0).sum();
            if area < TIP * limit * limit {
                return (area, own, None);
            }
            // Every spot stands for the same share of its triangle.
            let mut l: Vec<(DVec3, DVec3, f64, f64)> =
                own.iter().flat_map(|&t| found[t].1.iter().map(move |s| (s.0, t, s.1))).map(|(p, t, w)| (p, -m.normal(t), w, found[t].0 / found[t].1.len() as f64)).collect();
            let each = l.len().div_ceil(LOOKS);
            let (mut high, mut all) = (0.0, 0.0);
            for (p, d, w, a) in l.iter().step_by(each) {
                all += a;
                if stands(m, tree, *p, *d, *w, limit, w * LOW * 1.01, tol) > w * LOW {
                    high += a;
                }
            }
            if high < all * MANY {
                return (area, own, None);
            }
            // The thinnest, leaving out what is too small to matter.
            l.sort_by(|a, b| a.2.total_cmp(&b.2));
            let mut sum = 0.0;
            let first = l.iter().position(|s| (sum += s.3, sum >= area * 0.1).1).unwrap_or(l.len() - 1);
            // Of what is as thin, the spot farthest from anything solid: there both sides can be seen.
            let as_thin = l[first..].iter().take_while(|s| s.2 <= l[first].2 * 1.03).count();
            let s = l[first..first + as_thin]
                .iter()
                .step_by(as_thin.div_ceil(LOOKS))
                .map(|s| (stands(m, tree, s.0, s.1, s.2, limit, s.2 * 40.0, tol), s))
                .max_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap()
                .1;
            (area, own, Some(Across { from: s.0, to: s.0 + s.1 * s.2 }))
        })
        .collect();
    let mut on = vec![false; m.t.len()];
    let mut out = Thin { on: Vec::new(), area: 0.0, walls: Vec::new(), detail: 0.0 };
    let mut walls: Vec<(f64, Across)> = Vec::new();
    for (area, own, across) in groups {
        match across {
            Some(a) => {
                out.area += area;
                walls.push((area, a));
                own.into_iter().filter(|&t| found[t].0 > m.cross(t).length() * 0.2).for_each(|t| on[t] = true);
            }
            None => out.detail += area,
        }
    }
    walls.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.walls = walls.into_iter().map(|w| w.1).collect();
    out.on = on;
    out
}

/// Thickness of a layer thinner than `limit` that a cut would leave along one of its faces.
/// `skin` is the solid before it was cut.
pub fn layer(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], limit: f64) -> Option<f64> {
    let tol = tolerance(&skin.bounds());
    faces
        .par_iter()
        .filter_map(|f| {
            let m = &f.skin;
            let total: f64 = (0..m.t.len()).map(|t| m.cross(t).length() / 2.0).sum();
            let step = (total.sqrt() / 40.0).max(limit * 0.5);
            let mut walls: Vec<(f64, f64)> = Vec::new();
            for t in 0..m.t.len() {
                let n = m.normal(t);
                let l: Vec<DVec3> = spots(m.tri(t), step).collect();
                let each = m.cross(t).length() / 2.0 / l.len() as f64;
                walls.extend(l.into_iter().filter_map(|p| {
                    let w = [n, -n].into_iter().filter_map(|d| wall(skin, tree, p, d, limit, tol)).map(|w| w.0).reduce(f64::min)?;
                    Some((w, each))
                }));
            }
            let area: f64 = walls.iter().map(|w| w.1).sum();
            // Most cuts through a curved shape graze the skin somewhere. That only leaves an edge.
            if area < (total * 0.25).max(1.0) {
                return None;
            }
            walls.sort_by(|a, b| a.0.total_cmp(&b.0));
            Some(walls[walls.len() / 2].0)
        })
        .reduce_with(f64::min)
}
