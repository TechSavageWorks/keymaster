//! Two parts laid open at their joint like a book, to look at both faces of the cut at once.
//!
//! The first part stays where it is and the second is turned round beside it. Only what is near
//! the joint is shown, in a box round it, so a hand and the whole body it belongs to are equally
//! easy to see. The cut faces come apart from the rest, in small triangles, so they can follow a
//! brush right away while the real parts are still being worked out.

use crate::cap::{self, Frame};
use crate::cut::CutFace;
use crate::mesh::{Aabb, TriMesh};
use crate::shape::{Bench, Relief};
use glam::{DAffine3, DMat3, DVec2, DVec3};
use rayon::prelude::*;
use std::collections::HashMap;

/// How much round the face is shown, against its size, and the least and most of it, mm.
const ROUND: f64 = 0.3;
const LEAST: (f64, f64) = (2.0, 40.0);
/// How deep the parts are shown behind the face, and how far in front of it besides the keys.
const DEEP: f64 = 0.9;
const FRONT: f64 = 0.35;
/// How far a triangle may lie from the face and still be part of it, mm.
const ON: f64 = 0.06;
/// Most triangles a face is divided into, about.
const FINE: f64 = 16_000.0;

/// Where the parts stand while they are laid open.
#[derive(Clone, Debug)]
pub struct Look {
    pub frame: Frame,
    /// Middle of the face, and the ways right and up as it is seen.
    pub mid: DVec3,
    pub right: DVec3,
    pub up: DVec3,
    /// Half of what is shown, to the right and up.
    pub half: DVec2,
    /// Size of the face itself.
    pub size: f64,
    /// How far is shown behind the face and in front of it.
    reach: (f64, f64),
    /// Turns the second part round and puts it beside the first.
    pub turn: DAffine3,
}

impl Look {
    /// For a viewer whose screen goes this way to the right.
    pub fn new(face: &CutFace, keys: f64, right: DVec3) -> Look {
        let f = face.frame;
        let right = (right - f.n * right.dot(f.n)).normalize_or(f.u);
        let up = f.n.cross(right);
        let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        for p in &face.outline[0] {
            let d = f.at(*p, 0.0) - f.o;
            let q = DVec2::new(d.dot(right), d.dot(up));
            (lo, hi) = (lo.min(q), hi.max(q));
        }
        let (c, half) = ((lo + hi) / 2.0, (hi - lo) / 2.0);
        let mid = f.o + right * c.x + up * c.y;
        let size = half.max_element() * 2.0;
        let half = half + DVec2::splat((size * ROUND).clamp(LEAST.0, LEAST.1));
        let (low, high) = face.skin.v.iter().map(|p| f.height(*p)).fold((0.0f64, 0.0f64), |a, h| (a.0.min(h), a.1.max(h)));
        let reach = (size * DEEP + 2.0 + high - low, keys * 1.1 + size * FRONT + 2.0 + high - low);
        let round = DMat3::from_axis_angle(up, std::f64::consts::PI);
        let to = mid + right * (half.x * 2.0 + size * 0.1 + 1.0);
        Look { frame: f, mid, right, up, half, size, reach, turn: DAffine3 { matrix3: round, translation: to - round * mid } }
    }

    /// Where a point of one of the parts is seen.
    pub fn seen(&self, side: usize, p: DVec3) -> DVec3 {
        if side == 0 { p } else { self.turn.transform_point3(p) }
    }

    /// The middle of a face as it is seen.
    pub fn middle(&self, side: usize) -> DVec3 {
        self.seen(side, self.mid)
    }

    /// Both parts as far as they are shown.
    pub fn bounds(&self) -> Aabb {
        let mut b = Aabb::EMPTY;
        for side in 0..2 {
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                b.add(self.middle(side) + self.right * (self.half.x * x) + self.up * (self.half.y * y));
            }
        }
        b
    }
}

/// One part as it is shown.
pub struct Shown {
    pub side: usize,
    /// All but the cut face.
    pub body: TriMesh,
    /// The cut face, with every corner's place on it and height.
    pub face: TriMesh,
    spots: Vec<(DVec2, f64)>,
}

