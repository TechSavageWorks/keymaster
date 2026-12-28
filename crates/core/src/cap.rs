//! Fills closed loops with a surface: flat for plane cuts, a smooth membrane for curved seams.
//! Every loop edge ends up on exactly one cap triangle, so caps always seal.

use crate::bvh::Bvh;
use crate::mesh::{TriMesh, NONE};
use glam::{DMat3, DVec2, DVec3};
use rayon::prelude::*;
use spade::{ConstrainedDelaunayTriangulation, Point2, Triangulation};
use std::collections::{HashMap, HashSet, VecDeque};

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

#[derive(Clone)]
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
    untangled(loops, &flat).unwrap_or_else(|| fan(loops))
}

/// Two sides of a closed line that cross, by their first corners, the earlier one first.
fn crossing(l: &[u32], at: &[DVec2]) -> Option<(usize, usize)> {
    let n = l.len();
    let p = |i: usize| at[l[i % n] as usize];
    let side = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
    (0..n).into_par_iter().find_map_first(|i| {
        let (a, b) = (p(i), p(i + 1));
        (i + 2..n).filter(|&j| (j + 1) % n != i).find(|&j| {
            let (c, d) = (p(j), p(j + 1));
            side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
        }).map(|j| (i, j))
    })
}

/// The face for an outline that crosses itself, as the cross section of blocks does that run into
/// each other without being joined. It is taken apart where it crosses, each loop is filled by
/// itself, and two slivers at each crossing join them into one face again. So where the blocks
/// overlap there are two layers, as there are two blocks. `None` where that doesn't close it.
fn untangled(loops: &[Vec<DVec3>], flat: &[Vec<DVec2>]) -> Option<Filled> {
    let outline = &flat[0];
    let mut t: Vec<[u32; 3]> = Vec::new();
    let mut todo: Vec<Vec<u32>> = vec![(0..outline.len() as u32).collect()];
    let mut plain = Vec::new();
    while let Some(l) = todo.pop() {
        if l.len() < 3 {
            continue;
        }
        if plain.len() + todo.len() > 400 {
            return None;
        }
        let Some((i, j)) = crossing(&l, outline) else {
            plain.push(l);
            continue;
        };
        t.push([l[i], l[i + 1], l[j]]);
        t.push([l[i], l[j], l[(j + 1) % l.len()]]);
        todo.push(l[i + 1..=j].to_vec());
        todo.push(l[j + 1..].iter().chain(&l[..=i]).copied().collect());
    }
    if t.is_empty() {
        return None;
    }
    // Holes go with the loop they lie in.
    let mut starts = vec![0u32];
    flat.iter().for_each(|l| starts.push(starts.last().unwrap() + l.len() as u32));
    let mut holes: Vec<Vec<usize>> = vec![Vec::new(); plain.len()];
    let shape = |l: &[u32]| -> Vec<DVec2> { l.iter().map(|k| outline[*k as usize]).collect() };
    for h in 1..flat.len() {
        let own = (0..plain.len()).filter(|&k| inside(flat[h][0], &shape(&plain[k]))).min_by(|&a, &b| signed_area(&shape(&plain[a])).abs().total_cmp(&signed_area(&shape(&plain[b])).abs()))?;
        holes[own].push(h);
    }
    let mut rough = false;
    for (l, holes) in plain.iter().zip(&holes) {
        let mut ids = l.clone();
        let turned = signed_area(&shape(l)) < 0.0;
        if turned {
            // A loop the other way round, as half of a figure eight, faces the other way.
            if !holes.is_empty() {
                return None;
            }
            ids.reverse();
            // A kink is nothing to speak of.
            rough |= signed_area(&shape(l)).abs() > signed_area(outline).abs() * 0.02;
        }
        let mut parts = vec![shape(&ids)];
        for &h in holes {
            parts.push(flat[h].clone());
            ids.extend(starts[h]..starts[h + 1]);
        }
        let found = (0..3).find_map(|attempt| span(&parts, &[], &[], attempt as f64 * 1e-7))?;
        t.extend(found.into_iter().map(|x| {
            let x = x.map(|k| ids[k as usize]);
            if turned { [x[0], x[2], x[1]] } else { x }
        }));
    }
    seals(loops, &t).then_some(Filled { t, extra: Vec::new(), rough })
}

/// How steeply a plain face leaves the seam where that lies off its plane, and the share of the face
/// that has to stay level: half a right angle, so neither part gets a thin lip there, and steeper
/// for a seam that no other face fits.
const EASY: (f64, f64) = (1.0, 0.55);
const HARD: (f64, f64) = (2.0, 0.3);

/// Steps in the seam shorter than this many squares of its face don't show on the slopes.
const BLUR: f64 = 2.5;

/// How far a plain face may lie beside the plane of the seam where that plane runs in the surface of
/// the model, as under a hip that a leg goes into. Shares of its size, the first to fit is taken.
const BESIDE: [f64; 5] = [0.0, -0.006, 0.006, -0.014, 0.014];

/// The face for a seam that doesn't lie in a plane, inside the model: the plain one, unless the
/// smooth one stays in better.
pub fn fitted(loops: &[Vec<DVec3>], f: &Frame, m: &TriMesh, tree: &Bvh, side: Side) -> (Frame, Filled) {
    // The calmest of those that come out least.
    let held = |how| {
        let all = plain(loops, f, how, m, tree).into_iter().map(|(g, mut p)| (hold_inside(&mut p, loops, m, tree, side, true), (g, p)));
        all.min_by(|a, b| a.0.max(1e-9).total_cmp(&b.0.max(1e-9)).then_with(|| bends(loops, &a.1 .1).total_cmp(&bends(loops, &b.1 .1))))
    };
    let mut simple = held(EASY);
    if simple.as_ref().is_none_or(|s| s.0 > 0.0) {
        let mut smooth = fill(loops, f, true);
        if smooth.rough && simple.is_none() {
            // Better a plain one with little of it level than none at all.
            simple = held(HARD);
        }
        let out = hold_inside(&mut smooth, loops, m, tree, side, false);
        if simple.as_ref().is_none_or(|s| s.0 > out) {
            return (*f, smooth);
        }
    }
    simple.map_or_else(|| (*f, fan(loops)), |s| s.1)
}

/// The face for a seam whose part has to come off along `-f.n`: every line in that direction runs
/// through it once, so nothing hooks behind anything. The plain one where it stays inside, else one
/// that hangs from the seam. `None` when the seam covers itself seen from there, or when the face
/// would come out of the model. Comes with how restless it is.
pub fn along(loops: &[Vec<DVec3>], f: &Frame, m: &TriMesh, tree: &Bvh, side: Side) -> Option<(Filled, f64)> {
    upright(loops, f, m, tree, side).or_else(|| [1.0, -1.0].into_iter().find_map(|way| tapered(loops, f, m, side, way)))
}

/// [`along`] where part of the seam runs just that way, as beside a side wall. Seen from there it
/// lies on itself, so the walls get a slight taper: everything is drawn as from a point far off,
/// which keeps straight lines and flat sides as they are.
fn tapered(loops: &[Vec<DVec3>], f: &Frame, m: &TriMesh, side: Side, way: f64) -> Option<(Filled, f64)> {
    /// Slope of the walls furthest out.
    const TAPER: f64 = 0.08;
    let rim = || loops.iter().flatten();
    let f = Frame { o: rim().sum::<DVec3>() / rim().count() as f64, ..*f };
    let wide = rim().map(|p| f.to_2d(*p).length()).fold(1e-9, f64::max);
    let tall = m.v.iter().map(|p| f.height(*p).abs()).fold(1e-9, f64::max);
    let e = way * (TAPER / wide).min(0.8 / tall);
    let there = |p: &DVec3| {
        let (q, h) = (f.to_2d(*p), f.height(*p));
        let w = 1.0 / (1.0 - e * h);
        f.at(q * w, h * w)
    };
    let back = |p: &DVec3| {
        let (q, h) = (f.to_2d(*p), f.height(*p));
        let w = 1.0 / (1.0 + e * h);
        f.at(q * w, h * w)
    };
    let seams: Vec<Vec<DVec3>> = loops.iter().map(|l| l.iter().map(there).collect()).collect();
    let flat: Vec<Vec<DVec2>> = seams.iter().map(|l| l.iter().map(|p| f.to_2d(*p)).collect()).collect();
    apart(flat)?;
    let bent = TriMesh { v: m.v.par_iter().map(there).collect(), t: m.t.clone() };
    let tree = Bvh::new(&bent);
    let (mut r, _) = upright(&seams, &f, &bent, &tree, side)?;
    r.extra.iter_mut().for_each(|p| *p = back(p));
    let restless = bends(loops, &r);
    Some((r, restless))
}

