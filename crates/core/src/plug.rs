//! A key in the shape of the cut: the outline of the cut face, a little smaller, with leaning sides.
//!
//! It fills most of the face, so it holds a part in line better than a small key in the middle, and
//! goes in only one way round. The solid is measured over a grid on the face: a spot is free where
//! the part with the hole goes on deep enough. What is far enough inside of that, rounded off, and
//! seen from the roomiest spot in it, is the key. Being seen from there means that a smaller copy
//! always lies inside a larger one, so nothing can catch.

use crate::cap;
use crate::joints::{Joint, Kind, Room, Settings};
use crate::rails::distances;
use glam::DVec2;
use std::f64::consts::TAU;
use std::sync::Arc;

/// Points round the outline.
const POINTS: usize = 240;
/// Spots of the grid along the longer side of the face.
const SPOTS: f64 = 80.0;
/// Steps of a finer grid between two of those, so the outline comes out smooth. What lies between
/// is read off the spots around.
const FINER: usize = 3;
/// Heights tried, as shares of the one asked for.
const HEIGHTS: [f64; 5] = [1.0, 0.8, 0.6, 0.45, 0.3];
/// The highest one is taken that is this large, against the largest.
const LARGE: f64 = 0.65;
/// Share of the free room a key has to fill, or it says nothing about the shape of the cut. On a
/// ring it would be a small piece of that, and ordinary keys all round hold better.
const FILLS: f64 = 0.35;
/// Lowest one worth making, mm, and how many times its width one may be high.
const LEAST: f64 = 0.8;
const MOST: f64 = 1.5;
/// Widest rounding of the corners, mm.
const ROUND: f64 = 3.0;
/// Every side runs past the middle at least this far, against its closest spot. One that points
/// straight at the middle would leave no room for leaning.
const PAST: f64 = 0.75;
/// Points that lie this close to a straight line are left out, mm.
const STRAIGHT: f64 = 0.01;
/// Most of its half width that a key may get narrower toward the tip.
pub(crate) const LEANS: f64 = 0.6;
/// Looseness beyond the gap at which it still counts as fitting another way round, mm.
const LOOSE: f64 = 0.15;

/// Longest and shortest a key of this width may be.
pub(crate) fn lengths(s: &Settings, width: f64) -> (f64, f64) {
    let most = s.plug_height.min(width * MOST);
    (most, LEAST.min(most))
}

/// The outline moved out by this much, or in, always seen from the middle. Every point stays in its
/// direction, so a larger one goes round a smaller one everywhere, and so do solids made of them.
pub(crate) fn offset(l: &[DVec2], by: f64) -> Vec<DVec2> {
    if by == 0.0 {
        return l.to_vec();
    }
    let n = l.len();
    let r = by.abs();
    let moved = |p: &DVec2| {
        let (far, way) = (p.length(), p.normalize_or_zero());
        // Where the ray is within reach of each side: the last such spot going out, the first in.
        let mut t = far;
        for i in 0..n {
            let (a, b) = (l[i], l[(i + 1) % n]);
            // What lies behind the middle is no concern of this ray.
            let mut meet = |x: f64| t = if by > 0.0 { t.max(x) } else if x > 0.0 { t.min(x) } else { t };
            let (along, off) = (a.dot(way), a.perp_dot(way));
            if off.abs() < r {
                let half = (r * r - off * off).sqrt();
                meet(along + half * by.signum());
            }
            let d = (b - a).normalize_or_zero();
            let slope = d.perp_dot(way);
            if slope.abs() > 1e-9 {
                for side in [-r, r] {
                    let x = (d.perp_dot(a) + side) / slope;
                    let at = (way * x - a).dot(d);
                    if at >= 0.0 && at <= a.distance(b) {
                        meet(x);
                    }
                }
            }
        }
        way * t.max(far * 0.1)
    };
    l.iter().map(moved).collect()
}

/// How much narrower the tip is, on each side.
pub(crate) fn lean(j: &Joint, s: &Settings) -> f64 {
    let least = j.plug.iter().flat_map(|l| l.iter()).map(|p| p.length()).fold(f64::INFINITY, f64::min) * j.width;
    (j.length * s.plug_lean.clamp(0.0, 60.0).to_radians().tan()).min(least * LEANS)
}

