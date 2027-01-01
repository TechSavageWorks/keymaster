//! A shallow recess where a curved cut would leave a part with thin, sharp edges.
//!
//! A chest plate or an ear lies on the body, so a face that only follows the seam meets the
//! surface at a small angle there and the edge would break off. With a recess the part goes on a
//! little way into the body behind a steep wall: its edge gets some thickness, and it drops into
//! its place. Where the edge is sturdy already, nothing changes. The recess is as deep on one
//! side as on the other wherever there is room for that, or its floor would look warped.

use crate::bvh::Bvh;
use crate::cap::{self, signed_area};
use crate::cut::{CutFace, Pieces};
use crate::dent;
use crate::mesh::{TriMesh, NONE};
use crate::joints::same_parts;
use crate::pocket::pocket;
use crate::shells::tolerance;
use glam::DVec3;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// How deep a recess is, and how much room is left in it, in millimeters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Recess {
    pub depth: f64,
    /// Room round the part, on each side.
    pub gap: f64,
    /// What has to be left behind the recess.
    pub wall: f64,
}

/// An edge is sharp up to the first angle and sturdy from the second, in degrees.
const SHARP: (f64, f64) = (50.0, 80.0);
/// What the edge of the recess itself needs: from nothing at the first to enough at the second.
const LIP: (f64, f64) = (45.0, 60.0);
/// How far the wall leans in for every millimeter it goes down, so the part slides in. It leans
/// more where a steep one would leave too little of the model beside it.
const LEAN: f64 = 0.1;
const LEANS: [f64; 5] = [LEAN, 0.35, 0.6, 1.0, 1.6];
/// Share of the full depth and of a sturdy edge that a spot needs room for.
const ROOMY: f64 = 0.6;
/// Spots checked on the wall are this far apart.
const STEP: f64 = 0.15;
/// A shallower recess isn't worth making.
const LEAST: f64 = 0.15;
/// Deepest it gets, as a share of the way round the face.
pub(crate) const SMALL: f64 = 0.04;
/// The usual depth, in millimeters.
const USUAL: f64 = 1.2;
/// Share of the edge that has to be sharp.
const ENOUGH: f64 = 0.2;
/// An edge that comes out under this on average, in degrees, leans over like that of a dome. It
/// goes in too, as long as it can do so all round.
const SQUARE: f64 = 88.0;
/// Depths tried for a recess that is the same all round, as shares of the full one.
const EVEN: [f64; 2] = [1.0, 0.6];
/// Share of it that has to get the wall, or the floor would mostly be slopes.
const MOST: f64 = 0.5;
/// How much a floor may bend, see `cap::unrest`. One that has to come up to the seam somewhere
/// bends easily, and that looks warped.
const PLAIN: f64 = 2.2;
const PARTLY: f64 = 1.2;
/// How much of the full depth a spot has to ask for to get it.
const WANTED: f64 = 0.25;
/// From this share of a face on, what goes in counts as all of it.
const WHOLE: f64 = 0.7;

fn smooth(x: f64, (from, to): (f64, f64)) -> f64 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub(crate) type Key = [u64; 3];

pub(crate) fn key(p: DVec3) -> Key {
    // Zero has two signs.
    p.to_array().map(|x| (x + 0.0).to_bits())
}

/// How many times deeper than usual a recess is asked for. What keeps it shallow on small parts gives
/// way as much.
pub fn larger(depth: f64) -> f64 {
    (depth / USUAL).max(1.0)
}

/// Lets the parts of a cut into each other, so their edges are sturdy and they line up. `m` is the
/// model before the cut.
pub fn recess(p: &mut Pieces, m: &TriMesh, tree: &Bvh, r: &Recess) {
    // What goes in over only part of a face leaves a step in the middle of it. Where the same two
    // parts already sit in each other somewhere else, that is worse than none.
    let size = |f: &CutFace| f.outline.iter().map(|l| signed_area(l)).sum::<f64>().abs();
    let mut halves = Vec::new();
    let mut sits: Vec<(usize, f64)> = Vec::new();
    for i in 0..p.faces.len() {
        let all = size(&p.faces[i]);
        if let Some(done) = sunk(p, i, m, tree, r) {
            if size(&done.0) < all * WHOLE {
                halves.push((i, all));
            } else {
                sits.push((i, all));
                set(p, i, done);
            }
        }
    }
    for (i, all) in halves {
        if !sits.iter().any(|(k, other)| *other > all * 0.5 && same_parts(&p.faces[*k], &p.faces[i])) {
            recess_at(p, i, m, tree, r);
        }
    }
}