/// [`along`] for walls that run exactly that way.
fn upright(loops: &[Vec<DVec3>], f: &Frame, m: &TriMesh, tree: &Bvh, side: Side) -> Option<(Filled, f64)> {
    /// Share of a face that may come out of the model, as at a rough seam.
    const TRACE: f64 = 0.004;
    let flat: Vec<Vec<DVec2>> = loops.iter().map(|l| l.iter().map(|p| f.to_2d(*p)).collect()).collect();
    let whole = signed_area(&flat[0]);
    if whole <= 0.0 || flat[1..].iter().any(|l| signed_area(l) >= 0.0) {
        return None;
    }
    let out = |r: &Filled| {
        let p: Vec<DVec3> = loops.iter().flatten().chain(&r.extra).copied().collect();
        coming_out(&r.t, &p, loops, m, tree).0
    };
    let sided = |r: &Filled| r.extra.par_iter().filter(|p| gap_at(**p, f.n, m, tree, side).is_none_or(|(lo, hi)| lo > 1e-6 || hi < -1e-6)).count() as f64 <= r.extra.len() as f64 * TRACE;
    let mut best: Option<(Filled, f64)> = None;
    for soft in [false, true] {
        if let Some((_, r)) = plain_in(loops, f, EASY, 0.0, soft, m, tree) {
            if out(&r) <= whole * TRACE && sided(&r) {
                let bent = bends(loops, &r);
                if best.as_ref().is_none_or(|b| bent < b.1) {
                    best = Some((r, bent));
                }
            }
        }
    }
    if best.is_none() {
        let r = hung(loops, &apart(flat)?, f, m, tree, side)?;
        let bent = bends(loops, &r);
        best = (out(&r) <= whole * TRACE * 2.0).then_some((r, bent));
    }
    best
}

/// Where a line along `n` through `q` changes from the piece below to the one above: from where to
/// where it is solid there, as heights over `q`. The nearest such place.
fn gap_at(q: DVec3, n: DVec3, m: &TriMesh, tree: &Bvh, side: Side) -> Option<(f64, f64)> {
    let mut hits: Vec<(f64, usize)> = tree.through(m, q, n);
    hits.extend(tree.through(m, q, -n).into_iter().map(|h| (-h.0, h.1)));
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut depth, mut from) = (0, None);
    let mut best: Option<(f64, f64)> = None;
    let off = |(lo, hi): (f64, f64)| lo.max(-hi).max(0.0);
    for (t, tri) in hits {
        let was = depth;
        depth += if m.cross(tri).dot(n) < 0.0 { 1 } else { -1 };
        if was <= 0 && depth > 0 {
            from = Some((t, tri));
        } else if let (true, true, Some((low, below))) = (was > 0, depth <= 0, from) {
            if side(below) >= 0 && side(tri) <= 0 && best.is_none_or(|b| off((low, t)) < off(b)) {
                best = Some((low, t));
            }
        }
    }
    best
}

/// A cloth held by the seam that gives way, up or down only, where the surface of the model is.
fn hung(loops: &[Vec<DVec3>], flat: &[Vec<DVec2>], f: &Frame, m: &TriMesh, tree: &Bvh, side: Side) -> Option<Filled> {
    /// How deep it lies for every step away from the seam, and at most, as a share of the way round.
    const SLOPE: f64 = 0.7;
    const DEEPEST: f64 = 0.03;
    const FINER: usize = 5;
    let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
    flat[0].iter().for_each(|p| (lo, hi) = (lo.min(*p), hi.max(*p)));
    let step = (hi - lo).max_element() / 48.0;
    let around: f64 = loops.iter().flat_map(|l| (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()]))).sum();
    let (nx, ny) = (((hi.x - lo.x) / step) as i32 + 1, ((hi.y - lo.y) / (step * 0.866)) as i32 + 1);
    let mut at: Vec<DVec2> = (0..=ny)
        .flat_map(|j| (0..=nx).map(move |i| lo + DVec2::new((i as f64 + 0.5 * (j & 1) as f64) * step, j as f64 * step * 0.866)))
        .filter(|p| clearance(*p, flat) > step * 0.55)
        .collect();
    let mut t = (0..2).find_map(|k| span(flat, &[], &at, k as f64 * 1e-7))?;
    if !seals(loops, &t) {
        return None;
    }
    let rim: Vec<DVec2> = flat.iter().flatten().copied().collect();
    let given: Vec<Option<f64>> = loops.iter().flatten().map(|p| Some(f.height(*p))).collect();
    let fixed = rim.len();
    let mut h: Vec<f64> = vec![];
    for round in 0..FINER {
        let all: Vec<DVec2> = rim.iter().chain(&at).copied().collect();
        let mut held = given.clone();
        held.resize(all.len(), None);
        let first = hang(&t, &all, &held);
        // Which stretch of the line counts is found from where the cloth hangs freely.
        let room: Vec<(f64, f64)> = (0..at.len())
            .into_par_iter()
            .map(|i| {
                let from = first[fixed + i];
                let Some((lo, hi)) = gap_at(f.at(at[i], from), f.n, m, tree, side) else { return (f64::NEG_INFINITY, f64::INFINITY) };
                let edge = (clearance(at[i], flat).max(0.0) * SLOPE).min(around * DEEPEST).min((hi - lo) * 0.4);
                (from + lo + edge, from + hi - edge)
            })
            .collect();
        h = hang_within(&t, &all, &held, &first, &room);
        if round + 1 == FINER {
            break;
        }
        // More corners where it still comes out between them.
        let p: Vec<DVec3> = loops.iter().flatten().copied().chain(at.iter().zip(&h[fixed..]).map(|(p, h)| f.at(*p, *h))).collect();
        let (mut tris, mut q, mut n) = (t.clone(), p.clone(), vec![f.n; p.len()]);
        if !split_open(&mut tris, &mut q, &mut n, loops, m, tree) || q.len() > p.len() * 4 {
            break;
        }
        // Split in the plan as well: the new corners lie halfway between two old ones there.
        at.extend(q[p.len()..].iter().map(|p| f.to_2d(*p)));
        t = tris;
    }
    let extra = at.iter().zip(&h[fixed..]).map(|(p, h)| f.at(*p, *h)).collect();
    Some(Filled { t, extra, rough: false })
}

/// Like `hang`, from a first guess and with a lowest and highest place for every free corner.
fn hang_within(t: &[[u32; 3]], at: &[DVec2], given: &[Option<f64>], first: &[f64], room: &[(f64, f64)]) -> Vec<f64> {
    let nb = pulls(t, at, given);
    let fixed = given.len() - room.len();
    let mut h = first.to_vec();
    for _ in 0..1500 {
        let mut change: f64 = 0.0;
        for (i, nb) in nb.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            let (sum, all) = nb.iter().fold((0.0, 0.0), |(s, a), (k, w)| (s + h[*k as usize] * w, a + w));
            let (lo, hi) = room[i - fixed];
            let to = (h[i] + (sum / all - h[i]) * 1.6).max(lo).min(hi);
            change = change.max((to - h[i]).abs());
            h[i] = to;
        }
        if change < 1e-5 {
            break;
        }
    }
    h
}

/// How restless a face for these loops is, see `unrest`.
fn bends(loops: &[Vec<DVec3>], r: &Filled) -> f64 {
    let v: Vec<DVec3> = loops.iter().flatten().chain(&r.extra).copied().collect();
    unrest(&TriMesh::from_shared(&v, r.t.clone()))
}

