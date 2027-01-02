//! Finds the parts a person would name (a head, a forearm, a hand) and where they join.
//!
//! The whole solid is filled with small cells, however many shells it is made of, so smooth
//! sculpts and models of loose blocks look the same from here on. Lines run through the
//! middle from every tip to the body. Where the cross section along a line suddenly grows,
//! there is a joint. Every joint knows the cells it takes off, so a click on a finger offers
//! the finger, then the hand, then the whole arm.

use crate::cap::Frame;
use crate::cut::{cut_shells, plane_field, plane_rings, rings, rings_near, CutError, CutFace, Reach, Ring};
use crate::mesh::{Aabb, TriMesh};
use crate::select::Surface;
use glam::{DAffine3, DMat3, DVec2, DVec3, UVec3};
use rayon::prelude::*;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::sync::Mutex;

const CELLS: f64 = 2.5e6;
const NOTHING: u32 = u32::MAX;
/// How many times larger the cross section must get past a joint, and how far off that may
/// be, against the width of the joint.
const CLEAR: f64 = 1.45;
const REACH: f64 = 0.9;
/// The same where one block of a model ends and the next begins.
const STEP: f64 = 1.2;
/// The same for a place that a symmetric model has on one side only.
const ONE_SIDED: f64 = 2.0;
/// Largest thing that is cut along with a neck because it runs beside it, against the neck.
const BESIDE: f64 = 0.4;
/// Least volume of a part, against a cube as wide as its joint.
const STUB: f64 = 0.55;
const EAR: f64 = 0.42;
/// Least volume between two cuts, against a cube as wide as the smaller.
const SLICE: f64 = 0.8;
/// From this many times as much, two cuts close to each other have a block of its own between them.
const BLOCK: f64 = 2.0;
/// A cut moved onto a flat face close by that is this much larger there is measured where it was.
const THICKER: f64 = 1.25;
/// Largest share of the model that is a detail standing on it, and the least volume of one,
/// against a cube as wide as its foot. Flatter ones are panels and buttons.
const SMALL: f64 = 0.06;
const FLAT: f64 = 0.2;
/// Width of a joint with no room for a key, mm.
const NARROW: f64 = 3.5;

/// The solid filled with cells.
struct Cells {
    o: DVec3,
    h: f64,
    n: UVec3,
    /// Distance to the outside in cells, 0 outside.
    deep: Vec<f32>,
}

impl Cells {
    fn new(m: &TriMesh, count: f64) -> Cells {
        let b = m.bounds();
        let s = b.size().max(DVec3::splat(b.size().max_element() * 1e-3));
        let h = (s.x * s.y * s.z / count).cbrt().max(s.max_element() / 500.0);
        let n = (s / h).ceil().as_uvec3() + 3;
        // Off any round number, so columns don't run along edges.
        let o = b.min - DVec3::new(1.0 - 0.0137, 1.0 - 0.0219, 1.0 - 0.0171) * h;
        let (nx, ny, nz) = (n.x as usize, n.y as usize, n.z as usize);
        let mut rows: Vec<Vec<u32>> = vec![Vec::new(); ny];
        for i in 0..m.t.len() {
            let y = m.tri(i).map(|p| (p.y - o.y) / h);
            let lo = y[0].min(y[1]).min(y[2]).ceil().max(0.0) as usize;
            let hi = y[0].max(y[1]).max(y[2]).floor();
            if hi >= 0.0 {
                (lo..=(hi as usize).min(ny - 1)).for_each(|r| rows[r].push(i as u32));
            }
        }
        let mut inside = vec![false; nx * ny * nz];
        inside.par_chunks_mut(nx * nz).zip(&rows).enumerate().for_each(|(j, (out, tris))| {
            let y = o.y + j as f64 * h;
            let mut hits: Vec<Vec<(f64, i32)>> = vec![Vec::new(); nx];
            for &t in tris {
                let k = m.t[t as usize];
                let p = m.tri(t as usize);
                let lo = ((p[0].x.min(p[1].x).min(p[2].x) - o.x) / h).ceil().max(0.0) as usize;
                let hi = ((p[0].x.max(p[1].x).max(p[2].x) - o.x) / h).floor().min(nx as f64 - 1.0);
                for i in lo..(hi + 1.0).max(0.0) as usize {
                    let x = o.x + i as f64 * h;
                    // Both triangles of an edge work it out in the same order, so no column
                    // slips through between them.
                    let e = |a: usize, b: usize| {
                        let (s, a, b) = if k[a] < k[b] { (1.0, p[a], p[b]) } else { (-1.0, p[b], p[a]) };
                        s * ((b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x))
                    };
                    let w = [e(1, 2), e(2, 0), e(0, 1)];
                    let up = w.iter().all(|w| *w > 0.0);
                    if up || w.iter().all(|w| *w < 0.0) {
                        let z = (w[0] * p[0].z + w[1] * p[1].z + w[2] * p[2].z) / (w[0] + w[1] + w[2]);
                        hits[i].push(((z - o.z) / h, if up { -1 } else { 1 }));
                    }
                }
            }
            for (i, l) in hits.iter_mut().enumerate() {
                l.sort_by(|a, b| a.0.total_cmp(&b.0));
                let (mut at, mut round) = (0, 0);
                for k in 0..nz {
                    while at < l.len() && l[at].0 <= k as f64 {
                        round += l[at].1;
                        at += 1;
                    }
                    out[i * nz + k] = round > 0;
                }
            }
        });
        Cells { o, h, n, deep: depth(&inside, n) }
    }

    fn at(&self, i: usize) -> DVec3 {
        let (nx, nz) = (self.n.x as usize, self.n.z as usize);
        self.o + DVec3::new((i / nz % nx) as f64, (i / nz / nx) as f64, (i % nz) as f64) * self.h
    }

    fn cell(&self, p: DVec3) -> usize {
        let q = ((p - self.o) / self.h).round().clamp(DVec3::ZERO, (self.n - 1).as_dvec3()).as_uvec3();
        ((q.y * self.n.x + q.x) * self.n.z + q.z) as usize
    }

    fn place(&self, i: usize) -> (i32, i32, i32) {
        let (nx, nz) = (self.n.x as usize, self.n.z as usize);
        ((i / nz % nx) as i32, (i / nz / nx) as i32, (i % nz) as i32)
    }

    /// The axis across which the model is the same on both sides, x or y.
    fn mirror(&self, mid: DVec3) -> Option<usize> {
        let solid: Vec<usize> = (0..self.deep.len()).step_by(7).filter(|&i| self.deep[i] > 1.0).collect();
        [0, 1].into_iter().find(|&a| {
            let same = solid.par_iter().filter(|&&i| {
                let p = self.at(i);
                self.inside(p - DVec3::AXES[a] * (2.0 * (p - mid)[a]))
            });
            same.count() * 100 > solid.len() * 96
        })
    }

    fn mid(&self) -> usize {
        self.cell(self.o + self.n.as_dvec3() * (self.h * 0.5))
    }

    fn inside(&self, p: DVec3) -> bool {
        let q = (p - self.o) / self.h;
        q.cmpgt(DVec3::ZERO).all() && q.cmplt((self.n - 1).as_dvec3()).all() && self.deep[self.cell(p)] > 0.0
    }

    /// How deep a point lies, mm.
    fn depth_at(&self, p: DVec3) -> f64 {
        self.deep[self.cell(p)] as f64 * self.h
    }

    /// Steps to the 26 cells round one. The outermost cells are always outside.
    fn round(&self) -> Vec<isize> {
        let (a, b) = (self.n.z as isize, (self.n.x * self.n.z) as isize);
        let mut v: Vec<isize> =
            (-1..=1).flat_map(|y| (-1..=1).flat_map(move |x| (-1..=1).map(move |z| y * b + x * a + z))).collect();
        v.retain(|s| *s != 0);
        v
    }
}

/// Exact distance to the nearest outside cell, one axis after the other.
fn depth(inside: &[bool], n: UVec3) -> Vec<f32> {
    let (nx, ny, nz) = (n.x as usize, n.y as usize, n.z as usize);
    const FAR: f32 = 1e12;
    let mut d: Vec<f32> = inside.iter().map(|i| if *i { FAR } else { 0.0 }).collect();
    d.par_chunks_mut(nz).for_each(line);
    d.par_chunks_mut(nx * nz).for_each(|s| {
        let mut l = vec![0.0; nx];
        for k in 0..nz {
            (0..nx).for_each(|i| l[i] = s[i * nz + k]);
            line(&mut l);
            (0..nx).for_each(|i| s[i * nz + k] = l[i]);
        }
    });
    let across: Vec<Vec<f32>> = (0..nx * nz)
        .into_par_iter()
        .map(|c| {
            let mut l: Vec<f32> = (0..ny).map(|j| d[j * nx * nz + c]).collect();
            line(&mut l);
            l
        })
        .collect();
    d.par_chunks_mut(nx * nz).enumerate().for_each(|(j, s)| s.iter_mut().zip(&across).for_each(|(x, l)| *x = l[j].sqrt()));
    d
}

