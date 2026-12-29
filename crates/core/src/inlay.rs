//! Makes a solid part of a painted surface.
//!
//! Paint on one panel, or on the front of a chest, takes only a skin off, which nobody can print.
//! What is meant is a part that shows that surface. So it goes on into the model, straight down
//! from its edge to a level floor below its lowest spot, like an inlay: it lifts straight out, and
//! its walls line it up.

use crate::bvh::Bvh;
use crate::cap::{fill, signed_area, Frame};
use crate::cut::Pieces;
use crate::mesh::TriMesh;
use crate::recess::{build, capped, crossings, key, rims, walled, Key, Line, Recess, Shape};
use crate::shells::tolerance;
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::HashSet;

/// Depths tried, as shares of the one asked for.
const DEEP: [f64; 4] = [1.0, 0.75, 0.55, 0.4];
/// How far the walls lean in for every millimeter they go down. They lean more where a steep one
/// would leave a thin lip beside it.
const LEANS: [f64; 5] = [0.04, 0.3, 0.6, 1.0, 1.6];
/// Least angle of the lip that is left beside the wall, in degrees.
const LIP: f64 = 40.0;
/// Share of the edge that may have less.
const THIN: f64 = 0.08;
/// Share of the floor that may have less behind it than it should.
const CLOSE: f64 = 0.02;
/// Spots checked on walls and floor are this far apart, as a share of the depth.
const STEP: f64 = 0.25;

/// Lets a piece that is only a surface into the model, `r.depth` below its lowest spot or as deep
/// as there is room for. Returns how thick it is there, or `None` where that can't be done.
pub fn inlay(p: &mut Pieces, piece: usize, m: &TriMesh, tree: &Bvh, r: &Recess) -> Option<f64> {
    let mut on = (0..p.faces.len()).filter(|&i| p.faces[i].a == piece || p.faces[i].b == piece);
    let (i, None) = (on.next()?, on.next()) else { return None };
    let f = &p.faces[i];
    if f.a == f.b {
        return None;
    }
    let s = &f.skin;
    let mut lines = rims(s);
    if lines.len() != 1 {
        return None;
    }
    let rim: Vec<DVec3> = lines.pop()?.into_iter().map(|k| s.v[k as usize]).collect();
    let on: HashSet<Key> = s.v.iter().map(|p| key(*p)).collect();
    let tris: HashSet<[Key; 3]> = (0..s.t.len())
        .map(|t| {
            let mut k = s.tri(t).map(key);
            k.sort_unstable();
            k
        })
        .collect();
    let (pa, pb) = (&p.parts[f.a], &p.parts[f.b]);
    let (ca, cb) = (capped(pa, &on, &tris), capped(pb, &on, &tris));
    let count = |c: &[bool]| c.iter().filter(|c| **c).count();
    if count(&ca) != s.t.len() || count(&cb) != s.t.len() {
        return None;
    }
    let a_goes = f.a == piece;
    // Straight in from the surface that shows.
    let (part, cap) = if a_goes { (pa, &ca) } else { (pb, &cb) };
    let shown: Vec<usize> = (0..part.t.len()).filter(|&t| !cap[t]).collect();
    let mean = shown.iter().map(|&t| part.cross(t)).sum::<DVec3>();
    let ways = ways_in(&rim, -mean, if a_goes { f.frame.n } else { -f.frame.n });
    let shape = DEEP.iter().find_map(|k| ways.iter().find_map(|w| dig(&rim, *w, part, &shown, m, tree, &Recess { depth: r.depth * k, ..*r }, a_goes).map(|s| (s, r.depth * k))));
    let (shape, deep) = shape?;
    let mut f = f.clone();
    let floor = shape.hole.iter().sum::<DVec3>() / shape.hole.len() as f64;
    f.frame = Frame::new(floor, if a_goes { shape.way } else { -shape.way });
    let (face, a, b) = build(&f, (pa, pb), (&ca, &cb), &shape)?;
    let (fa, fb) = (f.a, f.b);
    (p.parts[fa], p.parts[fb]) = (a, b);
    p.faces[i] = face;
    Some(deep)
}

