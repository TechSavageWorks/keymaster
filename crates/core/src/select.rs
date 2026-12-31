//! Choosing part of a surface: brush, crease fill, drawn outlines and rings round a limb.

use crate::areas::Areas;
use crate::bvh::{closest_on_tri, Bvh, Hit};
use crate::cap::{self, Frame};
use crate::cut::{nearest_ring, plane_rings, section, Ring};
use crate::mesh::{TriMesh, NONE};
use crate::shells::{tolerance, Shells};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::OnceLock;

/// A mesh with everything needed to work on its surface.
pub struct Surface {
    pub m: TriMesh,
    pub nb: Vec<[u32; 3]>,
    pub tree: Bvh,
    /// Triangles round each vertex, packed.
    at: Vec<u32>,
    round: Vec<u32>,
    shells: OnceLock<Shells>,
    areas: OnceLock<Areas>,
    /// How much surface the model had that this is a piece of.
    whole: OnceLock<f64>,
    /// Vertices from this one on were put in by `held`. Smoothing leaves them on their side.
    held: usize,
}

/// Neighbors whose directions agree less than this meet in a crease.
pub(crate) const CREASED: f64 = 0.88;

/// A triangle this much lower than it is long is a needle.
const NEEDLE: f64 = 0.002;
/// How many times longer than the way along the fold a detour of a drawn line is that isn't meant.
const SPUR: f64 = 2.5;

impl Surface {
    pub fn new(m: TriMesh) -> Surface {
        let (nb, tree) = rayon::join(|| m.neighbors(), || Bvh::new(&m));
        let mut at = vec![0u32; m.v.len() + 1];
        for t in &m.t {
            t.iter().for_each(|&k| at[k as usize + 1] += 1);
        }
        for i in 1..at.len() {
            at[i] += at[i - 1];
        }
        let mut next = at.clone();
        let mut round = vec![0u32; m.t.len() * 3];
        for (i, t) in m.t.iter().enumerate() {
            for &k in t {
                round[next[k as usize] as usize] = i as u32;
                next[k as usize] += 1;
            }
        }
        let held = m.v.len();
        Surface { m, nb, tree, at, round, shells: OnceLock::new(), areas: OnceLock::new(), whole: OnceLock::new(), held }
    }

    /// The closed shells the model is made of. Worked out once, when first needed.
    pub fn shells(&self) -> &Shells {
        self.shells.get_or_init(|| Shells::new(&self.m, &self.nb))
    }

    /// What belongs together on it. Takes seconds on a large model, once.
    pub fn areas(&self) -> &Areas {
        self.areas.get_or_init(|| Areas::new(self))
    }

    pub fn areas_known(&self) -> bool {
        self.areas.get().is_some()
    }

    /// The surface after some of its triangles were divided. What was found out about it stays.
    pub fn divided_into(&self, m: TriMesh) -> Surface {
        let s = Surface::new(m);
        self.whole.get().map(|w| s.whole.set(*w));
        if let Some(a) = self.areas.get() {
            let patch = (0..s.m.t.len()).into_par_iter().map(|t| self.tree.nearest(&self.m, s.m.centroid(t)).map_or(0, |h| a.patch[h.tri])).collect();
            let _ = s.areas.set(a.on(patch));
        }
        s
    }

    /// How much surface the model has, or had before anything was cut off it.
    pub fn whole(&self) -> f64 {
        self.whole.get().copied().unwrap_or_else(|| (0..self.m.t.len()).map(|t| self.m.cross(t).length() / 2.0).sum())
    }

    /// Takes over what was found out about the surface this one was cut from, so that its other
    /// parts stay what they were.
    pub fn came_from(&self, from: &Surface) {
        let _ = self.whole.set(from.whole());
        if let Some(a) = from.areas.get().and_then(|a| a.on_piece(from, self)) {
            let _ = self.areas.set(a);
        }
    }

    /// `refine`, with a new surface as the answer.
    pub fn refined<T: Copy>(&self, longest: impl Fn(&TriMesh, usize) -> f64, painted: &mut Vec<T>) -> Option<Surface> {
        let Some(a) = self.areas.get() else { return self.refine(longest, painted).map(Surface::new) };
        let mut both: Vec<(T, u32)> = painted.iter().copied().zip(a.patch.iter().copied()).collect();
        let s = Surface::new(self.refine(longest, &mut both)?);
        *painted = both.iter().map(|b| b.0).collect();
        let _ = s.areas.set(a.on(both.into_iter().map(|b| b.1).collect()));
        Some(s)
    }

    pub fn around(&self, v: u32) -> &[u32] {
        &self.round[self.at[v as usize] as usize..self.at[v as usize + 1] as usize]
    }

    pub fn pick(&self, o: DVec3, d: DVec3) -> Option<Hit> {
        self.tree.ray(&self.m, o, d, 0.0, f64::INFINITY)
    }

    /// Triangles under a round brush. With `connected`, only those joined to the hit
    /// triangle inside the brush, so the far side of a thin part stays clean.
    pub fn brush(&self, hit: &Hit, r: f64, connected: bool) -> Vec<usize> {
        if !connected {
            return self.tree.in_sphere(&self.m, hit.p, r);
        }
        let mut seen = HashSet::from([hit.tri]);
        let mut stack = vec![hit.tri];
        let mut out = Vec::new();
        while let Some(t) = stack.pop() {
            out.push(t);
            for &n in &self.nb[t] {
                if n != NONE
                    && !seen.contains(&(n as usize))
                    && closest_on_tri(hit.p, self.m.tri(n as usize)).distance(hit.p) <= r
                {
                    seen.insert(n as usize);
                    stack.push(n as usize);
                }
            }
        }
        out
    }

    fn flood_from(&self, from: &[usize], pass: impl Fn(usize, usize, usize) -> bool) -> Vec<usize> {
        let mut seen = vec![false; self.m.t.len()];
        from.iter().for_each(|&t| seen[t] = true);
        let mut out = from.to_vec();
        let mut i = 0;
        while i < out.len() {
            let t = out[i];
            i += 1;
            for k in 0..3 {
                let n = self.nb[t][k];
                if n != NONE && !seen[n as usize] && pass(t, k, n as usize) {
                    seen[n as usize] = true;
                    out.push(n as usize);
                }
            }
        }
        out
    }

    pub fn nearest_corner(&self, h: &Hit) -> u32 {
        *self.m.t[h.tri]
            .iter()
            .min_by(|&&a, &&b| {
                let d = |k: u32| self.m.v[k as usize].distance_squared(h.p);
                d(a).total_cmp(&d(b))
            })
            .unwrap()
    }