/// Lower envelope of parabolas (Felzenszwalb and Huttenlocher).
fn line(f: &mut [f32]) {
    if f.iter().all(|x| *x == 0.0) {
        return;
    }
    let mut low: Vec<(usize, f64)> = Vec::with_capacity(f.len());
    let meet = |p: usize, q: usize| {
        let (a, b) = (p as f64, q as f64);
        ((f[q] as f64 + b * b) - (f[p] as f64 + a * a)) / (2.0 * (b - a))
    };
    for q in 0..f.len() {
        let mut from = f64::NEG_INFINITY;
        while let Some(&(p, s)) = low.last() {
            from = meet(p, q);
            if from > s {
                break;
            }
            low.pop();
            from = f64::NEG_INFINITY;
        }
        low.push((q, from));
    }
    let g = f.to_vec();
    let mut k = 0;
    for (q, x) in f.iter_mut().enumerate() {
        while k + 1 < low.len() && low[k + 1].1 < q as f64 {
            k += 1;
        }
        let p = low[k].0;
        *x = (q as f32 - p as f32).powi(2) + g[p];
    }
}

/// Where a part comes off.
#[derive(Clone, Debug)]
pub struct Neck {
    /// Where to cut. More than one where a cord or a strap runs along beside the neck.
    pub spots: Vec<DVec3>,
    /// Points from the body to the part.
    pub n: DVec3,
    /// Outline of the cut, for showing it.
    pub rings: Vec<Vec<DVec3>>,
    /// How many times larger the model is just past the place.
    pub clear: f64,
    /// Share of the whole that comes off.
    pub share: f64,
    /// Side of a square as large as the cut, mm.
    pub width: f64,
    /// What is left when the largest part comes off, for a click on the body itself.
    pub rest: bool,
    /// The part only gets thinner from here on, with no clear step at the cut.
    tapers: bool,
    cells: Bits,
}

#[derive(Clone, Debug)]
struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Bits {
        Bits(vec![0; n.div_ceil(64)])
    }
    fn has(&self, i: usize) -> bool {
        self.0[i / 64] >> (i % 64) & 1 == 1
    }
    fn add(&mut self, i: usize) {
        self.0[i / 64] |= 1 << (i % 64);
    }
    /// Cells in both, only in this and only in the other.
    fn compare(&self, o: &Bits) -> (f64, f64, f64) {
        let mut n = [0u32; 3];
        for (a, b) in self.0.iter().zip(&o.0) {
            n[0] += (a & b).count_ones();
            n[1] += (a & !b).count_ones();
            n[2] += (!a & b).count_ones();
        }
        (n[0] as f64, n[1] as f64, n[2] as f64)
    }
}

impl Neck {
    /// Middle of the place.
    pub fn at(&self) -> DVec3 {
        self.spots[0]
    }
}

/// A joint found earlier, on the model a piece was cut from. A piece alone says much less about
/// where its joints are: what was an arm on a body may be the largest thing left.
#[derive(Clone, Debug)]
pub struct Place {
    pub at: DVec3,
    pub n: DVec3,
    /// Side of a square as large as the joint, mm.
    pub width: f64,
    pub clear: f64,
    pub kind: Was,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Was {
    Joint,
    /// Narrow like a joint, but a cut there took nothing off, as with a leg while both feet
    /// stand on a base. It may once something else is gone.
    Loop,
    /// The face of a cut. Its key is no part.
    Cut,
}

impl Place {
    /// The face a cut left.
    pub fn of_cut(f: &CutFace) -> Place {
        let area: f64 = (0..f.skin.t.len()).map(|t| f.skin.cross(t).length() / 2.0).sum();
        let mid = (0..f.skin.t.len()).map(|t| f.skin.tri(t).iter().sum::<DVec3>() * (f.skin.cross(t).length() / 6.0)).sum::<DVec3>() / area.max(1e-12);
        Place { at: mid, n: f.frame.n, width: area.sqrt(), clear: 0.0, kind: Was::Cut }
    }

    pub fn transformed(&self, m: &DAffine3) -> Place {
        let turn = m.matrix3.inverse().transpose();
        let size = m.matrix3.determinant().abs().cbrt();
        Place { at: m.transform_point3(self.at), n: (turn * self.n).normalize_or(self.n), width: self.width * size, ..self.clone() }
    }

    fn alike(&self, o: &Place) -> bool {
        self.at.distance(o.at) < self.width.min(o.width) * 0.3 && self.n.dot(o.n).abs() > 0.9
    }
}

/// Joins what is known about several pieces.
pub fn join_places(lists: impl IntoIterator<Item = Vec<Place>>) -> Vec<Place> {
    let mut all: Vec<Place> = Vec::new();
    for p in lists.into_iter().flatten() {
        if !all.iter().any(|o| o.kind == p.kind && o.alike(&p)) {
            all.push(p);
        }
    }
    all
}

/// Largest share of a leftover piece that a joint not known before may take off.
const NEWS: f64 = 0.15;

/// The natural parts of a model.
pub struct Natural {
    cells: Cells,
    necks: Vec<Neck>,
    known: Vec<Place>,
    loops: Vec<Place>,
}

/// The connected cross section round a point, as squares the size of a cell.
struct Slab {
    f: Frame,
    half: i32,
    on: Vec<bool>,
    count: usize,
}

impl Slab {
    fn new(c: &Cells, o: DVec3, n: DVec3) -> Slab {
        Slab::every(c, o, n, 1.0)
    }

    /// Size of the cross section in squares the size of a cell. Where the model is thick,
    /// larger squares measure it just as well and much faster.
    fn size(c: &Cells, o: DVec3, n: DVec3, thick: f64) -> f64 {
        let step = (thick / c.h / 9.0).max(1.0);
        Slab::every(c, o, n, step).count as f64 * step * step
    }

    fn every(c: &Cells, o: DVec3, n: DVec3, step: f64) -> Slab {
        let f = Frame::new(o, n);
        let half = (c.n.as_dvec3().length() * 0.5 / step) as i32 + 1;
        let w = (half * 2 + 1) as usize;
        let mut s = Slab { f, half, on: vec![false; w * w], count: 0 };
        let solid = |x: i32, y: i32| c.inside(f.at(DVec2::new(x as f64, y as f64) * (c.h * step), 0.0));
        if !solid(0, 0) {
            return s;
        }
        let mut stack = vec![(0i32, 0i32)];
        let mid = s.spot(0, 0);
        s.on[mid] = true;
        while let Some((x, y)) = stack.pop() {
            s.count += 1;
            for (a, b) in [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)] {
                if a.abs() <= half && b.abs() <= half && !s.on[s.spot(a, b)] && solid(a, b) {
                    let i = s.spot(a, b);
                    s.on[i] = true;
                    stack.push((a, b));
                }
            }
        }
        s
    }
    /// Middle of the cross section, for a slab made with `size`'s squares.
    fn middle(&self, step: f64) -> DVec3 {
        let mut sum = DVec2::ZERO;
        for y in -self.half..=self.half {
            for x in -self.half..=self.half {
                if self.on[self.spot(x, y)] {
                    sum += DVec2::new(x as f64, y as f64);
                }
            }
        }
        self.f.at(sum / self.count as f64 * step, 0.0)
    }
    /// Longest way across, in squares.
    fn long(&self) -> f64 {
        let w = self.half * 2 + 1;
        let on: Vec<DVec2> =
            (0..self.on.len()).filter(|&i| self.on[i]).map(|i| DVec2::new((i as i32 % w) as f64, (i as i32 / w) as f64)).collect();
        (0..12)
            .map(|k| {
                let d = DVec2::from_angle(std::f64::consts::PI * k as f64 / 12.0);
                let (lo, hi) = on.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| (lo.min(p.dot(d)), hi.max(p.dot(d))));
                hi - lo + 1.0
            })
            .fold(0.0, f64::max)
    }
    /// Whether two things that only touch are cut together here, such as a waist and the hand
    /// resting on it. Shaving the outline down then leaves two pieces.
    fn double(&self) -> bool {
        let w = (self.half * 2 + 1) as usize;
        let mut on = self.on.clone();
        let least = (self.count as f64 * 0.03).max(6.0) as usize;
        for _ in 0..(self.count as f64).sqrt() as usize / 5 {
            let was = on.clone();
            for i in (0..on.len()).filter(|&i| was[i]) {
                let (x, y) = (i % w, i / w);
                on[i] = x > 0 && y > 0 && x + 1 < w && y + 1 < w && was[i - 1] && was[i + 1] && was[i - w] && was[i + w];
            }
            let mut left = on.clone();
            let mut big = 0;
            for i in 0..left.len() {
                if !left[i] {
                    continue;
                }
                left[i] = false;
                let (mut stack, mut n) = (vec![i], 0);
                while let Some(i) = stack.pop() {
                    n += 1;
                    // The outline never reaches the border after one round.
                    for q in [i - 1, i + 1, i - w, i + w] {
                        if left[q] {
                            left[q] = false;
                            stack.push(q);
                        }
                    }
                }
                big += (n >= least) as usize;
            }
            if big > 1 {
                return true;
            }
        }
        false
    }
    fn spot(&self, x: i32, y: i32) -> usize {
        ((y + self.half) * (self.half * 2 + 1) + x + self.half) as usize
    }
    /// Whether the plane is part of the cross section near this point.
    fn covers(&self, p: DVec3, h: f64) -> bool {
        let q = (self.f.to_2d(p) / h).round().as_ivec2();
        (-1..=1).any(|a| {
            (-1..=1).any(|b| {
                let (x, y) = (q.x + a, q.y + b);
                x.abs() <= self.half && y.abs() <= self.half && self.on[self.spot(x, y)]
            })
        })
    }
}

