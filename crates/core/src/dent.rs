//! A pocket under a face that isn't level, as a recess along a curved seam leaves it.
//!
//! Everything about such a pocket is worked out as if the face lay flat, and then bent to follow
//! it: heights are counted from the face itself. So such a pocket can be changed in the same ways
//! as one under a flat face. Its floor follows the face too, or is level where an inlay was made.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::CutFace;
use crate::grips::{rounded, Band};
use crate::mesh::TriMesh;
use crate::pocket::{Form, Plane, Sunk, INSET, SHALLOW};
use crate::recess::Shape;
use crate::select::Surface;
use glam::{DAffine3, DMat3, DVec2, DVec3};
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Longest straight piece of what is bent, against the size of the face, and at least that in mm.
const PIECE: f64 = 1.0 / 60.0;
const SHORT: f64 = 0.4;
/// How far it may be from the face between its corners.
const OFF: f64 = 0.01;

/// The face as it was cut, in its own frame, with one height at every spot.
#[derive(Clone)]
pub(crate) struct Dent {
    face: Arc<(TriMesh, Bvh)>,
    level: Option<Level>,
}

/// A level floor: its height for a pocket of some depth, which is what the wall has on average.
#[derive(Clone, Copy)]
struct Level {
    z: f64,
    deep: f64,
}

impl std::fmt::Debug for Dent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Dent({} triangles)", self.face().t.len())
    }
}

/// From the frame of a face to where it is.
pub(crate) fn placed(f: &Frame) -> DAffine3 {
    DAffine3::from_mat3_translation(DMat3::from_cols(f.u, f.v, f.n), f.o)
}

/// The frame of what is worked out before it is bent.
pub(crate) const FLAT: Frame = Frame { o: DVec3::ZERO, n: DVec3::Z, u: DVec3::X, v: DVec3::Y };

impl Dent {
    fn new(m: TriMesh, level: Option<Level>) -> Dent {
        let tree = Bvh::new(&m);
        Dent { face: Arc::new((m, tree)), level }
    }

    pub(crate) fn scaled(&self, by: f64) -> Dent {
        let m = self.face();
        Dent::new(TriMesh { v: m.v.iter().map(|p| *p * by).collect(), t: m.t.clone() }, self.level.map(|l| Level { z: l.z * by, deep: l.deep * by }))
    }

    /// The face itself.
    pub(crate) fn face(&self) -> &TriMesh {
        &self.face.0
    }

    /// Height of the face as it was cut.
    pub(crate) fn height(&self, p: DVec2) -> f64 {
        let (m, tree) = &*self.face;
        let b = m.bounds();
        tree.ray(m, p.extend(b.min.z - 1.0), DVec3::Z, 0.0, b.size().z + 2.0).map_or_else(
            || {
                // A hair beside it, so the closest spot of it will do.
                let mut z = b.center().z;
                for _ in 0..4 {
                    z = tree.nearest(m, p.extend(z)).map_or(z, |h| h.p.z);
                }
                z
            },
            |h| h.p.z,
        )
    }

    /// Height of the floor of a pocket this deep.
    pub(crate) fn floor(&self, p: DVec2, deep: f64, into: f64) -> f64 {
        self.level.map_or_else(|| self.height(p) + deep * into, |l| l.z + (deep - l.deep) * into)
    }

    /// Where something `z` over a level face goes, over a spot where this one is `ledge` high.
    fn follow(&self, ledge: f64, z: f64, form: &Form, into: f64) -> f64 {
        let (k, low) = (z * into, form.deep - form.gap);
        let Some(l) = self.level.filter(|_| k > 0.0) else { return ledge + z };
        let floor = l.z + (form.deep - l.deep) * into;
        // What stands in it keeps its gap from the floor, however deep it is there.
        if k >= low { floor + (k - form.deep) * into } else { ledge + (floor - form.gap * into - ledge) * k / low }
    }

    /// What was made for a pocket under a level face, following this one.
    pub(crate) fn bent(&self, m: TriMesh, form: &Form, into: f64) -> TriMesh {
        /// Only lengths across count, so what stands upright isn't cut up.
        const LOW: f64 = 1e-4;
        let size = self.face().bounds().size();
        let piece = (size.x.max(size.y) * PIECE).max(SHORT);
        let squeezed = |m: &TriMesh, by: f64| TriMesh { v: m.v.iter().map(|p| DVec3::new(p.x, p.y, p.z * by)).collect(), t: m.t.clone() };
        // The same spots come up again and again.
        let known = RefCell::new(HashMap::new());
        let height = |p: DVec2| *known.borrow_mut().entry([p.x.to_bits(), p.y.to_bits()]).or_insert_with(|| self.height(p));
        // Only where the face bends, or everything made with this gets slow.
        let longest = |m: &TriMesh, t: usize| {
            let c = m.tri(t).map(|p| p.truncate());
            let long = (0..3).map(|k| c[k].distance(c[(k + 1) % 3])).fold(0.0, f64::max);
            if long <= piece {
                return f64::INFINITY;
            }
            if long > piece * 8.0 {
                return piece;
            }
            let h = c.map(|p| height(p));
            let off = |k: usize| (height((c[k] + c[(k + 1) % 3]) / 2.0) - (h[k] + h[(k + 1) % 3]) / 2.0).abs();
            let middle = (height((c[0] + c[1] + c[2]) / 3.0) - (h[0] + h[1] + h[2]) / 3.0).abs();
            if (0..3).map(off).fold(middle, f64::max) > OFF { piece } else { f64::INFINITY }
        };
        let mut none = vec![(); m.t.len()];
        let mut m = Surface::new(squeezed(&m, LOW)).refine(longest, &mut none).map_or(m, |fine| squeezed(&fine, 1.0 / LOW));
        m.v.par_iter_mut().for_each(|p| p.z = self.follow(self.height(p.truncate()), p.z, form, into));
        m
    }

