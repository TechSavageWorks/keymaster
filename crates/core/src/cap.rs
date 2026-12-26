//! Fills closed loops with a surface: flat for plane cuts, a smooth membrane for curved seams.
//! Every loop edge ends up on exactly one cap triangle, so caps always seal.

use crate::bvh::Bvh;
use crate::mesh::{TriMesh, NONE};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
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
    let flat: Vec<Vec<DVec2>> = loops.iter().map(|l| l.iter().map(|p| f.to_2d(*p)).collect()).collect();
    for attempt in 0..3 {
        if let Some(r) = try_fill(loops, &flat, f, membrane && attempt < 2, false, attempt as f64 * 1e-7) {
            return r;
        }
    }
    if membrane {
        // A seam that dips into a recess and comes out again covers itself seen from the front.
        // Rounded off just enough, it doesn't, and the face is stretched over the real one.
        for waves in [24, 12, 8, 5, 3, 2, 1] {
            let round: Vec<Vec<DVec2>> = loops.iter().zip(&flat).map(|(l, p)| rounded(l, p, waves)).collect();
            if let Some(r) = try_fill(loops, &round, f, true, true, 0.0) {
                return r;
            }
        }
    }
    fan(loops)
}

/// A loop with only its slowest waves left. One wave is an ellipse.
fn rounded(l: &[DVec3], flat: &[DVec2], waves: usize) -> Vec<DVec2> {
    let n = l.len();
    let step: Vec<f64> = (0..n).map(|i| l[i].distance(l[(i + 1) % n])).collect();
    let all = step.iter().sum::<f64>().max(1e-300);
    let mut at = Vec::with_capacity(n);
    let mut far = 0.0;
    for s in &step {
        at.push(far / all * std::f64::consts::TAU);
        far += s;
    }
    // Each point counts for the stretch of line round it.
    let share = |i: usize| (step[i] + step[(i + n - 1) % n]) / 2.0 / all;
    let mid = (0..n).map(|i| flat[i] * share(i)).sum::<DVec2>();
    let parts: Vec<(DVec2, DVec2)> = (1..=waves)
        .map(|w| {
            let sum = |g: fn(f64) -> f64| (0..n).map(|i| flat[i] * (share(i) * 2.0 * g(at[i] * w as f64))).sum::<DVec2>();
            (sum(f64::cos), sum(f64::sin))
        })
        .collect();
    at.iter().map(|a| parts.iter().enumerate().fold(mid, |p, (i, (c, s))| p + *c * (a * (i + 1) as f64).cos() + *s * (a * (i + 1) as f64).sin())).collect()
}

/// Triangulates the loops as they lie in `flat`. With `free`, that is only a stand-in for where
/// they are, so the points between them find their own place in space.
fn try_fill(loops: &[Vec<DVec3>], flat: &[Vec<DVec2>], f: &Frame, membrane: bool, free: bool, jitter: f64) -> Option<Filled> {
    let mut cdt = ConstrainedDelaunayTriangulation::<Point2<f64>>::new();
    let mut ids = HashMap::new();
    let mut n = 0u32;
    let mut wobble = 0x9e37_79b9u32;
    for l in flat {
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
                if clearance(p, flat) > step * 0.55 {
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

    let extra = if free { stretch(loops, extra2.len(), &t) } else { relax(loops, f, &extra2, &t) };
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

/// The same in all three directions, for a seam no height over a plane can describe.
fn stretch(loops: &[Vec<DVec3>], count: usize, t: &[[u32; 3]]) -> Vec<DVec3> {
    let mut p: Vec<DVec3> = loops.iter().flatten().copied().collect();
    let fixed = p.len();
    p.resize(fixed + count, p.iter().sum::<DVec3>() / fixed as f64);
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); count];
    for t in t {
        for k in (0..3).filter(|&k| t[k] as usize >= fixed) {
            nb[t[k] as usize - fixed].extend([t[(k + 1) % 3], t[(k + 2) % 3]]);
        }
    }
    for _ in 0..600 {
        let mut change: f64 = 0.0;
        for (i, nb) in nb.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            let d = (nb.iter().map(|&k| p[k as usize]).sum::<DVec3>() / nb.len() as f64 - p[fixed + i]) * 1.7;
            p[fixed + i] += d;
            change = change.max(d.length());
        }
        if change < 1e-6 {
            break;
        }
    }
    p.split_off(fixed)
}

/// Keeps a curved face inside the model, and leaves no edge thinner than about a third of a right
/// angle on either side: the further from the seam, the deeper it lies. Where the face would come
/// out of the surface or run along just under it, it hangs lower, like a shallow cup.
pub fn hold_inside(f: &mut Filled, loops: &[Vec<DVec3>], m: &TriMesh, tree: &Bvh) {
    /// Depth for every step away from the seam: the sine of the thinnest edge.
    const SLOPE: f64 = 0.5;
    const ROUNDS: usize = 60;
    if f.extra.is_empty() || f.rough {
        return;
    }
    let mut p: Vec<DVec3> = loops.iter().flatten().copied().collect();
    let fixed = p.len();
    p.extend(&f.extra);
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); f.extra.len()];
    for t in &f.t {
        for k in (0..3).filter(|&k| t[k] as usize >= fixed) {
            nb[t[k] as usize - fixed].extend([t[(k + 1) % 3], t[(k + 2) % 3]]);
        }
    }
    let rim: Vec<(DVec3, DVec3)> = loops.iter().flat_map(|l| (0..l.len()).map(|i| (l[i], l[(i + 1) % l.len()]))).collect();
    let far = m.bounds().size().length();
    // How far a point has to move, and where to.
    let push = |q: DVec3| -> DVec3 {
        let Some(h) = tree.nearest(m, q) else { return DVec3::ZERO };
        let out = tree.winding(m, q) == 0;
        let deep = h.p.distance(q);
        let from_rim = rim
            .iter()
            .map(|&(a, b)| {
                let d = b - a;
                let t = ((q - a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0);
                q.distance(a + d * t)
            })
            .fold(f64::INFINITY, f64::min);
        let need = from_rim * SLOPE;
        if !out && deep >= need {
            return DVec3::ZERO;
        }
        let inward = if out { h.p - q } else { q - h.p }.normalize_or(-m.normal(h.tri));
        // A wall between two blocks pushed into each other isn't the outside.
        if !out && tree.winding(m, h.p - inward * far * 1e-6) != 0 {
            return DVec3::ZERO;
        }
        inward * if out { deep + need } else { need - deep }
    };
    let first: Vec<DVec3> = f.extra.par_iter().map(|q| push(*q)).collect();
    if first.iter().all(|d| *d == DVec3::ZERO) {
        return;
    }
    for round in 0..ROUNDS {
        for (i, nb) in nb.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            p[fixed + i] = nb.iter().map(|&k| p[k as usize]).sum::<DVec3>() / nb.len() as f64;
        }
        // Between two walls there may be no room for all of it, so it settles halfway.
        let part = if round + 1 < ROUNDS { 0.7 } else { 0.5 };
        let by: Vec<DVec3> = p[fixed..].par_iter().map(|q| push(*q) * part).collect();
        by.into_iter().enumerate().for_each(|(i, d)| p[fixed + i] += d);
    }
    f.extra = p.split_off(fixed);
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
