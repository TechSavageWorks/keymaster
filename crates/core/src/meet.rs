//! Brings two models together that were made apart, such as a figure and its base, so that `seat`
//! finds a face between them for the keys.

use crate::bvh::Bvh;
use crate::mesh::TriMesh;
use crate::seat::sunk;
use crate::solid;
use glam::{DAffine3, DVec3};
use rayon::prelude::*;

/// Parts closer together than this were meant to touch, against the size of the smaller one.
const NEAR: f64 = 0.03;
/// Directions tried for parts that touch already.
const TRIES: usize = 200;

/// What it took to bring the first part to the second one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Met {
    /// They run into each other already.
    Already,
    /// They touched, or nearly.
    Nudged(DVec3),
    /// They stood apart, and the first one was set down on the second.
    SetDown(DVec3),
}

impl Met {
    pub fn by(&self) -> DVec3 {
        match self {
            Met::Already => DVec3::ZERO,
            Met::Nudged(d) | Met::SetDown(d) => *d,
        }
    }
}

/// More of the smaller part than this in the other one is no contact: both files just start at the
/// same spot.
const MIXED: f64 = 0.2;

/// Whether the parts are where they belong: touching, nearly, or a little into each other.
pub fn placed(a: &TriMesh, b: &TriMesh) -> bool {
    let (ba, bb) = (a.bounds(), b.bounds());
    let near = reach(a, b);
    if !ba.grown(near).overlaps(&bb) {
        return false;
    }
    let shared = solid::common(a, b).map_or(0.0, |m| m.volume());
    if shared > 0.0 {
        return shared < a.volume().min(b.volume()) * MIXED;
    }
    let tb = Bvh::new(b);
    let ta = Bvh::new(a);
    a.v.par_iter().any(|p| tb.within(b, *p, near)) || b.v.par_iter().any(|p| ta.within(a, *p, near))
}

/// Whether the first part is more of a base than the second: lower for the ground it covers.
pub fn flatter(a: &TriMesh, b: &TriMesh) -> bool {
    let low = |m: &TriMesh| {
        let s = m.bounds().size();
        s.z / (s.x * s.y).sqrt().max(1e-9)
    };
    low(a) < low(b)
}

/// How close is meant to touch.
fn reach(a: &TriMesh, b: &TriMesh) -> f64 {
    (a.bounds().size().max_element().min(b.bounds().size().max_element()) * NEAR).max(1.0)
}

/// Moves `a` so that it stands on `b` and goes `deep` into it. Over its middle, unless it is over
/// it already.
pub fn stand(a: &TriMesh, b: &TriMesh, deep: f64) -> Option<Met> {
    let (ba, bb) = (a.bounds(), b.bounds());
    let (ca, cb) = (ba.center(), bb.center());
    let over = |k: usize| ca[k] > bb.min[k] && ca[k] < bb.max[k];
    let aside = if over(0) && over(1) { DVec3::ZERO } else { (cb - ca).with_z(0.0) };
    // High above it, and down until it touches.
    let lift = aside + DVec3::Z * (bb.max.z - ba.min.z + 1.0);
    let up = a.transformed(&DAffine3::from_translation(lift));
    let down = travel(&up, &Bvh::new(&up), b, &Bvh::new(b), -DVec3::Z)?;
    Some(Met::SetDown(lift - DVec3::Z * (down + deep)))
}

/// Which way and how far `a` has to move to go `deep` into `b`, for parts that are where they
/// belong.
pub fn meet(a: &TriMesh, b: &TriMesh, deep: f64) -> Option<Met> {
    let (ta, tb) = (Bvh::new(a), Bvh::new(b));
    let (ba, bb) = (a.bounds(), b.bounds());
    if ba.overlaps(&bb) && (sunk(a, b, &tb) || sunk(b, a, &ta)) {
        return Some(Met::Already);
    }
    let near = |m: &TriMesh, o: &TriMesh, t: &Bvh| {
        let to = |p: &DVec3| t.nearest(o, *p).map(|h| (h.p.distance(*p), h.p - *p));
        m.v.par_iter().filter_map(to).min_by(|x, y| x.0.total_cmp(&y.0))
    };
    let (d, way) = near(a, b, &tb).into_iter().chain(near(b, a, &ta).map(|(d, w)| (d, -w))).min_by(|x, y| x.0.total_cmp(&y.0))?;
    let near = reach(a, b);
    // Of the ways it can go in, the one that brings the largest area together.
    let turn = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    let ball = (0..TRIES).map(|i| {
        let z = 1.0 - (2 * i + 1) as f64 / TRIES as f64;
        let (r, t) = ((1.0 - z * z).sqrt(), turn * i as f64);
        DVec3::new(r * t.cos(), r * t.sin(), z)
    });
    let close: Vec<DVec3> = facing(a, b, &tb, d + 0.2).into_iter().chain(facing(b, a, &ta, d + 0.2).into_iter().map(|n| -n)).collect();
    let mean = close.iter().sum::<DVec3>();
    let good = |w: DVec3| close.iter().map(|n| n.dot(w)).map(|x| if x < 0.0 { x * 5.0 } else { x }).sum::<f64>();
    let way = DVec3::AXES.into_iter().flat_map(|x| [x, -x]).chain([mean, way]).filter_map(|w| w.try_normalize()).chain(ball).max_by(|x, y| good(*x).total_cmp(&good(*y)))?;
    let on = travel(a, &ta, b, &tb, way).filter(|t| *t < near * 2.0).unwrap_or(d);
    Some(Met::Nudged(way * (on + deep)))
}

/// Triangles of `a` that lie close to `b` and face it, as their normals times their size.
fn facing(a: &TriMesh, b: &TriMesh, tb: &Bvh, near: f64) -> Vec<DVec3> {
    let on = |t: usize| {
        let h = tb.nearest(b, a.centroid(t))?;
        (h.p.distance(a.centroid(t)) < near && b.normal(h.tri).dot(a.normal(t)) < -0.5).then(|| a.cross(t))
    };
    (0..a.t.len()).into_par_iter().filter_map(on).collect()
}

/// How far `a` can go along `way` until it touches `b`.
fn travel(a: &TriMesh, ta: &Bvh, b: &TriMesh, tb: &Bvh, way: DVec3) -> Option<f64> {
    let ahead = |m: &TriMesh, o: &TriMesh, t: &Bvh, way: DVec3| m.v.par_iter().chain(&middles(m)).filter_map(|p| t.ray(o, *p, way, 0.0, f64::MAX)).map(|h| h.t).min_by(f64::total_cmp);
    ahead(a, b, tb, way).into_iter().chain(ahead(b, a, ta, -way)).min_by(f64::total_cmp)
}

fn middles(m: &TriMesh) -> Vec<DVec3> {
    (0..m.t.len()).map(|t| m.centroid(t)).collect()
}
