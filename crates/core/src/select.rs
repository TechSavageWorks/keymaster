//! Choosing part of a surface: brush, crease fill, drawn outlines and rings round a limb.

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
}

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
        Surface { m, nb, tree, at, round, shells: OnceLock::new() }
    }

    /// The closed shells the model is made of. Worked out once, when first needed.
    pub fn shells(&self) -> &Shells {
        self.shells.get_or_init(|| Shells::new(&self.m, &self.nb))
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

    /// Everything reachable without crossing an edge sharper than `angle` degrees.
    pub fn fill_to_creases(&self, tri: usize, angle: f64) -> Vec<usize> {
        let limit = angle.to_radians().cos();
        self.flood_from(tri, |t, k, n| {
            let _ = k;
            self.m.normal(t).dot(self.m.normal(n)) >= limit
        })
    }

    fn flood_from(&self, tri: usize, pass: impl Fn(usize, usize, usize) -> bool) -> Vec<usize> {
        let mut seen = vec![false; self.m.t.len()];
        seen[tri] = true;
        let mut out = vec![tri];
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
        const CREASE: f64 = 0.35;
        let goal = self.m.v[to as usize];
        let ahead = |v: u32| self.m.v[v as usize].distance(goal) * if snap { CREASE } else { 1.0 };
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
                if snap {
                    let n = self.nb[t as usize][k];
                    if n != NONE && self.m.normal(t as usize).dot(self.m.normal(n as usize)) < 0.88 {
                        c *= CREASE;
                    }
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
            let shell = self.flood_from(*starts.first()?, |_, _, _| true);
            self.area(&shell)
        };
        let mut best: Option<(f64, Vec<usize>)> = None;
        let mut seen: HashSet<usize> = HashSet::new();
        for s in starts {
            if seen.contains(&s) {
                continue;
            }
            let side = self.flood_from(s, |t, k, _| {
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
        let deep = if one {
            self.tree.ray(&self.m, hit.p, inward, 1e-6, f64::INFINITY)?.t
        } else {
            self.depth(hit.p, inward)?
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

    /// How far it is from a point on the outside through to the other side, over all shells.
    fn depth(&self, p: DVec3, inward: DVec3) -> Option<f64> {
        let tol = tolerance(&self.m.bounds());
        let hits = self.tree.hits(&self.m, p - inward * tol, inward);
        let mut inside = 0;
        for (i, &(t, enters)) in hits.iter().enumerate() {
            inside += if enters { 1 } else { -1 };
            // Shells resting against each other are no way out.
            if inside <= 0 && t > 2.0 * tol && hits.get(i + 1).is_none_or(|h| h.0 - t > tol) {
                return Some(t - tol);
            }
        }
        None
    }

    /// Length round the outside of everything a plane crosses at `p`.
    fn girth(&self, p: DVec3, n: DVec3) -> Option<f64> {
        let rings = plane_rings(self, p, n);
        let f = Frame::new(p, n);
        let on: Vec<&Ring> = section(&rings, &f, nearest_ring(&rings, p)?, tolerance(&self.m.bounds()))
            .into_iter()
            .map(|i| &rings[i])
            .collect();
        if let [r] = on[..] {
            return Some(r.length);
        }
        let flat: Vec<Vec<DVec2>> = on.iter().map(|r| r.p.iter().map(|q| f.to_2d(*q)).collect()).collect();
        // Stretches of one ring that run inside another don't show from outside.
        let mut sum = 0.0;
        for (i, l) in flat.iter().enumerate() {
            let piece = on[i].length / 160.0;
            for k in 0..l.len() {
                let (a, b) = (l[k], l[(k + 1) % l.len()]);
                let len = a.distance(b);
                let parts = (len / piece).ceil().clamp(1.0, 160.0);
                for j in 0..parts as usize {
                    let q = a.lerp(b, (j as f64 + 0.5) / parts);
                    if !flat.iter().enumerate().any(|(o, l)| o != i && cap::inside(q, l)) {
                        sum += len / parts;
                    }
                }
            }
        }
        Some(sum)
    }

    /// Turns a painted area into a value per vertex whose zero line is the seam.
    /// More `rounds` give a smoother line.
    pub fn seam_field(&self, painted: &[bool], rounds: usize) -> Vec<f64> {
        let mut f: Vec<f64> = (0..self.m.v.len() as u32)
            .into_par_iter()
            .map(|v| {
                let r = self.around(v);
                let on = r.iter().filter(|&&t| painted[t as usize]).count();
                if r.is_empty() { -1.0 } else { 2.0 * on as f64 / r.len() as f64 - 1.0 }
            })
            .collect();
        // Only the neighborhood of the seam changes.
        let mut near = vec![false; f.len()];
        let mut band: Vec<u32> =
            (0..f.len() as u32).filter(|&v| f[v as usize].abs() < 1.0).collect();
        band.iter().for_each(|&v| near[v as usize] = true);
        let mut from = 0;
        for _ in 0..rounds {
            let end = band.len();
            for i in from..end {
                for &t in self.around(band[i]) {
                    for k in self.m.t[t as usize] {
                        if !std::mem::replace(&mut near[k as usize], true) {
                            band.push(k);
                        }
                    }
                }
            }
            from = end;
        }
        for _ in 0..rounds.max(1) {
            let next: Vec<f64> = band
                .par_iter()
                .map(|&v| {
                    let (mut s, mut n) = (0.0, 0.0);
                    for &t in self.around(v) {
                        for k in self.m.t[t as usize] {
                            if k != v {
                                s += f[k as usize];
                                n += 1.0;
                            }
                        }
                    }
                    0.4 * f[v as usize] + 0.6 * s / n
                })
                .collect();
            band.iter().zip(next).for_each(|(&v, x)| f[v as usize] = x);
        }
        f
    }

    /// Splits triangles until none of the picked ones has an edge longer than `longest`.
    /// Returns `None` when nothing had to change. `painted` follows along.
    pub fn refine(&self, pick: impl Fn(&TriMesh, usize) -> bool, longest: f64, painted: &mut Vec<bool>) -> Option<TriMesh> {
        let mut m: Option<TriMesh> = None;
        for _ in 0..12 {
            let cur = m.as_ref().unwrap_or(&self.m);
            let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
            let mut v = Vec::new();
            for i in (0..cur.t.len()).filter(|&i| pick(cur, i)) {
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

fn split(t: &[u32; 3], e: [Option<u32>; 3], v: &[DVec3], out: &mut Vec<[u32; 3]>) {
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