impl Natural {
    pub fn new(s: &Surface) -> Natural {
        Natural::with(s, CELLS, &[])
    }

    /// The same for a piece of a model whose joints are known, cut ones included.
    pub fn of_piece(s: &Surface, known: &[Place]) -> Natural {
        Natural::with(s, CELLS, known)
    }

    /// Every joint known by now, to look for again on the pieces.
    pub fn places(&self) -> Vec<Place> {
        let new = self.necks.iter().filter(|k| !k.rest).map(|k| Place { at: k.at(), n: k.n, width: k.width, clear: k.clear, kind: Was::Joint });
        join_places([self.known.clone(), new.collect(), self.loops.clone()])
    }

    fn with(s: &Surface, count: f64, known: &[Place]) -> Natural {
        let cells = Cells::new(&s.m, count);
        let (paths, island) = skeleton(&cells);
        let mut islands = vec![0usize; 1 + island.iter().filter(|i| **i != NOTHING).max().map_or(0, |i| *i as usize)];
        island.iter().filter(|i| **i != NOTHING).for_each(|&i| islands[i as usize] += 1);
        let mut found: Vec<Rough> = paths.par_iter().flat_map_iter(|p| narrow(&cells, p)).collect();
        found.extend(borders(s, &cells));
        found.sort_by(|a, b| a.least.total_cmp(&b.least).reverse().then(b.clear.total_cmp(&a.clear)));
        // The same place is often found from several sides.
        let mut few: Vec<Rough> = Vec::new();
        for c in found {
            let r = cells.depth_at(c.at);
            if !few.iter().any(|f| f.least <= c.least && f.at.distance(c.at) < r.max(cells.h * 2.0) && f.n.dot(c.n).abs() > 0.8) {
                few.push(c);
            }
        }
        let total = cells.deep.iter().filter(|d| **d > 0.0).count() as f64;
        let fits = |g: &Step, least: f64| g.clear >= least && (g.joint || least < CLEAR);
        let loops = Mutex::new(Vec::new());
        let settle = |at: DVec3, n: DVec3, g: Step| -> Option<Neck> {
            let Some((n, part, count, also)) = part(&cells, &island, &islands, at, n) else {
                if let Ok(mut l) = loops.lock() {
                    l.push(Place { at, n, width: g.area.sqrt() * cells.h, clear: g.clear, kind: Was::Loop });
                }
                return None;
            };
            // The corner of a box also gets larger further in. A part has some length.
            // Nor is a slice along something thin one.
            let slab = Slab::new(&cells, at, n);
            let long = slab.long() / g.area.sqrt();
            // An ear or a horn may be short where it stands out at once.
            let width = g.area.sqrt() * cells.h;
            let [inner, outer] = [-0.25, 0.5].map(|by| Slab::size(&cells, at + n * (width * by), n, cells.depth_at(at)) / g.area);
            let stub = if g.clear >= 4.0 && inner >= 1.8 && (count as f64) < total * 0.01 { EAR * (long / 1.6).max(1.0) } else { STUB * (long / 1.3).max(1.0) };
            if (count as f64) < g.area.powf(1.5) * stub || slab.double() {
                return None;
            }
            let share = count as f64 / total;
            // Wings and sheets get narrower in many places that aren't joints.
            if long > 2.2 && g.clear < 4.0 {
                return None;
            }
            // Taking the body itself apart needs a better reason.
            if share > 0.2 && g.clear < 1.8 {
                return None;
            }
            let spots: Vec<DVec3> = std::iter::once(at).chain(also).collect();
            let all = plane_rings(s, at, n);
            let rings: Vec<Vec<DVec3>> = rings_near(&s.m, &all, at, n, &spots).into_iter().map(|i| all[i].p.clone()).collect();
            // A cut that only grazes a flat face goes round next to nothing of what it should.
            let f = Frame::new(at, n);
            let round = |r: &Vec<DVec3>| {
                let p: Vec<DVec2> = r.iter().map(|q| f.to_2d(*q)).collect();
                (0..p.len()).map(|i| p[i].perp_dot(p[(i + 1) % p.len()])).sum::<f64>().abs() / 2.0
            };
            if rings.iter().map(round).sum::<f64>() < g.area * cells.h * cells.h * 0.25 {
                return None;
            }
            // Skin too thin for the cells still shows in the outline, as on a wing.
            let across = |r: &Vec<DVec3>| {
                let p = |k: usize| r.iter().map(move |q| f.to_2d(*q).dot(DVec2::from_angle(std::f64::consts::PI * k as f64 / 12.0)));
                (0..12).map(|k| p(k).fold(f64::MIN, f64::max) - p(k).fold(f64::MAX, f64::min)).fold(0.0, f64::max)
            };
            if g.clear < 4.0 && rings.iter().any(|r| round(r) > g.area * cells.h * cells.h * 0.25 && across(r) > round(r).sqrt() * 3.0) {
                return None;
            }
            if through_another(s, &rings_near(&s.m, &all, at, n, &[at]).into_iter().map(|i| &all[i]).collect::<Vec<_>>(), &f) {
                return None;
            }
            let tapers = outer < 0.36 || outer < 0.75 && inner < 2.8;
            Some(Neck { spots, n, rings, clear: g.clear, share, width, rest: false, tapers, cells: part })
        };
        let finish = |r: &Rough| -> Option<Neck> {
            let Rough { at, n, least, .. } = *r;
            // The freest turn that keeps the step in size.
            let mut turned = 0.0;
            [0.6, 0.85, 0.96, 1.0].into_iter().find_map(|turn| {
                // Held less tightly, it would only turn the same way again.
                if turn < 1.0 && turned > turn {
                    return None;
                }
                let rough = n;
                let (at, n) = if turn < 1.0 { square(s, at, n, turn, cells.h)? } else { (at, n) };
                turned = n.dot(rough);
                let moved = if turn < 1.0 { slide(&cells, at, n).and_then(|at| square(s, at, n, turn, cells.h)) } else { None };
                let (at, n) = moved.filter(|m| m.1.dot(n) > 0.95).unwrap_or((at, n));
                let g = growth(&cells, at, n);
                if !fits(&g, least) {
                    return None;
                }
                if let Some((to, m)) = flush(s, at, n, g.area * cells.h * cells.h, g.area.sqrt() * cells.h * 0.6 + cells.h * 3.0, cells.h) {
                    let there = growth(&cells, to, m);
                    // Right at the face of a block the cells are the block's already, and a slim
                    // neck looks as thick as that. What was measured in the neck holds then.
                    if there.area > g.area * THICKER {
                        let mut k = settle(at, n, g)?;
                        k.spots.iter_mut().for_each(|p| *p += n * ((to - *p).dot(m) / n.dot(m)));
                        k.n = if k.n.dot(m) < 0.0 { -m } else { m };
                        return Some(k);
                    }
                    if fits(&there, least) {
                        return settle(to, m, there);
                    }
                }
                settle(at, n, g)
            })
        };
        // Where blocks meet, one side is enough: their maker put the joint there.
        let mut necks: Vec<(Neck, bool)> = few.par_iter().filter_map(|r| Some((finish(r)?, r.least < CLEAR))).collect();
        // What is found on one side of a symmetric model is there on the other side too, and
        // what sits in the middle is cut straight.
        let mid = s.m.bounds().center();
        let mirror = cells.mirror(mid);
        if let Some(axis) = mirror {
            let turn = |p: DVec3| p - DVec3::AXES[axis] * (2.0 * p[axis]);
            let exact = |at: DVec3, n: DVec3| {
                // A hair to either side where it would run along a flat face.
                [0.0, 0.1, -0.1, 0.5, -0.5].into_iter().find_map(|by| {
                    let at = at + n * (cells.h * by);
                    let g = growth(&cells, at, n);
                    if g.clear >= STEP { settle(at, n, g) } else { None }
                })
            };
            necks = necks
                .into_par_iter()
                .flat_map_iter(|(k, block)| {
                    let (at, n) = (k.at(), k.n);
                    if (at - mid)[axis].abs() < k.width * 0.25 && n[axis].abs() < 0.6 {
                        let level = n[axis].abs() < 0.3;
                        let (mut at, mut n) = (at, n);
                        // A hair off the middle, where many models have an edge.
                        at[axis] = mid[axis] + cells.h * 0.01;
                        n[axis] = 0.0;
                        return [exact(at, n.normalize()).or_else(|| (level || block).then_some(k)).map(|k| (k, block)), None];
                    }
                    let other = exact(turn(at - mid) + mid, turn(n));
                    // A weak place on one side only is a chance shape, not a joint.
                    let real = other.is_some() || block || k.clear >= ONE_SIDED;
                    [real.then_some((k, block)), other.map(|k| (k, block))]
                })
                .flatten()
                .collect();
        }
        // Straight across and clear comes first. Later ones that run through an earlier cut, or
        // leave only a slice between the two, are dropped.
        let good = |k: &Neck| (k.clear.min(8.0) * cells.depth_at(k.at()) / k.width * 100.0).round();
        necks.sort_by(|a, b| good(&b.0).total_cmp(&good(&a.0)));
        // Slicing through something that tapers is only worth it where nothing better is near.
        let near = |f: &Neck, k: &Neck| {
            let alike = f.share.max(k.share) < f.share.min(k.share) * 1.65;
            alike && f.at().distance(k.at()) < k.width && f.cells.compare(&k.cells).0 > 0.0
        };
        let worse: Vec<bool> = necks
            .par_iter()
            .map(|(k, _)| k.tapers && necks.iter().any(|(f, _)| !f.tapers && f.clear.min(8.0) > k.clear.min(8.0) * 0.5 && near(f, k)))
            .collect();
        // They wait until last, in case what was better falls through.
        let (last, first): (Vec<_>, Vec<_>) = necks.into_iter().zip(worse).partition(|k| k.1);
        let necks = first.into_iter().chain(last).map(|k| k.0);
        // Joints known from the whole model come first.
        let old: Vec<Option<Neck>> = known.par_iter().filter(|p| p.kind == Was::Joint).map(|p| again(s, &cells, &island, &islands, total, p)).collect();
        let studied = !old.is_empty();
        let scars: Vec<&Place> = known.iter().filter(|p| p.kind == Was::Cut && !goes_on(&cells, p)).collect();
        let mut few: Vec<Neck> = old.into_iter().flatten().collect();
        // What stands on the model with a crease round its foot comes off right there.
        let mut at = feet(s);
        at.extend(borders(s, &cells).into_iter().filter_map(|b| surfaces(s, &cells, b.at, b.n)));
        if let Some(axis) = mirror {
            let turn = |p: DVec3| p - DVec3::AXES[axis] * (2.0 * p[axis]);
            at.extend(at.clone().into_iter().map(|(p, n)| (turn(p - mid) + mid, turn(n))));
        }
        let feet: Vec<Neck> = at.par_iter().filter_map(|(at, n)| stands(s, &cells, &island, &islands, total, *at, *n)).collect();
        let necks = feet.into_iter().map(|k| (k, true)).chain(necks);
        // Cuts where blocks meet.
        let mut blocks: Vec<bool> = vec![true; few.len()];
        for (k, block) in necks {
            // A key standing on a cut face is no part, nor is what is left round its hole.
            let size = k.share * total * cells.h.powi(3);
            let key = |c: &&Place| c.at.distance(k.at()) < c.width && size < c.width.powi(3) * 0.3;
            let free = || known.iter().any(|p| p.kind == Was::Loop && p.at.distance(k.at()) < k.width * 0.5 && p.n.dot(k.n).abs() > 0.8);
            if studied && k.share > NEWS && !free() || scars.iter().any(key) {
                continue;
            }
            let clash = |f: &Neck| {
                let (both, only, other) = f.cells.compare(&k.cells);
                // The weaker they are, the further apart two have to be.
                let slice = SLICE * (3.0 / f.clear.min(k.clear)).clamp(1.0, 1.4) * (f.width.min(k.width) / cells.h).powi(3);
                // Two at one spot, facing different ways. A block may lie between them all the same:
                // a shoulder, with the arm below it and the chest beside it.
                let block = only.min(other) <= slice * 0.1 && only + other > slice * BLOCK;
                let spot = !block && f.at().distance(k.at()) < f.width.min(k.width) * 1.2 && f.n.dot(k.n).abs() < 0.9;
                if both == 0.0 { false } else if spot || k.tapers && near(f, &k) { true } else { only.min(other) > slice * 0.1 || only + other < slice }
            };
            if !few.iter().any(clash) {
                if let Some(k) = clean(s, k, cells.h) {
                    few.push(k);
                    blocks.push(block);
                }
            }
        }
        let mut necks = few;
        // The match on the other side may have been dropped since.
        if let Some(axis) = mirror {
            let paired = |k: &Neck| {
                let (mut p, mut n) = (k.at(), k.n);
                p[axis] = 2.0 * mid[axis] - p[axis];
                n[axis] = -n[axis];
                necks.iter().any(|f| f.at().distance(p) < k.width * 0.5 && f.n.dot(n) > 0.9)
            };
            let middle = |k: &Neck| (k.at() - mid)[axis].abs() < k.width * 0.25;
            // One of two cuts at about the same place.
            let spare = |k: &Neck| necks.iter().any(|f| f.at() != k.at() && near(f, k));
            let keep: Vec<bool> =
                necks.iter().zip(&blocks).map(|(k, block)| middle(k) || paired(k) || (k.clear >= ONE_SIDED || *block) && !spare(k)).collect();
            let mut i = keep.iter();
            necks.retain(|_| *i.next().unwrap());
        }
        necks.sort_by(|a, b| a.share.total_cmp(&b.share));
        // With only one part left on it, the body can be clicked too. The cut is the same.
        let own = (0..cells.deep.len()).filter(|&i| cells.deep[i] > 0.0 && !necks.iter().any(|k| k.cells.has(i))).count() as f64 / total;
        if let Some(k) = necks.last().filter(|k| k.share > 0.3 && own > (1.0 - k.share) * 0.6) {
            let mut rest = Bits::new(cells.deep.len());
            (0..cells.deep.len()).filter(|&i| cells.deep[i] > 0.0 && !k.cells.has(i)).for_each(|i| rest.add(i));
            necks.push(Neck { n: -k.n, share: 1.0 - k.share, rest: true, cells: rest, ..k.clone() });
        }
        Natural { cells, necks, known: known.to_vec(), loops: loops.into_inner().unwrap_or_default() }
    }

