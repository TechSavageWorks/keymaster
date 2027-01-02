//! Bounding volume hierarchy for picking, brushing and wall checks.

use crate::mesh::{Aabb, TriMesh};
use glam::DVec3;

struct Node {
    b: Aabb,
    /// Leaf: first index into `order`. Inner: right child (left child is next in the array).
    at: u32,
    count: u32,
}

pub struct Bvh {
    nodes: Vec<Node>,
    order: Vec<u32>,
}

#[derive(Clone, Copy, Debug)]
pub struct Hit {
    pub t: f64,
    pub tri: usize,
    pub p: DVec3,
}

impl Bvh {
    pub fn new(m: &TriMesh) -> Bvh {
        let boxes: Vec<Aabb> = (0..m.t.len())
            .map(|i| {
                let mut b = Aabb::EMPTY;
                m.tri(i).into_iter().for_each(|p| b.add(p));
                b
            })
            .collect();
        let mids: Vec<DVec3> = boxes.iter().map(|b| b.center()).collect();
        let mut bvh = Bvh {
            nodes: Vec::with_capacity(m.t.len() / 2 + 1),
            order: (0..m.t.len() as u32).collect(),
        };
        if !m.t.is_empty() {
            bvh.build(&boxes, &mids, 0, m.t.len());
        }
        bvh
    }

    fn build(&mut self, boxes: &[Aabb], mids: &[DVec3], from: usize, to: usize) {
        let mut b = Aabb::EMPTY;
        let mut c = Aabb::EMPTY;
        for &i in &self.order[from..to] {
            b = b.union(boxes[i as usize]);
            c.add(mids[i as usize]);
        }
        let id = self.nodes.len();
        self.nodes.push(Node { b, at: from as u32, count: (to - from) as u32 });
        if to - from <= 4 {
            return;
        }
        let s = c.size();
        let axis = if s.x >= s.y && s.x >= s.z { 0 } else if s.y >= s.z { 1 } else { 2 };
        let mid = (from + to) / 2;
        self.order[from..to].select_nth_unstable_by(mid - from, |&a, &b| {
            mids[a as usize][axis].total_cmp(&mids[b as usize][axis])
        });
        self.build(boxes, mids, from, mid);
        let right = self.nodes.len() as u32;
        self.build(boxes, mids, mid, to);
        self.nodes[id].at = right;
        self.nodes[id].count = 0;
    }

    /// Nearest hit beyond `min_t` and before `max_t`. `d` need not be unit length.
    pub fn ray(&self, m: &TriMesh, o: DVec3, d: DVec3, min_t: f64, max_t: f64) -> Option<Hit> {
        let mut best: Option<Hit> = None;
        let mut far = max_t;
        self.walk_ray(m, o, d, min_t, &mut far, &mut |h, far| {
            *far = h.t;
            best = Some(h);
        });
        best
    }

