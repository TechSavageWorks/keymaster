//! Places too thin to print.

use crate::bvh::Bvh;
use crate::cut::CutFace;
use crate::mesh::TriMesh;
use crate::shells::tolerance;
use glam::DVec3;
use rayon::prelude::*;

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
/// `limit` and the far side is a wall's other face.
fn wall(m: &TriMesh, tree: &Bvh, p: DVec3, d: DVec3, limit: f64, tol: f64) -> Option<f64> {
    let h = tree.ray(m, p, d, 1e-5, limit)?;
    // Only where something is close is it worth asking whether that is the outside: shells may
    // overlap, and files often hold the same face twice.
    let t = tree.way_out(m, p + d * 1e-5, d, tol).filter(|t| *t < limit)?.max(h.t);
    let far = tree.ray(m, p, d, t - 1e-4, t + 1e-3)?;
    (t > tol && m.normal(far.tri).dot(d) > FACING).then_some(t)
}

pub struct Thin {
    /// Triangles on walls thinner than asked for.
    pub on: Vec<bool>,
    /// Their area, mm².
    pub area: f64,
    /// The thinnest wall found, leaving out what is too small to matter.
    pub least: f64,
}

impl Thin {
    /// Whether there is enough of it to tell anyone.
    pub fn any(&self) -> bool {
        self.area > 1.0
    }
}

/// Finds walls thinner than `limit`.
pub fn thin(m: &TriMesh, tree: &Bvh, limit: f64) -> Thin {
    let tol = tolerance(&m.bounds());
    let found: Vec<(f64, f64)> = (0..m.t.len())
        .into_par_iter()
        .map(|t| {
            let n = m.normal(t);
            let (mut all, mut thin, mut least) = (0, 0, f64::INFINITY);
            for p in spots(m.tri(t), limit.max(0.2) * 2.0) {
                all += 1;
                // A face buried in another shell is no wall.
                if let Some(w) = wall(m, tree, p, -n, limit, tol).filter(|_| tree.winding(m, p + n * (tol + 1e-4)) <= 0) {
                    thin += 1;
                    least = least.min(w);
                }
            }
            (m.cross(t).length() / 2.0 * thin as f64 / all as f64, least)
        })
        .collect();
    let mut walls: Vec<(f64, f64)> = found.iter().filter(|f| f.0 > 0.0).map(|f| (f.1, f.0)).collect();
    walls.sort_by(|a, b| a.0.total_cmp(&b.0));
    let area: f64 = walls.iter().map(|w| w.1).sum();
    let mut sum = 0.0;
    let least = walls
        .iter()
        .find(|w| {
            sum += w.1;
            sum >= (area * 0.02).max(0.5)
        })
        .map_or(limit, |w| w.0);
    let on = (0..m.t.len()).map(|t| found[t].0 > m.cross(t).length() * 0.2).collect();
    Thin { on, area, least }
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
                    let w = [n, -n].into_iter().filter_map(|d| wall(skin, tree, p, d, limit, tol)).reduce(f64::min)?;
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
