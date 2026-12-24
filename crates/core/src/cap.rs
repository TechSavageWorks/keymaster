//! Fills closed loops with a surface: flat for plane cuts, a smooth membrane for curved seams.
//! Every loop edge ends up on exactly one cap triangle, so caps always seal.

use crate::mesh::NONE;
use glam::{DVec2, DVec3};
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
use std::collections::{HashMap, VecDeque};

/// Right-handed frame: `u × v = n`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub o: DVec3,
    pub n: DVec3,
    pub u: DVec3,
    pub v: DVec3,
}

impl Frame {
    pub fn new(o: DVec3, n: DVec3) -> Frame {
        let n = n.normalize_or(DVec3::Z);
        // Level horizontal axis where there is one, so "upright" keys look upright.
        let u = DVec3::Z.cross(n);
        let u = if u.length() > 1e-3 { u.normalize() } else { (DVec3::X - n * n.x).normalize() };
        Frame { o, n, u, v: n.cross(u) }
    }
    pub fn to_2d(&self, p: DVec3) -> DVec2 {
        let d = p - self.o;
        DVec2::new(d.dot(self.u), d.dot(self.v))
    }
    pub fn height(&self, p: DVec3) -> f64 {
        (p - self.o).dot(self.n)
    }
    pub fn at(&self, p: DVec2, h: f64) -> DVec3 {
        self.o + self.u * p.x + self.v * p.y + self.n * h
    }
}

/// Newell normal, twice the enclosed area long. Counterclockwise loops point at the viewer.
pub fn loop_normal(p: &[DVec3]) -> DVec3 {
    let o = p[0];
    (0..p.len()).map(|i| (p[i] - o).cross(p[(i + 1) % p.len()] - o)).sum()
}

pub fn signed_area(p: &[DVec2]) -> f64 {
    (0..p.len()).map(|i| p[i].perp_dot(p[(i + 1) % p.len()])).sum::<f64>() * 0.5
}

pub fn inside(p: DVec2, poly: &[DVec2]) -> bool {
    let mut c = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            c = !c;
        }
        j = i;
    }
    c
}

pub fn seg_dist(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let d = b - a;
    let l = d.length_squared();
    let t = if l > 0.0 { ((p - a).dot(d) / l).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + d * t)
}

/// Signed clearance: positive inside the outline (first loop) and outside its holes.
pub fn clearance(p: DVec2, loops: &[Vec<DVec2>]) -> f64 {
    let mut d = f64::INFINITY;
    let mut c = false;
    for l in loops {
        c ^= inside(p, l);
        for i in 0..l.len() {
            d = d.min(seg_dist(p, l[i], l[(i + 1) % l.len()]));
        }
    }
    if c { d } else { -d }
}

pub struct Filled {
    /// Indices below the total loop length are loop points in order; the rest are `extra`.
    pub t: Vec<[u32; 3]>,
    pub extra: Vec<DVec3>,
    /// True when the clean triangulation failed and a plain fan was used.
    pub rough: bool,
}

/// Triangulates `loops[0]` minus the other loops, wound counterclockwise round `f.n`.
/// With `membrane`, interior points are added and relaxed so a curved seam gets a smooth face.
pub fn fill(loops: &[Vec<DVec3>], f: &Frame, membrane: bool) -> Filled {
    for attempt in 0..3 {
        if let Some(r) = try_fill(loops, f, membrane && attempt < 2, attempt as f64 * 1e-7) {
            return r;
        }
    }
    fan(loops)
}