    /// Calls `f` for every hit; `f` may pull `far` closer to prune.
    fn walk_ray(
        &self, m: &TriMesh, o: DVec3, d: DVec3, min_t: f64, far: &mut f64,
        f: &mut impl FnMut(Hit, &mut f64),
    ) {
        if self.nodes.is_empty() {
            return;
        }
        let inv = d.recip();
        let enter = |b: &Aabb, far: f64| -> Option<f64> {
            let (mut lo, mut hi) = (min_t, far);
            for k in 0..3 {
                if d[k] == 0.0 {
                    if o[k] < b.min[k] || o[k] > b.max[k] {
                        return None;
                    }
                    continue;
                }
                let (a, c) = ((b.min[k] - o[k]) * inv[k], (b.max[k] - o[k]) * inv[k]);
                lo = lo.max(a.min(c));
                hi = hi.min(a.max(c));
            }
            (lo <= hi).then_some(lo)
        };
        let mut stack = vec![0u32];
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if enter(&n.b, *far).is_none() {
                continue;
            }
            if n.count > 0 {
                for &t in &self.order[n.at as usize..(n.at + n.count) as usize] {
                    if let Some(h) = ray_tri(m, t as usize, o, d) {
                        if h.t > min_t && h.t < *far {
                            f(h, far);
                        }
                    }
                }
            } else {
                let (l, r) = (i + 1, n.at);
                let (el, er) = (
                    enter(&self.nodes[l as usize].b, *far),
                    enter(&self.nodes[r as usize].b, *far),
                );
                match (el, er) {
                    (Some(a), Some(b)) if a <= b => stack.extend([r, l]),
                    (Some(_), Some(_)) => stack.extend([l, r]),
                    (Some(_), None) => stack.push(l),
                    (None, Some(_)) => stack.push(r),
                    _ => {}
                }
            }
        }
    }

    /// Winding of the surface round a point: 0 outside, 1 inside one solid.
    pub fn winding(&self, m: &TriMesh, p: DVec3) -> i32 {
        // An odd direction, so the ray does not run along edges of modeled shapes.
        let d = DVec3::new(0.5377, 0.2713, 0.7982);
        let mut w = 0;
        let mut far = f64::INFINITY;
        self.walk_ray(m, p, d, 0.0, &mut far, &mut |h, _| {
            w += if m.cross(h.tri).dot(d) > 0.0 { 1 } else { -1 };
        });
        w
    }

    /// Every place a ray meets the surface, nearest first, and whether it goes in there.
    pub fn hits(&self, m: &TriMesh, o: DVec3, d: DVec3) -> Vec<(f64, bool)> {
        let mut out = Vec::new();
        let mut far = f64::INFINITY;
        self.walk_ray(m, o, d, 0.0, &mut far, &mut |h, _| {
            out.push((h.t, m.cross(h.tri).dot(d) < 0.0));
        });
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Every triangle a ray runs through, in no order, and how far off.
    pub fn through(&self, m: &TriMesh, o: DVec3, d: DVec3) -> Vec<(f64, usize)> {
        let mut out = Vec::new();
        let mut far = f64::INFINITY;
        self.walk_ray(m, o, d, 0.0, &mut far, &mut |h, _| out.push((h.t, h.tri)));
        out
    }

    /// How far a ray that starts inside goes until it is out in the open. Surfaces of shells
    /// that overlap, or rest against each other within `tol`, are no way out.
    pub fn way_out(&self, m: &TriMesh, o: DVec3, d: DVec3, tol: f64) -> Option<f64> {
        let hits = self.hits(m, o, d);
        // Everything it leaves and never entered is what it starts in.
        let mut inside: i32 = hits.iter().map(|h| if h.1 { -1 } else { 1 }).sum();
        for (i, &(t, enters)) in hits.iter().enumerate() {
            inside += if enters { 1 } else { -1 };
            if inside <= 0 && hits.get(i + 1).is_none_or(|h| h.0 - t > tol) {
                return Some(t);
            }
        }
        None
    }

    /// Triangles a plane may cross: a few too many, never too few.
    pub fn near_plane(&self, o: DVec3, n: DVec3) -> Vec<u32> {
        let mut out = Vec::new();
        let mut stack = if self.nodes.is_empty() { vec![] } else { vec![0u32] };
        while let Some(i) = stack.pop() {
            let node = &self.nodes[i as usize];
            let reach = (node.b.size() * 0.5).dot(n.abs());
            if (node.b.center() - o).dot(n).abs() > reach * (1.0 + 1e-9) + 1e-9 {
                continue;
            }
            if node.count > 0 {
                out.extend(&self.order[node.at as usize..(node.at + node.count) as usize]);
            } else {
                stack.extend([i + 1, node.at]);
            }
        }
        out
    }

    /// Whether the surface comes within `r` of a point.
    pub fn within(&self, m: &TriMesh, p: DVec3, r: f64) -> bool {
        let mut stack = if self.nodes.is_empty() { vec![] } else { vec![0u32] };
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if box_dist2(&n.b, p) > r * r {
                continue;
            }
            if n.count == 0 {
                stack.extend([i + 1, n.at]);
            } else if self.order[n.at as usize..(n.at + n.count) as usize]
                .iter()
                .any(|&t| closest_on_tri(p, m.tri(t as usize)).distance_squared(p) <= r * r)
            {
                return true;
            }
        }
        false
    }

    /// Nearest point of the surface.
    pub fn nearest(&self, m: &TriMesh, p: DVec3) -> Option<Hit> {
        self.nearest_within(m, p, f64::INFINITY)
    }

    /// The same, if it is closer than `r`. Deep inside a model that is known at once, while a search
    /// for the nearest wall would try most of them.
    pub fn nearest_within(&self, m: &TriMesh, p: DVec3, r: f64) -> Option<Hit> {
        let most = r * r;
        let mut best: Option<Hit> = None;
        let mut stack = vec![0u32];
        if self.nodes.is_empty() {
            return None;
        }
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            let limit = best.map_or(most, |h| h.t);
            if box_dist2(&n.b, p) >= limit {
                continue;
            }
            if n.count > 0 {
                for &t in &self.order[n.at as usize..(n.at + n.count) as usize] {
                    let q = closest_on_tri(p, m.tri(t as usize));
                    let d = q.distance_squared(p);
                    if d < best.map_or(most, |h| h.t) {
                        best = Some(Hit { t: d, tri: t as usize, p: q });
                    }
                }
            } else {
                let (l, r) = (i + 1, n.at);
                if box_dist2(&self.nodes[l as usize].b, p) < box_dist2(&self.nodes[r as usize].b, p) {
                    stack.extend([r, l]);
                } else {
                    stack.extend([l, r]);
                }
            }
        }
        best.map(|h| Hit { t: h.t.sqrt(), ..h })
    }

    /// Triangles that come within `r` of a point.
    pub fn in_sphere(&self, m: &TriMesh, p: DVec3, r: f64) -> Vec<usize> {
        let mut out = Vec::new();
        let mut stack = vec![0u32];
        if self.nodes.is_empty() {
            return out;
        }
        while let Some(i) = stack.pop() {
            let n = &self.nodes[i as usize];
            if box_dist2(&n.b, p) > r * r {
                continue;
            }
            if n.count > 0 {
                out.extend(
                    self.order[n.at as usize..(n.at + n.count) as usize]
                        .iter()
                        .map(|&t| t as usize)
                        .filter(|&t| closest_on_tri(p, m.tri(t)).distance_squared(p) <= r * r),
                );
            } else {
                stack.extend([i + 1, n.at]);
            }
        }
        out
    }
}

fn box_dist2(b: &Aabb, p: DVec3) -> f64 {
    (b.min - p).max(p - b.max).max(DVec3::ZERO).length_squared()
}

/// Where a ray hits one triangle.
pub fn ray_tri(m: &TriMesh, i: usize, o: DVec3, d: DVec3) -> Option<Hit> {
    let [a, b, c] = m.tri(i);
    let (e1, e2) = (b - a, c - a);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det == 0.0 {
        return None;
    }
    let s = o - a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = d.dot(q) / det;
    if u < 0.0 || v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) / det;
    Some(Hit { t, tri: i, p: o + d * t })
}

pub fn closest_on_tri(p: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return a + ab * (d1 / (d1 - d3));
    }
    let cp = p - c;
    let (d5, d6) = (ab.dot(cp), ac.dot(cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return a + ac * (d2 / (d2 - d6));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        return b + (c - b) * ((d4 - d3) / ((d4 - d3) + (d5 - d6)));
    }
    let k = 1.0 / (va + vb + vc);
    a + ab * (vb * k) + ac * (vc * k)
}