/// The key in the shape of this face, or `None` where that makes no good one.
pub(crate) fn place(room: &Room, face: usize, s: &Settings) -> Option<Joint> {
    let other = Settings { swap: !s.swap, ..s.clone() };
    let own = one(room, face, s);
    // The other part may have more room for the hole.
    let enough = own.as_ref().is_some_and(|j| j.length >= lengths(s, j.width).0 * 0.6);
    if enough || s.kind != Kind::Peg {
        return own;
    }
    let turned = one(room, face, &other).map(|j| Joint { flip: true, ..j });
    let long = |j: &Option<Joint>| j.as_ref().map_or(0.0, |j| j.length);
    if long(&turned) > long(&own) * 1.3 { turned } else { own }
}

/// Room all over a face.
struct Map {
    lo: DVec2,
    step: f64,
    nx: usize,
    ny: usize,
}

impl Map {
    fn at(&self, k: usize) -> DVec2 {
        self.lo + DVec2::new((k % self.nx) as f64, (k / self.nx) as f64) * self.step
    }

    /// A value between the spots.
    fn read(&self, d: &[f64], p: DVec2) -> f64 {
        let q = ((p - self.lo) / self.step).clamp(DVec2::ZERO, DVec2::new(self.nx as f64 - 1.001, self.ny as f64 - 1.001));
        let (x, y) = (q.x as usize, q.y as usize);
        let (u, v) = (q.x - x as f64, q.y - y as f64);
        let g = |x: usize, y: usize| d[y * self.nx + x];
        (g(x, y) * (1.0 - u) + g(x + 1, y) * u) * (1.0 - v) + (g(x, y + 1) * (1.0 - u) + g(x + 1, y + 1) * u) * v
    }

    /// How far each spot is from the nearest one that isn't `on`.
    fn inside(&self, on: &[bool]) -> Vec<f64> {
        distances(self.nx, self.ny, |k| on[k], self.step).into_iter().map(|d| d as f64 - self.step * 0.5).collect()
    }
}

/// A spot of the finer grid.
struct Spot {
    /// How far it is from the edge of the face, less than 0 outside.
    edge: f64,
    /// Where the solid ends there.
    end: f64,
}

/// Where the solid ends at a spot of the finer grid.
fn between(map: &Map, spots: &[Option<(f64, f64)>], x: usize, y: usize) -> f64 {
    let (i, k) = ((x / FINER).min(map.nx - 2), (y / FINER).min(map.ny - 2));
    let (u, v) = (x as f64 / FINER as f64 - i as f64, y as f64 / FINER as f64 - k as f64);
    let around = [(0, 0, (1.0 - u) * (1.0 - v)), (1, 0, u * (1.0 - v)), (0, 1, (1.0 - u) * v), (1, 1, u * v)];
    let (sum, all) = around.iter().filter_map(|(a, b, w)| spots[(k + b) * map.nx + i + a].map(|s| (s.1 * w, w))).fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    if all > 0.0 { sum / all } else { f64::NEG_INFINITY }
}