/// The same for one face. Says whether there was room for it.
pub fn recess_at(p: &mut Pieces, i: usize, m: &TriMesh, tree: &Bvh, r: &Recess) -> bool {
    sunk(p, i, m, tree, r).map(|done| set(p, i, done)).is_some()
}

/// A face with one part let into the other, and both parts.
fn sunk(p: &Pieces, i: usize, m: &TriMesh, tree: &Bvh, r: &Recess) -> Option<(CutFace, TriMesh, TriMesh)> {
    let f = &p.faces[i];
    if f.a == f.b {
        return None;
    }
    // Thin and leaning edges get a wall that starts right at the seam.
    let done = if f.flat || f.outline.len() != 1 { None } else { one(f, &p.parts[f.a], &p.parts[f.b], m, tree, r) };
    done.or_else(|| pocket(p, i, r))
}

fn set(p: &mut Pieces, i: usize, (face, a, b): (CutFace, TriMesh, TriMesh)) {
    (p.parts[face.a], p.parts[face.b]) = (a, b);
    p.faces[i] = face;
}

/// The triangles of a part that make up a cut face.
pub(crate) fn capped(part: &TriMesh, on: &HashSet<Key>, tris: &HashSet<[Key; 3]>) -> Vec<bool> {
    let hit: Vec<bool> = part.v.par_iter().map(|p| on.contains(&key(*p))).collect();
    part.t
        .par_iter()
        .map(|t| {
            t.iter().all(|&k| hit[k as usize]) && {
                let mut k = t.map(|k| key(part.v[k as usize]));
                k.sort_unstable();
                tris.contains(&k)
            }
        })
        .collect()
}

/// A closed line and how far along it each corner lies.
pub(crate) struct Line {
    pub p: Vec<DVec3>,
    pub along: Vec<f64>,
    pub whole: f64,
}

impl Line {
    pub fn new(p: Vec<DVec3>) -> Line {
        let (mut along, mut whole) = (Vec::with_capacity(p.len()), 0.0);
        for i in 0..p.len() {
            along.push(whole);
            whole += p[i].distance(p[(i + 1) % p.len()]);
        }
        Line { p, along, whole }
    }
    fn at(&self, s: f64) -> DVec3 {
        let s = s.rem_euclid(self.whole);
        let i = self.along.partition_point(|a| *a <= s).max(1) - 1;
        let (a, b) = (self.p[i], self.p[(i + 1) % self.p.len()]);
        a.lerp(b, ((s - self.along[i]) / a.distance(b).max(1e-12)).clamp(0.0, 1.0))
    }
    /// The corners up to `reach` away along it, and at least the ones next to it.
    pub fn near(&self, i: usize, reach: f64) -> Vec<usize> {
        let n = self.p.len();
        let far = |k: usize| {
            let d = (self.along[k % n] - self.along[i]).abs();
            d.min(self.whole - d)
        };
        let on = (1..n / 2).take_while(|k| *k < 2 || far(i + k) <= reach).map(|k| (i + k) % n);
        let back = (1..n / 2).take_while(|k| *k < 2 || far(i + n - k) <= reach).map(|k| (i + n - k) % n);
        std::iter::once(i).chain(on).chain(back).collect()
    }
    /// Which way it runs there, over `reach` to both sides, so that crumbs in it don't matter.
    pub fn way(&self, s: f64, reach: f64) -> DVec3 {
        (self.at(s + reach) - self.at(s - reach)).normalize_or_zero()
    }
}