    /// Every place found, smallest part first.
    pub fn all(&self) -> &[Neck] {
        &self.necks
    }

    /// Whether a spot on the surface belongs to what a cut takes off. `n` points out of the model.
    pub fn takes(&self, k: &Neck, p: DVec3, n: DVec3) -> bool {
        self.under(p, n).is_some_and(|c| k.cells.has(c))
    }

    /// Triangles that are part of what each cut takes off, whole or in part.
    pub fn triangles(&self, s: &Surface) -> Vec<Vec<u32>> {
        let on: Vec<Vec<usize>> = (0..s.m.t.len())
            .into_par_iter()
            .map(|t| {
                let [a, b, c] = s.m.tri(t);
                let n = s.m.normal(t);
                let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
                let k = ((long / (self.cells.h * 5.0)).ceil() as usize).clamp(1, 14);
                let mut cells = Vec::new();
                for i in 0..k {
                    for j in 0..k - i {
                        let (u, v) = ((i as f64 + 1.0 / 3.0) / k as f64, (j as f64 + 1.0 / 3.0) / k as f64);
                        cells.extend(self.under(a + (b - a) * u + (c - a) * v, n));
                    }
                }
                (0..self.necks.len()).filter(|&i| cells.iter().any(|&c| self.necks[i].cells.has(c))).collect()
            })
            .collect();
        let mut out = vec![Vec::new(); self.necks.len()];
        for (t, l) in on.iter().enumerate() {
            l.iter().for_each(|&i| out[i].push(t as u32));
        }
        out
    }