/// Ways to go in along which the edge doesn't run over itself, the straightest first.
fn ways_in(rim: &[DVec3], mean: DVec3, face: DVec3) -> Vec<DVec3> {
    /// As many are tried in full.
    const MOST: usize = 3;
    let Some(mean) = mean.try_normalize() else { return Vec::new() };
    let (x, y) = mean.any_orthonormal_pair();
    let round = [15.0f64, 30.0, 45.0].into_iter().flat_map(|tilt| {
        let (sin, cos) = tilt.to_radians().sin_cos();
        (0..8).map(move |k| {
            let a = k as f64 * std::f64::consts::FRAC_PI_4;
            mean * cos + (x * a.cos() + y * a.sin()) * sin
        })
    });
    let all: Vec<DVec3> = [mean, face].into_iter().chain(round).collect();
    let clear: Vec<bool> = all.par_iter().map(|w| !crosses_itself(rim, *w)).collect();
    all.into_iter().zip(clear).filter(|w| w.1).map(|w| w.0).take(MOST).collect()
}

fn crosses_itself(rim: &[DVec3], way: DVec3) -> bool {
    let f = Frame::new(rim[0], way);
    let p: Vec<DVec2> = rim.iter().map(|p| f.to_2d(*p)).collect();
    let n = p.len();
    let side = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
    (0..n).any(|i| {
        let (a, b) = (p[i], p[(i + 1) % n]);
        let (lo, hi) = (a.min(b), a.max(b));
        (i + 2..n).filter(|&j| (j + 1) % n != i).any(|j| {
            let (c, d) = (p[j], p[(j + 1) % n]);
            c.min(d).cmple(hi).all() && c.max(d).cmpge(lo).all() && side(a, b, c) * side(a, b, d) < 0.0 && side(c, d, a) * side(c, d, b) < 0.0
        })
    })
}

/// [`shrunk`] for a seam, which has many points at the same corner. They go in as one and then stand
/// in a row, close together.
fn inset(line: &[DVec2], by: &[f64], turn: f64) -> (Vec<DVec2>, Vec<DVec2>) {
    /// Points closer than this are one corner.
    const ONE: f64 = 0.1;
    /// How far apart they stand then.
    const ROW: f64 = 0.03;
    let n = line.len();
    let start = (0..n).max_by(|a, b| line[*a].distance(line[(a + n - 1) % n]).total_cmp(&line[*b].distance(line[(b + n - 1) % n]))).unwrap_or(0);
    let mut corners: Vec<Vec<usize>> = Vec::new();
    for i in (0..n).map(|i| (start + i) % n) {
        match corners.last_mut() {
            Some(c) if line[c[0]].distance(line[i]) < ONE => c.push(i),
            _ => corners.push(vec![i]),
        }
    }
    let m = corners.len();
    if m < 3 {
        return shrunk(line, by, turn);
    }
    let few: Vec<DVec2> = corners.iter().map(|c| c.iter().map(|i| line[*i]).sum::<DVec2>() / c.len() as f64).collect();
    let most: Vec<f64> = corners.iter().map(|c| c.iter().map(|i| by[*i]).fold(0.0, f64::max)).collect();
    let (few, ways) = shrunk(&few, &most, turn);
    let (mut p, mut way) = (vec![DVec2::ZERO; n], vec![DVec2::ZERO; n]);
    for (g, c) in corners.iter().enumerate() {
        let mid = (c.len() - 1) as f64 / 2.0;
        for (k, i) in c.iter().enumerate() {
            let at = k as f64 - mid;
            let to = few[if at < 0.0 { (g + m - 1) % m } else { (g + 1) % m }] - few[g];
            let row = ROW.min(to.length() * 0.3 / c.len() as f64);
            p[*i] = few[g] + to.normalize_or_zero() * at.abs() * row;
            way[*i] = ways[g];
        }
    }
    (p, way)
}