/// The angles inside both parts at a spot on the seam, in degrees: first the one the direction
/// `way` leads away from. They are measured in the solid, `over` this far, because the triangles
/// beside a seam are often needles that point anywhere.
fn angles(m: &TriMesh, tree: &Bvh, skin: (&TriMesh, &Bvh), (mid, along): (DVec3, DVec3), way: DVec3, over: f64) -> [f64; 2] {
    const TURN: f64 = 7.5;
    if along.dot(way).abs() > 0.7 {
        // Straight up or down a step, where the face has no edge of its own.
        return [90.0; 2];
    }
    let mut inward = way.cross(along).normalize_or_zero();
    // How the face lies further in, so a small step to the seam doesn't make the edge a sharp one.
    let from = mid + inward * over;
    if let Some(h) = [way, -way].iter().filter_map(|w| skin.1.ray(skin.0, from, *w, 0.0, over * 2.0)).min_by(|a, b| a.t.total_cmp(&b.t)) {
        inward = (h.p - mid).reject_from(along).normalize_or(inward);
    }
    let up = along.cross(inward).normalize_or_zero();
    let up = if up.dot(way) < 0.0 { -up } else { up };
    [-up, up].map(|up| {
        let inside = |a: f64| {
            let (sin, cos) = a.to_radians().sin_cos();
            tree.winding(m, mid + (inward * cos + up * sin) * over * 0.5) > 0
        };
        let Some(k) = (1..24).find(|k| !inside(*k as f64 * TURN)) else { return 180.0 };
        let (mut lo, mut hi) = ((k - 1) as f64 * TURN, k as f64 * TURN);
        for _ in 0..3 {
            let a = (lo + hi) / 2.0;
            *(if inside(a) { &mut lo } else { &mut hi }) = a;
        }
        (lo + hi) / 2.0
    })
}

fn one(f: &CutFace, pa: &TriMesh, pb: &TriMesh, m: &TriMesh, tree: &Bvh, r: &Recess) -> Option<(CutFace, TriMesh, TriMesh)> {
    let s = &f.skin;
    let mut lines = rims(s);
    if lines.len() != 1 || lines[0].len() < 12 {
        return None;
    }
    let rim = lines.pop().unwrap();
    let n = rim.len();
    let at = |i: usize| s.v[rim[i % n] as usize];
    let on: HashSet<Key> = s.v.iter().map(|p| key(*p)).collect();
    let tris: HashSet<[Key; 3]> = (0..s.t.len())
        .map(|t| {
            let mut k = s.tri(t).map(key);
            k.sort_unstable();
            k
        })
        .collect();
    let (ca, cb) = (capped(pa, &on, &tris), capped(pb, &on, &tris));
    let count = |c: &[bool]| c.iter().filter(|c| **c).count();
    if count(&ca) != s.t.len() || count(&cb) != s.t.len() {
        return None;
    }

    // The side with the sharper edges goes into the other.
    let line = Line::new((0..n).map(at).collect());
    let whole = line.whole;
    let length: Vec<f64> = (0..n).map(|i| at(i).distance(at(i + 1))).collect();
    // Small faces get a shallower one.
    let r = &Recess { depth: r.depth.min(whole * SMALL * larger(r.depth)), ..*r };
    let own = Bvh::new(s);
    let both: Vec<[f64; 2]> = (0..n)
        .into_par_iter()
        .map(|i| {
            let to = line.along[i] + length[i] / 2.0;
            angles(m, tree, (s, &own), (line.at(to), line.way(to, r.depth * 0.3)), f.frame.n, r.depth)
        })
        .collect();
    let (ea, eb): (Vec<f64>, Vec<f64>) = both.iter().map(|e| (e[0], e[1])).unzip();
    let share = |e: &[f64], by: &dyn Fn(f64) -> f64| e.iter().zip(&length).map(|(e, l)| by(*e) * l).sum::<f64>() / whole;
    let sharp = |e: &[f64]| share(e, &|e| 1.0 - smooth(e, SHARP));
    let mean = |e: &[f64]| share(e, &|e| e);
    let (sa, sb) = (sharp(&ea), sharp(&eb));
    let thin = sa.max(sb) >= ENOUGH;
    let a_goes = if thin { sa >= sb } else { mean(&ea) <= mean(&eb) };
    let (way, plug) = if a_goes { (f.frame.n, &ea) } else { (-f.frame.n, &eb) };
    if !thin && mean(plug) > SQUARE {
        return None;
    }
    let e = Edge { f, parts: (pa, pb), caps: (&ca, &cb), m, tree, own: &own, line: &line, length: &length, plug, way, a_goes };
    // The same depth all round leaves a floor as plain as the face. Only where there is no room
    // for that, and the edge would break, it goes in along a part of it.
    EVEN.iter().find_map(|k| dig(&e, &Recess { depth: r.depth * k, ..*r }, true)).or_else(|| if thin { dig(&e, r, false) } else { None })
}