impl Shown {
    /// `t` is the shape the part was built with.
    pub fn new(m: &TriMesh, side: usize, bench: &Bench, t: &[f64], gap: f64, look: &Look) -> Shown {
        let level = bench.level(side, t, gap);
        let f = &look.frame;
        let outline = &bench.contact.face.outline;
        let own = |p: DVec3| {
            let d = p - look.mid;
            DVec3::new(d.dot(look.right), d.dot(look.up), d.dot(f.n))
        };
        let (deep, front) = look.reach;
        let hi = DVec3::new(look.half.x, look.half.y, if side == 0 { front } else { deep });
        let lo = DVec3::new(-look.half.x, -look.half.y, if side == 0 { -deep } else { -front });
        let sign = if side == 0 { 1.0 } else { -1.0 };
        enum Is {
            Face,
            Body,
            Cut(Vec<DVec3>),
        }
        let sorted: Vec<(usize, Is)> = (0..m.t.len())
            .into_par_iter()
            .filter_map(|i| {
                let v = m.tri(i);
                let q = v.map(own);
                let (a, b) = (q[0].min(q[1]).min(q[2]), q[0].max(q[1]).max(q[2]));
                if a.cmpgt(hi).any() || b.cmplt(lo).any() {
                    return None;
                }
                let n = m.cross(i);
                let flat = n.dot(f.n) * sign > n.length() * 0.3;
                let c = m.centroid(i);
                let on = |p: DVec3| (f.height(p) - bench.start.read(&level, f.to_2d(p))).abs() < ON;
                // Well inside its corners: those can lie right at the wall of a pocket, where the
                // grid already reads what is beyond it, and a pointed one is beside it for long.
                let inside = |p: DVec3| p.lerp(c, (2.0 * bench.start.step / p.distance(c).max(1e-9)).clamp(0.35, 1.0));
                if flat && v.iter().filter(|p| on(inside(**p))).count() + on(c) as usize > 2 && cap::clearance(f.to_2d(c), outline) > -gap - bench.start.step {
                    return Some((i, Is::Face));
                }
                if a.cmpge(lo).all() && b.cmple(hi).all() {
                    return Some((i, Is::Body));
                }
                let p = clipped(q.to_vec(), lo, hi);
                (p.len() > 2).then_some((i, Is::Cut(p)))
            })
            .collect();
        let mut body = TriMesh { v: m.v.clone(), t: vec![] };
        let mut faces: Vec<usize> = Vec::new();
        for (i, is) in sorted {
            match is {
                Is::Face => faces.push(i),
                Is::Body => body.t.push(m.t[i]),
                Is::Cut(p) => {
                    let k = body.v.len() as u32;
                    body.v.extend(p.iter().map(|q| look.mid + look.right * q.x + look.up * q.y + f.n * q.z));
                    body.t.extend((1..p.len() as u32 - 1).map(|j| [k, k + j, k + j + 1]));
                }
            }
        }
        body.compact();
        if side == 1 {
            body = body.transformed(&look.turn);
        }
        let mut face = m.subset(faces);
        divide(&mut face, f, bench.start.step);
        let spots = face.v.iter().map(|p| (f.to_2d(*p), f.height(*p) - bench.start.read(t, f.to_2d(*p)))).collect();
        let mut s = Shown { side, body, face, spots };
        s.follow(&bench.start, t, look);
        s
    }

    /// Only the cut face, to follow a brush.
    pub fn live(&self) -> Shown {
        Shown { side: self.side, body: TriMesh::default(), face: self.face.clone(), spots: self.spots.clone() }
    }

    /// Moves the cut face to another shape. The gap is left out until the part is built.
    pub fn follow(&mut self, g: &Relief, t: &[f64], look: &Look) {
        let to = |(p, h): &(DVec2, f64)| look.seen(self.side, look.frame.at(*p, h + g.read(t, *p)));
        self.face.v = self.spots.iter().map(to).collect();
    }
}

/// A convex outline as far as it lies in a box.
fn clipped(mut p: Vec<DVec3>, lo: DVec3, hi: DVec3) -> Vec<DVec3> {
    for axis in 0..3 {
        for (at, sign) in [(hi[axis], 1.0), (-lo[axis], -1.0)] {
            let over = |q: DVec3| q[axis] * sign - at;
            let mut out = Vec::with_capacity(p.len() + 1);
            for i in 0..p.len() {
                let (a, b) = (p[i], p[(i + 1) % p.len()]);
                let (x, y) = (over(a), over(b));
                if x <= 0.0 {
                    out.push(a);
                }
                if (x < 0.0) != (y < 0.0) && x != 0.0 && y != 0.0 {
                    out.push(a.lerp(b, x / (x - y)));
                }
            }
            p = out;
        }
    }
    p
}

/// Splits triangles until their edges are short enough to follow a brush, seen along the face.
fn divide(m: &mut TriMesh, f: &Frame, step: f64) {
    let area: f64 = (0..m.t.len()).map(|i| m.cross(i).length() / 2.0).sum();
    let long = (step * 2.0).max((area / FINE * 4.0).sqrt());
    for _ in 0..12 {
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        let mut t = Vec::with_capacity(m.t.len() * 2);
        for c in std::mem::take(&mut m.t) {
            let half = [0, 1, 2].map(|k| {
                let (a, b) = (c[k].min(c[(k + 1) % 3]), c[k].max(c[(k + 1) % 3]));
                let (p, q) = (m.v[a as usize], m.v[b as usize]);
                (f.to_2d(p).distance(f.to_2d(q)) > long).then(|| {
                    *mids.entry((a, b)).or_insert_with(|| {
                        m.v.push((p + q) / 2.0);
                        m.v.len() as u32 - 1
                    })
                })
            });
            let n = half.iter().flatten().count();
            // Turned so that the first edge is a split one, and the last isn't if two are.
            let k = match n {
                1 => half.iter().position(|h| h.is_some()).unwrap(),
                2 => (half.iter().position(|h| h.is_none()).unwrap() + 1) % 3,
                _ => 0,
            };
            let [a, b, c] = [0, 1, 2].map(|i| c[(i + k) % 3]);
            let [ab, bc, ca] = [0, 1, 2].map(|i| half[(i + k) % 3].unwrap_or_default());
            match n {
                0 => t.push([a, b, c]),
                1 => t.extend([[a, ab, c], [ab, b, c]]),
                2 => t.extend([[ab, b, bc], [a, ab, bc], [a, bc, c]]),
                _ => t.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]),
            }
        }
        m.t = t;
        if mids.is_empty() {
            break;
        }
    }
}