    /// The first solid cell below a spot on the surface.
    fn under(&self, p: DVec3, n: DVec3) -> Option<usize> {
        (1..16).map(|i| self.cells.cell(p - n * (self.cells.h * 0.5 * i as f64))).find(|&i| self.cells.deep[i] > 0.0)
    }

    /// The places to cut to take off what is under a clicked point, smallest part first, as
    /// positions in `all`.
    pub fn at(&self, p: DVec3, n: DVec3) -> Vec<usize> {
        let c = self.under(p, n);
        c.map_or(vec![], |c| (0..self.necks.len()).filter(|&i| self.necks[i].cells.has(c)).collect())
    }

    /// Which of the places from `at` to offer first. A fin on an ear is too thin to hold a key, so
    /// the ear comes first and the fin is one step smaller.
    pub fn first(&self, l: &[usize]) -> usize {
        let thin = |w: &[usize]| self.necks[w[0]].width < NARROW && self.necks[w[1]].share < SMALL;
        l.windows(2).take_while(|w| thin(w)).count()
    }
}

/// Whether the piece is solid on both sides of a place. Where a cut was made there is nothing on
/// one side, or only a key.
fn goes_on(c: &Cells, p: &Place) -> bool {
    let f = Frame::new(p.at, p.n);
    let step = p.width / 16.0;
    [2.0, -2.0].into_iter().all(|up| {
        let spots = (-12..=12).flat_map(|x| (-12..=12).map(move |y| DVec2::new(x as f64, y as f64) * step));
        spots.filter(|q| c.depth_at(f.at(*q, up * c.h)) > 0.0).count() as f64 * step * step > p.width.powi(2) * 0.4
    })
}

/// Where a block comes out of the larger one it is sunk into, from a spot inside both.
fn surfaces(s: &Surface, c: &Cells, at: DVec3, n: DVec3) -> Option<(DVec3, DVec3)> {
    [n, -n].into_iter().find_map(|n| {
        let mut last = f64::INFINITY;
        (0..40).map(|i| at + n * (c.h * i as f64)).take_while(|p| c.inside(*p)).find_map(|p| {
            let area = Slab::size(c, p, n, c.depth_at(p));
            let out = last > area * STEP && last.is_finite();
            last = area;
            let mm = area * c.h * c.h;
            out.then(|| flush(s, p, n, mm, c.h * 2.0, c.h).unwrap_or((p - n * (c.h * 0.5), n)))
        })
    })
}

/// A part standing on the model, from the middle of its foot.
fn stands(s: &Surface, c: &Cells, island: &[u32], islands: &[usize], total: f64, at: DVec3, n: DVec3) -> Option<Neck> {
    // Off the face it stands on, or the cut would run along it.
    let gap = (s.m.bounds().size().max_element() * 1e-4).clamp(0.005, 0.02);
    [n, -n].into_iter().find_map(|n| {
        let up = at + n * (c.h * 1.3);
        let thick = c.depth_at(up);
        let area = Slab::size(c, up, n, thick);
        let clear = Slab::size(c, at - n * (c.h * 1.3), n, thick) / area.max(1.0);
        if area < 40.0 || clear < STEP {
            return None;
        }
        let (way, cells, count, also) = part(c, island, islands, up, n)?;
        let (share, tall) = (count as f64 / total, count as f64 / area.powf(1.5));
        if way.dot(n) < 0.0 || share > SMALL || tall < FLAT {
            return None;
        }
        let spots = std::iter::once(up).chain(also).map(|p| p + n * (gap - c.h * 1.3)).collect();
        let k = Neck { spots, n, rings: vec![], clear, share, width: area.sqrt() * c.h, rest: false, tapers: false, cells };
        clean(s, k, c.h)
    })
}

/// A joint known from the whole model, if this piece still goes on past it on both sides. It
/// takes off the same side as before, however little is left on the other: with the rest of a
/// figure gone, a leg is larger than the hips it hangs from, and is still a leg.
fn again(s: &Surface, c: &Cells, island: &[u32], islands: &[usize], total: f64, p: &Place) -> Option<Neck> {
    let want = (p.width / c.h).powi(2);
    if !goes_on(c, p) {
        return None;
    }
    // The cells lie differently here, so a place right at an edge may need a nudge.
    [0.0, 1.0, -1.0, 2.0, -2.0].into_iter().find_map(|by| {
        let at = p.at + p.n * (c.h * by);
        // A nudge too far runs through what the part hangs on. The place itself was good before, also
        // where it lies right at that.
        if by != 0.0 && Slab::new(c, at, p.n).count as f64 > want * 2.0 {
            return None;
        }
        let (n, mut cells, mut count, also) = part(c, island, islands, at, p.n)?;
        if (count as f64) < want.powf(1.5) * EAR * 0.5 {
            return None;
        }
        if n.dot(p.n) < 0.0 {
            let own = island[c.cell(at)];
            let mut other = Bits::new(island.len());
            (0..island.len()).filter(|&i| island[i] == own && !cells.has(i)).for_each(|i| other.add(i));
            count = islands[own as usize] - count;
            cells = other;
        }
        let spots = std::iter::once(at).chain(also).collect();
        let k = Neck { spots, n: p.n, rings: vec![], clear: p.clear, share: count as f64 / total, width: p.width, rest: false, tapers: false, cells };
        clean(s, k, c.h)
    })
}

/// Whether the cut also goes through something that only lies against what is cut, such as a
/// hand on a hip: outlines that touch the largest one but lie beside it.
fn through_another(s: &Surface, on: &[&Ring], f: &Frame) -> bool {
    let flat: Vec<Vec<DVec2>> = on.iter().map(|r| r.p.iter().map(|q| f.to_2d(*q)).collect()).collect();
    let area = |p: &[DVec2]| (0..p.len()).map(|i| p[i].perp_dot(p[(i + 1) % p.len()])).sum::<f64>().abs() / 2.0;
    let Some(main) = (0..on.len()).max_by(|&a, &b| area(&flat[a]).total_cmp(&area(&flat[b]))) else { return false };
    let label = &s.shells().label;
    let shell = |r: &Ring| label[r.triangle()];
    (0..on.len()).filter(|&i| i != main && area(&flat[i]) > area(&flat[main]) * 0.02).any(|i| {
        let out = flat[i].iter().filter(|p| !crate::cap::inside(**p, &flat[main])).count();
        if out * 20 < flat[i].len() * 11 {
            return false;
        }
        let own = shell(on[i]);
        if own == shell(on[main]) {
            return true;
        }
        // A block that ends here is part of the joint. One that goes on both ways isn't.
        let (lo, hi) = (0..s.m.t.len())
            .filter(|&t| label[t] == own)
            .flat_map(|t| s.m.tri(t))
            .map(|p| (p - f.o).dot(f.n))
            .fold((0.0, 0.0), |(lo, hi), d| (f64::min(lo, d), f64::max(hi, d)));
        hi.min(-lo) > (hi - lo) * 0.15
    })
}

/// Tries the cut for real: it must give two parts, each as large as it should be, and no
/// crumbs. Where it doesn't, a place just beside it may.
fn clean(s: &Surface, mut k: Neck, h: f64) -> Option<Neck> {
    let spots = k.spots.clone();
    for by in [0.0, 1.5, -1.5, 3.0, -3.0] {
        k.spots = spots.iter().map(|p| p + k.n * (h * by)).collect();
        let field = plane_field(&s.m, k.at(), k.n);
        let all = rings(&s.m, &s.nb, &field);
        let on = rings_near(&s.m, &all, k.at(), k.n, &k.spots);
        match cut_shells(&s.m, &s.nb, s.shells(), &field, Some(&on), true, Reach::Here) {
            Ok(p) if p.parts.len() == 2 && p.parts.iter().all(|m| m.volume() > s.m.volume() * k.share.min(1.0 - k.share) * 0.4) => {
                k.rings = on.into_iter().map(|i| all[i].p.clone()).collect();
                return Some(k);
            }
            // Nothing can be cut on an open surface, but the parts are still worth showing.
            Err(CutError::OpenMesh) => return Some(k),
            _ => {}
        }
    }
    None
}