    /// Whether the surface folds or has an edge along side `k` of a triangle.
    fn creased(&self, t: usize, k: usize) -> bool {
        let n = self.nb[t][k];
        n != NONE && self.facing(t).dot(self.facing(n as usize)) < CREASED
    }

    /// Which way the surface faces at a triangle. A needle faces anywhere, so for one of those it
    /// is what the next real triangle past its long sides says.
    fn facing(&self, t: usize) -> DVec3 {
        let (mut at, mut from) = (t, NONE);
        for _ in 0..50 {
            let p = self.m.tri(at);
            let side = |k: usize| p[k].distance(p[(k + 1) % 3]);
            let long = (0..3).map(side).fold(0.0, f64::max);
            if self.m.cross(at).length() > long * long * NEEDLE {
                return self.m.normal(at);
            }
            let next = (0..3).filter(|&k| self.nb[at][k] != NONE && self.nb[at][k] != from).max_by(|&a, &b| side(a).total_cmp(&side(b)));
            let Some(k) = next else { break };
            (at, from) = (self.nb[at][k] as usize, at as u32);
        }
        self.m.normal(t)
    }

    /// Whether the triangle past side `k` rises in front of this one.
    fn folds_in(&self, t: usize, k: usize) -> bool {
        let a = self.m.v[self.m.t[t][k] as usize];
        let n = self.nb[t][k];
        n != NONE && self.m.tri(n as usize).iter().map(|&v| v - a).sum::<DVec3>().dot(self.facing(t)) > 0.0
    }