fn try_fill(loops: &[Vec<DVec3>], f: &Frame, membrane: bool, jitter: f64) -> Option<Filled> {
    let flat: Vec<Vec<DVec2>> =
        loops.iter().map(|l| l.iter().map(|p| f.to_2d(*p)).collect()).collect();
    let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
    let mut ids = HashMap::new();
    let mut n = 0u32;
    let mut wobble = 0x9e37_79b9u32;
    for l in &flat {
        let mut hs = Vec::with_capacity(l.len());
        for p in l {
            let mut p = *p;
            if jitter > 0.0 {
                wobble = wobble.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                p.x += jitter * (wobble >> 16) as f64 / 65536.0;
                p.y += jitter * (wobble & 0xffff) as f64 / 65536.0;
            }
            let h = cdt.insert(Point2::new(p.x, p.y)).ok()?;
            if ids.insert(h, n).is_some() {
                return None;
            }
            hs.push(h);
            n += 1;
        }
        for i in 0..hs.len() {
            let (a, b) = (hs[i], hs[(i + 1) % hs.len()]);
            if !cdt.can_add_constraint(a, b) {
                return None;
            }
            cdt.add_constraint(a, b);
            if !cdt.exists_constraint(a, b) {
                return None;
            }
        }
    }

    let mut extra2 = Vec::new();
    if membrane {
        let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
        let mut len = 0.0;
        for i in 0..flat[0].len() {
            lo = lo.min(flat[0][i]);
            hi = hi.max(flat[0][i]);
            len += flat[0][i].distance(flat[0][(i + 1) % flat[0].len()]);
        }
        let step = (len / flat[0].len() as f64).max((hi - lo).max_element() / 36.0);
        let (nx, ny) = (((hi.x - lo.x) / step) as i32 + 1, ((hi.y - lo.y) / (step * 0.866)) as i32 + 1);
        for j in 0..=ny {
            for i in 0..=nx {
                let p = lo
                    + DVec2::new((i as f64 + 0.5 * (j & 1) as f64) * step, j as f64 * step * 0.866);
                if clearance(p, &flat) > step * 0.55 {
                    let h = cdt.insert(Point2::new(p.x, p.y)).ok()?;
                    if ids.insert(h, n).is_some() {
                        return None;
                    }
                    n += 1;
                    extra2.push(p);
                }
            }
        }
    }

    // Walk in from outside; crossing a loop edge toggles between outside and inside.
    let mut depth = vec![NONE; cdt.num_all_faces()];
    let mut q = VecDeque::new();
    depth[cdt.outer_face().fix().index()] = 0;
    for e in cdt.convex_hull() {
        // Hull edges have the outer face on their left; step to the inner side.
        let inner = e.rev().face();
        let d = e.is_constraint_edge() as u32;
        let i = inner.fix().index();
        if depth[i] == NONE {
            depth[i] = d;
            q.push_back(inner.fix());
        }
    }
    let mut t = Vec::new();
    while let Some(fh) = q.pop_front() {
        let face = cdt.face(fh);
        let d = depth[fh.index()];
        let Some(inner) = face.as_inner() else { continue };
        if d & 1 == 1 {
            t.push(inner.vertices().map(|v| ids[&v.fix()]));
        }
        for e in inner.adjacent_edges() {
            let o = e.rev().face();
            let i = o.fix().index();
            if depth[i] == NONE {
                depth[i] = d + e.is_constraint_edge() as u32;
                q.push_back(o.fix());
            }
        }
    }

    let extra = relax(loops, f, &extra2, &t);
    let r = Filled { t, extra, rough: false };
    seals(loops, &r.t).then_some(r)
}

/// Solves for interior heights so the membrane hangs smoothly from the seam.
fn relax(loops: &[Vec<DVec3>], f: &Frame, pts: &[DVec2], t: &[[u32; 3]]) -> Vec<DVec3> {
    let mut h: Vec<f64> = loops.iter().flatten().map(|p| f.height(*p)).collect();
    let fixed = h.len();
    if pts.is_empty() {
        return Vec::new();
    }
    let mean = h.iter().sum::<f64>() / fixed as f64;
    h.resize(fixed + pts.len(), mean);
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); pts.len()];
    for t in t {
        for k in 0..3 {
            if t[k] as usize >= fixed {
                nb[t[k] as usize - fixed].extend([t[(k + 1) % 3], t[(k + 2) % 3]]);
            }
        }
    }
    for _ in 0..600 {
        let mut change: f64 = 0.0;
        for (i, nb) in nb.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            let avg = nb.iter().map(|&k| h[k as usize]).sum::<f64>() / nb.len() as f64;
            let d = (avg - h[fixed + i]) * 1.7;
            h[fixed + i] += d;
            change = change.max(d.abs());
        }
        if change < 1e-6 {
            break;
        }
    }
    pts.iter().enumerate().map(|(i, p)| f.at(*p, h[fixed + i])).collect()
}

/// Every loop edge must be used once, forward, and every other edge by two triangles.
fn seals(loops: &[Vec<DVec3>], t: &[[u32; 3]]) -> bool {
    let mut e: HashMap<(u32, u32), i32> = HashMap::new();
    for t in t {
        for k in 0..3 {
            *e.entry((t[k], t[(k + 1) % 3])).or_default() += 1;
        }
    }
    let mut base = 0u32;
    for l in loops {
        let n = l.len() as u32;
        for i in 0..n {
            let (a, b) = (base + i, base + (i + 1) % n);
            match (e.remove(&(a, b)), e.remove(&(b, a))) {
                (Some(1), None) => {}
                _ => return false,
            }
        }
        base += n;
    }
    e.iter().all(|(&(a, b), &c)| c == 1 && e.get(&(b, a)) == Some(&1))
}

/// Last resort for loops that cross themselves: always seals, never pretty.
fn fan(loops: &[Vec<DVec3>]) -> Filled {
    let total: usize = loops.iter().map(|l| l.len()).sum();
    let mut r = Filled { t: Vec::new(), extra: Vec::new(), rough: true };
    let mut base = 0u32;
    for l in loops {
        let c = (total + r.extra.len()) as u32;
        r.extra.push(l.iter().sum::<DVec3>() / l.len() as f64);
        let n = l.len() as u32;
        r.t.extend((0..n).map(|i| [base + i, base + (i + 1) % n, c]));
        base += n;
    }
    r
}