fn one(room: &Room, face: usize, s: &Settings) -> Option<Joint> {
    use rayon::prelude::*;
    let f = room.face;
    let (lo, hi) = f.outline[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |a, p| (a.0.min(*p), a.1.max(*p)));
    let step = ((hi - lo).max_element() / SPOTS).max(0.05);
    let beside = (ROUND / step).ceil() + 2.0;
    let lo = lo - DVec2::splat(beside * step);
    let size = (hi - lo) / step + beside;
    let map = Map { lo, step, nx: size.x.ceil() as usize + 1, ny: size.y.ceil() as usize + 1 };
    let n = map.nx * map.ny;
    let into = if s.swap { -1.0 } else { 1.0 };
    let both = s.kind != Kind::Peg;
    // Where the face is along the way in, and where the solid ends beyond it.
    let spots: Vec<Option<(f64, f64)>> = (0..n)
        .into_par_iter()
        .map(|k| {
            let p = map.at(k);
            if cap::clearance(p, &f.outline) <= 0.0 {
                return None;
            }
            let h = f.height(p) * into;
            let deep = room.depth(p, &[DVec2::ZERO], &[0.0], into);
            let back = room.depth(p, &[DVec2::ZERO], &[0.0], -into);
            // A dowel goes just as far the other way.
            let deep = if both { deep.min(back) } else if back < 0.6 { 0.0 } else { deep };
            Some((h, h + deep))
        })
        .collect();
    let fine = Map { lo: map.lo, step: step / FINER as f64, nx: (map.nx - 1) * FINER + 1, ny: (map.ny - 1) * FINER + 1 };
    let spots: Vec<Spot> = (0..fine.nx * fine.ny).into_par_iter().map(|k| Spot { edge: cap::clearance(fine.at(k), &f.outline), end: between(&map, &spots, k % fine.nx, k / fine.nx) }).collect();
    let map = fine;
    let middle = (0..spots.len()).max_by(|&a, &b| spots[a].edge.total_cmp(&spots[b].edge))?;
    let mut made: Vec<(f64, Joint)> = Vec::new();
    for by in HEIGHTS {
        let high = s.plug_height * by;
        let mut from = map.at(middle);
        let mut found = None;
        // On a face that isn't level the height counts from the middle of the key.
        for _ in 0..if f.flat { 1 } else { 2 } {
            let end = f.height(from) * into + high + s.gap + s.wall;
            found = shaped(&map, &spots, end, s);
            match &found {
                Some((_, at, _)) => from = *at,
                None => break,
            }
        }
        let Some((share, at, l)) = found else { continue };
        if share < FILLS {
            continue;
        }
        // The grid is a little coarse, so the last bit is found by trying.
        let first = s.plug_share.clamp(0.1, 1.0);
        let fits = |l: &[DVec2], from: i32| (from..14).find_map(|i| {
            let by = first * 0.965f64.powi(i);
            let width = l.iter().map(|p| p.length()).fold(f64::INFINITY, f64::min) * 2.0 * by;
            if width < s.smallest {
                return None;
            }
            let own = Arc::new(l.iter().map(|p| *p * by / width).collect::<Vec<_>>());
            let j = Joint { plug: Some(own), ..Joint::new(face, at, 0.0, width) };
            let length = room.check(s, &j, &[]).ok()?;
            (length >= lengths(s, width).0.min(high) * 0.9).then_some((i, Joint { length: length.min(high), ..j }))
        });
        let mut l = one_way(l, first, s);
        let mut found = fits(&l, 0);
        // A smaller one of the same shape may go in turned after all.
        if let Some((i, _)) = found.as_ref().filter(|f| f.0 > 0) {
            let i = *i;
            let less = one_way(l.clone(), first * 0.965f64.powi(i), s);
            if less != l {
                l = less;
                found = fits(&l, i);
            }
        }
        if let Some((_, j)) = found {
            made.push((area(&l), j));
        }
    }
    let best = made.iter().map(|m| m.0).fold(0.0, f64::max);
    made.into_iter().find(|m| m.0 >= best * LARGE).map(|m| m.1)
}