    /// The place on a fold or an edge that a click close to it means, `reach` away at most.
    /// Folds come first, because that is where parts meet.
    pub fn crease_near(&self, h: &Hit, reach: f64) -> Option<DVec3> {
        let mut seen = HashSet::from([h.tri]);
        let mut todo = vec![h.tri];
        let mut best: Option<(f64, DVec3)> = None;
        let mut meet: HashMap<u32, usize> = HashMap::new();
        while let Some(t) = todo.pop() {
            for k in 0..3 {
                let (i, j) = (self.m.t[t][k], self.m.t[t][(k + 1) % 3]);
                let (a, b) = (self.m.v[i as usize], self.m.v[j as usize]);
                let d = b - a;
                let q = a + d * ((h.p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0);
                let far = q.distance(h.p);
                let n = self.nb[t][k];
                if far > reach || n == NONE {
                    continue;
                }
                if self.creased(t, k) {
                    if i < j {
                        [i, j].into_iter().for_each(|v| *meet.entry(v).or_default() += 1);
                    }
                    let cost = if self.folds_in(t, k) { far * 0.5 } else { far };
                    if best.is_none_or(|b| cost < b.0) {
                        best = Some((cost, q));
                    }
                }
                if seen.insert(n as usize) {
                    todo.push(n as usize);
                }
            }
        }
        // The corner itself, where several of them meet right beside it.
        let (_, q) = best?;
        let corners = meet.iter().filter(|c| *c.1 > 2).map(|c| self.m.v[*c.0 as usize]);
        let near = corners.filter(|c| c.distance(q) < reach / 2.0 && c.distance(h.p) <= reach).min_by(|a, b| a.distance_squared(q).total_cmp(&b.distance_squared(q)));
        Some(near.unwrap_or(q))
    }

    /// The corner closest to `p` that lies on a fold or an edge, among the triangles within `reach`.
    pub fn creased_corner(&self, p: DVec3, from: usize, reach: f64) -> Option<u32> {
        let mut seen = HashSet::from([from]);
        let mut todo = vec![from];
        let mut best: Option<(f64, u32)> = None;
        while let Some(t) = todo.pop() {
            for k in 0..3 {
                let n = self.nb[t][k];
                if self.creased(t, k) {
                    for v in [self.m.t[t][k], self.m.t[t][(k + 1) % 3]] {
                        let far = self.m.v[v as usize].distance(p);
                        if best.is_none_or(|b| (far, v) < b) {
                            best = Some((far, v));
                        }
                    }
                }
                if n != NONE && closest_on_tri(p, self.m.tri(n as usize)).distance(p) <= reach && seen.insert(n as usize) {
                    todo.push(n as usize);
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Shortest way between two vertices along edges. Creases count as shorter when
    /// `snap` is on, so the line falls into seams and folds.
    pub fn path(&self, from: u32, to: u32, snap: bool) -> Option<Vec<u32>> {
        #[derive(PartialEq)]
        struct Item(f64, f64, u32);
        impl Eq for Item {}
        impl PartialOrd for Item {
            fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
                Some(self.cmp(o))
            }
        }
        impl Ord for Item {
            fn cmp(&self, o: &Self) -> std::cmp::Ordering {
                o.0.total_cmp(&self.0)
            }
        }
        // Parts meet in folds, so those come before an edge that runs beside them.
        const FOLD: f64 = 0.25;
        const EDGE: f64 = 0.35;
        let goal = self.m.v[to as usize];
        let ahead = |v: u32| self.m.v[v as usize].distance(goal) * if snap { FOLD } else { 1.0 };
        let mut best: HashMap<u32, (f64, u32)> = HashMap::from([(from, (0.0, NONE))]);
        let mut heap = BinaryHeap::from([Item(ahead(from), 0.0, from)]);
        while let Some(Item(_, d, v)) = heap.pop() {
            if v == to {
                let mut p = vec![to];
                let mut v = to;
                while v != from {
                    v = best[&v].1;
                    p.push(v);
                }
                p.reverse();
                return Some(p);
            }
            if d > best[&v].0 {
                continue;
            }
            for &t in self.around(v) {
                let tri = self.m.t[t as usize];
                let k = tri.iter().position(|&x| x == v).unwrap();
                let w = tri[(k + 1) % 3];
                let mut c = self.m.v[v as usize].distance(self.m.v[w as usize]);
                if snap && self.creased(t as usize, k) {
                    c *= if self.folds_in(t as usize, k) { FOLD } else { EDGE };
                }
                let nd = d + c;
                if best.get(&w).is_none_or(|b| nd < b.0) {
                    best.insert(w, (nd, v));
                    heap.push(Item(nd + ahead(w), nd, w));
                }
            }
        }
        None
    }

    /// A line along folds without its narrow detours. They come from points set a little beside the
    /// fold, and each would leave a thin fin on one of the parts. One with several of the points
    /// `set`, or further from the fold than `high`, is meant.
    pub fn without_spurs(&self, line: &[u32], set: &[u32], close: bool, high: f64) -> Vec<u32> {
        let along = |a: u32, b: u32| {
            self.around(a).iter().any(|&t| {
                let tri = self.m.t[t as usize];
                (0..3).any(|k| [(a, b), (b, a)].contains(&(tri[k], tri[(k + 1) % 3])) && self.creased(t as usize, k) && self.folds_in(t as usize, k))
            })
        };
        let long = |l: &[u32]| l.windows(2).map(|w| self.m.v[w[0] as usize].distance(self.m.v[w[1] as usize])).sum::<f64>();
        let at = |v: u32| self.m.v[v as usize];
        let slip = |l: &[u32], d: &[u32]| l.iter().filter(|v| set.contains(v)).count() < 2 && l.iter().all(|&v| d.iter().any(|&w| at(v).distance(at(w)) < high));
        let mut l = line.to_vec();
        if close && l.len() > 2 {
            // Starting on a fold, so that no detour runs across the end.
            let Some(k) = (0..l.len()).find(|&k| along(l[(k + l.len() - 1) % l.len()], l[k])) else { return l };
            l.rotate_left(k);
            l.push(l[0]);
        }
        let on: Vec<bool> = l.windows(2).map(|w| along(w[0], w[1])).collect();
        let mut out: Vec<u32> = Vec::new();
        let mut i = 0;
        while i < on.len() {
            let n = on[i..].iter().take_while(|x| **x == on[i]).count();
            let (part, end) = (&l[i..=i + n], i + n);
            let direct = (!on[i] && i > 0 && end < on.len()).then(|| self.path(l[i], l[end], true)).flatten();
            match direct {
                Some(d) if long(&d) * SPUR < long(part) && slip(part, &d) => out.extend(&d[..d.len() - 1]),
                _ => out.extend(&part[..n]),
            }
            i = end;
        }
        if !close {
            out.extend(l.last());
        }
        out
    }

    /// The smaller area a closed vertex line encloses, or `None` if it doesn't divide the
    /// surface.
    pub fn enclosed(&self, line: &[u32]) -> Option<Vec<usize>> {
        let mut walls = HashSet::new();
        for i in 0..line.len() {
            let (a, b) = (line[i], line[(i + 1) % line.len()]);
            if a != b {
                walls.insert((a.min(b), a.max(b)));
            }
        }
        // A line that doubles back on itself leaves dead ends, which wall nothing off.
        let mut starts = Vec::new();
        for (i, &a) in line.iter().enumerate() {
            let b = line[(i + 1) % line.len()];
            for &t in self.around(a) {
                let tri = self.m.t[t as usize];
                for k in 0..3 {
                    if (tri[k], tri[(k + 1) % 3]) == (a, b) || (tri[k], tri[(k + 1) % 3]) == (b, a) {
                        starts.push(t as usize);
                    }
                }
            }
        }
        let total: f64 = {
            let shell = self.flood_from(&[*starts.first()?], |_, _, _| true);
            self.area(&shell)
        };
        let mut best: Option<(f64, Vec<usize>)> = None;
        let mut seen: HashSet<usize> = HashSet::new();
        for s in starts {
            if seen.contains(&s) {
                continue;
            }
            let side = self.flood_from(&[s], |t, k, _| {
                let (a, b) = (self.m.t[t][k], self.m.t[t][(k + 1) % 3]);
                !walls.contains(&(a.min(b), a.max(b)))
            });
            seen.extend(&side);
            let a = self.area(&side);
            // Slivers pinched off where the line touches itself don't count.
            if a > total * 1e-5 && a <= total * 0.5000001 && best.as_ref().is_none_or(|b| a > b.0) {
                best = Some((a, side));
            }
        }
        best.map(|b| b.1)
    }

    pub fn area(&self, tris: &[usize]) -> f64 {
        tris.iter().map(|&t| self.m.cross(t).length() * 0.5).sum()
    }

    /// Ring where a plane through `p` (on triangle `tri`) goes round the surface.
    pub fn ring_at(&self, tri: usize, p: DVec3, n: DVec3) -> Option<(f64, Vec<DVec3>)> {
        let m = &self.m;
        let h = |k: u32| {
            let d = (m.v[k as usize] - p).dot(n);
            if d == 0.0 { 1e-12 } else { d }
        };
        let mut t = tri;
        let mut pts = Vec::new();
        let mut len = 0.0;
        for _ in 0..m.t.len().min(200_000) {
            let c = m.t[t];
            let k = (0..3).find(|&k| h(c[k]) > 0.0 && h(c[(k + 1) % 3]) <= 0.0)?;
            let (a, b) = (c[k], c[(k + 1) % 3]);
            let (ha, hb) = (h(a), h(b));
            let q = m.v[a as usize].lerp(m.v[b as usize], ha / (ha - hb));
            if let Some(l) = pts.last() {
                len += q.distance(*l);
            }
            pts.push(q);
            t = self.nb[t][k] as usize;
            if t == NONE as usize {
                return None;
            }
            if t == tri {
                len += pts[0].distance(*pts.last().unwrap());
                return Some((len, pts));
            }
        }
        None
    }

    /// Shortest ring round the limb under a clicked point: where a cut looks natural.
    /// Returns a point on the plane and its normal. Where the limb is made of several shells,
    /// the ring goes round all of them.
    pub fn limb(&self, hit: &Hit) -> Option<(DVec3, DVec3)> {
        let inward = -self.m.normal(hit.tri);
        let one = self.shells().count < 2;
        let tol = tolerance(&self.m.bounds());
        let deep = if one {
            self.tree.ray(&self.m, hit.p, inward, 1e-6, f64::INFINITY)?.t
        } else {
            self.tree.way_out(&self.m, hit.p + inward * tol, inward, tol)? + tol
        };
        let c = hit.p + inward * (deep * 0.5);
        let round = |tri: usize, p: DVec3, n: DVec3| if one { self.ring_at(tri, p, n).map(|r| r.0) } else { self.girth(p, n) };
        let axis = inward;
        let u = axis.any_orthonormal_vector();
        let w = axis.cross(u);
        let mut best = (0..36)
            .into_par_iter()
            .filter_map(|i| {
                let a = std::f64::consts::PI * i as f64 / 36.0;
                let n = u * a.cos() + w * a.sin();
                Some((round(hit.tri, hit.p, n)?, n))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        // Then let the plane tip freely round the middle of the limb.
        let mut step = 0.2;
        while step > 0.01 {
            let u = best.1.any_orthonormal_vector();
            let w = best.1.cross(u);
            let better = (0..8)
                .into_par_iter()
                .filter_map(|i| {
                    let a = std::f64::consts::TAU * i as f64 / 8.0;
                    let n = (best.1 + (u * a.cos() + w * a.sin()) * step).normalize();
                    let out = (hit.p - c) - n * (hit.p - c).dot(n);
                    if !one {
                        return Some((self.girth(c + out, n)?, n));
                    }
                    let h = self.tree.ray(&self.m, c, out, 1e-9, f64::INFINITY)?;
                    Some((round(h.tri, h.p, n)?, n))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            match better {
                Some(b) if b.0 < best.0 * 0.999 => best = b,
                _ => step *= 0.5,
            }
        }
        Some((c, best.1))
    }

    /// Length round the outside of everything a plane crosses at `p`.
    pub fn girth(&self, p: DVec3, n: DVec3) -> Option<f64> {
        let rings = plane_rings(self, p, n);
        let f = Frame::new(p, n);
        let on: Vec<&Ring> = section(&rings, &f, nearest_ring(&rings, p)?, tolerance(&self.m.bounds()))
            .into_iter()
            .map(|i| &rings[i])
            .collect();
        if let [r] = on[..] {
            return Some(r.length);
        }
        // A few hundred points say as much about a ring here as ten thousand.
        let flat: Vec<Vec<DVec2>> =
            on.iter().map(|r| r.p.iter().step_by(r.p.len() / 200 + 1).map(|q| f.to_2d(*q)).collect()).collect();
        // Stretches of one ring that run inside another don't show from outside.
        let mut sum = 0.0;
        for (i, l) in flat.iter().enumerate() {
            let piece = on[i].length / 160.0;
            let thin: f64 = (0..l.len()).map(|k| l[k].distance(l[(k + 1) % l.len()])).sum();
            let scale = if thin > 0.0 { on[i].length / thin } else { 1.0 };
            for k in 0..l.len() {
                let (a, b) = (l[k], l[(k + 1) % l.len()]);
                let len = a.distance(b);
                let parts = (len / piece).ceil().clamp(1.0, 160.0);
                for j in 0..parts as usize {
                    let q = a.lerp(b, (j as f64 + 0.5) / parts);
                    if !flat.iter().enumerate().any(|(o, l)| o != i && cap::inside(q, l)) {
                        sum += len / parts * scale;
                    }
                }
            }
        }
        Some(sum)
    }

    /// The surface with vertices added in the middle of what has none of its own: a strip or a
    /// single large triangle with every corner on the edge of the painted area. A value per vertex
    /// can't say which side those are on. Returns `None` where there are none; `painted` follows.
    /// Comes with the triangle each of the new ones was part of.
    pub fn held(&self, painted: &mut Vec<bool>, exact: bool) -> Option<(Surface, Vec<u32>)> {
        /// Narrower ones may go with their surroundings, against the size of the model. The second
        /// is for a seam that has to be exact.
        const NARROW: (f64, f64) = (0.002, 0.0002);
        let m = &self.m;
        let seam = |t: usize, k: usize| self.nb[t][k] != NONE && painted[self.nb[t][k] as usize] != painted[t];
        let mut on: HashSet<u32> = HashSet::new();
        for t in 0..m.t.len() {
            for k in (0..3).filter(|&k| seam(t, k)) {
                on.extend([m.t[t][k], m.t[t][(k + 1) % 3]]);
            }
        }
        let size = m.bounds().size().length();
        let narrow = size * if exact { NARROW.1 } else { NARROW.0 };
        // A corner a hair away from the edge goes wherever the edge does.
        let near: Vec<u32> = on.iter().flat_map(|&v| self.next_to(v).filter(move |&o| m.v[v as usize].distance(m.v[o as usize]) < size * NARROW.1)).collect();
        on.extend(near);
        let wide = |t: usize| {
            let long = (0..3).map(|k| m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize])).fold(0.0, f64::max);
            m.t[t].iter().all(|k| on.contains(k)) && m.cross(t).length() > narrow * long
        };
        let inside = |t: usize| (0..3).filter(move |&k| self.nb[t][k] != NONE && !seam(t, k));
        let mut hold: HashSet<usize> = (0..m.t.len()).filter(|&t| wide(t)).collect();
        // Slivers with more of the same on two sides of them belong to it, or the parts would keep
        // hanging together there by a hair.
        let mut slivers: HashSet<usize> = (0..m.t.len()).filter(|t| !hold.contains(t) && m.t[*t].iter().all(|k| on.contains(k))).collect();
        loop {
            // One that leads nowhere is only the pointed end of the paint.
            let ends: Vec<usize> = slivers
                .iter()
                .copied()
                .filter(|&t| inside(t).map(|k| self.nb[t][k] as usize).filter(|o| hold.contains(o) || slivers.contains(o) || !m.t[*o].iter().all(|k| on.contains(k))).count() < 2)
                .collect();
            if ends.is_empty() {
                break;
            }
            ends.iter().for_each(|t| {
                slivers.remove(t);
            });
        }
        hold.extend(slivers);
        let mut hold: Vec<usize> = hold.into_iter().collect();
        hold.sort_unstable();
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        let mut v = m.v.clone();
        let mut hearts: HashMap<usize, u32> = HashMap::new();
        for t in hold {
            let inner: Vec<usize> = inside(t).collect();
            for &k in &inner {
                let (a, b) = (m.t[t][k], m.t[t][(k + 1) % 3]);
                mids.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    v.push((m.v[a as usize] + m.v[b as usize]) * 0.5);
                    v.len() as u32 - 1
                });
            }
            if inner.is_empty() {
                v.push(m.centroid(t));
                hearts.insert(t, v.len() as u32 - 1);
            }
        }
        if mids.is_empty() && hearts.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(m.t.len() + mids.len() * 2 + hearts.len() * 2);
        let mut from = Vec::with_capacity(out.capacity());
        for (i, t) in m.t.iter().enumerate() {
            match hearts.get(&i) {
                Some(&c) => out.extend((0..3).map(|k| [t[k], t[(k + 1) % 3], c])),
                None => {
                    let e = [0, 1, 2].map(|k| {
                        let (a, b) = (t[k], t[(k + 1) % 3]);
                        mids.get(&(a.min(b), a.max(b))).copied()
                    });
                    split(t, e, &v, &mut out);
                }
            }
            from.resize(out.len(), i as u32);
        }
        *painted = from.iter().map(|&t| painted[t as usize]).collect();
        Some((Surface { held: m.v.len(), ..Surface::new(TriMesh { v, t: out }) }, from))
    }

    /// Turns a painted area into a value per vertex whose zero line is the seam: how far a vertex
    /// is from the edge of the area, negative outside. With one of the `rounds` or none that line is
    /// the edge of the paint itself; more give a smoother one. Where the edge runs along a crease
    /// it stays there.
    pub fn seam_field(&self, painted: &[bool], rounds: usize) -> Vec<f64> {
        self.seam_moved(painted, rounds, 0.0)
    }

    /// The same with the seam moved over the surface.
    pub fn seam_moved(&self, painted: &[bool], rounds: usize, shift: impl Into<Shift>) -> Vec<f64> {
        let shift: Shift = shift.into();
        let by = shift.by;
        // Past the place it is moved to.
        let wide = by.abs() * 1.5;
        /// Furthest smoothing moves the seam at the usual setting, against the size of the model.
        const ASTRAY: f64 = 0.004;
        let m = &self.m;
        let mut lines: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut creased: HashMap<u32, usize> = HashMap::new();
        // What faces each stretch: the corners across it on both sides.
        let mut faced: Vec<[u32; 4]> = Vec::new();
        for t in (0..m.t.len()).filter(|&t| painted[t]) {
            for k in 0..3 {
                let o = self.nb[t][k];
                if o != NONE && !painted[o as usize] {
                    let (a, b) = (m.t[t][k], m.t[t][(k + 1) % 3]);
                    lines.entry(a).or_default().push(b);
                    lines.entry(b).or_default().push(a);
                    if m.normal(t).dot(m.normal(o as usize)) < CREASED {
                        [a, b].into_iter().for_each(|v| *creased.entry(v).or_default() += 1);
                    }
                    let over = m.t[o as usize].into_iter().find(|v| *v != a && *v != b).unwrap_or(a);
                    faced.push([a, b, m.t[t][(k + 2) % 3], over]);
                }
            }
        }
        let asked = rounds;
        let rounds = if asked > 1 { rounds * finer(m, &lines) } else { 0 };
        // How many triangles away smoothing can still be felt.
        let felt = rounds.min((rounds as f64).sqrt().ceil() as usize * 3) + 2;
        let far = m.bounds().size().length();
        let mut f: Vec<f64> = (0..m.v.len() as u32)
            .into_par_iter()
            .map(|v| if self.around(v).first().is_some_and(|&t| painted[t as usize]) { far } else { -far })
            .collect();
        // Only the neighborhood of the seam changes. Each vertex learns from its neighbors which
        // stretch of the edge is nearest.
        let mut near: HashMap<u32, (f64, [u32; 2])> = lines.iter().map(|(&v, l)| (v, (0.0, [v, l[0]]))).collect();
        let mut band: Vec<u32> = lines.keys().copied().collect();
        band.sort_unstable();
        let mut from = 0;
        for round in 0.. {
            let end = band.len();
            // Far enough to smooth the seam, and past the place it is moved to.
            let within = band[from..].iter().any(|v| near.get(v).is_some_and(|n| n.0 < wide));
            if from == end || round >= felt && !within {
                break;
            }
            let mut next: Vec<u32> = Vec::new();
            for &v in &band[from..end] {
                for &t in self.around(v) {
                    next.extend(m.t[t as usize].into_iter().filter(|k| !near.contains_key(k)));
                }
            }
            next.sort_unstable();
            next.dedup();
            let found: Vec<(u32, (f64, [u32; 2]))> = next
                .par_iter()
                .filter_map(|&v| {
                    let p = m.v[v as usize];
                    let ends = self.around(v).iter().flat_map(|&t| m.t[t as usize]).filter_map(|k| near.get(&k)).flat_map(|n| n.1);
                    ends.flat_map(|a| lines[&a].iter().map(move |&b| [a, b]))
                        .map(|e| {
                            let [a, b] = e.map(|k| m.v[k as usize]);
                            let t = ((p - a).dot(b - a) / a.distance_squared(b).max(1e-300)).clamp(0.0, 1.0);
                            (p.distance(a.lerp(b, t)), e)
                        })
                        .min_by(|a, b| a.0.total_cmp(&b.0))
                        .map(|n| (v, n))
                })
                .collect();
            near.extend(found);
            band.extend(next);
            from = end;
        }
        near.iter().for_each(|(&v, n)| f[v as usize] = if n.0 == 0.0 { 0.0 } else { n.0 * f[v as usize].signum() });
        // A corner of the edge is smoothed too; a stretch along a crease is where it should be,
        // unless it runs up and down the small triangles of a sculpted fold.
        let most = m.bounds().size().length() * ASTRAY;
        let more = (asked.saturating_sub(1) as f64 / 13.0).sqrt();
        let reach = |v: u32| {
            let edges = self.around(v).iter().flat_map(|&t| {
                let c = m.t[t as usize].map(|k| m.v[k as usize]);
                [c[0].distance(c[1]), c[1].distance(c[2]), c[2].distance(c[0])]
            });
            let (n, long) = edges.fold((0.0, 0.0), |a, l| (a.0 + 1.0, a.1 + l));
            (long / n).min(most) * more
        };
        // Neither is the edge of a large triangle a tooth.
        let large: HashSet<u32> = (self.held as u32..m.v.len() as u32)
            .filter(|&v| near.get(&v).is_some_and(|n| n.0 > reach(v) * 1.5))
            .flat_map(|v| self.around(v).iter().flat_map(|&t| m.t[t as usize]))
            .filter(|k| lines.contains_key(k))
            .collect();
        let teeth = Teeth::new(m, &lines);
        // On shapes made of flat panels a line between two far corners is meant to be straight, and
        // so is one that ends in the edge of a panel. A row of teeth across a panel never is.
        // The triangles of a sculpt are all small, so nothing there is a panel.
        let long = |t: u32| {
            let c = m.t[t as usize].map(|k| m.v[k as usize]);
            (0..3).any(|k| c[k].distance(c[(k + 1) % 3]) > teeth.small)
        };
        let paneled = |v: u32| {
            if !self.around(v).iter().any(|&t| long(t)) {
                return false;
            }
            let turns: Vec<f64> = self
                .around(v)
                .iter()
                .flat_map(|&t| (0..3).map(move |k| (t, k)))
                .filter(|&(t, k)| m.t[t as usize][k] == v && self.nb[t as usize][k] != NONE)
                .map(|(t, k)| m.normal(t as usize).dot(m.normal(self.nb[t as usize][k] as usize)))
                .collect();
            let sharp = turns.iter().filter(|d| **d < CREASED).count();
            let hard = sharp + turns.iter().filter(|d| **d > 0.9998).count();
            let far = lines.get(&v).is_some_and(|l| l.iter().any(|&o| m.v[v as usize].distance(m.v[o as usize]) > teeth.small));
            hard * 2 >= turns.len() && (far || sharp > 0) && (creased.contains_key(&v) || !teeth.at(v))
        };
        let fixed = |v: &u32| {
            let along = |n: &usize| *n >= 2 && !teeth.at(*v);
            lines.contains_key(v) && (large.contains(v) || creased.get(v).is_some_and(along) || paneled(*v))
        };
        band.retain(|v| !fixed(v));
        // The seam only stays there while what is beside it stays on its side.
        let beside: HashSet<u32> = faced.iter().filter(|e| fixed(&e[0]) || fixed(&e[1])).flat_map(|e| [e[2], e[3]]).collect();
        // Weights that keep a straight line straight however the triangles lie.
        let weights: Vec<Vec<(u32, f64)>> = band
            .par_iter()
            .map(|&v| {
                let p = m.v[v as usize];
                let mut w: Vec<(u32, f64)> = Vec::new();
                for &t in self.around(v) {
                    let c = m.t[t as usize];
                    let k = c.iter().position(|&x| x == v).unwrap();
                    let (a, b) = (c[(k + 1) % 3], c[(k + 2) % 3]);
                    let (u, q) = (m.v[a as usize] - p, m.v[b as usize] - p);
                    let half = (u.angle_between(q) / 2.0).tan().clamp(0.0, 1e3);
                    for (x, l) in [(a, u.length()), (b, q.length())] {
                        let part = if half.is_finite() && l > 1e-12 { half / l } else { 0.0 };
                        match w.iter_mut().find(|y| y.0 == x) {
                            Some(y) => y.1 += part,
                            None => w.push((x, part)),
                        }
                    }
                }
                let all: f64 = w.iter().map(|x| x.1).sum();
                w.iter_mut().for_each(|x| x.1 /= all.max(1e-300));
                w.retain(|x| near.contains_key(&x.0));
                w
            })
            .collect();
        let start: Vec<f64> = band.iter().map(|&v| f[v as usize]).collect();
        for _ in 0..rounds {
            let next: Vec<f64> = band
                .par_iter()
                .zip(&weights)
                .map(|(&v, w)| {
                    let own = f[v as usize];
                    own + 0.6 * w.iter().map(|&(k, w)| (f[k as usize] - own) * w).sum::<f64>()
                })
                .collect();
            band.iter().zip(next).for_each(|(&v, x)| f[v as usize] = x);
        }
        // Smoothing takes the teeth off the edge. It must not carry the seam away from the paint,
        // which on coarse triangles would leave whole ones behind.
        for (&v, was) in band.iter().zip(start) {
            let reach = reach(v);
            f[v as usize] = f[v as usize].clamp(was - reach, was + reach);
            if v as usize >= self.held || was != 0.0 && beside.contains(&v) {
                let least = was.abs() * 0.3;
                f[v as usize] = if was > 0.0 { f[v as usize].max(least) } else { f[v as usize].min(-least) };
            }
        }
        let mut all: Vec<u32> = near.keys().copied().collect();
        all.sort_unstable();
        if by != 0.0 {
            all.iter().for_each(|&v| f[v as usize] += by);
        }
        self.drop_crumbs(&mut f, &all);
        for p in &shift.pulls {
            let far = self.away(&f, p.reach);
            self.pull(&mut f, &far, p);
        }
        f
    }

    /// How far each vertex is from the seam of a field, negative outside, up to `wide`. It goes from
    /// neighbor to neighbor, so a seam on the other side of a thin wall doesn't count.
    pub fn away(&self, field: &[f64], wide: f64) -> HashMap<u32, f64> {
        let m = &self.m;
        let far = |v: u32, (a, b): (DVec3, DVec3)| {
            let (p, d) = (m.v[v as usize], b - a);
            p.distance(a + d * ((p - a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0))
        };
        let mut near: HashMap<u32, (f64, (DVec3, DVec3))> = HashMap::new();
        let take = |v: u32, l: (DVec3, DVec3), near: &mut HashMap<u32, (f64, (DVec3, DVec3))>| {
            let d = far(v, l);
            let better = near.get(&v).is_none_or(|n| d < n.0 - 1e-9);
            if better {
                near.insert(v, (d, l));
            }
            better
        };
        for r in crate::cut::rings(m, &self.nb, field) {
            for (i, t) in r.crossed().enumerate() {
                let n = r.p.len();
                // The stretch in this triangle, whichever of its ends the triangle belongs to.
                for l in [(r.p[(i + n - 1) % n], r.p[i]), (r.p[i], r.p[(i + 1) % n])] {
                    m.t[t].iter().for_each(|&v| {
                        take(v, l, &mut near);
                    });
                }
            }
        }
        let mut edge: Vec<u32> = near.keys().copied().collect();
        edge.sort_unstable();
        while !edge.is_empty() {
            let mut next = Vec::new();
            for v in edge {
                let (d, l) = near[&v];
                if d < wide {
                    next.extend(self.around(v).iter().flat_map(|&t| m.t[t as usize]).filter(|&k| k != v && take(k, l, &mut near)));
                }
            }
            next.sort_unstable();
            next.dedup();
            edge = next;
        }
        near.into_iter().map(|(v, n)| (v, if field[v as usize] < 0.0 { -n.0 } else { n.0 })).collect()
    }

    /// Moves the seam of a field where one pull takes it. `far` is how far everything is from it.
    /// It stays one line: where the pull reaches over a spike or a finger, no piece of that comes
    /// off by itself.
    pub fn pull(&self, field: &mut [f64], far: &HashMap<u32, f64>, p: &Pull) {
        let mut turned: HashMap<u32, f64> = HashMap::new();
        for (v, by) in self.pulled(p) {
            let f = &mut field[v as usize];
            let was = *f;
            // Real distances, or what was dragged before would come loose from the rest.
            let d = far.get(&v).copied().unwrap_or(if *f < 0.0 { -p.reach } else { p.reach });
            *f += (d - *f) * (by * 6.0).min(1.0) + p.by * by;
            if (was < 0.0) != (*f < 0.0) {
                turned.insert(v, was);
            }
        }
        // What changed sides without touching that side goes back.
        for mut lone in self.sides(field, turned.keys().copied(), |v| turned.contains_key(&v)) {
            for v in lone.drain(..) {
                field[v as usize] = turned.remove(&v).unwrap_or(0.0);
            }
        }
        // What was cut off from its own side by that goes along.
        for side in [false, true] {
            let next = turned.iter().filter(|t| (*t.1 < 0.0) == side).flat_map(|t| self.next_to(*t.0)).filter(|v| (field[*v as usize] < 0.0) == side);
            let next: HashSet<u32> = next.collect();
            let near = |v: u32| self.m.v[v as usize].distance(p.at) < p.reach * 2.5;
            let small = self.sides(field, next.iter().copied(), near);
            let all: usize = small.iter().map(|l| next.iter().filter(|v| l.contains(v)).count()).sum();
            // One of them is the side itself, if none goes on beyond.
            let keep = if all == next.len() { (0..small.len()).max_by_key(|&i| small[i].len()) } else { None };
            for (_, l) in small.iter().enumerate().filter(|(i, _)| Some(*i) != keep) {
                l.iter().for_each(|&v| field[v as usize] *= -1.0);
            }
        }
    }

    /// The vertices next to this one.
    fn next_to(&self, v: u32) -> impl Iterator<Item = u32> + '_ {
        self.around(v).iter().flat_map(move |&t| self.m.t[t as usize]).filter(move |k| *k != v)
    }

    /// The connected areas of one side of a field that these vertices are in, without those that
    /// go on to where `on` says no.
    fn sides(&self, field: &[f64], from: impl Iterator<Item = u32>, on: impl Fn(u32) -> bool) -> Vec<Vec<u32>> {
        let mut seen: HashSet<u32> = HashSet::new();
        let mut out = Vec::new();
        for first in from {
            if !seen.insert(first) {
                continue;
            }
            let side = field[first as usize] < 0.0;
            let (mut own, mut i, mut whole) = (vec![first], 0, on(first));
            while i < own.len() {
                for k in self.next_to(own[i]) {
                    if (field[k as usize] < 0.0) == side {
                        if !on(k) {
                            whole = false;
                        } else if seen.insert(k) {
                            own.push(k);
                        }
                    }
                }
                i += 1;
            }
            if whole {
                out.push(own);
            }
        }
        out
    }

    /// The share of a pull that each vertex it reaches gets. It goes over the surface, so what is
    /// close by but on the other side of a gap or a thin wall stays where it is.
    fn pulled(&self, p: &Pull) -> Vec<(u32, f64)> {
        /// A way along the edges of triangles is up to this much longer than a straight one.
        const ZIGZAG: f64 = 1.42;
        let m = &self.m;
        let Some(hit) = self.tree.nearest(m, p.at) else { return vec![] };
        let mut far: HashMap<u32, f64> = HashMap::new();
        let mut todo = std::collections::BinaryHeap::new();
        let mut reach = |v: u32, d: f64, todo: &mut std::collections::BinaryHeap<_>| {
            if d < p.reach * ZIGZAG && far.get(&v).is_none_or(|was| d < *was) {
                far.insert(v, d);
                todo.push((std::cmp::Reverse(Far(d)), v));
            }
            far.get(&v).copied()
        };
        m.t[hit.tri].iter().for_each(|&v| {
            reach(v, m.v[v as usize].distance(p.at), &mut todo);
        });
        while let Some((std::cmp::Reverse(Far(d)), v)) = todo.pop() {
            if reach(v, f64::INFINITY, &mut todo).is_some_and(|best| best < d) {
                continue;
            }
            for &t in self.around(v) {
                for k in m.t[t as usize] {
                    reach(k, d + m.v[v as usize].distance(m.v[k as usize]), &mut todo);
                }
            }
        }
        far.into_iter()
            .filter_map(|(v, d)| {
                let x = m.v[v as usize].distance(p.at).max(d / ZIGZAG) / p.reach;
                (x < 1.0).then(|| (v, (1.0 - x * x).powi(2)))
            })
            .collect()
    }

    /// The pull that takes the seam to a spot on the surface, and at least so much of the line
    /// beside it along. `None` where the distance isn't known.
    pub fn pull_to(&self, far: &HashMap<u32, f64>, at: DVec3, reach: f64) -> Option<Pull> {
        /// Against how far it goes. With less the seam would tear off there.
        const LEAST: f64 = 2.2;
        let hit = self.tree.nearest(&self.m, at)?;
        let [a, b, c] = self.m.tri(hit.tri);
        let n = (b - a).cross(c - a);
        let part = |u: DVec3, v: DVec3| (u - hit.p).cross(v - hit.p).dot(n) / n.length_squared().max(1e-300);
        let [Some(x), Some(y), Some(z)] = self.m.t[hit.tri].map(|v| far.get(&v)) else { return None };
        let t = [x, y, z];
        let by = -(t[0] * part(b, c) + t[1] * part(c, a) + t[2] * part(a, b));
        Some(Pull { at: hit.p, by, reach: reach.max(by.abs() * LEAST) })
    }

    /// Smoothing can leave specks of one side in the other, and the paint can miss a triangle. They
    /// go with what is round them, so the cut makes no crumbs of its own.
    fn drop_crumbs(&self, f: &mut [f64], band: &[u32]) {
        /// Largest speck, against the whole surface.
        const SPECK: f64 = 2e-5;
        let m = &self.m;
        let around = |v: u32| self.around(v).iter().copied();
        let own = |v: u32| around(v).map(|t| m.cross(t as usize).length() / 6.0).sum::<f64>();
        let most = (0..m.t.len()).into_par_iter().map(|t| m.cross(t).length() / 2.0).sum::<f64>() * SPECK;
        let mut seen: HashSet<u32> = HashSet::new();
        for &first in band {
            if !seen.insert(first) {
                continue;
            }
            let side = f[first as usize] >= 0.0;
            let (mut speck, mut i, mut size, mut edge) = (vec![first], 0, 0.0, false);
            while i < speck.len() && size <= most {
                size += own(speck[i]);
                for k in around(speck[i]).flat_map(|t| m.t[t as usize]) {
                    if (f[k as usize] >= 0.0) != side {
                        edge = true;
                    } else if seen.insert(k) {
                        speck.push(k);
                    }
                }
                i += 1;
            }
            if i == speck.len() && size <= most && edge {
                speck.iter().for_each(|&v| f[v as usize] = if side { -f[v as usize].max(1e-9) } else { -f[v as usize] });
            } else {
                // A large side was looked at only in part; the rest of it needs no second look.
                let mut left: Vec<u32> = speck.split_off(i.min(speck.len()));
                while let Some(v) = left.pop() {
                    for k in around(v).flat_map(|t| m.t[t as usize]) {
                        if (f[k as usize] >= 0.0) == side && seen.insert(k) {
                            left.push(k);
                        }
                    }
                }
            }
        }
    }

    /// Splits triangles until none has an edge longer than `longest` says for it.
    /// Returns `None` when nothing had to change. `painted` follows along.
    pub fn refine<T: Copy>(&self, longest: impl Fn(&TriMesh, usize) -> f64, painted: &mut Vec<T>) -> Option<TriMesh> {
        let mut m: Option<TriMesh> = None;
        for _ in 0..12 {
            let cur = m.as_ref().unwrap_or(&self.m);
            let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
            let mut v = Vec::new();
            for i in 0..cur.t.len() {
                let longest = longest(cur, i);
                if longest == f64::INFINITY {
                    continue;
                }
                let t = cur.t[i];
                // Longest edge only, so triangles stay well shaped.
                let k = (0..3)
                    .max_by(|&a, &b| {
                        let l = |k: usize| cur.v[t[k] as usize].distance_squared(cur.v[t[(k + 1) % 3] as usize]);
                        l(a).total_cmp(&l(b))
                    })
                    .unwrap();
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let (pa, pb) = (cur.v[a as usize], cur.v[b as usize]);
                if pa.distance(pb) > longest {
                    mids.entry((a.min(b), a.max(b))).or_insert_with(|| {
                        v.push((pa + pb) * 0.5);
                        (cur.v.len() + v.len() - 1) as u32
                    });
                }
            }
            if mids.is_empty() || cur.t.len() > 6_000_000 {
                break;
            }
            let mut out = TriMesh { v: cur.v.clone(), t: Vec::with_capacity(cur.t.len() + mids.len() * 2) };
            out.v.extend(v);
            let mut paint = Vec::with_capacity(out.t.capacity());
            for (i, t) in cur.t.iter().enumerate() {
                let e = [0, 1, 2].map(|k| {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    mids.get(&(a.min(b), a.max(b))).copied()
                });
                let before = out.t.len();
                split(t, e, &out.v, &mut out.t);
                paint.resize(paint.len() + out.t.len() - before, painted[i]);
            }
            *painted = paint;
            m = Some(out);
        }
        m
    }
}

/// Where a seam is moved to from the edge of the paint, over the surface.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shift {
    /// All of it, mm outward or, below zero, into the area.
    pub by: f64,
    /// Places where it was dragged further, in the order that was done.
    pub pulls: Vec<Pull>,
}

/// One place where a seam was dragged somewhere else.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pull {
    /// The spot it was dragged to.
    pub at: DVec3,
    /// How far it moved there, mm outward.
    pub by: f64,
    /// How far from there the line follows, less and less.
    pub reach: f64,
}

impl From<f64> for Shift {
    fn from(by: f64) -> Shift {
        Shift { by, pulls: vec![] }
    }
}

impl From<&Shift> for Shift {
    fn from(s: &Shift) -> Shift {
        s.clone()
    }
}

/// A distance that can be sorted.
#[derive(PartialEq)]
struct Far(f64);

impl Eq for Far {}

impl PartialOrd for Far {
    fn partial_cmp(&self, o: &Far) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}

impl Ord for Far {
    fn cmp(&self, o: &Far) -> std::cmp::Ordering {
        self.0.total_cmp(&o.0)
    }
}

pub(crate) fn split(t: &[u32; 3], e: [Option<u32>; 3], v: &[DVec3], out: &mut Vec<[u32; 3]>) {
    let n = e.iter().flatten().count();
    let turn = |k: usize| ([t[k], t[(k + 1) % 3], t[(k + 2) % 3]], [e[k], e[(k + 1) % 3], e[(k + 2) % 3]]);
    match n {
        0 => out.push(*t),
        1 => {
            let ([a, b, c], [m, ..]) = turn(e.iter().position(|x| x.is_some()).unwrap());
            let m = m.unwrap();
            out.extend([[a, m, c], [m, b, c]]);
        }
        2 => {
            // Rotate so the untouched edge comes last: middles on ab and bc.
            let ([a, b, c], [m, k, _]) = turn((e.iter().position(|x| x.is_none()).unwrap() + 1) % 3);
            let (m, k) = (m.unwrap(), k.unwrap());
            out.push([m, b, k]);
            let d = |x: u32, y: u32| v[x as usize].distance_squared(v[y as usize]);
            if d(a, k) < d(m, c) {
                out.extend([[a, m, k], [a, k, c]]);
            } else {
                out.extend([[a, m, c], [m, k, c]]);
            }
        }
        _ => {
            let [m, k, l] = e.map(|x| x.unwrap());
            out.extend([[t[0], m, l], [m, t[1], k], [l, k, t[2]], [m, k, l]]);
        }
    }
}

/// How many times more rounds of smoothing a seam needs than one with coarse triangles. A round
/// reaches one triangle far, so on a finely sculpted model it would hardly do anything.
fn finer(m: &TriMesh, lines: &HashMap<u32, Vec<u32>>) -> usize {
    /// Triangles along a seam that need no more than one.
    const PLAIN: f64 = 130.0;
    const MOST: f64 = 16.0;
    let mut seen: HashSet<u32> = HashSet::new();
    // Length and number of edges of each seam.
    let mut seams: Vec<(f64, usize)> = Vec::new();
    for &first in lines.keys() {
        if !seen.insert(first) {
            continue;
        }
        let (mut todo, mut long, mut edges) = (vec![first], 0.0, 0);
        while let Some(a) = todo.pop() {
            for &b in &lines[&a] {
                long += m.v[a as usize].distance(m.v[b as usize]) / 2.0;
                edges += 1;
                if seen.insert(b) {
                    todo.push(b);
                }
            }
        }
        seams.push((long, edges / 2));
    }
    let longest = seams.iter().map(|s| s.0).fold(0.0, f64::max);
    let edges = seams.iter().filter(|s| s.0 > longest * 0.15).map(|s| s.1).min().unwrap_or(0);
    (edges as f64 / PLAIN).powi(2).clamp(1.0, MOST).round() as usize
}

/// Finds where a line along the edges of triangles goes back and forth like a saw.
struct Teeth<'a> {
    m: &'a TriMesh,
    lines: &'a HashMap<u32, Vec<u32>>,
    /// Longest an edge can be and still count as a tooth.
    small: f64,
}

impl<'a> Teeth<'a> {
    /// Edges looked at on each side.
    const REACH: usize = 4;
    /// Turning that leads nowhere, in radians.
    const IDLE: f64 = 0.7;