/// The simplest face for a seam that doesn't lie in a plane: flat all over the middle, in the plane
/// most of the seam lies in, with slopes up or down to the rest of it. A dent in the seam stays a
/// small dent in the face. Comes with the frame of that plane, once with slopes of a few flat sides,
/// which suit a seam with a few corners, and once with soft ones, for a rough seam. Empty when the
/// seam covers itself seen from the front, or when little of the face would be flat.
fn plain(loops: &[Vec<DVec3>], f: &Frame, how: (f64, f64), m: &TriMesh, tree: &Bvh) -> Vec<(Frame, Filled)> {
    let out = |r: &Filled| {
        let p: Vec<DVec3> = loops.iter().flatten().chain(&r.extra).copied().collect();
        coming_out(&r.t, &p, loops, m, tree).0
    };
    for f in [steady(&loops[0], f), *f] {
        let both = [false, true].into_iter().filter_map(|soft| {
            // The first that stays inside, or else the one that comes out least.
            let mut best: Option<(f64, (Frame, Filled))> = None;
            for by in BESIDE {
                let Some(r) = plain_in(loops, &f, how, by, soft, m, tree) else { break };
                let out = out(&r.1);
                if best.as_ref().is_none_or(|b| out <= 0.0 || out < b.0 * 0.7) {
                    best = Some((out, r));
                }
                if out <= 0.0 {
                    break;
                }
            }
            best.map(|b| b.1)
        });
        let both: Vec<_> = both.collect();
        if !both.is_empty() {
            return both;
        }
    }
    vec![]
}

/// The plane most of a line lies in. A stretch far from it has no more say than one close by.
fn steady(l: &[DVec3], f: &Frame) -> Frame {
    let n = l.len();
    let parts: Vec<(DVec3, f64)> = (0..n).map(|i| ((l[i] + l[(i + 1) % n]) / 2.0, l[i].distance(l[(i + 1) % n]))).collect();
    let whole: f64 = parts.iter().map(|p| p.1).sum();
    let mut at = *f;
    for _ in 0..40 {
        // Heights over the last plane, each weighed by how close it was.
        let (mut m, mut r) = (DMat3::ZERO, DVec3::ZERO);
        for (p, long) in &parts {
            let (q, h) = (at.to_2d(*p), at.height(*p));
            let w = long / h.abs().max(whole * 1e-4);
            let x = DVec3::new(q.x, q.y, 1.0);
            m += DMat3::from_cols(x * x.x, x * x.y, x * x.z) * w;
            r += x * h * w;
        }
        if m.determinant().abs() < 1e-300 {
            break;
        }
        let c = m.inverse() * r;
        if !c.is_finite() {
            break;
        }
        let turned = Frame::new(at.at(DVec2::ZERO, c.z), (at.n - at.u * c.x - at.v * c.y).normalize());
        let still = c.x.abs() + c.y.abs() < 1e-6;
        at = turned;
        if still {
            break;
        }
    }
    // Seen from too far aside, the seam would cover itself.
    if at.n.dot(f.n) > 0.6 { at } else { *f }
}

fn plain_in(loops: &[Vec<DVec3>], f: &Frame, (slope, level): (f64, f64), beside: f64, soft: bool, m: &TriMesh, tree: &Bvh) -> Option<(Frame, Filled)> {
    let flat: Vec<Vec<DVec2>> = apart(loops.iter().map(|l| l.iter().map(|p| f.to_2d(*p)).collect()).collect())?;
    let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
    flat[0].iter().for_each(|p| (lo, hi) = (lo.min(*p), hi.max(*p)));
    let step = (hi - lo).max_element() / 45.0;
    // The seam as spots close to each other.
    let mut rim: Vec<(DVec2, f64)> = loops.iter().flat_map(|l| marks(l, step * 0.25)).map(|p| (f.to_2d(p), f.height(p))).collect();
    // The plane where the seam doesn't ask for a bend.
    let sheet = Sheet::new(&rim);
    let beside = beside * (hi - lo).max_element();
    let level_at = |p: DVec2| sheet.at(p) + beside;
    rim.iter_mut().for_each(|r| r.1 -= level_at(r.0));
    // Walls are for a face that would do without them. They don't make a bent seam a plain one.
    let full: Vec<(DVec2, f64)> = rim.iter().map(|r| (r.0, r.1.abs() / slope)).collect();
    Level::new(&flat, &full, (lo, hi), level)?;
    let mut from = 0;
    for l in loops {
        let n = marks(l, step * 0.25).count();
        slants(&mut rim[from..from + n], slope, &level_at, f, m, tree);
        from += n;
    }
    let level = Level::new(&flat, &rim, (lo, hi), level)?;
    let mut lines = level.lines;
    if !sheet.h.is_empty() {
        // Long sides have to bend along.
        for l in &mut lines {
            let was = std::mem::take(l);
            for i in 0..was.len() {
                let (a, b) = (was[i], was[(i + 1) % was.len()]);
                let k = (a.distance(b) / step).ceil().max(1.0) as usize;
                l.extend((0..k).map(|j| a.lerp(b, j as f64 / k as f64)));
            }
        }
    }
    let mut pts: Vec<DVec2> = lines.iter().flatten().copied().collect();
    let corners = pts.len();
    let (nx, ny) = (((hi.x - lo.x) / step) as i32 + 1, ((hi.y - lo.y) / (step * 0.866)) as i32 + 1);
    for j in 0..=ny {
        let row = (0..=nx).map(|i| lo + DVec2::new((i as f64 + 0.5 * (j & 1) as f64) * step, j as f64 * step * 0.866));
        pts.extend(row.filter(|p| {
            let deep = clearance(*p, &lines);
            clearance(*p, &flat) > step * 0.55 && if soft { deep.abs() } else { deep } > step * 0.55
        }));
    }
    let t = (0..2).find_map(|k| span(&flat, &lines, &pts, k as f64 * 1e-7))?;
    // From the seam to the level part it goes evenly, whatever small steps the seam has.
    let seam: Vec<(DVec2, f64)> = loops.iter().flat_map(|l| marks(l, step * 0.5)).map(|p| (f.to_2d(p), f.height(p) - level_at(f.to_2d(p)))).collect();
    let slope = |p: DVec2| {
        let (sum, all) = seam.iter().fold((0.0, 0.0), |(s, a), (q, h)| {
            let w = (p.distance_squared(*q) + (step * BLUR).powi(2)).powi(-2);
            (s + h * w, a + w)
        });
        let (up, down) = (clearance(p, &flat), -clearance(p, &lines));
        sum / all * down / (up + down)
    };
    let h: Vec<f64> = pts.par_iter().enumerate().map(|(i, p)| if i < corners || clearance(*p, &lines) > 0.0 { 0.0 } else { slope(*p) }).collect();
    let r = Filled { t, extra: pts.iter().zip(&h).map(|(p, h)| f.at(*p, h + level_at(*p))).collect(), rough: false };
    seals(loops, &r.t).then_some((Frame { o: f.o + f.n * beside, ..*f }, r))
}

/// Turns how far spots of a seam lie off the level into how much room a slant needs there. A slant
/// keeps the part outside the seam from ending in a thin blade between it and the skin. Where that
/// part is solid behind the seam, as at a corner sunk into the next block, a small wall does, and
/// the rest of the face stays level. Only for small drops: a tall wall would cut deep into the model.
fn slants(rim: &mut [(DVec2, f64)], slope: f64, level: &(dyn Fn(DVec2) -> f64 + Sync), f: &Frame, m: &TriMesh, tree: &Bvh) {
    /// How tall a wall may be, as a share of the size of the face: up to the first all of the slant may
    /// go, from the second on none of it.
    const TALL: (f64, f64) = (0.16, 0.22);
    let n = rim.len();
    let (lo, hi) = rim.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), r| (lo.min(r.0), hi.max(r.0)));
    let size = (hi - lo).max_element();
    let around = signed_area(&rim.iter().map(|r| r.0).collect::<Vec<_>>()).signum();
    let hair = m.bounds().size().max_element() * 1e-5;
    let room: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|i| {
            let (p, h) = rim[i];
            let most = h.abs() / slope;
            let small = ((TALL.1 - h.abs() / size) / (TALL.1 - TALL.0)).clamp(0.0, 1.0);
            if small == 0.0 {
                return most;
            }
            // Away from the face, seen over a stretch as long as the seam is off here.
            let reach = |back: bool| {
                let l = (1..n).map(|k| rim[if back { i + n - k } else { i + k } % n].0);
                let mut last = p;
                for q in l {
                    last = q;
                    if q.distance(p) > h.abs() * 0.5 {
                        break;
                    }
                }
                last
            };
            let out = -(reach(false) - reach(true)).perp().normalize_or_zero() * around;
            if out == DVec2::ZERO {
                return most;
            }
            let d = f.at(out, 0.0) - f.at(DVec2::ZERO, 0.0);
            let solid = |part: f64| {
                let at = f.at(p, level(p) + h * part) + d * hair * 10.0;
                if tree.winding(m, at) <= 0 {
                    return 0.0;
                }
                tree.way_out(m, at, d, hair).unwrap_or(most)
            };
            let behind = [0.25, 0.5, 0.75].map(solid).into_iter().fold(most, f64::min);
            most - behind * small
        })
        .collect();
    rim.iter_mut().zip(room).for_each(|(r, w)| r.1 = w);
}