/// What `dig` needs to know about a cut face and its edge.
struct Edge<'a> {
    f: &'a CutFace,
    parts: (&'a TriMesh, &'a TriMesh),
    caps: (&'a [bool], &'a [bool]),
    m: &'a TriMesh,
    tree: &'a Bvh,
    own: &'a Bvh,
    line: &'a Line,
    length: &'a [f64],
    /// The angle at the edge of the part that goes in, and which way it goes.
    plug: &'a [f64],
    way: DVec3,
    a_goes: bool,
}

fn dig(e: &Edge, r: &Recess, even: bool) -> Option<(CutFace, TriMesh, TriMesh)> {
    let Edge { f, m, tree, own, line, length, plug, way, .. } = *e;
    let (s, whole, n) = (&f.skin, line.whole, line.p.len());
    let at = |i: usize| line.p[i % n];
    // Toward the middle, across the direction it goes in. The line is smoothed a little for it.
    let inward: Vec<DVec3> = (0..n).map(|i| f.frame.n.cross(line.way(line.along[i], r.depth * 0.6)).normalize_or_zero()).collect();
    let tol = tolerance(&m.bounds());
    // How far down there is room, from a spot on the old face, which may lie off the seam.
    let room = |p: DVec3| {
        let on = [way, -way].iter().filter_map(|w| own.ray(s, p - *w * 1e-6, *w, 0.0, r.depth * 2.0)).min_by(|a, b| a.t.total_cmp(&b.t));
        let o = on.map_or(p, |h| h.p) + way * 0.02;
        if tree.winding(m, o) <= 0 {
            return 0.0;
        }
        (tree.way_out(m, o, way, tol).unwrap_or(0.0) - r.wall).max(0.0)
    };
    // How sturdy the edge of the recess would be: how much is left beside the wall halfway down.
    let left = |i: usize, lean: f64| {
        let down = r.depth * 0.6;
        let o = at(i) + way * down + inward[i] * (0.02 + down * lean);
        if tree.winding(m, o) <= 0 {
            return 0.0;
        }
        let beside = tree.way_out(m, o, -inward[i], tol).unwrap_or(0.0) - down * lean;
        smooth((lean.atan() + beside.atan2(down)).to_degrees(), LIP)
    };
    let lean: Vec<f64> = if even {
        let least: Vec<f64> = (0..n).into_par_iter().map(|i| LEANS.into_iter().find(|l| left(i, *l) > ROOMY)).collect::<Option<_>>()?;
        // It changes little by little.
        let most: Vec<f64> = (0..n).map(|i| line.near(i, r.depth).into_iter().map(|k| least[k]).fold(0.0, f64::max)).collect();
        (0..n)
            .map(|i| {
                let l = line.near(i, r.depth);
                l.iter().map(|&k| most[k]).sum::<f64>() / l.len() as f64
            })
            .collect()
    } else {
        vec![LEAN; n]
    };
    let most: Vec<f64> = (0..n).into_par_iter().map(|i| room(at(i) + inward[i] * (0.1 + r.depth * f64::max(0.3, lean[i]))).min(r.depth)).collect();
    let lip: Vec<f64> = (0..n).into_par_iter().map(|i| left(i, lean[i])).collect();
    let want: Vec<f64> = (0..n)
        .map(|i| {
            let sharp = |k: usize| 1.0 - smooth(plug[k], SHARP);
            sharp(i).max(sharp((i + n - 1) % n)) * lip[i] * most[i]
        })
        .collect();
    // One depth all along, so the floor is as plain as the face. Single spots don't matter, short
    // ones go with what is beside them, and it never goes deeper than there is room.
    let span = |l: &[f64], i: usize| line.near(i, r.depth * 0.6).into_iter().map(|k| l[k]).fold(0.0, f64::max);
    let room: Vec<f64> = (0..n).map(|i| lip[i] * most[i]).collect();
    let fits: Vec<bool> = room.iter().map(|r2| *r2 > r.depth * ROOMY).collect();
    if even && fits.contains(&false) {
        return None;
    }
    let mut goes: Vec<bool> = (0..n).map(|i| fits[i] && (even || span(&want, i) > r.depth * WANTED)).collect();
    for (what, short) in [(false, 3.0), (true, 4.0)] {
        for run in runs(&goes, what) {
            let long: f64 = run.iter().map(|&i| length[i]).sum();
            if long < r.depth * short && (what || run.iter().all(|&i| fits[i])) {
                run.iter().for_each(|&i| goes[i] = !what);
            }
        }
    }
    // The seam itself may lie a little off the face, which the wall makes up for.
    let above = |i: usize| {
        let o = at(i) + inward[i] * r.depth * 1.2;
        let hit = |w: DVec3| own.ray(s, o, w, 0.0, r.depth * 2.0).map(|h| h.t);
        match (hit(way), hit(-way)) {
            (Some(t), None) => -t,
            (Some(t), Some(u)) if t < u => -t,
            (_, Some(u)) => u,
            _ => 0.0,
        }
    };
    let mut deep: Vec<f64> = (0..n)
        .map(|i| {
            let off = above(i);
            if !goes[i] || !even && off.abs() > r.depth * 0.6 { 0.0 } else { (r.depth.min(room[i] + r.depth * 0.3) - off).max(LEAST) }
        })
        .collect();
    // The foot of the wall in the hole. Where it would come out of the model there is none.
    let foot = |i: usize, d: f64| at(i) + way * d + inward[i % n] * (0.02 + d * lean[i % n]);
    for _ in 0..12 {
        let out: Vec<bool> = (0..n)
            .into_par_iter()
            .map(|i| {
                let d = [deep[i], deep[(i + 1) % n]];
                let ends = [(at(i), foot(i, d[0])), (at(i + 1), foot(i + 1, d[1]))];
                let steps = ((length[i] / STEP).ceil() as usize).clamp(1, 8);
                (d[0] > 0.0 || d[1] > 0.0)
                    && (0..=steps).any(|k| {
                        let t = k as f64 / steps as f64;
                        let (top, low) = (ends[0].0.lerp(ends[1].0, t), ends[0].1.lerp(ends[1].1, t));
                        let down = top.distance(low);
                        let steps = (down / STEP).ceil() as usize;
                        down > 0.05 && (1..=steps).any(|j| tree.winding(m, top.lerp(low, j as f64 / steps as f64)) <= 0)
                    })
            })
            .collect();
        if !out.contains(&true) {
            break;
        }
        if even {
            return None;
        }
        for i in (0..n).filter(|&i| out[i]) {
            [i, (i + 1) % n].iter().flat_map(|&k| line.near(k, r.depth)).for_each(|k| deep[k] = 0.0);
        }
    }
    let made: f64 = deep.iter().zip(length).filter(|(d, _)| **d > r.depth * 0.4).map(|(_, l)| l).sum();
    if made < whole * MOST {
        return None;
    }

    // A new face from there, in the frame of the old one.
    let low: Vec<DVec3> = (0..n).map(|i| if deep[i] > 0.0 { foot(i, deep[i]) } else { at(i) }).collect();
    let low = [low];
    let (_, floor) = cap::fitted(&low, &f.frame, m, tree, &|_| 0);
    if floor.rough {
        return None;
    }
    let hole: Vec<DVec3> = low[0].iter().chain(&floor.extra).copied().collect();
    // It isn't worth a face that is much less plain than the one without it.
    if cap::unrest(&TriMesh::from_shared(&hole, floor.t.clone())) > f64::max(cap::unrest(s) + 0.3, PLAIN).min(if even { f64::MAX } else { PARTLY }) {
        return None;
    }
    let through = |t: &[u32; 3]| {
        let q = t.map(|k| hole[k as usize]);
        let sides = (0..3).map(|k| q[k].distance(q[(k + 1) % 3])).fold(0.0, f64::max);
        let steps = ((sides / (STEP * 3.0)).ceil() as usize).clamp(2, 12);
        (1..steps).any(|i| {
            (1..steps - i).any(|j| {
                let (u, v) = (i as f64 / steps as f64, j as f64 / steps as f64);
                let p = q[0] * (1.0 - u - v) + q[1] * u + q[2] * v;
                tree.winding(m, p) <= 0 && tree.nearest(m, p).is_some_and(|h| h.p.distance(p) > 0.02)
            })
        })
    };
    if floor.t.par_iter().any(through) {
        return None;
    }
    let rim: Vec<DVec3> = (0..n).map(at).collect();
    let moved: Vec<bool> = deep.iter().map(|d| *d > 0.0).collect();
    let tris = walled(&floor.t, &moved);
    let skin = |low: &[DVec3]| TriMesh { v: [&rim, low].concat(), t: tris.clone() };
    if !crossings(&skin(&hole)).is_empty() {
        return None;
    }
    // The part that goes in keeps clear of the wall and the floor. In narrow corners there is
    // less room for that.
    let depth = spread(&floor.t, &deep, hole.len());
    let mut give: Vec<f64> = depth.iter().map(|d| r.gap.min(d * 0.4)).collect();
    let mut aside: Vec<f64> = give[..n].to_vec();
    let mut plug = hole.clone();
    for round in 0.. {
        for (k, p) in plug.iter_mut().enumerate() {
            *p = hole[k] - way * give[k] + if k < n { inward[k] * aside[k] } else { DVec3::ZERO };
        }
        let bad = crossings(&skin(&plug));
        if bad.is_empty() {
            break;
        }
        if round == 8 {
            return None;
        }
        // What is right beside it moves along, or there would be a step in the wall.
        let less: HashSet<usize> = bad.into_iter().map(|k| k as usize).filter(|k| *k < 2 * n).flat_map(|k| line.near(k % n, r.depth * 0.5)).collect();
        for k in less {
            aside[k] *= 0.5;
            give[k] *= if round > 2 { 0.5 } else { 1.0 };
        }
    }
    build(f, e.parts, e.caps, &Shape { rim, moved, hole, plug, tris, inward, way, a_goes: e.a_goes, by: *r, level: false })
}