/// Lines through the middle of everything thick enough to see, each from a tip toward the
/// body, and the separate island each cell belongs to.
fn skeleton(c: &Cells) -> (Vec<Vec<DVec3>>, Vec<u32>) {
    #[derive(PartialEq)]
    struct Item(f32, u32);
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
    let d = &c.deep;
    let round = c.round();
    let step: Vec<f32> = round.iter().map(|s| c.at(c.mid()).distance(c.at((c.mid() as isize + s) as usize)) as f32 / c.h as f32).collect();
    let mut deepest: Vec<u32> = (0..d.len() as u32).filter(|&i| d[i as usize] >= 1.5).collect();
    deepest.par_sort_unstable_by(|&a, &b| d[b as usize].total_cmp(&d[a as usize]).then(a.cmp(&b)));
    let mut island = vec![NOTHING; d.len()];
    let mut out = Vec::new();
    let mut cost = vec![f32::INFINITY; d.len()];
    let mut far = vec![0f32; d.len()];
    let mut from = vec![NOTHING; d.len()];
    let mut done = vec![false; d.len()];
    let mut islands = 0;
    for &s in &deepest {
        if island[s as usize] != NOTHING {
            continue;
        }
        // Paths that keep to the middle, from the deepest cell to every other one.
        let mut heap = BinaryHeap::from([Item(0.0, s)]);
        let mut order = Vec::new();
        cost[s as usize] = 0.0;
        while let Some(Item(w, i)) = heap.pop() {
            let i = i as usize;
            if island[i] != NOTHING {
                continue;
            }
            island[i] = islands;
            order.push(i as u32);
            for (o, l) in round.iter().zip(&step) {
                let q = (i as isize + o) as usize;
                if d[q] <= 0.0 || island[q] != NOTHING {
                    continue;
                }
                let to = w + l / (d[q] * d[q]);
                if to < cost[q] {
                    cost[q] = to;
                    from[q] = i as u32;
                    far[q] = far[i] + l;
                    heap.push(Item(to, q as u32));
                }
            }
        }
        islands += 1;
        order.retain(|&i| d[i as usize] >= 1.5);
        order.sort_unstable_by(|&a, &b| far[b as usize].total_cmp(&far[a as usize]).then(a.cmp(&b)));
        // Farthest first: follow each tip down, then forget everything near that line.
        for &tip in &order {
            if done[tip as usize] {
                continue;
            }
            let mut line = vec![tip];
            let mut past = 0.0;
            let mut fresh = usize::MAX;
            loop {
                let i = from[line[line.len() - 1] as usize];
                if i == NOTHING {
                    break;
                }
                line.push(i);
                // On past the fork, to see what the branch grows out of.
                if done[i as usize] {
                    fresh = fresh.min(line.len());
                    past += 1.0;
                    if past > 4.0 * d[i as usize] + 8.0 {
                        break;
                    }
                }
            }
            let mut next = 0;
            for (at, &i) in line.iter().take(fresh.saturating_add(12)).enumerate() {
                if at < next {
                    continue;
                }
                let r = d[i as usize] * 1.1 + 2.0;
                next = at + (r / 6.0).max(2.0) as usize;
                let k = r.ceil() as i32;
                let (x, y, z) = c.place(i as usize);
                for b in (y - k).max(0)..=(y + k).min(c.n.y as i32 - 1) {
                    for a in (x - k).max(0)..=(x + k).min(c.n.x as i32 - 1) {
                        for e in (z - k).max(0)..=(z + k).min(c.n.z as i32 - 1) {
                            if ((a - x).pow(2) + (b - y).pow(2) + (e - z).pow(2)) as f32 <= r * r {
                                done[((b * c.n.x as i32 + a) * c.n.z as i32 + e) as usize] = true;
                            }
                        }
                    }
                }
            }
            if line.len() > 6 {
                out.push(line.iter().map(|&i| c.at(i as usize)).collect());
            }
        }
    }
    (out, island)
}

/// A place that may be a joint.
#[derive(Clone, Copy)]
struct Rough {
    at: DVec3,
    n: DVec3,
    clear: f64,
    /// How much larger the cross section must get past the finished cut.
    least: f64,
}

/// Places where one block of a model built from blocks is pushed into the next. That is
/// where its maker saw a joint, so a small step is enough.
fn borders(s: &Surface, c: &Cells) -> Vec<Rough> {
    let shells = s.shells();
    if shells.count < 2 {
        return vec![];
    }
    let mut b = vec![Aabb::EMPTY; shells.count];
    let mut volume = vec![0.0; shells.count];
    for (i, &l) in shells.label.iter().enumerate() {
        let [p, q, r] = s.m.tri(i);
        [p, q, r].into_iter().for_each(|v| b[l as usize].add(v));
        volume[l as usize] += (p - c.o).dot((q - c.o).cross(r - c.o)) / 6.0;
    }
    let size = s.m.bounds().size().length();
    let least = c.h.powi(3) * 60.0;
    shells
        .links
        .iter()
        .filter(|l| l.2 > size * 0.015 && volume[l.0 as usize].min(volume[l.1 as usize]) > least)
        .filter_map(|&(i, j, _)| {
            let (p, q) = (&b[i as usize], &b[j as usize]);
            let shared = Aabb { min: p.min.max(q.min), max: p.max.min(q.max) };
            let (at, way) = (shared.center(), p.center() - q.center());
            // Blocks meet across the flat side of the space they share.
            let s = shared.size().max(DVec3::splat(c.h));
            let n = (way.normalize_or_zero() / s).normalize_or_zero();
            (c.inside(at) && n != DVec3::ZERO).then_some(Rough { at, n, clear: STEP, least: STEP })
        })
        .collect()
}

/// A closed line and the plane it lies closest to.
struct Line {
    mid: DVec3,
    n: DVec3,
    length: f64,
    /// Side of a square as large as what it goes round.
    width: f64,
    /// How far it is off the plane on average.
    off: f64,
}

impl Line {
    /// From its stretches, in any order but all running the same way.
    fn new(ends: impl Iterator<Item = [DVec3; 2]> + Clone) -> Option<Line> {
        let length: f64 = ends.clone().map(|[a, b]| a.distance(b)).sum();
        let mid = ends.clone().map(|[a, b]| (a + b) * (a.distance(b) / 2.0)).sum::<DVec3>() / length;
        // The flattest direction, also where part of the line is missing.
        let mut spread = DMat3::ZERO;
        ends.clone().for_each(|[a, b]| {
            let d = (a + b) / 2.0 - mid;
            spread += DMat3::from_cols(d * d.x, d * d.y, d * d.z) * a.distance(b);
        });
        let rest = DMat3::from_diagonal(DVec3::splat(spread.x_axis.x + spread.y_axis.y + spread.z_axis.z)) - spread;
        // Twice the area it goes round, as a vector.
        let round = ends.clone().map(|[a, b]| (a - mid).cross(b - mid)).sum::<DVec3>();
        let n = (0..60).fold(round.normalize_or_zero(), |n, _| (rest * n).normalize_or_zero());
        let width = (round.dot(n).abs() / 2.0).sqrt();
        let off = (ends.map(|[a, b]| ((a + b) / 2.0 - mid).dot(n).powi(2) * a.distance(b)).sum::<f64>() / length).sqrt();
        (length > 0.0 && n != DVec3::ZERO).then_some(Line { mid, n, length, width, off })
    }
}

/// The plane of a drawn seam that is nearly flat, moved onto the face right beside it if there is
/// one. An ear drawn round by hand then comes off flush with the helmet, without a rim. The
/// painted area lies in front of the plane. None where a flat face would give away something
/// that is painted, or take something that isn't.
pub fn level(s: &Surface, ring: &[DVec3], painted: &[bool]) -> Option<(DVec3, DVec3)> {
    /// How much surface may change sides, against what is painted, and how far from the plane it
    /// may lie, against the width of the face.
    const MUCH: f64 = 0.06;
    const FAR: f64 = 0.07;
    let l = Line::new((0..ring.len()).map(|i| [ring[i], ring[(i + 1) % ring.len()]])).filter(|l| l.off < l.width * 0.06)?;
    let flat = |at: DVec3| flush(s, at, l.n, l.width * l.width, l.width * 0.1, 0.0);
    let (o, n) = flat(l.mid).unwrap_or((l.mid, l.n));
    let (much, far, n) = beside(s, painted, (o, n));
    (much < MUCH && far < l.width * FAR).then_some((o, n))
}

/// How much surface a plane at the edge of a painted area puts on the wrong side, against what is
/// painted, how far from the plane that lies, and the plane turned so that the paint is in front.
fn beside(s: &Surface, painted: &[bool], (o, n): (DVec3, DVec3)) -> (f64, f64, DVec3) {
    let m = &s.m;
    let area = |t: usize| m.cross(t).length() / 2.0;
    let edge: Vec<usize> = (0..m.t.len()).filter(|&t| painted[t] && s.nb[t].iter().any(|&o| o != NOTHING && !painted[o as usize])).collect();
    let own: f64 = (0..m.t.len()).filter(|&t| painted[t]).map(area).sum();
    // What lies between the edge and the plane hangs together with the edge.
    let wrong = |n: DVec3| {
        let off = |t: usize| ((m.centroid(t) - o).dot(n) > 0.0) != painted[t];
        let mut seen = std::collections::HashSet::new();
        let (mut sum, mut far) = (0.0, 0.0f64);
        let mut stack: Vec<usize> = edge.iter().copied().chain(edge.iter().flat_map(|&t| s.nb[t]).filter(|&o| o != NOTHING).map(|o| o as usize)).collect();
        while let Some(t) = stack.pop() {
            if off(t) && seen.insert(t) {
                sum += area(t);
                far = far.max((m.centroid(t) - o).dot(n).abs());
                if sum > own {
                    break;
                }
                stack.extend(s.nb[t].iter().filter(|&&o| o != NOTHING).map(|&o| o as usize));
            }
        }
        (sum / own.max(1e-12), far)
    };
    let (a, b) = (wrong(n), wrong(-n));
    if a.0 <= b.0 { (a.0, a.1, n) } else { (b.0, b.1, -n) }
}