/// Spots along a closed line, at most this far apart.
fn marks(l: &[DVec3], step: f64) -> impl Iterator<Item = DVec3> + '_ {
    (0..l.len()).flat_map(move |i| {
        let (a, b) = (l[i], l[(i + 1) % l.len()]);
        let k = (a.distance(b) / step).ceil().max(1.0) as usize;
        (0..k).map(move |j| a.lerp(b, j as f64 / k as f64))
    })
}

/// Where a plain face is level: all but a slanted strip along the parts of the seam that lie
/// higher or lower. Its outline has few corners, so the strip is made of large flat sides.
struct Level {
    lines: Vec<Vec<DVec2>>,
}

impl Level {
    /// Squares across, and the strip along a seam that is level itself, as a share of the size.
    const GRID: usize = 150;
    const HEM: f64 = 0.006;
    /// How much steeper a slant may get to save a corner.
    const STEEPER: f64 = 1.6;
    /// Largest bit given up to save a corner, in squares of the grid.
    const BIT: f64 = 90.0;

    /// `rim` has spots on the seam and the room for a slant there. None when little is level.
    fn new(flat: &[Vec<DVec2>], rim: &[(DVec2, f64)], (lo, hi): (DVec2, DVec2), enough: f64) -> Option<Level> {
        let size = (hi - lo).max_element();
        let (g, hem) = (size / Self::GRID as f64, size * Self::HEM);
        let off: Vec<(DVec2, f64)> = rim.iter().filter(|r| r.1 > hem).copied().collect();
        // How far a spot is from where the face has to slant, with slants this much steeper.
        let free = |p: DVec2, by: f64| {
            let edge = clearance(p, flat);
            if edge < 0.0 {
                return edge - hem;
            }
            off.iter().map(|(q, r)| p.distance(*q) - r / by).fold(edge - hem / by, f64::min)
        };
        let from = lo - DVec2::splat(g * 1.5);
        let (nx, ny) = (((hi.x - lo.x) / g) as usize + 4, ((hi.y - lo.y) / g) as usize + 4);
        let spot = |i: usize, j: usize| from + DVec2::new(i as f64, j as f64) * g;
        let at: Vec<f64> = (0..nx * ny).into_par_iter().map(|k| free(spot(k % nx, k / nx), 1.0)).collect();
        let mut lines = border(&at, nx);
        lines.iter_mut().flatten().for_each(|p| *p = from + *p * g);
        let area = |l: &[Vec<DVec2>]| l.iter().map(|l| signed_area(l)).sum::<f64>();
        lines.retain(|l| signed_area(l).abs() > g * g * Self::BIT);
        let whole = signed_area(&flat[0]).abs() - flat[1..].iter().map(|l| signed_area(l).abs()).sum::<f64>();
        if area(&lines) < whole * enough {
            return None;
        }
        let clear = |a: DVec2, b: DVec2| {
            let k = (a.distance(b) / g).ceil() as usize + 1;
            (0..=k).all(|i| free(a.lerp(b, i as f64 / k as f64), Self::STEEPER) >= 0.0)
        };
        let cross = |a: DVec2, b: DVec2, c: DVec2, d: DVec2| {
            let side = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
            side(a, b, c) * side(a, b, d) <= 0.0 && side(c, d, a) * side(c, d, b) <= 0.0
        };
        // Corners go one after the other, the least one first, while the face stays clear.
        for i in 0..lines.len() {
            let mut kept: Vec<bool> = vec![false; lines[i].len()];
            loop {
                let l = &lines[i];
                let n = l.len();
                if n <= 3 {
                    break;
                }
                let bit = |k: usize| (l[k] - l[(k + n - 1) % n]).perp_dot(l[(k + 1) % n] - l[k]).abs() / 2.0;
                let Some(k) = (0..n).filter(|&k| !kept[k]).min_by(|a, b| bit(*a).total_cmp(&bit(*b))) else { break };
                let (a, b) = (l[(k + n - 1) % n], l[(k + 1) % n]);
                let hits = || {
                    lines.iter().enumerate().any(|(o, m)| {
                        (0..m.len()).any(|j| {
                            let e = (j + 1) % m.len();
                            let own = o == i && [j, e].iter().any(|x| [k, (k + 1) % n, (k + n - 1) % n].contains(x));
                            !own && cross(a, b, m[j], m[e])
                        })
                    })
                };
                if bit(k) < g * g * Self::BIT && clear(a, b) && !hits() {
                    lines[i].remove(k);
                    kept.remove(k);
                    let n = n - 1;
                    (kept[k % n], kept[(k + n - 1) % n]) = (false, false);
                } else {
                    kept[k] = true;
                }
            }
        }
        (area(&lines) >= whole * enough).then_some(Level { lines })
    }
}

/// The lines round the spots of a grid with a value above zero, those on their left.
fn border(at: &[f64], nx: usize) -> Vec<Vec<DVec2>> {
    // Every square is two triangles, so a line never has two ways to go.
    let mut next: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
    let up = |k: usize| at[k] > 0.0;
    for j in 0..at.len() / nx - 1 {
        for i in 0..nx - 1 {
            let k = j * nx + i;
            for t in [[k, k + 1, k + nx + 1], [k, k + nx + 1, k + nx]] {
                let Some(o) = (0..3).find(|&o| up(t[o]) != up(t[(o + 1) % 3]) && up(t[o]) != up(t[(o + 2) % 3])) else { continue };
                let (a, b, c) = (t[o], t[(o + 1) % 3], t[(o + 2) % 3]);
                let e = |a: usize, b: usize| (a.min(b), a.max(b));
                if up(a) { next.insert(e(a, b), e(a, c)) } else { next.insert(e(a, c), e(a, b)) };
            }
        }
    }
    let spot = |(a, b): (usize, usize)| {
        let p = |k: usize| DVec2::new((k % nx) as f64, (k / nx) as f64);
        p(a).lerp(p(b), (at[a] / (at[a] - at[b])).clamp(0.02, 0.98))
    };
    let mut starts: Vec<(usize, usize)> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut out = Vec::new();
    for s in starts {
        let mut line = Vec::new();
        let mut e = s;
        while let Some(o) = next.remove(&e) {
            line.push(spot(e));
            e = o;
        }
        if line.len() > 2 {
            out.push(line);
        }
    }
    out
}

/// A plane, or a sheet bent in one direction where the seam as a whole is bent like that, as it is
/// round the back of a helmet.
struct Sheet {
    along: DVec2,
    from: f64,
    step: f64,
    /// Heights at even steps. None for a plane.
    h: Vec<f64>,
}

impl Sheet {
    const STEPS: usize = 32;