    /// All between the face and past `skin`, which is what the face looks like with its pocket.
    pub(crate) fn under(&self, skin: &TriMesh, into: f64, past: f64) -> TriMesh {
        let deep = skin.v.par_iter().map(|p| (p.z - self.height(p.truncate())) * into).reduce(|| 0.0, f64::max) + past;
        let low = skin.v.iter().map(|p| p.z * into).fold(f64::NEG_INFINITY, f64::max) + past;
        let down = |p: &DVec3| p.truncate().extend(if self.level.is_some() { low * into } else { p.z + deep * into });
        self.to(down)
    }

    /// The solid from the face up over what stands out of it on the other side in `skin`: the plain
    /// floor of a recess runs straight through under the top of an arch.
    pub(crate) fn over(&self, skin: &TriMesh, into: f64, past: f64) -> Option<TriMesh> {
        let up = skin.v.par_iter().map(|p| (self.height(p.truncate()) - p.z) * into).reduce(|| f64::NEG_INFINITY, f64::max);
        (up > -past).then(|| self.to(|p| *p - DVec3::Z * (up + past) * into))
    }

    /// The solid between the face and where all of it is moved to.
    fn to(&self, down: impl Fn(&DVec3) -> DVec3) -> TriMesh {
        let m = self.face();
        let n = m.v.len() as u32;
        let v = m.v.iter().copied().chain(m.v.iter().map(down)).collect();
        let edges: HashSet<(u32, u32)> = m.t.iter().flat_map(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3]))).collect();
        let mut t: Vec<[u32; 3]> = m.t.iter().flat_map(|t| [t.map(|k| k + n), [t[0], t[2], t[1]]]).collect();
        for q in &m.t {
            for (a, b) in (0..3).map(|k| (q[k], q[(k + 1) % 3])).filter(|(a, b)| !edges.contains(&(*b, *a))) {
                t.extend([[a, b, b + n], [a, b + n, a + n]]);
            }
        }
        let mut out = TriMesh { v, t };
        if out.volume() < 0.0 {
            out.flip();
        }
        out
    }
}

/// What `recess` made of a face as a pocket that can be changed later, where it has a wall all
/// round. `f` is the face as it was before.
pub(crate) fn kept(f: &CutFace, s: &Shape) -> Option<Sunk> {
    if s.moved.contains(&false) || f.outline.len() != 1 {
        return None;
    }
    let mut m = f.skin.transformed(&placed(&f.frame).inverse());
    m.weld();
    let m = unfolded(m)?;
    let mut dent = Dent::new(m, None);
    let into = if s.a_goes { 1.0 } else { -1.0 };
    let n = s.rim.len();
    let to = |p: DVec3| f.frame.to_2d(p);
    let seam = vec![s.rim.iter().map(|p| to(*p)).collect::<Vec<DVec2>>()];
    let foot: Vec<DVec2> = s.hole[..n].iter().map(|p| to(*p)).collect();
    let rim: Vec<DVec2> = (0..n)
        .map(|k| {
            let at = |i: usize| seam[0][k].lerp(foot[k], i as f64 / 20.0);
            (1..20).map(at).find(|p| cap::clearance(*p, &seam) > INSET).unwrap_or(foot[k])
        })
        .collect();
    let drop = |k: usize| (f.frame.height(s.hole[k]) - dent.height(foot[k])) * into;
    let deep = (0..n).map(drop).sum::<f64>() / n as f64;
    if s.level {
        dent.level = Some(Level { z: f.frame.height(s.hole[0]), deep });
    }
    if deep < SHALLOW {
        return None;
    }
    // The floor's edge has small kinks that nobody sees, but they grow with the depth.
    let off: Vec<DVec2> = foot.iter().zip(&rim).map(|(f, r)| *f - *r).collect();
    let even: Vec<DVec2> = rim.iter().zip(rounded(&rim, deep, &off)).map(|(r, o)| *r + o).collect();
    let made = |foot: &[DVec2]| {
        let (rim, foot) = plainer(&rim, foot);
        Some(Band::between(&rim, &foot)).filter(|b| b.as_good(0.0, 0.0))
    };
    // In a narrow place the floor's edge can cross itself, and a steeper wall helps.
    let steep = |by: f64| rim.iter().zip(&even).map(|(r, e)| r.lerp(*e, by)).collect::<Vec<_>>();
    let wall = made(&even).or_else(|| made(&foot)).or_else(|| [0.75, 0.5, 0.25].into_iter().find_map(|by| made(&steep(by))))?;
    let form = Form::new(vec![wall], deep, s.by.gap);
    Some(Sunk { first: form.clone(), form, seam, plane: Plane { z: 0.0, by: DVec2::ZERO }, into, top: INSET, off: 0.0, wall: s.by.wall, dent: Some(dent), raw: true })
}