/// The stretches of a closed line where all are `what`.
fn runs(l: &[bool], what: bool) -> Vec<Vec<usize>> {
    let n = l.len();
    let Some(start) = (0..n).find(|&i| l[i] != what) else { return Vec::new() };
    let mut out: Vec<Vec<usize>> = Vec::new();
    for i in (start..start + n).map(|i| i % n) {
        match (l[i] == what, l[(i + n - 1) % n] == what) {
            (true, true) => out.last_mut().unwrap().push(i),
            (true, false) => out.push(vec![i]),
            _ => {}
        }
    }
    out
}

/// Depth at every corner of a floor, from the depth along its rim, which comes first.
fn spread(t: &[[u32; 3]], deep: &[f64], count: usize) -> Vec<f64> {
    let (n, mean) = (deep.len(), deep.iter().sum::<f64>() / deep.len() as f64);
    let mut d = deep.to_vec();
    d.resize(count, mean);
    let mut nb: Vec<Vec<u32>> = vec![Vec::new(); count];
    for t in t {
        (0..3).filter(|&k| t[k] as usize >= n).for_each(|k| nb[t[k] as usize].extend([t[(k + 1) % 3], t[(k + 2) % 3]]));
    }
    for _ in 0..200 {
        for k in (n..count).filter(|&k| !nb[k].is_empty()) {
            d[k] = nb[k].iter().map(|&o| d[o as usize]).sum::<f64>() / nb[k].len() as f64;
        }
    }
    d
}