/// A closed line moved in by `by` at every point, and the way in at each of them. It goes in small
/// steps, and points that come together share out the room, so it doesn't run over itself in
/// corners.
fn shrunk(line: &[DVec2], by: &[f64], turn: f64) -> (Vec<DVec2>, Vec<DVec2>) {
    const STEPS: usize = 24;
    let n = line.len();
    let long: Vec<f64> = (0..n).map(|i| line[i].distance(line[(i + 1) % n])).collect();
    let mut p = line.to_vec();
    let ways = |p: &[DVec2]| -> Vec<DVec2> {
        let along: Vec<DVec2> = (0..n).map(|i| (p[(i + 1) % n] - p[i]).normalize_or_zero()).collect();
        (0..n)
            .map(|i| {
                let (a, b) = (along[(i + n - 1) % n].perp() * turn, along[i].perp() * turn);
                let mid = (a + b).normalize_or_zero();
                mid / mid.dot(b).max(0.6)
            })
            .collect()
    };
    for _ in 0..STEPS {
        let way = ways(&p);
        let was = p.clone();
        (0..n).for_each(|i| p[i] += way[i] * by[i] / STEPS as f64);
        for _ in 0..4 {
            for i in 0..n {
                let j = (i + 1) % n;
                let dir = (was[j] - was[i]).normalize_or_zero();
                // Never less than a part of what it was.
                let short = was[i].distance(was[j]).min(long[i]) * 0.8 - (p[j] - p[i]).dot(dir);
                if short > 0.0 {
                    p[i] -= dir * short * 0.5;
                    p[j] += dir * short * 0.5;
                }
            }
        }
    }
    let way = ways(&p);
    (p, way)
}