    fn new(rim: &[(DVec2, f64)]) -> Self {
        /// Directions tried, and what a bend must leave of the way from the seam to the plane.
        const WAYS: usize = 24;
        const WORTH: f64 = 0.45;
        let off = |s: &Sheet| rim.iter().map(|(p, z)| (z - s.at(*p)).abs()).sum::<f64>();
        let flat = Sheet { along: DVec2::X, from: 0.0, step: 1.0, h: Vec::new() };
        let size = rim.iter().map(|r| r.0.length()).fold(0.0, f64::max);
        let least = off(&flat);
        if least < size * 0.03 * rim.len() as f64 {
            return flat;
        }
        let best = (0..WAYS)
            .into_par_iter()
            .map(|k| {
                let s = Self::bent(rim, DVec2::from_angle(std::f64::consts::PI * k as f64 / WAYS as f64));
                (off(&s), s)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        best.filter(|b| b.0 < least * WORTH).map_or(flat, |b| b.1)
    }

    fn bent(rim: &[(DVec2, f64)], along: DVec2) -> Self {
        let (lo, hi) = rim.iter().map(|r| r.0.dot(along)).fold((f64::INFINITY, f64::NEG_INFINITY), |b, x| (b.0.min(x), b.1.max(x)));
        let step = ((hi - lo) / (Self::STEPS - 1) as f64).max(1e-9);
        // The seam passes every step at least twice. Halfway between its sides is fairest.
        let mut at: Vec<Vec<f64>> = vec![Vec::new(); Self::STEPS];
        for (p, z) in rim {
            at[((p.dot(along) - lo) / step).round() as usize].push(*z);
        }
        let mut h: Vec<f64> = vec![f64::NAN; Self::STEPS];
        for (h, l) in h.iter_mut().zip(&mut at).filter(|x| !x.1.is_empty()) {
            l.sort_by(f64::total_cmp);
            *h = (l[l.len() / 4] + l[l.len() / 2] + l[l.len() * 3 / 4]) / 3.0;
        }
        for i in 1..h.len() {
            if h[i].is_nan() {
                h[i] = h[i - 1];
            }
        }
        for _ in 0..12 {
            let was = h.clone();
            (1..h.len() - 1).for_each(|i| h[i] = (was[i - 1] + 2.0 * was[i] + was[i + 1]) / 4.0);
        }
        Sheet { along, from: lo, step, h }
    }

    fn at(&self, p: DVec2) -> f64 {
        if self.h.is_empty() {
            return 0.0;
        }
        let x = ((p.dot(self.along) - self.from) / self.step).clamp(0.0, (self.h.len() - 1) as f64);
        let i = (x as usize).min(self.h.len() - 2);
        self.h[i] + (self.h[i + 1] - self.h[i]) * (x - i as f64)
    }
}

/// Loops that lie on themselves in places, as where a seam runs straight down a step, eased apart
/// just there. It only serves to tell what lies next to what. `None` when that takes too much.
fn apart(mut loops: Vec<Vec<DVec2>>) -> Option<Vec<Vec<DVec2>>> {
    let size = {
        let (lo, hi) = loops[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
        (hi - lo).max_element()
    };
    // A seam along the edges of triangles has many points right on top of each other.
    let gap = loops.iter().map(|l| (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum::<f64>() / l.len() as f64 / 4.0).fold(size * 6e-4, f64::min);
    let close = gap / 3.0;
    loops.iter_mut().for_each(|l| *l = spaced(l, gap));
    let mut wide = 0usize;
    for round in 0..160 {
        let segs: Vec<(usize, usize, DVec2, DVec2)> =
            loops.iter().enumerate().flat_map(|(l, p)| (0..p.len()).map(move |i| (l, i, p[i], p[(i + 1) % p.len()]))).collect();
        let mut order: Vec<usize> = (0..segs.len()).collect();
        let left = |s: usize| segs[s].2.x.min(segs[s].3.x);
        order.sort_by(|a, b| left(*a).total_cmp(&left(*b)));
        let bad: Vec<(usize, usize)> = (0..order.len())
            .into_par_iter()
            .flat_map_iter(|i| {
                let a = &segs[order[i]];
                let (order, segs, loops) = (&order, &segs, &loops);
                let end = a.2.x.max(a.3.x) + close;
                order[i + 1..].iter().take_while(move |&&s| segs[s].2.x.min(segs[s].3.x) <= end).filter_map(move |&s| {
                    let b = &segs[s];
                    if a.2.y.min(a.3.y) > b.2.y.max(b.3.y) + close || b.2.y.min(b.3.y) > a.2.y.max(a.3.y) + close {
                        return None;
                    }
                    let n = loops[a.0].len();
                    let next = a.0 == b.0 && ((a.1 + 1) % n == b.1 || (b.1 + 1) % n == a.1);
                    let hit = if next {
                        // Two in a row: too short, or straight back.
                        let (p, q) = if (a.1 + 1) % n == b.1 { (a, b) } else { (b, a) };
                        let (d, e) = (p.3 - p.2, q.3 - q.2);
                        d.length() < close || e.length() < close || d.normalize().dot(e.normalize()) < -0.9995
                    } else {
                        let cross = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
                        let over = cross(a.2, a.3, b.2) * cross(a.2, a.3, b.3) < 0.0 && cross(b.2, b.3, a.2) * cross(b.2, b.3, a.3) < 0.0;
                        over || seg_dist(a.2, b.2, b.3) < close || seg_dist(a.3, b.2, b.3) < close || seg_dist(b.2, a.2, a.3) < close || seg_dist(b.3, a.2, a.3) < close
                    };
                    hit.then_some((order[i], s))
                })
            })
            .collect();
        if bad.is_empty() {
            return Some(loops);
        }
        // Wider and wider round what doesn't come apart.
        wide = wide.max(round / 6);
        let mut ease: Vec<Vec<bool>> = loops.iter().map(|l| vec![false; l.len()]).collect();
        for s in bad.iter().flat_map(|b| [b.0, b.1]) {
            let (l, i) = (segs[s].0, segs[s].1);
            let n = loops[l].len();
            for k in 0..(2 * wide + 2).min(n) {
                ease[l][(i + n - wide.min(n - 1) + k) % n] = true;
            }
        }
        if ease.iter().flatten().filter(|e| **e).count() * 2 > segs.len() && segs.len() > 60 {
            return None;
        }
        for _ in 0..4 {
            for (l, e) in loops.iter_mut().zip(&ease) {
                let n = l.len();
                let was = l.clone();
                (0..n).filter(|&i| e[i]).for_each(|i| l[i] = was[i] * 0.4 + (was[(i + 1) % n] + was[(i + n - 1) % n]) * 0.3);
            }
        }
    }
    None
}

/// The points of a loop moved along it until each is at least `gap` from the last.
fn spaced(l: &[DVec2], gap: f64) -> Vec<DVec2> {
    let n = l.len();
    let long = |i: usize| l[i % n].distance(l[(i + 1) % n]);
    // Starting behind the longest stretch, which has room to spare.
    let first = (0..n).max_by(|a, b| long(*a).total_cmp(&long(*b))).unwrap() + 1;
    let mut at = vec![0.0; n + 1];
    (0..n).for_each(|i| at[i + 1] = at[i] + long(first + i));
    // Runs that are too close spread out round their middle.
    let mut runs: Vec<(f64, usize)> = Vec::new();
    for (i, s) in at[..n].iter().enumerate() {
        runs.push((s - i as f64 * gap, 1));
        while let [.., a, b] = runs[..] {
            if a.0 <= b.0 {
                break;
            }
            runs.truncate(runs.len() - 2);
            let count = a.1 + b.1;
            runs.push(((a.0 * a.1 as f64 + b.0 * b.1 as f64) / count as f64, count));
        }
    }
    let mut seg = 0;
    runs.iter()
        .flat_map(|r| std::iter::repeat_n(r.0, r.1))
        .enumerate()
        .map(|(i, s)| {
            let s = s + i as f64 * gap;
            if s < 0.0 {
                // Back into the longest stretch.
                let (a, b) = (l[first % n], l[(first + n - 1) % n]);
                return a + (b - a) * (-s / a.distance(b)).min(0.5);
            }
            while seg + 1 < n && at[seg + 1] < s {
                seg += 1;
            }
            let part = (s - at[seg]) / (at[seg + 1] - at[seg]).max(1e-300);
            l[(first + seg) % n].lerp(l[(first + seg + 1) % n], part.clamp(0.0, 1.0))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .cycle()
        .skip(n - first % n)
        .take(n)
        .collect()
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
                    extra2.push(p);
                }
            }
        }
    }
    let t = span(flat, &[], &extra2, jitter)?;
    let extra = if free { stretch(loops, extra2.len(), &t) } else { relax(loops, f, &extra2, &t) };
    let r = Filled { t, extra, rough: false };
    seals(loops, &r.t).then_some(r)
}

/// Triangles between the loops and over the points inside them. The first of those points are the
/// corners of `lines`, whose sides become edges. `None` when loops touch or cross.
fn span(flat: &[Vec<DVec2>], lines: &[Vec<DVec2>], inner: &[DVec2], jitter: f64) -> Option<Vec<[u32; 3]>> {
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

    let mut within = Vec::with_capacity(inner.len());
    for p in inner {
        let h = cdt.insert(Point2::new(p.x, p.y)).ok()?;
        if ids.insert(h, n).is_some() {
            return None;
        }
        n += 1;
        within.push(h);
    }
    // Edges only, which don't count as a way in or out.
    let mut plain = HashSet::new();
    let mut from = 0;
    for l in lines {
        for i in 0..l.len() {
            let (a, b) = (within[from + i], within[from + (i + 1) % l.len()]);
            if !cdt.can_add_constraint(a, b) || !cdt.add_constraint(a, b) || !cdt.exists_constraint(a, b) {
                return None;
            }
            plain.insert((a.min(b), a.max(b)));
        }
        from += l.len();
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
                let [a, b] = e.vertices().map(|v| v.fix());
                depth[i] = d + (e.is_constraint_edge() && !plain.contains(&(a.min(b), a.max(b)))) as u32;
                q.push_back(o.fix());
            }
        }
    }
    Some(t)
}