/// A recess worked out: the seam, and the corners of the floor below it, the rim's first.
pub(crate) struct Shape {
    pub rim: Vec<DVec3>,
    /// Where the floor lies below the seam. Elsewhere both share a corner.
    pub moved: Vec<bool>,
    pub hole: Vec<DVec3>,
    pub plug: Vec<DVec3>,
    /// The wall and the floor, over the rim and then the corners below.
    pub tris: Vec<[u32; 3]>,
    pub inward: Vec<DVec3>,
    pub way: DVec3,
    pub a_goes: bool,
    pub by: Recess,
    /// Whether the floor is level, rather than following the face.
    pub level: bool,
}

/// The wall from the seam down, then the floor.
pub(crate) fn walled(floor: &[[u32; 3]], moved: &[bool]) -> Vec<[u32; 3]> {
    let n = moved.len() as u32;
    let to = |k: u32| if k < n && !moved[k as usize] { k } else { k + n };
    let mut t: Vec<[u32; 3]> = floor.iter().map(|t| t.map(to)).collect();
    for a in 0..n {
        let b = (a + 1) % n;
        t.extend([[a, b, to(b)], [a, to(b), to(a)]].into_iter().filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]));
    }
    t
}

pub(crate) fn build(f: &CutFace, (pa, pb): (&TriMesh, &TriMesh), caps: (&[bool], &[bool]), s: &Shape) -> Option<(CutFace, TriMesh, TriMesh)> {
    /// Half the thickness a fill has where both sides meet.
    const HAIR: f64 = 1e-3;
    let n = s.rim.len() as u32;
    let t = &s.tris;
    let skin = |low: &[DVec3]| TriMesh::from_shared(&[&s.rim, low].concat(), t.clone());
    let (hole, plug) = (skin(&s.hole), skin(&s.plug));
    let put = |part: &TriMesh, cap: &[bool], new: &TriMesh, back: bool| -> Option<TriMesh> {
        let mut out = part.subset((0..part.t.len()).filter(|&t| !cap[t]));
        let mut new = new.clone();
        if back {
            new.flip();
        }
        out.append(&new);
        out.weld();
        (out.health().closed() && out.volume() > 0.0).then_some(out)
    };
    let (a, b) = if s.a_goes { (&plug, &hole) } else { (&hole, &plug) };
    let (a, b) = (put(pa, caps.0, a, false)?, put(pb, caps.1, b, true)?);

    // What closes the cut again: the room between both, and a hair into each of them.
    let shift = |low: &[DVec3], by: f64| {
        let aside = |k: usize| s.inward.get(k).map_or(DVec3::ZERO, |i| *i);
        low.iter().enumerate().map(|(k, p)| *p + (s.way - aside(k)) * by).collect::<Vec<DVec3>>()
    };
    let mut v = s.rim.clone();
    v.extend(shift(&s.hole, HAIR));
    let up = v.len() as u32 - n;
    v.extend(shift(&s.plug, -HAIR));
    let mut fill = Vec::new();
    let mut lens = |tri: [u32; 3], by: f64| {
        if tri.iter().any(|&k| k >= n) {
            return fill.push(tri);
        }
        // Between corners on the seam it needs some thickness too.
        let c = v.len() as u32;
        v.push(tri.iter().map(|&k| v[k as usize]).sum::<DVec3>() / 3.0 + s.way * by);
        fill.extend((0..3).map(|k| [tri[k], tri[(k + 1) % 3], c]));
    };
    for q in t {
        lens(*q, HAIR);
        lens([q[0], q[2], q[1]].map(|k| if k < n { k } else { k + up }), -HAIR);
    }
    let mut fill = TriMesh::from_shared(&v, fill);
    if fill.volume() < 0.0 {
        fill.flip();
    }
    let edge = (0..n as usize).map(|i| if s.moved[i] { s.plug[i] } else { s.rim[i] });
    let outline = vec![edge.map(|p| f.frame.to_2d(p)).collect()];
    Some((CutFace { outline, skin: hole, fill: Some(fill), sunk: dent::kept(f, s).map(Arc::new), ..f.clone() }, a, b))
}