    fn new(m: &'a TriMesh, lines: &'a HashMap<u32, Vec<u32>>) -> Self {
        let long: f64 = lines.iter().flat_map(|(&a, l)| l.iter().map(move |&b| m.v[a as usize].distance(m.v[b as usize]))).sum();
        // Every edge was counted from both ends. The corners of a plain shape are far apart.
        Teeth { m, lines, small: long / 2.0 / 60.0 }
    }

    fn at(&self, v: u32) -> bool {
        let Some([a, b]) = self.lines[&v].get(..2) else { return false };
        let walk = |mut to: u32| {
            let (mut from, mut l) = (v, vec![to]);
            while let ([p, q], true) = (&self.lines[&to][..], l.len() < Self::REACH) {
                (from, to) = (to, if *p == from { *q } else { *p });
                l.push(to);
            }
            l
        };
        let mut path = walk(*a);
        path.reverse();
        path.push(v);
        path.extend(walk(*b));
        let steps: Vec<DVec3> = path.windows(2).map(|w| self.m.v[w[1] as usize] - self.m.v[w[0] as usize]).collect();
        let mean = steps.iter().map(|s| s.length()).sum::<f64>() / steps.len() as f64;
        let turned: f64 = steps.windows(2).map(|w| w[0].angle_between(w[1])).filter(|a| a.is_finite()).sum();
        mean < self.small && turned - steps[0].angle_between(steps[steps.len() - 1]) > Self::IDLE
    }
}
