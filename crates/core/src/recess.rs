//! A shallow recess where a curved cut would leave a part with thin, sharp edges.
//!
//! A chest plate or an ear lies on the body, so a face that only follows the seam meets the
//! surface at a small angle there and the edge would break off. With a recess the part goes on a
//! little way into the body behind a steep wall: its edge gets some thickness, and it drops into
//! its place. Where the edge is sturdy already, as round a wrist, nothing changes.

use crate::bvh::Bvh;
use crate::cap;
use crate::cut::{CutFace, Pieces};
use crate::mesh::{TriMesh, NONE};
use crate::shells::tolerance;
use glam::DVec3;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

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
/// How far the wall leans in for every millimeter it goes down, so the part slides in.
const LEAN: f64 = 0.1;
/// Triangles beside the seam that are thinner than this share of the depth don't count.
const HAIR: f64 = 0.1;
/// Spots checked on the wall are this far apart.
const STEP: f64 = 0.15;
/// A shallower recess isn't worth making.
const LEAST: f64 = 0.15;
/// Deepest it gets, as a share of the way round the face.
const SMALL: f64 = 0.04;
/// Share of the edge that has to be sharp.
const ENOUGH: f64 = 0.2;
/// Share of it that has to get the wall, or the floor would mostly be slopes.
const MOST: f64 = 0.5;
/// How much a floor may bend that has a slope or two to the seam, see `cap::unrest`.
const PLAIN: f64 = 2.2;
/// How much of the full depth a spot has to ask for to get it.
const WANTED: f64 = 0.25;

fn smooth(x: f64, (from, to): (f64, f64)) -> f64 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

type Key = [u64; 3];

fn key(p: DVec3) -> Key {
    // Zero has two signs.
    p.to_array().map(|x| (x + 0.0).to_bits())
}

/// Gives the parts of a cut sturdy edges. `m` is the model before the cut.
pub fn recess(p: &mut Pieces, m: &TriMesh, tree: &Bvh, r: &Recess) {
    for i in 0..p.faces.len() {
        let f = &p.faces[i];
        if f.flat || f.outline.len() != 1 || f.a == f.b {
            continue;
        }
        if let Some((face, a, b)) = one(f, &p.parts[f.a], &p.parts[f.b], m, tree, r) {
            (p.parts[f.a], p.parts[f.b]) = (a, b);
            p.faces[i] = face;
        }
    }
}