/// The corners where a surface runs through itself, unless it is by less than anyone can see.
pub(crate) fn crossings(m: &TriMesh) -> Vec<u32> {
    const SEEN: f64 = 0.01;
    let tree = Bvh::new(m);
    let mut out: Vec<u32> = (0..m.t.len())
        .into_par_iter()
        .flat_map_iter(|t| {
            let (m, tree) = (m, &tree);
            (0..3).flat_map(move |k| {
                let (i, j) = (m.t[t][k], m.t[t][(k + 1) % 3]);
                let (a, b) = (m.v[i as usize], m.v[j as usize]);
                let long = a.distance(b);
                let way = (b - a) / long.max(1e-12);
                let hits = if long > SEEN { tree.through(m, a, way) } else { Vec::new() };
                hits.into_iter()
                    .filter(move |&(far, o)| (long - far).min(far) * m.normal(o).dot(way).abs() > SEEN && !m.t[o].contains(&i) && !m.t[o].contains(&j))
                    .flat_map(move |(_, o)| [i, j, m.t[o][0], m.t[o][1], m.t[o][2]])
            })
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The lines round an open surface.
pub(crate) fn rims(m: &TriMesh) -> Vec<Vec<u32>> {
    let nb = m.neighbors();
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    for (t, tri) in m.t.iter().enumerate() {
        (0..3).filter(|&k| nb[t][k] == NONE).for_each(|k| next.entry(tri[k]).or_default().push(tri[(k + 1) % 3]));
    }
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut out = Vec::new();
    for s in starts {
        while let Some(mut v) = next.get_mut(&s).and_then(|l| l.pop()) {
            let mut line = vec![s];
            while v != s {
                line.push(v);
                match next.get_mut(&v).and_then(|l| l.pop()) {
                    Some(o) => v = o,
                    None => break,
                }
            }
            if line.len() > 2 {
                out.push(line);
            }
        }
    }
    out
}