/// Solves for interior heights so the membrane hangs smoothly from the seam.
fn relax(loops: &[Vec<DVec3>], f: &Frame, pts: &[DVec2], t: &[[u32; 3]]) -> Vec<DVec3> {
    let mut h: Vec<Option<f64>> = loops.iter().flatten().map(|p| Some(f.height(*p))).collect();
    let fixed = h.len();
    h.resize(fixed + pts.len(), None);
    let at: Vec<DVec2> = loops.iter().flatten().map(|p| f.to_2d(*p)).chain(pts.iter().copied()).collect();
    pts.iter().zip(&hang(t, &at, &h)[fixed..]).map(|(p, h)| f.at(*p, *h)).collect()
}

/// Heights for the corners that have none yet, as a cloth takes them that is held by the others.
/// `at` is where the corners lie.
fn hang(t: &[[u32; 3]], at: &[DVec2], given: &[Option<f64>]) -> Vec<f64> {
    let (sum, count) = given.iter().flatten().fold((0.0, 0), |(s, n), h| (s + h, n + 1));
    let mut h: Vec<f64> = given.iter().map(|h| h.unwrap_or(sum / count.max(1) as f64)).collect();
    let nb = pulls(t, at, given);
    for _ in 0..600 {
        let mut change: f64 = 0.0;
        for (i, nb) in nb.iter().enumerate().filter(|(_, n)| !n.is_empty()) {
            let (sum, all) = nb.iter().fold((0.0, 0.0), |(s, a), (k, w)| (s + h[*k as usize] * w, a + w));
            let d = (sum / all - h[i]) * 1.7;
            h[i] += d;
            change = change.max(d.abs());
        }
        if change < 1e-6 {
            break;
        }
    }
    h
}