/// The shape of the room for a hole that ends at this height, the middle to see it from, and how
/// much of the room it fills.
fn shaped(map: &Map, spots: &[Spot], end: f64, s: &Settings) -> Option<(f64, DVec2, Vec<DVec2>)> {
    // The edge of the face is known exactly, only shallow spots have to be measured.
    let on: Vec<bool> = spots.iter().map(|x| x.edge <= 0.0 || x.end >= end).collect();
    let keep = s.wall + s.gap;
    let deep: Vec<f64> = map.inside(&on).into_iter().zip(spots).map(|(d, x)| d.min(x.edge) - keep).collect();
    let k = (0..deep.len()).max_by(|&a, &b| deep[a].total_cmp(&deep[b]))?;
    if deep[k] <= 0.0 {
        return None;
    }
    // Round off the corners, and leave out what is too narrow for that.
    let round = (deep[k] * 0.5).min(ROUND);
    let core: Vec<bool> = deep.iter().map(|d| *d < round).collect();
    let room: Vec<f64> = map.inside(&core).into_iter().map(|d| round - d).collect();
    let all = deep.iter().filter(|d| **d > 0.0).count() as f64 * map.step * map.step;

    // Seen from the middle of the widest place. In a long one that is a whole line, whose middle
    // sees the most.
    let wide: Vec<usize> = (0..deep.len()).filter(|&i| deep[i] >= deep[k] * 0.9).collect();
    let mean = wide.iter().map(|&i| map.at(i)).sum::<DVec2>() / wide.len() as f64;
    let mut from: Vec<DVec2> = vec![map.at(*wide.iter().min_by(|&&a, &&b| map.at(a).distance(mean).total_cmp(&map.at(b).distance(mean)))?), map.at(k)];
    from.extend((1..8).map(|i| map.at(wide[wide.len() * i / 8])));
    let look = |at: DVec2| -> Vec<f64> {
        let mut r: Vec<f64> = (0..POINTS)
            .map(|i| {
                let way = DVec2::from_angle(TAU * i as f64 / POINTS as f64);
                let mut t = 0.0;
                while map.read(&room, at + way * (t + map.step * 0.5)) > 0.0 {
                    t += map.step * 0.5;
                }
                t
            })
            .collect();
        let past = r.iter().copied().fold(f64::INFINITY, f64::min) * PAST;
        let next = |r: f64| {
            let turned = (past / r.max(past + 1e-9)).asin() - TAU / POINTS as f64;
            if turned > 0.0 { past / turned.sin() } else { f64::INFINITY }
        };
        for i in (0..POINTS * 2).chain((0..POINTS * 2).rev()) {
            let i = i % POINTS;
            r[i] = r[i].min(next(r[(i + POINTS - 1) % POINTS])).min(next(r[(i + 1) % POINTS]));
        }
        for _ in 0..8 {
            r = (0..POINTS).map(|i| (r[(i + POINTS - 1) % POINTS] + 2.0 * r[i] + r[(i + 1) % POINTS]) / 4.0).collect();
        }
        r
    };
    let lines = from.into_iter().map(|at| (at, look(at)));
    let (at, r) = lines.max_by(|a, b| round_area(&a.1).total_cmp(&round_area(&b.1)))?;
    if r.iter().any(|r| *r < map.step) {
        return None;
    }
    let l: Vec<DVec2> = r.iter().enumerate().map(|(i, r)| DVec2::from_angle(TAU * i as f64 / POINTS as f64) * *r).collect();
    Some((round_area(&r) / all, at, l))
}

/// The line without the points it doesn't need.
fn plain(l: &[DVec2]) -> Vec<DVec2> {
    let n = l.len();
    let mut out = vec![l[0]];
    let mut from = 0;
    while from < n {
        // As far as one straight side goes, but no more than an eighth of the way round.
        let good = |to: usize| (from + 1..to).all(|i| cap::seg_dist(l[i % n], l[from], l[to % n]) < STRAIGHT);
        let to = (from + 1..=(from + n / 8).min(n)).take_while(|&to| good(to)).last().unwrap_or(from + 1);
        if to < n {
            out.push(l[to]);
        }
        from = to;
    }
    out
}

fn round_area(r: &[f64]) -> f64 {
    r.iter().map(|r| r * r).sum::<f64>() / 2.0 * TAU / r.len() as f64
}

fn area(l: &[DVec2]) -> f64 {
    cap::signed_area(l).abs()
}

/// Takes a corner off a shape that would also go in another way round.
fn one_way(l: Vec<DVec2>, share: f64, s: &Settings) -> Vec<DVec2> {
    if !fits_turned(&l, share, s) {
        return l;
    }
    for keep in [0.8, 0.7, 0.6, 0.5, 0.4] {
        let less = (0..16)
            .map(|k| {
                let way = DVec2::from_angle(TAU * k as f64 / 16.0);
                let far = l.iter().map(|p| p.dot(way)).fold(0.0, f64::max) * keep;
                l.iter().map(|p| if p.dot(way) > far { *p * (far / p.dot(way)) } else { *p }).collect::<Vec<_>>()
            })
            .filter(|l| !fits_turned(l, share, s))
            .max_by(|a, b| area(a).total_cmp(&area(b)));
        if let Some(l) = less {
            return l;
        }
    }
    l
}

/// Whether the key would also go into its hole turned by more than a little.
fn fits_turned(l: &[DVec2], share: f64, s: &Settings) -> bool {
    let own: Vec<DVec2> = l.iter().map(|p| *p * share).collect();
    let l = plain(&own);
    let n = l.len();
    let whole = cap::signed_area(&l);
    let c = (0..n).map(|i| (l[i] + l[(i + 1) % n]) * l[i].perp_dot(l[(i + 1) % n])).sum::<DVec2>() / (6.0 * whole);
    let hole = [plain(&offset(&own, s.gap + LOOSE))];
    (4..=68).any(|k| {
        let turn = DVec2::from_angle(TAU * k as f64 / 72.0);
        l.iter().all(|p| cap::clearance(c + turn.rotate(*p - c), &hole) >= 0.0)
    })
}