/// Where something stands on the model with a crease all the way around its foot, such as an ear on
/// a helmet or a wheel on a boot. It may be flat and wide, so no line through its middle shows
/// that it is a part. Returns the middle of the foot, a direction square to it and its width.
fn feet(s: &Surface) -> Vec<(DVec3, DVec3)> {
    const SHARP: f64 = 0.9;
    let m = &s.m;
    let normals: Vec<DVec3> = (0..m.t.len()).into_par_iter().map(|t| m.normal(t)).collect();
    // Edges that fold inward.
    let fold = |t: usize, k: usize| {
        let o = s.nb[t][k];
        if o == NOTHING || normals[t].dot(normals[o as usize]) > SHARP {
            return false;
        }
        let edge = [m.t[t][k], m.t[t][(k + 1) % 3]];
        let far = m.t[o as usize].into_iter().find(|v| !edge.contains(v));
        far.is_some_and(|v| (m.v[v as usize] - m.v[edge[0] as usize]).dot(normals[t]) > 0.0)
    };
    let mut region = vec![NOTHING; m.t.len()];
    let mut count = 0;
    for t in 0..m.t.len() {
        if region[t] != NOTHING {
            continue;
        }
        region[t] = count;
        let mut stack = vec![t];
        while let Some(t) = stack.pop() {
            for k in 0..3 {
                let o = s.nb[t][k];
                if o != NOTHING && region[o as usize] == NOTHING && !fold(t, k) {
                    region[o as usize] = count;
                    stack.push(o as usize);
                }
            }
        }
        count += 1;
    }
    let mut lines: HashMap<(u32, u32), Vec<[u32; 2]>> = HashMap::new();
    for t in 0..m.t.len() {
        for k in 0..3 {
            let o = s.nb[t][k];
            if o != NOTHING && region[t] < region[o as usize] {
                lines.entry((region[t], region[o as usize])).or_default().push([m.t[t][k], m.t[t][(k + 1) % 3]]);
            }
        }
    }
    let size = m.bounds().size().max_element();
    let mut out: Vec<(f64, DVec3, DVec3)> = Vec::new();
    for edges in lines.into_values() {
        // Every line of its own: two regions may meet in several places.
        let mut at: HashMap<u32, Vec<usize>> = HashMap::new();
        edges.iter().enumerate().for_each(|(i, e)| e.iter().for_each(|v| at.entry(*v).or_default().push(i)));
        let mut seen = vec![false; edges.len()];
        for i in 0..edges.len() {
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let (mut stack, mut line) = (vec![i], Vec::new());
            while let Some(i) = stack.pop() {
                line.push(i);
                for v in edges[i] {
                    for &j in &at[&v] {
                        if !std::mem::replace(&mut seen[j], true) {
                            stack.push(j);
                        }
                    }
                }
            }
            let ends = line.iter().map(|&i| edges[i].map(|v| m.v[v as usize]));
            let Some(l) = Line::new(ends).filter(|l| l.length > size * 0.07) else { continue };
            if l.width > size * 0.025 && l.width * 5.5 > l.length && l.off < l.width * 0.08 {
                out.push((l.width, l.mid, l.n));
            }
        }
    }
    out.sort_by(|a, b| b.0.total_cmp(&a.0));
    out.truncate(200);
    out.into_iter().map(|o| (o.1, o.2)).collect()
}

/// Places along a line where the cross section is much smaller than a little further on:
/// a wrist, or an arm where it meets the chest. Returns the place, a direction and how many
/// times larger it gets.
fn narrow(c: &Cells, line: &[DVec3]) -> Vec<Rough> {
    let n = line.len();
    let smooth: Vec<DVec3> = (0..n)
        .map(|i| {
            let k = 3.min(i).min(n - 1 - i);
            line[i - k..=i + k].iter().sum::<DVec3>() / (2 * k + 1) as f64
        })
        .collect();
    let mut way = vec![0.0; n];
    for i in 1..n {
        way[i] = way[i - 1] + smooth[i].distance(smooth[i - 1]);
    }
    let area: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|i| {
            let k = ((c.depth_at(line[i]) / c.h) as usize).clamp(3, 12);
            let t = (smooth[(i + k).min(n - 1)] - smooth[i.saturating_sub(k)]).normalize_or(DVec3::Z);
            Slab::size(c, line[i], t, c.depth_at(line[i]))
        })
        .collect();
    let dir = |i: usize| {
        let k = ((c.depth_at(line[i]) / c.h) as usize).clamp(3, 12);
        (smooth[(i + k).min(n - 1)] - smooth[i.saturating_sub(k)]).normalize_or(DVec3::Z)
    };
    // The smaller of a few in a row, so one odd slice doesn't count.
    let calm: Vec<f64> = (0..n)
        .map(|i| {
            let mut w: Vec<f64> = area[i.saturating_sub(2)..(i + 3).min(n)].to_vec();
            w.sort_by(f64::total_cmp);
            w[w.len() / 2]
        })
        .collect();
    let mut out = Vec::new();
    for back in [false, true] {
        let grows: Vec<f64> = (0..n)
            .map(|i| {
                if calm[i] < 4.0 {
                    return 0.0;
                }
                let reach = calm[i].sqrt() * c.h * REACH;
                let mut most = calm[i];
                let mut j = i;
                loop {
                    if back && j == 0 || !back && j + 1 == n {
                        break;
                    }
                    j = if back { j - 1 } else { j + 1 };
                    if (way[j] - way[i]).abs() > reach {
                        break;
                    }
                    most = most.max(calm[j]);
                }
                most / calm[i]
            })
            .collect();
        for i in 0..n {
            if grows[i] < CLEAR {
                continue;
            }
            let near = calm[i].sqrt() * c.h * REACH;
            let best = (0..n).filter(|&j| (way[j] - way[i]).abs() < near).all(|j| (grows[j], j) <= (grows[i], i));
            if best {
                out.push(Rough { at: line[i], n: dir(i), clear: grows[i], least: CLEAR });
            }
        }
    }
    out
}

/// What the cross sections close to a flat cut say about it.
struct Step {
    /// How many times larger they get, on the side where they grow more.
    clear: f64,
    /// Size of the cut in squares.
    area: f64,
    /// A real joint: larger on both sides, larger at once, or much larger. A shin that only
    /// gets wider toward the foot is none of these.
    joint: bool,
}

fn growth(c: &Cells, at: DVec3, n: DVec3) -> Step {
    let thick = c.depth_at(at);
    let area = Slab::size(c, at, n, thick);
    if area < 4.0 {
        return Step { clear: 0.0, area, joint: false };
    }
    let reach = (area.sqrt() * REACH).max(3.0);
    let [up, down] = [1.0, -1.0].map(|way: f64| {
        let l: Vec<f64> =
            (1..=8).map(|i| Slab::size(c, at + n * (way * reach * c.h * i as f64 / 8.0), n, thick) / area).collect();
        // Not the very largest, so one odd slice doesn't count.
        let most = |l: &[f64]| {
            let mut l = l.to_vec();
            l.sort_by(f64::total_cmp);
            l[l.len() - 2]
        };
        (most(&l), most(&l[..4]))
    });
    let clear = up.0.max(down.0);
    let joint = clear >= 2.2 || up.0.min(down.0) >= 1.2 && clear >= 1.4 || up.1.max(down.1) >= 1.4;
    Step { clear, area, joint }
}