/// The triangles of a part that make up a cut face.
fn capped(part: &TriMesh, on: &HashSet<Key>, tris: &HashSet<[Key; 3]>) -> Vec<bool> {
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

/// The triangle beside an edge, past any that are thinner than a hair: a seam that runs along an
/// edge of the model lies a trace beside it.
fn beyond(part: &TriMesh, nb: &[[u32; 3]], cap: &[bool], from: usize, (a, along): (DVec3, DVec3), hair: f64) -> usize {
    let off = |k: u32| {
        let d = part.v[k as usize] - a;
        (d - along * d.dot(along)).length()
    };
    let (mut at, mut was) = (from, NONE);
    for _ in 0..8 {
        if part.t[at].iter().any(|&k| off(k) > hair) {
            return at;
        }
        // On across the side that is furthest off.
        let side = |k: usize| off(part.t[at][k]) + off(part.t[at][(k + 1) % 3]);
        let next = (0..3).filter(|&k| nb[at][k] != NONE && nb[at][k] != was && !cap[nb[at][k] as usize]).max_by(|x, y| side(*x).total_cmp(&side(*y)));
        let Some(k) = next else { break };
        (was, at) = (at as u32, nb[at][k] as usize);
    }
    from
}

/// For every edge of the rim: the angle inside the part, in degrees. It counts how the face lies
/// `over` this far, so a small step up or down to the seam doesn't make the edge a sharp one.
fn edges(part: &TriMesh, cap: &[bool], skin: (&TriMesh, &Bvh), way: DVec3, over: f64) -> HashMap<(Key, Key), f64> {
    let nb = part.neighbors();
    let mut out = HashMap::new();
    for t in (0..part.t.len()).filter(|&t| cap[t]) {
        for k in 0..3 {
            let u = nb[t][k];
            if u == NONE || cap[u as usize] {
                continue;
            }
            let (a, b) = (part.v[part.t[t][k] as usize], part.v[part.t[t][(k + 1) % 3] as usize]);
            let along = (b - a).normalize_or_zero();
            if along.dot(way).abs() > 0.7 {
                // Straight up or down a step, where the face has no edge of its own.
                out.insert((key(a), key(b)), 90.0);
                continue;
            }
            let (mut n, o) = (part.normal(t), part.normal(beyond(part, &nb, cap, u as usize, (a, along), over * HAIR)));
            let mid = (a + b) / 2.0;
            let aside = way.cross(along).normalize_or_zero();
            let from = mid + if aside.dot(n.cross(along)) < 0.0 { -aside } else { aside } * over;
            let there = [way, -way].iter().filter_map(|w| skin.1.ray(skin.0, from, *w, 0.0, over * 2.0)).min_by(|a, b| a.t.total_cmp(&b.t));
            if let Some(h) = there {
                let flat = (h.p - mid).cross(along).normalize_or_zero();
                if flat != DVec3::ZERO {
                    n = if flat.dot(n) < 0.0 { -flat } else { flat };
                }
            }
            let inside = std::f64::consts::PI - n.cross(o).dot(along).atan2(n.dot(o));
            out.insert((key(a), key(b)), inside.to_degrees());
        }
    }
    out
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
    let length: Vec<f64> = (0..n).map(|i| at(i).distance(at(i + 1))).collect();
    let whole: f64 = length.iter().sum();
    // Small faces get a shallower one.
    let r = &Recess { depth: r.depth.min(whole * SMALL), ..*r };
    let own = Bvh::new(s);
    let [ea, eb] = [(pa, &ca), (pb, &cb)].map(|(p, c)| edges(p, c, (s, &own), f.frame.n, r.depth));
    let side = |e: &HashMap<(Key, Key), f64>, back: bool| -> Option<Vec<f64>> {
        (0..n)
            .map(|i| {
                let (a, b) = (key(at(i)), key(at(i + 1)));
                e.get(&if back { (b, a) } else { (a, b) }).copied()
            })
            .collect()
    };
    let (ea, eb) = (side(&ea, false)?, side(&eb, true)?);
    let sharp = |e: &[f64]| e.iter().zip(&length).map(|(e, l)| (1.0 - smooth(*e, SHARP)) * l).sum::<f64>() / whole;
    let (sa, sb) = (sharp(&ea), sharp(&eb));
    let a_goes = sa >= sb;
    if sa.max(sb) < ENOUGH {
        return None;
    }
    let (way, plug) = if a_goes { (f.frame.n, &ea) } else { (-f.frame.n, &eb) };

    // Toward the middle, across the direction it goes in. The line is smoothed a little for it.
    let step = whole / n as f64;
    let reach = ((r.depth * 0.6 / step).ceil() as usize).clamp(1, n / 6);
    let inward: Vec<DVec3> = (0..n)
        .map(|i| f.frame.n.cross(at(i + reach) - at(i + n - reach)).normalize_or_zero())
        .collect();
    let tol = tolerance(&m.bounds());
    // How far down there is room, from a spot on the old face.
    let room = |p: DVec3| {
        let o = p + way * 0.02;
        if tree.winding(m, o) <= 0 {
            return 0.0;
        }
        (tree.way_out(m, o, way, tol).unwrap_or(0.0) - r.wall).max(0.0)
    };
    let most: Vec<f64> = (0..n).into_par_iter().map(|i| room(at(i) + inward[i] * (0.1 + r.depth * 0.3)).min(r.depth)).collect();
    // How sturdy the edge of the recess would be: how much is left beside the wall halfway down.
    let lip: Vec<f64> = (0..n)
        .into_par_iter()
        .map(|i| {
            let down = r.depth * 0.6;
            let o = at(i) + way * down + inward[i] * 0.02;
            if tree.winding(m, o) <= 0 {
                return 0.0;
            }
            let beside = tree.way_out(m, o, -inward[i], tol).unwrap_or(0.0);
            smooth(beside.atan2(down).to_degrees(), LIP)
        })
        .collect();
    let want: Vec<f64> = (0..n)
        .map(|i| {
            let sharp = |k: usize| 1.0 - smooth(plug[k], SHARP);
            sharp(i).max(sharp((i + n - 1) % n)) * lip[i] * most[i]
        })
        .collect();
    // One depth all along, so the floor is as plain as the face. Single spots don't matter, short
    // ones go with what is beside them, and it never goes deeper than there is room.
    let w = reach.max(1);
    let span = |l: &[f64], i: usize| (0..=2 * w).map(|k| l[(i + n + k - w) % n]).fold(0.0, f64::max);
    let room: Vec<f64> = (0..n).map(|i| lip[i] * most[i]).collect();
    let fits: Vec<bool> = room.iter().map(|r2| *r2 > r.depth * 0.6).collect();
    let mut goes: Vec<bool> = (0..n).map(|i| fits[i] && span(&want, i) > r.depth * WANTED).collect();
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
            if !goes[i] || off.abs() > r.depth * 0.6 { 0.0 } else { (r.depth - off).min(room[i] + r.depth * 0.3).max(LEAST) }
        })
        .collect();
    // The foot of the wall in the hole. Where it would come out of the model there is none.
    let foot = |i: usize, d: f64| at(i) + way * d + inward[i % n] * (0.02 + d * LEAN);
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
        for i in (0..n).filter(|&i| out[i]) {
            (0..4).for_each(|k| (deep[(i + k) % n], deep[(i + n + 1 - k) % n]) = (0.0, 0.0));
        }
    }
    let made: f64 = deep.iter().zip(&length).filter(|(d, _)| **d > r.depth * 0.4).map(|(_, l)| l).sum();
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
    if cap::unrest(&TriMesh::from_shared(&hole, floor.t.clone())) > f64::max(cap::unrest(s) + 0.3, PLAIN) {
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
    // The part that goes in keeps clear of the wall and the floor.
    let depth = spread(&floor.t, &deep, hole.len());
    let give: Vec<f64> = depth.iter().map(|d| r.gap.min(d * 0.4)).collect();
    let mut aside: Vec<f64> = give[..n].to_vec();
    let mut plug = hole.clone();
    for _ in 0..8 {
        for (k, p) in plug.iter_mut().enumerate() {
            *p = hole[k] - way * give[k] + if k < n { inward[k] * aside[k] } else { DVec3::ZERO };
        }
        let mut bad = vec![false; hole.len()];
        for t in &floor.t {
            let normal = |v: &[DVec3]| {
                let [a, b, c] = t.map(|k| v[k as usize]);
                (b - a).cross(c - a).normalize_or_zero()
            };
            if normal(&plug).dot(normal(&hole)) < 0.2 {
                t.iter().for_each(|&k| bad[k as usize] = true);
            }
        }
        if !bad.contains(&true) {
            break;
        }
        (0..n).filter(|&k| bad[k]).for_each(|k| aside[k] *= 0.5);
    }
    let rim: Vec<DVec3> = (0..n).map(at).collect();
    build(f, pa, pb, (&ca, &cb), &Shape { rim, moved: deep.iter().map(|d| *d > 0.0).collect(), hole, plug, floor: floor.t, inward, way, a_goes })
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
struct Shape {
    rim: Vec<DVec3>,
    /// Where the floor lies below the seam. Elsewhere both share a corner.
    moved: Vec<bool>,
    hole: Vec<DVec3>,
    plug: Vec<DVec3>,
    floor: Vec<[u32; 3]>,
    inward: Vec<DVec3>,
    way: DVec3,
    a_goes: bool,
}

fn build(f: &CutFace, pa: &TriMesh, pb: &TriMesh, caps: (&[bool], &[bool]), s: &Shape) -> Option<(CutFace, TriMesh, TriMesh)> {
    /// Half the thickness a fill has where both sides meet.
    const HAIR: f64 = 1e-3;
    let n = s.rim.len() as u32;
    // The wall from the seam down, then the floor.
    let to = |k: u32| if k < n && !s.moved[k as usize] { k } else { k + n };
    let mut t: Vec<[u32; 3]> = s.floor.iter().map(|t| t.map(to)).collect();
    for a in 0..n {
        let b = (a + 1) % n;
        t.extend([[a, b, to(b)], [a, to(b), to(a)]].into_iter().filter(|t| t[0] != t[1] && t[1] != t[2] && t[0] != t[2]));
    }
    let skin = |low: &[DVec3]| {
        let v: Vec<DVec3> = s.rim.iter().chain(low).copied().collect();
        TriMesh::from_shared(&v, t.clone())
    };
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
    for q in &t {
        lens(*q, HAIR);
        lens([q[0], q[2], q[1]].map(|k| if k < n { k } else { k + up }), -HAIR);
    }
    let mut fill = TriMesh::from_shared(&v, fill);
    if fill.volume() < 0.0 {
        fill.flip();
    }
    let edge = (0..n as usize).map(|i| if s.moved[i] { s.plug[i] } else { s.rim[i] });
    let outline = vec![edge.map(|p| f.frame.to_2d(p)).collect()];
    Some((CutFace { outline, skin: hole, fill: Some(fill), ..f.clone() }, a, b))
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