/// How much the corners round each free one pull on it.
fn pulls(t: &[[u32; 3]], at: &[DVec2], given: &[Option<f64>]) -> Vec<Vec<(u32, f64)>> {
    // How much two corners pull on each other, from the angles across from their side.
    let mut nb: Vec<Vec<(u32, f64)>> = vec![Vec::new(); given.len()];
    for t in t {
        for k in 0..3 {
            let (a, b, c) = (t[k], t[(k + 1) % 3], t[(k + 2) % 3]);
            let (d, e) = (at[a as usize] - at[c as usize], at[b as usize] - at[c as usize]);
            let pull = d.dot(e) / d.perp_dot(e).abs().max(1e-12);
            for (a, b) in [(a, b), (b, a)] {
                if given[a as usize].is_none() {
                    match nb[a as usize].iter_mut().find(|n| n.0 == b) {
                        Some(n) => n.1 += pull,
                        None => nb[a as usize].push((b, pull)),
                    }
                }
            }
        }
    }
    nb.iter_mut().flatten().for_each(|n| n.1 = n.1.max(1e-3));
    nb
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

/// Which piece a triangle of the model goes to: above zero, below zero, or zero for one that is
/// cut, or when nobody knows.
pub type Side<'a> = &'a (dyn Fn(usize) -> i8 + Sync);

/// Keeps a curved face inside the model, and leaves no edge thinner than about half of a right
/// angle on either side: the further from the seam, the deeper it lies. Where the face would come
/// out of the surface or run along just under it, it hangs lower, like a shallow cup. With `side`
/// it also stays between the surfaces of both pieces, round folds that reach deep into the model.
/// A `plain` face keeps its shape wherever it is inside already. Returns how much of the face still
/// comes out of the model.
fn hold_inside(f: &mut Filled, loops: &[Vec<DVec3>], m: &TriMesh, tree: &Bvh, side: Side, plain: bool) -> f64 {
    /// Depth for every step away from the seam: near it, which is the sine of the thinnest edge,
    /// and further in, where a steep face would only make a deep bowl.
    const SLOPE: (f64, f64) = (0.8, 0.35);
    /// How far the steep stretch goes, as a share of the way round the face.
    const STEEP: f64 = 0.03;
    /// The share of it that will do for a plain face, which shouldn't lose its shape.
    const LITTLE: f64 = 0.2;
    const ROUNDS: usize = 25;
    /// Rounds after a face got more corners.
    const AGAIN: usize = 12;
    const FINER: usize = 8;
    /// Furthest a corner goes to get past a fold, as a share of the way round the face.
    const FURTHEST: f64 = 0.12;
    if f.extra.is_empty() || f.rough {
        return if f.rough { f64::INFINITY } else { 0.0 };
    }
    let mut p: Vec<DVec3> = loops.iter().flatten().copied().collect();
    let fixed = p.len();
    p.extend(&f.extra);
    let rim: Vec<(DVec3, DVec3)> = loops.iter().flat_map(|l| (0..l.len()).map(|i| (l[i], l[(i + 1) % l.len()]))).collect();
    let far = m.bounds().size().length();
    let whole = loops.iter().map(|l| (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum::<f64>()).fold(0.0, f64::max);
    // How far a point has to move, and where to. `n` is the way the face looks there.
    let push = |q: DVec3, n: DVec3, sided: bool| -> DVec3 {
        let Some(h) = tree.nearest(m, q) else { return DVec3::ZERO };
        let deep = h.p.distance(q);
        let from_rim = rim
            .iter()
            .map(|&(a, b)| {
                let d = b - a;
                let t = ((q - a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0);
                q.distance(a + d * t)
            })
            .fold(f64::INFINITY, f64::min);
        let steep = from_rim.min(whole * STEEP);
        let need = (steep * SLOPE.0 + (from_rim - steep) * SLOPE.1) * if plain { LITTLE } else { 1.0 };
        let t = if sided { between(q, n, need, whole * FURTHEST, m, tree, side) } else { None };
        if let Some(t) = t.filter(|t| *t != 0.0) {
            return n * t;
        }
        let out = tree.winding(m, q) == 0;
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
    // The way the plain face looks, for all that comes later: a folded one has no say in it.
    let mut n = vec![DVec3::ZERO; p.len()];
    for t in &f.t {
        let [a, b, c] = t.map(|k| p[k as usize]);
        t.iter().for_each(|&k| n[k as usize] += (b - a).cross(c - a));
    }
    n.iter_mut().for_each(|n| *n = n.normalize_or_zero());
    let settle = |t: &[[u32; 3]], p: &mut [DVec3], n: &[DVec3], rounds: usize, sided: bool, even: bool| {
        let mut nb: Vec<Vec<u32>> = vec![Vec::new(); p.len() - fixed];
        for t in t {
            for k in (0..3).filter(|&k| t[k] as usize >= fixed) {
                nb[t[k] as usize - fixed].extend([t[(k + 1) % 3], t[(k + 2) % 3]]);
            }
        }
        // A plain face gives way only where it comes out, and right beside that when it is evened.
        let mut gives = vec![!plain; p.len()];
        if plain {
            astray(t, p, m, tree).for_each(|t| t.iter().for_each(|&k| gives[k as usize] = true));
            for _ in 0..if even { 2 } else { 0 } {
                let was = gives.clone();
                nb.iter().enumerate().filter(|(_, nb)| nb.iter().any(|&k| was[k as usize])).for_each(|(i, _)| gives[fixed + i] = true);
            }
        }
        let by = |p: &[DVec3]| -> Vec<DVec3> {
            (fixed..p.len()).into_par_iter().map(|k| if gives[k] { push(p[k], n[k], sided) } else { DVec3::ZERO }).collect()
        };
        for round in 0..rounds {
            for (i, nb) in nb.iter().enumerate().filter(|(i, n)| even && gives[fixed + i] && !n.is_empty()) {
                p[fixed + i] = nb.iter().map(|&k| p[k as usize]).sum::<DVec3>() / nb.len() as f64;
            }
            // Between two walls there may be no room for all of it, so it settles halfway.
            let part = if round + 1 < rounds { 0.7 } else { 0.5 };
            for (i, d) in by(p).into_iter().enumerate() {
                p[fixed + i] += d * part;
            }
        }
    };
    // A plain face that is inside as it is stays as it is.
    if plain && coming_out(&f.t, &p, loops, m, tree).0 <= 0.0 {
        return 0.0;
    }
    let work = |even: bool| {
        let (mut tris, mut p, mut n) = (f.t.clone(), p.clone(), n.clone());
        settle(&tris, &mut p, &n, ROUNDS, true, even);
        // Between corners that are all inside it can still span a fold, so it gets more of them there.
        let mut left = coming_out(&tris, &p, loops, m, tree).0;
        // What that can't solve goes to the nearest surface instead.
        let mut sided = true;
        for _ in 0..FINER {
            let (mut t, mut q) = (tris.clone(), p.clone());
            if left <= 0.0 || !split_open(&mut t, &mut q, &mut n, loops, m, tree) {
                break;
            }
            settle(&t, &mut q, &n, AGAIN, sided, even);
            let now = coming_out(&t, &q, loops, m, tree).0;
            if now >= left * 0.9 {
                n.truncate(p.len());
                if !sided {
                    break;
                }
                sided = false;
                continue;
            }
            (tris, p, left) = (t, q, now);
        }
        (tris, p.split_off(fixed), left)
    };
    // Just the spots that come out are moved in a plain face, if that will do.
    let mut best = work(!plain);
    if plain && best.2 > 0.0 {
        let evened = work(true);
        if evened.2 < best.2 * 0.5 {
            best = evened;
        }
    }
    if plain {
        let free: Vec<bool> = (0..fixed + best.1.len()).map(|k| k >= fixed && (k >= p.len() || best.1[k - fixed] != p[k])).collect();
        let mut all: Vec<DVec3> = p[..fixed].iter().chain(&best.1).copied().collect();
        calm(&mut best.0, &mut all, &free, whole * 0.002, m, tree);
        best.1 = all.split_off(fixed);
    }
    (f.t, f.extra) = (best.0, best.1);
    best.2
}

/// Takes corners out of a face again where it gets calmer without them and stays inside. Only the
/// `free` ones, which were added or moved to keep it inside: one by one they leave it crumpled.
fn calm(tris: &mut Vec<[u32; 3]>, p: &mut Vec<DVec3>, free: &[bool], step: f64, m: &TriMesh, tree: &Bvh) {
    const ROUNDS: usize = 40;
    let cross = |t: &[u32; 3], p: &[DVec3]| {
        let [a, b, c] = t.map(|k| p[k as usize]);
        (b - a).cross(c - a)
    };
    let mut gone = vec![false; p.len()];
    let mut drops = vec![false; tris.len()];
    // What each corner would best go to, and which have to look again.
    let mut plan: Vec<Option<(f64, u32)>> = vec![None; p.len()];
    let mut stale = free.to_vec();
    for _ in 0..ROUNDS {
        let mut at: Vec<Vec<usize>> = vec![Vec::new(); p.len()];
        let mut edges: HashMap<Edge, usize> = HashMap::new();
        for (i, t) in tris.iter().enumerate().filter(|t| !drops[t.0]) {
            for k in 0..3 {
                at[t[k] as usize].push(i);
                edges.insert((t[k], t[(k + 1) % 3]), i);
            }
        }
        // How much the edges of some triangles bend, those to the rest included.
        let bend = |own: &[(usize, [u32; 3])]| -> f64 {
            let mut mine: HashMap<Edge, usize> = HashMap::new();
            own.iter().enumerate().for_each(|(i, (_, t))| mine.extend((0..3).map(|k| ((t[k], t[(k + 1) % 3]), i))));
            let mut sum = 0.0;
            for (i, (_, t)) in own.iter().enumerate() {
                for k in 0..3 {
                    let (a, b) = (t[k], t[(k + 1) % 3]);
                    let long = p[a as usize].distance(p[b as usize]);
                    let other = match mine.get(&(b, a)) {
                        Some(&o) if o < i => continue,
                        Some(&o) => own[o].1,
                        None => match edges.get(&(b, a)) {
                            Some(&o) => tris[o],
                            None => continue,
                        },
                    };
                    sum += long * cross(t, p).angle_between(cross(&other, p));
                }
            }
            sum
        };
        let look = |v: u32| -> Option<(f64, u32)> {
            let ring: Vec<(usize, [u32; 3])> = at[v as usize].iter().map(|&i| (i, tris[i])).collect();
            let way = ring.iter().map(|r| cross(&r.1, p)).sum::<DVec3>().normalize_or_zero();
            let before = bend(&ring);
            let mut next: Vec<u32> = ring.iter().flat_map(|r| r.1).filter(|k| *k != v).collect();
            next.sort_unstable();
            next.dedup();
            let mut ways: Vec<(f64, u32, Vec<[u32; 3]>)> = Vec::new();
            for &u in &next {
                // Both ends of an edge that goes may share no more than the corners beside it.
                if next.iter().filter(|&&k| k != u && at[u as usize].iter().any(|&i| tris[i].contains(&k))).count() != 2 {
                    continue;
                }
                let new: Vec<(usize, [u32; 3])> = ring.iter().filter(|r| !r.1.contains(&u)).map(|r| (r.0, r.1.map(|k| if k == v { u } else { k }))).collect();
                let folds = new.iter().map(|(_, t)| cross(t, p)).any(|c| c.dot(way) <= c.length() * 0.05 || c.length() < 1e-9);
                let after = bend(&new);
                if !folds && after < before * 0.999 {
                    ways.push((before - after, u, new.into_iter().map(|n| n.1).collect()));
                }
            }
            ways.sort_by(|a, b| b.0.total_cmp(&a.0));
            ways.into_iter().find(|w| !w.2.iter().any(|t| pierced(t.map(|k| p[k as usize]), step, m, tree))).map(|w| (w.0, w.1))
        };
        let new: Vec<(usize, Option<(f64, u32)>)> = (0..p.len()).into_par_iter().filter(|&v| stale[v] && !gone[v]).map(|v| (v, look(v as u32))).collect();
        new.into_iter().for_each(|(v, w)| (plan[v], stale[v]) = (w, false));
        let mut found: Vec<(f64, u32, u32)> = plan.iter().enumerate().filter(|(v, _)| !gone[*v]).filter_map(|(v, w)| w.map(|(d, u)| (d, v as u32, u))).collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut touched = vec![false; tris.len()];
        let mut any = false;
        for (_, v, u) in found {
            // One at a time in every place: the rest was measured before.
            let near: Vec<usize> = at[v as usize].iter().flat_map(|&i| tris[i]).flat_map(|k| at[k as usize].iter().copied()).collect();
            if near.iter().any(|&i| touched[i]) {
                continue;
            }
            for &i in &near {
                touched[i] = true;
                tris[i].iter().for_each(|&k| stale[k as usize] = free[k as usize]);
            }
            for &i in &at[v as usize] {
                drops[i] = tris[i].contains(&u);
                tris[i] = tris[i].map(|k| if k == v { u } else { k });
            }
            (gone[v as usize], any) = (true, true);
        }
        if !any {
            break;
        }
    }
    let mut i = 0;
    tris.retain(|_| (!drops[i], i += 1).0);
    // Without the corners nothing uses any more.
    let mut id = 0;
    let to: Vec<u32> = gone.iter().map(|g| (id, id += !g as u32).0).collect();
    tris.iter_mut().for_each(|t| *t = t.map(|k| to[k as usize]));
    let mut i = 0;
    p.retain(|_| (!gone[i], i += 1).0);
}

/// How far along `n` a spot has to go to lie inside the model with the surface of one piece
/// behind it and that of the other ahead. `None` when no such place is within `reach`.
fn between(q: DVec3, n: DVec3, need: f64, reach: f64, m: &TriMesh, tree: &Bvh, side: Side) -> Option<f64> {
    let mut hits: Vec<(f64, usize)> = tree.through(m, q, n);
    hits.extend(tree.through(m, q, -n).into_iter().map(|h| (-h.0, h.1)));
    hits.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (mut depth, mut from) = (0, None);
    let mut best: Option<f64> = None;
    for (t, tri) in hits {
        let was = depth;
        depth += if m.cross(tri).dot(n) < 0.0 { 1 } else { -1 };
        if was <= 0 && depth > 0 {
            from = Some((t, tri));
        } else if let (true, true, Some((low, below))) = (was > 0, depth <= 0, from) {
            if side(below) < 0 || side(tri) > 0 {
                continue;
            }
            let edge = need.min((t - low) / 3.0);
            // Under a slanted surface the nearest spot is what counts, not the way straight up.
            let to = if low <= 0.0 && t >= 0.0 { 0.0 } else { 0.0f64.clamp(low + edge, t - edge) };
            if to.abs() <= reach && best.is_none_or(|b| to.abs() < b.abs()) {
                best = Some(to);
            }
        }
    }
    best
}

/// Bits of a face that come out of the model by less are left alone, in millimeters.
const SPAN: f64 = 0.02;

type Edge = (u32, u32);

/// Whether a spot lies out of the model by more than a trace.
fn is_out(q: DVec3, m: &TriMesh, tree: &Bvh) -> bool {
    tree.winding(m, q) <= 0 && tree.nearest(m, q).is_some_and(|h| h.p.distance(q) > SPAN)
}

/// Whether a corner or an edge of the model may come through a triangle: looks at spots all over it,
/// at most `step` apart.
fn pierced(q: [DVec3; 3], step: f64, m: &TriMesh, tree: &Bvh) -> bool {
    let long = (0..3).map(|k| q[k].distance(q[(k + 1) % 3])).fold(0.0, f64::max);
    let k = ((long / step).ceil() as usize).clamp(2, 40);
    (0..=k).any(|i| {
        (0..=k - i).any(|j| {
            let corner = i == k || j == k || i + j == 0;
            !corner && is_out(q[0] + (q[1] - q[0]) * (i as f64 / k as f64) + (q[2] - q[0]) * (j as f64 / k as f64), m, tree)
        })
    })
}

/// The triangles of a face that come out of the model.
fn astray<'a>(tris: &'a [[u32; 3]], p: &[DVec3], m: &TriMesh, tree: &Bvh) -> impl Iterator<Item = &'a [u32; 3]> {
    let bad: Vec<bool> = tris
        .par_iter()
        .map(|t| {
            let q = t.map(|k| p[k as usize]);
            is_out(q.iter().sum::<DVec3>() / 3.0, m, tree) || (0..3).any(|k| is_out((q[k] + q[(k + 1) % 3]) / 2.0, m, tree))
        })
        .collect();
    tris.iter().zip(bad).filter(|t| t.1).map(|t| t.0)
}

/// The area of a face that comes out of the model, and the edges to split there, longest first.
fn coming_out(tris: &[[u32; 3]], p: &[DVec3], loops: &[Vec<DVec3>], m: &TriMesh, tree: &Bvh) -> (f64, Vec<Edge>) {
    let fixed: usize = loops.iter().map(|l| l.len()).sum();
    let out = |q: DVec3| is_out(q, m, tree);
    let bad: Vec<(f64, Option<(f64, Edge)>)> = tris
        .par_iter()
        .filter_map(|t| {
            let q = t.map(|k| p[k as usize]);
            let mut sides: Vec<(f64, Edge)> = (0..3)
                .map(|k| (q[k].distance(q[(k + 1) % 3]), (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))))
                .filter(|(_, (a, b))| *b as usize >= fixed || !follow(loops, *a, *b))
                .collect();
            sides.sort_by(|a, b| b.0.total_cmp(&a.0));
            let open = sides.iter().find(|s| out((p[s.1 .0 as usize] + p[s.1 .1 as usize]) / 2.0));
            let area = (q[1] - q[0]).cross(q[2] - q[0]).length() / 2.0;
            let split = open.or(sides.first()).copied().filter(|s| s.0 > SPAN * 5.0);
            (open.is_some() || out(q.iter().sum::<DVec3>() / 3.0)).then_some((area, split))
        })
        .collect();
    let mut split: Vec<(f64, Edge)> = bad.iter().filter_map(|b| b.1).collect();
    split.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    split.dedup();
    (bad.iter().map(|b| b.0).sum(), split.into_iter().map(|s| s.1).collect())
}

/// Gives a face more corners where it comes out of the model. False when there is nothing to do.
fn split_open(
    tris: &mut Vec<[u32; 3]>, p: &mut Vec<DVec3>, n: &mut Vec<DVec3>, loops: &[Vec<DVec3>], m: &TriMesh, tree: &Bvh) -> bool {
    let from = p.len();
    for _ in 0..3 {
        let split = coming_out(tris, p, loops, m, tree).1;
        let mut at: HashMap<Edge, Vec<usize>> = HashMap::new();
        for (i, t) in tris.iter().enumerate() {
            (0..3).for_each(|k| at.entry((t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]))).or_default().push(i));
        }
        let mut done = vec![false; tris.len()];
        for (a, b) in split {
            let both = &at[&(a, b)];
            if both.len() != 2 || both.iter().any(|&t| done[t]) {
                continue;
            }
            let new = p.len() as u32;
            p.push((p[a as usize] + p[b as usize]) / 2.0);
            n.push((n[a as usize] + n[b as usize]).normalize_or_zero());
            for &i in both {
                done[i] = true;
                let t = tris[i];
                tris[i] = t.map(|k| if k == a { new } else { k });
                tris.push(t.map(|k| if k == b { new } else { k }));
            }
        }
    }
    p.len() > from
}

