//! Indexed triangle mesh and the topology helpers everything else builds on.
//! Units are millimeters. A solid is closed and wound counterclockwise seen from outside.

use glam::{DAffine3, DVec3};
use rayon::prelude::*;
use std::collections::HashMap;

pub const NONE: u32 = u32::MAX;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TriMesh {
    pub v: Vec<DVec3>,
    pub t: Vec<[u32; 3]>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Aabb {
    pub min: DVec3,
    pub max: DVec3,
}

impl Aabb {
    pub const EMPTY: Aabb = Aabb {
        min: DVec3::splat(f64::INFINITY),
        max: DVec3::splat(f64::NEG_INFINITY),
    };
    pub fn add(&mut self, p: DVec3) {
        self.min = self.min.min(p);
        self.max = self.max.max(p);
    }
    pub fn union(self, o: Aabb) -> Aabb {
        Aabb { min: self.min.min(o.min), max: self.max.max(o.max) }
    }
    pub fn size(&self) -> DVec3 {
        (self.max - self.min).max(DVec3::ZERO)
    }
    pub fn center(&self) -> DVec3 {
        (self.min + self.max) * 0.5
    }
    pub fn overlaps(&self, o: &Aabb) -> bool {
        self.min.cmple(o.max).all() && o.min.cmple(self.max).all()
    }
    pub fn grown(&self, by: f64) -> Aabb {
        Aabb { min: self.min - by, max: self.max + by }
    }
    /// The stretch of a segment inside the box.
    pub fn clip(&self, p: DVec3, q: DVec3) -> Option<(DVec3, DVec3)> {
        let d = q - p;
        let (mut lo, mut hi) = (0.0f64, 1.0f64);
        for k in 0..3 {
            if d[k] == 0.0 {
                if p[k] < self.min[k] || p[k] > self.max[k] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((self.min[k] - p[k]) / d[k], (self.max[k] - p[k]) / d[k]);
            lo = lo.max(a.min(b));
            hi = hi.min(a.max(b));
        }
        (lo <= hi).then(|| (p + d * lo, p + d * hi))
    }
    pub fn is_empty(&self) -> bool {
        self.min.x > self.max.x
    }
}

/// How sound a mesh is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Health {
    /// Edges with a triangle on one side only.
    pub open_edges: usize,
    /// Edges shared by more than two triangles, or by two that disagree about direction.
    pub bad_edges: usize,
}

impl Health {
    pub fn closed(&self) -> bool {
        self.open_edges == 0 && self.bad_edges == 0
    }
}

impl TriMesh {
    pub fn tri(&self, i: usize) -> [DVec3; 3] {
        self.t[i].map(|k| self.v[k as usize])
    }

    /// Twice-area normal of a triangle.
    pub fn cross(&self, i: usize) -> DVec3 {
        let [a, b, c] = self.tri(i);
        (b - a).cross(c - a)
    }

    pub fn normal(&self, i: usize) -> DVec3 {
        self.cross(i).normalize_or_zero()
    }

    pub fn centroid(&self, i: usize) -> DVec3 {
        let [a, b, c] = self.tri(i);
        (a + b + c) / 3.0
    }

    pub fn bounds(&self) -> Aabb {
        let mut b = Aabb::EMPTY;
        for &p in &self.v {
            b.add(p);
        }
        b
    }

    pub fn volume(&self) -> f64 {
        if self.v.is_empty() {
            return 0.0;
        }
        let o = self.v[0];
        self.t
            .iter()
            .map(|t| {
                let [a, b, c] = t.map(|k| self.v[k as usize] - o);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    pub fn transformed(&self, m: &DAffine3) -> TriMesh {
        let v = self.v.iter().map(|p| m.transform_point3(*p)).collect();
        let mut t = self.t.clone();
        if m.matrix3.determinant() < 0.0 {
            t.iter_mut().for_each(|t| t.swap(1, 2));
        }
        TriMesh { v, t }
    }

    pub fn flip(&mut self) {
        self.t.iter_mut().for_each(|t| t.swap(1, 2));
    }

    pub fn append(&mut self, o: &TriMesh) {
        let base = self.v.len() as u32;
        self.v.extend_from_slice(&o.v);
        self.t.extend(o.t.iter().map(|t| t.map(|k| k + base)));
    }

    /// Drops vertices no triangle uses.
    pub fn compact(&mut self) {
        *self = TriMesh::from_shared(&self.v, std::mem::take(&mut self.t));
    }

    /// Mesh from triangles that index into a larger vertex list.
    pub fn from_shared(v: &[DVec3], mut t: Vec<[u32; 3]>) -> TriMesh {
        let mut out = Vec::new();
        let mut take = |k: &mut u32, m: &mut u32| {
            if *m == NONE {
                *m = out.len() as u32;
                out.push(v[*k as usize]);
            }
            *k = *m;
        };
        if t.len() * 8 < v.len() {
            let mut map = HashMap::with_capacity(t.len());
            t.iter_mut().flatten().for_each(|k| {
                let m = map.entry(*k).or_insert(NONE);
                take(k, m)
            });
        } else {
            let mut map = vec![NONE; v.len()];
            t.iter_mut().flatten().for_each(|k| {
                let i = *k as usize;
                take(k, &mut map[i])
            });
        }
        TriMesh { v: out, t }
    }

    /// Mesh made of the listed triangles.
    pub fn subset(&self, tris: impl IntoIterator<Item = usize>) -> TriMesh {
        TriMesh::from_shared(&self.v, tris.into_iter().map(|i| self.t[i]).collect())
    }

    /// Joins vertices at the same place and drops triangles that collapse.
    /// Coordinates are compared as f32, which is what STL files store.
    pub fn weld(&mut self) {
        let mut map: HashMap<[u32; 3], u32> = HashMap::with_capacity(self.v.len() / 2);
        let mut v = Vec::with_capacity(self.v.len() / 2);
        let remap: Vec<u32> = self
            .v
            .iter()
            .map(|p| {
                // Adding zero turns -0.0 into 0.0 so both land in one place.
                let key = [p.x, p.y, p.z].map(|c| (c as f32 + 0.0).to_bits());
                *map.entry(key).or_insert_with(|| {
                    v.push(*p);
                    v.len() as u32 - 1
                })
            })
            .collect();
        self.v = v;
        self.t = self
            .t
            .iter()
            .map(|t| t.map(|k| remap[k as usize]))
            .filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0])
            .collect();
    }

    pub fn health(&self) -> Health {
        let edges = sorted_edges(&self.t);
        let mut h = Health::default();
        let mut i = 0;
        while i < edges.len() {
            let mut j = i;
            let (mut fwd, mut back) = (0, 0);
            while j < edges.len() && edges[j].0 == edges[i].0 {
                if edges[j].1 & 1 == 0 { fwd += 1 } else { back += 1 }
                j += 1;
            }
            if fwd + back == 1 {
                h.open_edges += 1;
            } else if fwd != back {
                h.bad_edges += 1;
            }
            i = j;
        }
        h
    }

    /// Per triangle, the neighbor across each edge (edge `k` runs from corner `k` to `k+1`).
    /// Where more than two triangles share an edge they are paired by angle, so each
    /// pair bounds a wedge of solid. Open edges give `NONE`.
    pub fn neighbors(&self) -> Vec<[u32; 3]> {
        let edges = sorted_edges(&self.t);
        let mut out = vec![[NONE; 3]; self.t.len()];
        let mut link = |a: u32, b: u32| {
            out[(a / 3) as usize][(a % 3) as usize] = b / 3;
            out[(b / 3) as usize][(b % 3) as usize] = a / 3;
        };
        let mut i = 0;
        while i < edges.len() {
            let mut j = i + 1;
            while j < edges.len() && edges[j].0 == edges[i].0 {
                j += 1;
            }
            let run = &edges[i..j];
            if run.len() == 2 {
                if run[0].1 & 1 != run[1].1 & 1 {
                    link(run[0].1 >> 1, run[1].1 >> 1);
                }
            } else if run.len() > 2 {
                self.pair_by_angle(run, &mut link);
            }
            i = j;
        }
        out
    }

    fn pair_by_angle(&self, run: &[(u64, u32)], link: &mut impl FnMut(u32, u32)) {
        let (lo, hi) = ((run[0].0 >> 32) as usize, (run[0].0 & 0xffff_ffff) as usize);
        let axis = (self.v[hi] - self.v[lo]).normalize_or_zero();
        let u = axis.any_orthonormal_vector();
        let w = axis.cross(u);
        let mut fans: Vec<(f64, bool, u32)> = run
            .iter()
            .map(|&(_, h)| {
                let he = h >> 1;
                let opp = self.t[(he / 3) as usize][((he % 3 + 2) % 3) as usize];
                let d = self.v[opp as usize] - self.v[lo];
                (d.dot(w).atan2(d.dot(u)), h & 1 == 0, he)
            })
            .collect();
        fans.sort_by(|a, b| a.0.total_cmp(&b.0));
        // Solid lies on one side of a forward triangle, so it pairs with the
        // backward triangle that comes before it going round the edge.
        let n = fans.len();
        let mut used = vec![false; n];
        for i in 0..n {
            if !fans[i].1 || used[i] {
                continue;
            }
            for s in 1..n {
                let j = (i + n - s) % n;
                if !fans[j].1 && !used[j] {
                    used[i] = true;
                    used[j] = true;
                    link(fans[i].2, fans[j].2);
                    break;
                }
            }
        }
    }

    /// Labels triangles by connected shell. Returns labels and the shell count.
    pub fn shells(&self, nb: &[[u32; 3]]) -> (Vec<u32>, usize) {
        flood(self.t.len(), |t, f| {
            for &n in &nb[t] {
                if n != NONE {
                    f(n as usize);
                }
            }
        })
    }

    /// The mesh without loose shells smaller than `least` every way, or a few times that with next
    /// to no volume, or without any thickness: specks, flakes, films and bubbles that no printer
    /// makes, which a cut or a boolean can leave behind. `None` where there are none.
    pub fn without_specks(&self, least: f64) -> Option<TriMesh> {
        let (of, n) = self.shells(&self.neighbors());
        if n < 2 {
            return None;
        }
        let mut size = vec![Aabb::EMPTY; n];
        let mut volume = vec![0.0; n];
        let mut area = vec![0.0; n];
        for (t, s) in of.iter().enumerate() {
            area[*s as usize] += self.cross(t).length() / 2.0;
            let [a, b, c] = self.tri(t);
            [a, b, c].into_iter().for_each(|p| size[*s as usize].add(p));
            volume[*s as usize] += a.dot(b.cross(c)) / 6.0;
        }
        let little = |i: usize| volume[i].abs() < 0.5 * least.powi(3);
        let flake = |i: usize| size[i].size().max_element() < 4.0 * least && little(i);
        // Two sides on top of each other, however large.
        let film = |i: usize| little(i) && volume[i].abs() < area[i] * least * 0.005;
        let speck: Vec<bool> = (0..n).map(|i| size[i].size().max_element() < least || flake(i) || film(i)).collect();
        // Never all of it.
        if !speck.contains(&true) || speck.iter().all(|s| *s) {
            return None;
        }
        Some(self.subset((0..self.t.len()).filter(|t| !speck[of[*t] as usize])))
    }

    /// Area-weighted normal per vertex.
    pub fn vertex_normals(&self) -> Vec<DVec3> {
        let mut n = vec![DVec3::ZERO; self.v.len()];
        for (i, t) in self.t.iter().enumerate() {
            let c = self.cross(i);
            for &k in t {
                n[k as usize] += c;
            }
        }
        n.iter_mut().for_each(|n| *n = n.normalize_or_zero());
        n
    }
}

/// Labels items 0..n by connectivity.
pub fn flood(n: usize, each: impl Fn(usize, &mut dyn FnMut(usize))) -> (Vec<u32>, usize) {
    let mut label = vec![NONE; n];
    let mut count = 0;
    let mut stack = Vec::new();
    for s in 0..n {
        if label[s] != NONE {
            continue;
        }
        label[s] = count;
        stack.push(s);
        while let Some(i) = stack.pop() {
            each(i, &mut |j| {
                if label[j] == NONE {
                    label[j] = count;
                    stack.push(j);
                }
            });
        }
        count += 1;
    }
    (label, count as usize)
}

/// Every edge as (low vertex, high vertex) packed, with `half edge << 1 | reversed`.
fn sorted_edges(t: &[[u32; 3]]) -> Vec<(u64, u32)> {
    let mut e: Vec<(u64, u32)> = t
        .par_iter()
        .enumerate()
        .flat_map_iter(|(i, t)| {
            (0..3).map(move |k| {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let (lo, hi, rev) = if a < b { (a, b, 0) } else { (b, a, 1) };
                ((lo as u64) << 32 | hi as u64, ((i * 3 + k) as u32) << 1 | rev)
            })
        })
        .collect();
    e.par_sort_unstable();
    e
}

/// Axis-aligned box, handy for tests and demos.
pub fn box_mesh(min: DVec3, max: DVec3) -> TriMesh {
    let v = (0..8)
        .map(|i| {
            DVec3::new(
                if i & 1 == 0 { min.x } else { max.x },
                if i & 2 == 0 { min.y } else { max.y },
                if i & 4 == 0 { min.z } else { max.z },
            )
        })
        .collect();
    let t = vec![
        [0, 2, 1], [1, 2, 3], [4, 5, 6], [5, 7, 6], [0, 1, 4], [1, 5, 4],
        [2, 6, 3], [3, 6, 7], [0, 4, 2], [2, 4, 6], [1, 3, 5], [3, 7, 5],
    ];
    TriMesh { v, t }
}