/// Turns and moves a rough cut until it goes round the shortest way.
fn square(s: &Surface, c: DVec3, n: DVec3, turn: f64, h: f64) -> Option<(DVec3, DVec3)> {
    let long = |p: DVec3, n: DVec3| s.girth(p, n);
    let mut best = (long(c, n)?, n, c);
    // Blocks look best cut straight, and the nearest smaller place may be past a bump.
    let axis = DVec3::AXES[(0..3).max_by(|&a, &b| n[a].abs().total_cmp(&n[b].abs())).unwrap()] * 1f64;
    let axis = axis * n.dot(axis).signum();
    for m in [axis, n].into_iter().filter(|m| m.dot(n) > turn.max(0.8)) {
        for k in -3..=3 {
            let p = c + m * (h * 1.6 * k as f64);
            if let Some(l) = long(p, m).filter(|l| *l < best.0 * if m == axis { 1.02 } else { 0.97 }) {
                best = (l, m, p);
            }
        }
    }
    let c = best.2;
    let mut step = 0.24;
    while step > 0.008 {
        let u = best.1.any_orthonormal_vector();
        let w = best.1.cross(u);
        let turned = (0..8).map(|i| {
            let a = std::f64::consts::TAU * i as f64 / 8.0;
            (best.2, (best.1 + (u * a.cos() + w * a.sin()) * step).normalize())
        });
        let moved = [1.0, -1.0].map(|k| best.2 + best.1 * (h * step * 8.0 * k)).into_iter().filter(|p| p.distance(c) < 4.0 * h);
        let better = turned
            .chain(moved.map(|p| (p, best.1)))
            .filter(|(_, m)| m.dot(n) > turn)
            .filter_map(|(p, n)| Some((long(p, n)?, n, p)))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        match better {
            Some(b) if b.0 < best.0 * 0.999 => best = b,
            _ => step *= 0.5,
        }
    }
    Some((best.2, best.1))
}

/// Moves a cut along the limb to the narrowest place close by, when the limb gets thicker
/// again past it: from halfway down a thigh to the knee.
fn slide(c: &Cells, at: DVec3, n: DVec3) -> Option<DVec3> {
    let thick = c.depth_at(at);
    let own = Slab::size(c, at, n, thick);
    let step = own.sqrt() * c.h * 0.1;
    [n, -n]
        .into_iter()
        .filter_map(|n| {
            // Where the other side stands out at once, the cut is at an edge already.
            if Slab::size(c, at - n * (step * 2.5), n, thick) > own * 1.3 {
                return None;
            }
            let mut p = at;
            let mut way: Vec<(f64, DVec3)> = Vec::new();
            for _ in 0..14 {
                let slab = Slab::every(c, p + n * step, n, (thick / c.h / 9.0).max(1.0));
                if slab.count == 0 {
                    break;
                }
                // Limbs lean, so keep to the middle.
                let mid = slab.middle(c.h * (thick / c.h / 9.0).max(1.0));
                p = if c.inside(mid) { mid } else { p + n * step };
                way.push((Slab::size(c, p, n, thick) / own, p));
            }
            let i = (0..way.len().min(8)).min_by(|&a, &b| way[a].0.total_cmp(&way[b].0))?;
            let (least, to) = way[i];
            // A sudden drop is a finger or a fold, not the same limb.
            let mut last = 1.0;
            let even = way[..=i].iter().all(|w| std::mem::replace(&mut last, w.0) < w.0 * 1.25);
            let again = way[i..].iter().take(6).any(|w| w.0 > least * 1.25);
            ((0.7..0.93).contains(&least) && even && again).then_some((least, to))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|w| w.1)
}

/// Moves a cut onto a flat face of the model close by, such as the underside of a shoulder
/// block, so nothing is left standing on it.
fn flush(s: &Surface, at: DVec3, n: DVec3, area: f64, within: f64, h: f64) -> Option<(DVec3, DVec3)> {
    let gap = (s.m.bounds().size().max_element() * 1e-4).clamp(0.005, 0.02);
    let mut faces: Vec<(f64, DVec3, f64)> = Vec::new();
    for t in s.tree.in_sphere(&s.m, at, area.sqrt() + h * 3.0) {
        let m = s.m.normal(t);
        let level = m.abs().max_element() > 0.9995;
        if m.dot(n).abs() < if level { 0.9 } else { 0.97 } {
            continue;
        }
        let m = if m.dot(n) < 0.0 { -m } else { m };
        let (a, d) = (s.m.cross(t).length() * 0.5, m.dot(s.m.v[s.m.t[t][0] as usize] - at));
        match faces.iter().position(|f| f.1.dot(m) > 0.99995 && (f.2 - d).abs() < gap) {
            Some(i) => faces[i].0 += a,
            None if faces.len() < 400 => faces.push((a, m, d)),
            None => {}
        }
    }
    let now = s.girth(at, n)?;
    faces.retain(|f| f.0 > area * 0.1 && f.2.abs() < within);
    faces
        .iter()
        .flat_map(|&(_, m, d)| [gap, -gap].map(|e| (at + m * (d + e), m)))
        .filter_map(|(p, m)| {
            // Along the limb, not along the face, to stay inside.
            let p = at + n * ((p - at).dot(m) / n.dot(m));
            (s.tree.winding(&s.m, p) > 0).then(|| Some((s.girth(p, m)?, p, m)))?
        })
        .filter(|l| l.0 < now * 1.1)
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, p, m)| (p, m))
}

/// The cells on the smaller side of a cut and the direction toward them, or `None` when the
/// cut doesn't take anything apart.
fn part(c: &Cells, island: &[u32], islands: &[usize], at: DVec3, n: DVec3) -> Option<(DVec3, Bits, usize, Vec<DVec3>)> {
    let slab = Slab::new(c, at, n);
    if slab.count == 0 {
        return None;
    }
    let high = |i: usize| (c.at(i) - at).dot(n) > 0.0;
    let (a, b) = (c.n.z as isize, (c.n.x * c.n.z) as isize);
    let all = *islands.get(island[c.cell(at)] as usize)?;
    let mut start = (Vec::new(), Vec::new());
    for y in -slab.half..=slab.half {
        for x in -slab.half..=slab.half {
            if slab.on[slab.spot(x, y)] {
                for (k, l) in [(1.0, &mut start.0), (-1.0, &mut start.1)] {
                    let i = c.cell(slab.f.at(DVec2::new(x as f64, y as f64) * c.h, k * c.h));
                    if c.deep[i] > 0.0 && high(i) == (k > 0.0) {
                        l.push(i);
                    }
                }
            }
        }
    }
    // Both sides grow in step, so this takes no longer than the smaller one is large, and
    // stops soon where they meet round the cut.
    let split = |mut also: Option<Vec<Slab>>| -> Option<(DVec3, Bits, usize, Vec<DVec3>)> {
        let mut got = [Bits::new(c.deep.len()), Bits::new(c.deep.len())];
        let mut edge = [VecDeque::new(), VecDeque::new()];
        let mut count = [0usize; 2];
        for (k, from) in [&start.0, &start.1].into_iter().enumerate() {
            for &i in from {
                if !got[k].has(i) {
                    got[k].add(i);
                    edge[k].push_back(i);
                    count[k] += 1;
                }
            }
        }
        loop {
            for k in 0..2 {
                for _ in 0..512 {
                    let Some(i) = edge[k].pop_front() else {
                        let also = also.unwrap_or_default().iter().map(|m| m.f.o).collect();
                        let [a, b] = got;
                        let (n, got) = if k == 0 { (n, a) } else { (-n, b) };
                        return (count[k] > 40 && count[k] * 2 <= all).then_some((n, got, count[k], also));
                    };
                    let up = high(i);
                    for o in [1, -1, a, -a, b, -b] {
                        let q = (i as isize + o) as usize;
                        if c.deep[q] <= 0.0 || got[k].has(q) {
                            continue;
                        }
                        if high(q) != up {
                            let p = (c.at(i) + c.at(q)) * 0.5;
                            if slab.covers(p, c.h) {
                                continue;
                            }
                            if let Some(more) = &mut also {
                                if more.iter().any(|m| m.covers(p, c.h)) {
                                    continue;
                                }
                                // Something smaller that runs along beside it is cut too.
                                let m = Slab::new(c, p - n * (p - at).dot(n), n);
                                if more.len() < 3 && m.count > 0 && (m.count as f64) < slab.count as f64 * BESIDE {
                                    more.push(m);
                                    continue;
                                }
                            }
                        }
                        if got[1 - k].has(q) {
                            return None;
                        }
                        got[k].add(q);
                        count[k] += 1;
                        edge[k].push_back(q);
                    }
                }
            }
        }
    };
    split(None).or_else(|| split(Some(vec![])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::box_mesh;

    #[test]
    fn depth_is_the_distance_to_the_outside() {
        let m = box_mesh(DVec3::ZERO, DVec3::new(40.0, 20.0, 30.0));
        let c = Cells::new(&m, 2e5);
        let at = |x, y, z| c.deep[c.cell(DVec3::new(x, y, z))] as f64 * c.h;
        for (got, want) in [(at(20., 10., 15.), 10.0), (at(4., 10., 15.), 4.0), (at(20., 10., 27.), 3.0), (at(-0.6, 0., 0.), 0.0)] {
            assert!((got - want).abs() < c.h, "{got} should be {want}");
        }
    }
}