#[allow(clippy::too_many_arguments)]
fn dig(rim: &[DVec3], way: DVec3, part: &TriMesh, shown: &[usize], m: &TriMesh, tree: &Bvh, r: &Recess, a_goes: bool) -> Option<Shape> {
    let n = rim.len();
    // Seen along the way in, the edge may not run over itself.
    let f = Frame::new(rim[0], way);
    let flat: Vec<DVec2> = rim.iter().map(|p| f.to_2d(*p)).collect();
    let turn = signed_area(&flat).signum();
    let lowest = shown.iter().flat_map(|&t| part.tri(t)).map(|p| f.height(p)).fold(f64::NEG_INFINITY, f64::max);
    let level = lowest + r.depth;
    let line = Line::new(rim.to_vec());
    let mut inward: Vec<DVec3> = (0..n).map(|i| (way.cross(line.way(line.along[i], r.depth * 0.2)) * turn).normalize_or_zero()).collect();
    let deep: Vec<f64> = rim.iter().map(|p| level - f.height(*p)).collect();
    let tol = tolerance(&m.bounds());
    let out = |p: DVec3| tree.winding(m, p) <= 0;
    // How much is left beside the wall, a little way down.
    let left = |i: usize, lean: f64| {
        let down = r.depth.min(1.0) * 0.6;
        let o = rim[i] + way * down + inward[i] * (0.02 + down * lean);
        if tree.winding(m, o) <= 0 {
            return false;
        }
        // Below, what is beside it may draw in under it.
        if [0.5, 1.0].iter().any(|k| out(rim[i] + way * deep[i] * *k + inward[i] * (0.02 + deep[i] * k * lean))) {
            return false;
        }
        let beside = tree.way_out(m, o, -inward[i], tol).unwrap_or(0.0) - down * lean;
        (lean.atan() + beside.max(0.0).atan2(down)).to_degrees() > LIP
    };
    let lips: Vec<Option<f64>> = (0..n).into_par_iter().map(|i| LEANS.into_iter().find(|l| left(i, *l))).collect();
    // A short stretch may get a thin one: `chips` takes that off.
    let long = |i: usize| rim[i].distance(rim[(i + 1) % n]);
    let thin: f64 = (0..n).filter(|&i| lips[i].is_none()).map(long).sum();
    if thin > line.whole * THIN {
        return None;
    }
    let most: Vec<f64> = lips.into_iter().map(|l| l.unwrap_or(LEANS[1])).collect();
    // It changes little by little along the edge.
    let near: Vec<Vec<usize>> = (0..n).map(|i| line.near(i, r.depth)).collect();
    let most: Vec<f64> = near.iter().map(|l| l.iter().map(|&k| most[k]).fold(0.0, f64::max)).collect();
    let mut lean: Vec<f64> = (0..n).map(|i| 0.02 + deep[i] * near[i].iter().map(|&k| most[k]).sum::<f64>() / near[i].len() as f64).collect();
    let step = (r.depth * STEP).max(0.1);
    let mut round = 0;
    let (hole, floor) = loop {
        let (foot, turned) = inset(&flat, &lean, turn);
        let hole: Vec<DVec3> = foot.iter().map(|q| f.at(*q, level)).collect();
        inward = turned.iter().map(|q| f.at(*q, 0.0) - f.o).collect();
        let low = Frame::new(hole[0], way);
        let floor = fill(&[hole.clone()], &low, false);
        if !floor.rough {
            let all: Vec<DVec3> = hole.iter().chain(&floor.extra).copied().collect();
            let t = walled(&floor.t, &vec![true; n]);
            let bad = crossings(&TriMesh { v: [rim, &all[..]].concat(), t });
            if bad.is_empty() {
                break (all, floor.t);
            }
            if bad.iter().any(|k| *k as usize >= 2 * n) {
                return None;
            }
            // In narrow corners it leans less.
            let less: HashSet<usize> = bad.into_iter().flat_map(|k| line.near(k as usize % n, r.depth * 0.5)).collect();
            less.into_iter().for_each(|k| lean[k] *= if round < 4 { 0.4 } else { 0.0 });
        } else {
            lean.iter_mut().for_each(|l| *l *= if round < 2 { 0.4 } else { 0.0 });
        }
        round += 1;
        if round == 8 {
            return None;
        }
    };
    // All of the wall and the floor lie inside the model, with enough behind the floor.
    let wall = (0..n).into_par_iter().any(|i| {
        let steps = (deep[i] / step).ceil().max(2.0) as usize;
        let j = (i + 1) % n;
        (1..=steps).any(|k| {
            let t = k as f64 / steps as f64;
            let across = (rim[i].distance(rim[j]) / step).ceil().clamp(1.0, 40.0) as usize;
            (0..across).any(|x| {
                let x = x as f64 / across as f64;
                let p = rim[i].lerp(hole[i], t).lerp(rim[j].lerp(hole[j], t), x);
                p.distance(rim[i].lerp(rim[j], x)) > 0.05 && out(p)
            })
        })
    });
    if wall {
        return None;
    }
    // Hardly any of it may be too close to the other side.
    let (all, shallow) = floor
        .par_iter()
        .map(|t| {
            let q = t.map(|k| hole[k as usize]);
            let long = (0..3).map(|k| q[k].distance(q[(k + 1) % 3])).fold(0.0, f64::max);
            let steps = ((long / (step * 2.0)).ceil() as usize).clamp(1, 24);
            let spots = (0..steps).flat_map(|i| (0..steps - i).map(move |j| ((i as f64 + 1.0 / 3.0) / steps as f64, (j as f64 + 1.0 / 3.0) / steps as f64)));
            let (mut count, mut bad) = (0, 0);
            for (u, v) in spots {
                let p = q[0] * (1.0 - u - v) + q[1] * u + q[2] * v;
                count += 1;
                bad += (out(p) || tree.way_out(m, p, way, tol).is_none_or(|d| d < r.wall)) as usize;
            }
            let area = (q[1] - q[0]).cross(q[2] - q[0]).length();
            (area, area * bad as f64 / count as f64)
        })
        .reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    let shallow = shallow > all * CLOSE;
    if shallow {
        return None;
    }
    // The part keeps clear of the wall and the floor.
    let tris = walled(&floor, &vec![true; n]);
    let mut aside = vec![r.gap; n];
    for _ in 0..8 {
        let plug: Vec<DVec3> = hole.iter().enumerate().map(|(k, p)| *p - way * r.gap + if k < n { inward[k] * aside[k] } else { DVec3::ZERO }).collect();
        let bad = crossings(&TriMesh { v: [rim, &plug[..]].concat(), t: tris.clone() });
        if bad.is_empty() {
            return Some(Shape { rim: rim.to_vec(), moved: vec![true; n], hole, plug, tris, inward, way, a_goes, by: *r, level: true });
        }
        let less: HashSet<usize> = bad.into_iter().map(|k| k as usize).filter(|k| *k < 2 * n).flat_map(|k| line.near(k % n, r.depth * 0.5)).collect();
        less.into_iter().for_each(|k| aside[k] *= 0.5);
    }
    None
}