/// The face with one height at every spot. Small folds are pulled straight, which nobody sees, as
/// the pocket has taken that place already. None where more of it is folded over.
fn unfolded(mut m: TriMesh) -> Option<TriMesh> {
    /// Most of the face that may be folded.
    const FOLDED: f64 = 0.01;
    let up = |m: &TriMesh| (0..m.t.len()).map(|t| m.cross(t).z).collect::<Vec<f64>>();
    let first = up(&m);
    let (all, way) = (first.iter().map(|u| u.abs()).sum::<f64>(), first.iter().sum::<f64>().signum());
    let folded = |up: &[f64]| -> Vec<usize> { (0..up.len()).filter(|t| up[*t] * way < -all * 1e-9).collect() };
    let area = |up: &[f64]| folded(up).iter().map(|t| up[*t].abs()).sum::<f64>();
    if area(&first) > all * FOLDED {
        return None;
    }
    let edges: HashSet<(u32, u32)> = m.t.iter().flat_map(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3]))).collect();
    let rim: HashSet<u32> = edges.iter().filter(|(a, b)| !edges.contains(&(*b, *a))).flat_map(|(a, b)| [*a, *b]).collect();
    let mut beside: HashMap<u32, Vec<u32>> = HashMap::new();
    edges.iter().for_each(|(a, b)| beside.entry(*a).or_default().push(*b));
    beside.values_mut().for_each(|l| l.sort_unstable());
    let mut now = first;
    for _ in 0..60 {
        let bad = folded(&now);
        if bad.is_empty() {
            break;
        }
        let mut loose: Vec<u32> = bad.iter().flat_map(|t| m.t[*t]).filter(|v| !rim.contains(v)).collect();
        loose.sort_unstable();
        loose.dedup();
        for v in loose {
            let l = &beside[&v];
            m.v[v as usize] = l.iter().map(|k| m.v[*k as usize]).sum::<DVec3>() / l.len() as f64;
        }
        now = up(&m);
    }
    (area(&now) <= all * 1e-5).then_some(m)
}

/// Two lines that go along with each other without the corners neither of them needs.
fn plainer(a: &[DVec2], b: &[DVec2]) -> (Vec<DVec2>, Vec<DVec2>) {
    let n = a.len();
    let near = |i: usize, j: usize| {
        let on = |l: &[DVec2]| (i + 1..j).all(|k| cap::seg_dist(l[k], l[i], l[j % n]) < OFF);
        on(a) && on(b)
    };
    let mut keep = vec![0];
    while let Some(&i) = keep.last().filter(|i| **i < n) {
        keep.push((i + 1..=n).take_while(|j| near(i, *j)).last().unwrap_or(i + 1));
    }
    keep.pop();
    (keep.iter().map(|k| a[*k]).collect(), keep.iter().map(|k| b[*k]).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square of 10 by 10 spots with the middle one pushed this far over its neighbors.
    fn sheet(by: f64) -> TriMesh {
        let n = 11u32;
        let mut v: Vec<DVec3> = (0..n * n).map(|i| DVec3::new((i % n) as f64, (i / n) as f64, 0.0)).collect();
        v[60] += DVec3::new(by, 0.2, 0.5);
        let t = (0..n * n).filter(|i| i % n < n - 1 && i / n < n - 1).flat_map(|i| [[i, i + 1, i + n + 1], [i, i + n + 1, i + n]]).collect();
        TriMesh { v, t }
    }

    #[test]
    fn a_small_fold_is_pulled_straight() {
        let folded = |m: &TriMesh| (0..m.t.len()).filter(|t| m.cross(*t).z < 0.0).count();
        let m = sheet(1.3);
        assert!(folded(&m) > 0);
        let out = unfolded(m.clone()).unwrap();
        assert_eq!(folded(&out), 0);
        assert!((0..121).filter(|i| i % 11 == 0 || i / 11 == 0).all(|i| m.v[i] == out.v[i]), "the edge moved");
        assert!(unfolded(sheet(4.0)).is_none(), "a large one stays");
    }
}