/// Whether two corners follow each other on one of the loops.
fn follow(loops: &[Vec<DVec3>], a: u32, b: u32) -> bool {
    let (mut from, a, b) = (0, a.min(b), a.max(b));
    for l in loops {
        let n = l.len() as u32;
        if b < from + n {
            return a >= from && (b - a == 1 || b - a == n - 1);
        }
        from += n;
    }
    false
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

/// How much an open face bends and folds in all, for every millimeter of its rim, in radians. A flat
/// one has none, one with a slope all round has about one, and lumps and tears add to it.
pub fn unrest(skin: &TriMesh) -> f64 {
    let nb = skin.neighbors();
    let (mut bent, mut rim) = (0.0, 0.0);
    for (t, nb) in nb.iter().enumerate() {
        let q = skin.tri(t);
        for k in 0..3 {
            let long = q[k].distance(q[(k + 1) % 3]);
            match nb[k] {
                NONE => rim += long,
                o if o as usize > t => bent += long * skin.normal(t).angle_between(skin.normal(o as usize)),
                _ => {}
            }
        }
    }
    bent / f64::max(rim, 1e-300)
}

/// The same for the worst spot of a face: how much bends within a small way of a corner, for every
/// millimeter across that spot. A clean step has about three, a crumpled spot far more. The average
/// says nothing about one small spot in a large face.
pub fn worst_spot(skin: &TriMesh) -> f64 {
    let nb = skin.neighbors();
    let r = skin.bounds().size().max_element() * 0.03;
    let mut folds: Vec<(DVec3, DVec3, f64)> = Vec::new();
    for (t, nb) in nb.iter().enumerate() {
        let q = skin.tri(t);
        for k in (0..3).filter(|&k| nb[k] != NONE && nb[k] as usize > t) {
            let bend = skin.normal(t).angle_between(skin.normal(nb[k] as usize));
            if bend > 0.05 {
                folds.push((q[k], q[(k + 1) % 3], bend));
            }
        }
    }
    let at = |c: &DVec3| -> f64 {
        let within = |(a, b, bend): &(DVec3, DVec3, f64)| {
            let long = a.distance(*b);
            let n = (long / r * 8.0).ceil().max(1.0) as usize;
            let near = (0..n).filter(|i| a.lerp(*b, (*i as f64 + 0.5) / n as f64).distance(*c) < r).count();
            near as f64 / n as f64 * long * bend
        };
        folds.iter().map(within).sum::<f64>() / (2.0 * r)
    };
    skin.v.par_iter().map(at).reduce(|| 0.0, f64::max)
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
