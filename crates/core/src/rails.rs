//! Rails: small keys for parts that touch in a strip or a spot too narrow for an ordinary one.
//!
//! An ordinary key keeps a full wall to the edge of the cut face. Where a small part sits on a
//! large one that is more than it takes: past the edge the large part goes on. So the solid itself
//! is measured here, column by column, all round the face. A rail may even reach a little past the
//! face where the part still covers it closely, as a pipe does that lies on a wall.

use crate::bvh::Bvh;
use crate::cap;
use crate::cut::CutFace;
use crate::joints::{Joint, Settings};
use crate::mesh::TriMesh;
use glam::DVec2;
use rayon::prelude::*;
use std::f64::consts::PI;

/// How far apart both parts may be beside the face for a rail to stay out of sight there, mm.
const COVER: f64 = 0.15;
/// How deep a rail is rooted in its own part.
pub(crate) const ROOT: f64 = 0.6;
/// Widest rail. Whatever has room for more has room for a key.
const WIDEST: f64 = 2.4;
/// How far it reaches into the other part, at least and at most.
const REACH: (f64, f64) = (0.8, 2.5);
/// Lengths tried, as many times the width. The last ones only stop it from sliding.
const LONG: [f64; 6] = [5.0, 4.0, 3.0, 2.0, 1.4, 1.0];
/// No wall of a slot is thinner, and no rail much, mm.
const THINNEST: f64 = 0.4;
/// How far from the pointer a rail may end up that is put there by hand, mm.
const NEAR: f64 = 1.5;
/// Most columns measured for one face.
const MOST: f64 = 120_000.0;

/// What one column of the solid has round the cut face. Heights count from the face into the part
/// that gets the slot.
#[derive(Clone, Copy)]
struct Column {
    /// Whether a rail here would be rooted, and hidden once both parts are together.
    hidden: bool,
    /// Where the part with the slot begins and ends.
    from: f32,
    to: f32,
    /// Distance to the edge of the face, negative outside it.
    edge: f32,
}

/// The columns round one cut face.
pub(crate) struct Map {
    lo: DVec2,
    step: f64,
    nx: usize,
    ny: usize,
    all: Vec<Column>,
    /// Distance from every column to the nearest that isn't hidden.
    hidden: Vec<f32>,
    middle: DVec2,
    flip: bool,
}

impl Map {
    pub fn new(skin: &TriMesh, tree: &Bvh, face: &CutFace, swap: bool, s: &Settings) -> Option<Map> {
        let l = &face.outline[0];
        let (lo, hi) = l.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |a, p| (a.0.min(*p), a.1.max(*p)));
        let area = face.outline.iter().map(|l| area(l)).sum::<f64>().abs();
        let round: f64 = face.outline.iter().map(|l| (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum::<f64>()).sum();
        if area < 0.3 || round <= 0.0 {
            return None;
        }
        // Room for the widest rail beside the face and the wall next to it.
        let more = DVec2::splat(WIDEST / 2.0 + s.gap + s.wall + 0.3);
        let (lo, size) = (lo - more, hi - lo + more * 2.0);
        // A strip is about as wide as its area over half its rim.
        let step = (area / round * 2.0 / 14.0).clamp(0.05, 0.25).max((size.x * size.y / MOST).sqrt());
        let (nx, ny) = ((size.x / step) as usize + 1, (size.y / step) as usize + 1);
        let into = if swap { -1.0 } else { 1.0 };
        let b = skin.bounds();
        let far = b.size().length() + 1.0;
        let f = &face.frame;
        let nothing = Column { hidden: false, from: f32::INFINITY, to: f32::NEG_INFINITY, edge: f32::NEG_INFINITY };
        let all: Vec<Column> = (0..nx * ny)
            .into_par_iter()
            .map(|k| {
                let p = lo + DVec2::new((k % nx) as f64 + 0.5, (k / nx) as f64 + 0.5) * step;
                let edge = cap::clearance(p, &face.outline);
                if edge < -more.x {
                    return nothing;
                }
                let h = height(face, p, edge);
                let o = f.at(p, h) - f.n * (into * far);
                // The solid along this line, as stretches.
                let mut deep = 0;
                let mut l: Vec<(f64, f64)> = Vec::new();
                for (t, goes_in) in tree.hits(skin, o, f.n * into) {
                    deep += if goes_in { 1 } else { -1 };
                    if goes_in && deep == 1 {
                        l.push((t - far, f64::INFINITY));
                    } else if let (0, Some(x)) = (deep, l.last_mut()) {
                        x.1 = t - far;
                    }
                }
                // Beside the face the parts are told apart by the air between them. Without any, what
                // is there may all belong to the part with the slot.
                let covered = l.windows(2).any(|w| w[0].0 <= -ROOT && w[0].1 >= -COVER && w[1].0 <= COVER && w[1].0 - w[0].1 <= COVER);
                // Cracks between shells don't count.
                l.dedup_by(|b, a| b.0 - a.1 < 0.02 && {
                    a.1 = b.1;
                    true
                });
                let Some(other) = l.iter().find(|x| x.1 >= COVER * 2.0) else { return Column { edge: edge as f32, ..nothing } };
                // Down in a recess its wall is in the way beside the face.
                let hidden = covered && face.fill.is_none() || edge > 0.0 && other.0 <= -ROOT;
                Column { hidden, from: other.0 as f32, to: other.1 as f32, edge: edge as f32 }
            })
            .collect();
        let hidden = distances(nx, ny, |k| all[k].hidden, step);
        let middle = l.iter().sum::<DVec2>() / l.len() as f64;
        Some(Map { lo, step, nx, ny, all, hidden, middle, flip: swap != s.swap })
    }

    /// Distance from every column to the nearest one without a floor for a slot this deep.
    fn floor(&self, deep: f64, s: &Settings, wall: f64) -> Vec<f32> {
        let to = (deep + s.gap + wall) as f32;
        let from = (deep * 0.5) as f32;
        distances(self.nx, self.ny, |k| self.all[k].from <= from && self.all[k].to >= to, self.step)
    }

    fn read(&self, d: &[f32], p: DVec2) -> f64 {
        let q = (p - self.lo) / self.step;
        if q.x < 0.0 || q.y < 0.0 || q.x as usize >= self.nx || q.y as usize >= self.ny {
            return 0.0;
        }
        d[q.y as usize * self.nx + q.x as usize] as f64 - self.step * 0.5
    }

    /// Least distance along the middle line of a rail.
    fn along(&self, d: &[f32], j: &Joint) -> f64 {
        let half = (j.rail - j.width).max(0.0) / 2.0;
        let way = DVec2::from_angle(j.angle);
        let n = (half * 2.0 / self.step).ceil() as usize;
        (0..=n).map(|i| self.read(d, j.at + way * (half * (i as f64 / n.max(1) as f64 * 2.0 - 1.0)))).fold(f64::INFINITY, f64::min)
    }

    fn is_hidden(&self, j: &Joint, s: &Settings) -> bool {
        self.along(&self.hidden, j) >= j.width / 2.0 + s.gap + 0.03
    }

    /// How deep a rail gets where it is, or why it can't be there.
    pub fn check(&self, j: &Joint, s: &Settings) -> Result<f64, &'static str> {
        if !self.is_hidden(j, s) {
            return Err("Would show from outside");
        }
        for wall in walls(s) {
            for deep in depths(j.width) {
                if self.along(&self.floor(deep, s, wall), j) >= j.width / 2.0 + s.gap + wall {
                    return Ok(deep);
                }
            }
        }
        Err("Breaks through the surface")
    }

    /// Every place on the face where the middle of a rail is tried.
    fn spots(&self) -> Vec<DVec2> {
        let inside = |k: usize| self.all[k].edge > 0.0;
        let count = (0..self.all.len()).filter(|&k| inside(k)).count();
        let every = ((count as f64 / 1500.0).sqrt().ceil() as usize).max(1);
        let mut out = Vec::new();
        for y in (0..self.ny).step_by(every) {
            for x in (0..self.nx).step_by(every) {
                if inside(y * self.nx + x) {
                    out.push(self.lo + DVec2::new(x as f64 + 0.5, y as f64 + 0.5) * self.step);
                }
            }
        }
        out
    }

    /// Most room anywhere on the face.
    fn most(&self, d: &[f32]) -> f64 {
        (0..self.all.len()).filter(|&k| self.all[k].edge > 0.0).map(|k| d[k]).fold(0.0, f32::max) as f64
    }

    /// Widths worth trying, widest first.
    fn widths(&self, s: &Settings) -> Vec<f64> {
        let least = s.thinnest.max(THINNEST * 1.25);
        let wall = walls(s)[2];
        let room = self.most(&self.hidden).min(self.most(&self.floor(REACH.0, s, wall)) - wall) * 2.0 - s.gap * 2.0;
        std::iter::successors(Some(WIDEST.min(s.largest)), |w| Some(w * 0.88)).take_while(|w| *w > least).chain([least]).filter(|w| *w <= room).collect()
    }

    /// The rail of one size with the best score, as long as it can be.
    fn best(&self, spots: &[DVec2], size: &Size, long: &[f64], s: &Settings, score: impl Fn(&Joint) -> Option<f64> + Sync) -> Option<Joint> {
        let (width, half) = (size.width, size.width / 2.0 + s.gap);
        long.iter().find_map(|l| {
            spots
                .par_iter()
                .flat_map_iter(|at| (0..if *l > 1.0 { 12 } else { 1 }).map(move |k| (at, PI * k as f64 / 12.0)))
                .map(|(at, angle)| Joint { face: size.face, at: *at, angle, width, rail: width * l, flip: self.flip, length: size.deep, long: None, mover: None, problem: None })
                // The middle is the quickest to look up.
                .filter(|j| self.read(&size.floor, j.at) >= half + size.wall)
                .filter_map(|j| Some((score(&j)?, j)))
                .filter(|(_, j)| self.is_hidden(j, s) && self.along(&size.floor, j) >= half + size.wall)
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1.angle.total_cmp(&a.1.angle)).then(a.1.at.x.total_cmp(&b.1.at.x)))
                .map(|x| x.1)
        })
    }

    /// What `found` makes of the widest rail it finds one for, long ones first.
    fn widest<T>(&self, face: usize, s: &Settings, found: impl Fn(&Size, &[f64]) -> Option<T>) -> Option<T> {
        let widths = self.widths(s);
        // Long enough to give a direction first, then whatever fits.
        for (long, wall) in [(&LONG[..4], 0), (&LONG[..4], 1), (&LONG[4..], 1), (&LONG[..4], 2), (&LONG[4..], 2)] {
            let wall = walls(s)[wall];
            for &width in &widths {
                for deep in depths(width) {
                    let floor = self.floor(deep, s, wall);
                    if self.most(&floor) < width / 2.0 + s.gap + wall {
                        continue;
                    }
                    if let Some(x) = found(&Size { face, width, deep, wall, floor }, long) {
                        return Some(x);
                    }
                }
            }
        }
        None
    }

    /// The best rail on this face, and a short one at the other end where there is room, so the
    /// parts go together only one way round.
    fn place(&self, face: usize, s: &Settings) -> Vec<Joint> {
        let spots = self.spots();
        let both = |size: &Size, long: &[f64]| {
            let first = self.best(&spots, size, long, s, |j| Some(j.at.distance(self.middle)))?;
            // Shorter than the first, or it would fit the other way round too.
            let short: Vec<f64> = LONG[3..].iter().copied().filter(|l| l * size.width < first.rail * 0.8).collect();
            let apart = |j: &Joint| (first.rail + j.rail) / 2.0 + 2.0 * s.gap + size.wall;
            let far = |j: &Joint| Some(j.at.distance(first.at)).filter(|d| *d >= apart(j));
            let second = if s.count == Some(1) { None } else { self.best(&spots, size, &short, s, far) };
            Some([Some(first), second].into_iter().flatten().collect())
        };
        self.widest(face, s, both).unwrap_or_default()
    }

    /// The same rail at the closest spot where it can be. On a narrow strip nobody hits the middle.
    pub fn slide(&self, j: &Joint, others: &[(DVec2, f64)], s: &Settings) -> Option<Joint> {
        let spots: Vec<DVec2> = self.spots().into_iter().filter(|p| p.distance(j.at) < NEAR).collect();
        let score = |k: &Joint| clear(k, others, s).then(|| -k.at.distance(j.at) - turned(k.angle, j.angle) * 0.2);
        walls(s).into_iter().flat_map(|wall| depths(j.width).map(|deep| (wall, deep))).find_map(|(wall, deep)| {
            let size = Size { face: j.face, width: j.width, deep, wall, floor: self.floor(deep, s, wall) };
            self.best(&spots, &size, &[j.rail / j.width], s, score)
        })
    }

    /// The widest rail around a spot that keeps clear of what is there already.
    fn near(&self, face: usize, at: DVec2, others: &[(DVec2, f64)], s: &Settings) -> Option<Joint> {
        let spots: Vec<DVec2> = self.spots().into_iter().filter(|p| p.distance(at) < NEAR).collect();
        self.widest(face, s, |size, long| self.best(&spots, size, long, s, |j| clear(j, others, s).then(|| -j.at.distance(at))))
    }
}

fn clear(j: &Joint, others: &[(DVec2, f64)], s: &Settings) -> bool {
    others.iter().all(|o| o.0.distance(j.at) >= o.1 + j.rail / 2.0 + 2.0 * s.gap + THINNEST)
}

/// How far two rails are turned from each other, whichever way round.
fn turned(a: f64, b: f64) -> f64 {
    let d = (a - b).rem_euclid(PI);
    d.min(PI - d)
}

/// One size of rail, and the room there is for it.
struct Size {
    face: usize,
    width: f64,
    deep: f64,
    wall: f64,
    floor: Vec<f32>,
}

/// A rail near a hand-picked spot, on whichever part leaves room for the wider one.
pub(crate) fn near(skin: &TriMesh, tree: &Bvh, face: &CutFace, i: usize, at: DVec2, others: &[(DVec2, f64)], s: &Settings) -> Option<Joint> {
    let way = |swap: bool| Map::new(skin, tree, face, swap, s).and_then(|m| m.near(i, at, others, s));
    let (own, other) = (way(s.swap), way(!s.swap));
    if other.as_ref().map_or(0.0, |j| j.width) > own.as_ref().map_or(0.0, |j| j.width) * 1.05 { other } else { own }
}

/// Rails for one face, on whichever part leaves room for the wider one.
pub(crate) fn place(skin: &TriMesh, tree: &Bvh, face: &CutFace, i: usize, s: &Settings) -> Vec<Joint> {
    let way = |swap: bool| Map::new(skin, tree, face, swap, s).map_or(vec![], |m| m.place(i, s));
    let (own, other) = (way(s.swap), way(!s.swap));
    let size = |l: &[Joint]| l.first().map_or(0.0, |j| j.width * j.rail.min(j.width * 2.0));
    if size(&other) > size(&own) * 1.05 { other } else { own }
}

/// Walls round a slot, best first: a sturdy one, the thinnest that prints well, and for filament
/// at last one of a single printed line. On a rod of 2 mm that is all there is room for.
fn walls(s: &Settings) -> [f64; 3] {
    [1.5, 1.0, 0.6].map(|k| s.wall.min((s.thinnest * k).max(THINNEST)))
}

fn depths(width: f64) -> [f64; 3] {
    let most = (width * 1.25).clamp(REACH.0, REACH.1);
    [most, (most * 0.75).max(REACH.0), REACH.0]
}

/// Height of the cut face, also a little past its edge.
fn height(face: &CutFace, p: DVec2, edge: f64) -> f64 {
    if face.flat {
        return 0.0;
    }
    if edge > 0.0 {
        return face.height(p);
    }
    let l = face.outline.iter().flat_map(|l| (0..l.len()).map(move |i| (l[i], l[(i + 1) % l.len()])));
    let near = l
        .map(|(a, b)| {
            let d = b - a;
            a + d * ((p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0)
        })
        .min_by(|a, b| a.distance_squared(p).total_cmp(&b.distance_squared(p)));
    near.map_or(0.0, |q| face.height(q))
}

fn area(l: &[DVec2]) -> f64 {
    (0..l.len()).map(|i| l[i].perp_dot(l[(i + 1) % l.len()])).sum::<f64>() / 2.0
}

/// Distance from the middle of every cell to the nearest cell that is not `on`, or to the border.
fn distances(nx: usize, ny: usize, on: impl Fn(usize) -> bool + Sync, step: f64) -> Vec<f32> {
    // Along the rows first, then the lower envelope of parabolas down each column.
    let mut d: Vec<f64> = vec![0.0; nx * ny];
    d.par_chunks_mut(nx).enumerate().for_each(|(y, row)| {
        let mut far = 0.0;
        for x in 0..nx {
            far = if on(y * nx + x) { far + 1.0 } else { 0.0 };
            row[x] = far;
        }
        far = 0.0;
        for x in (0..nx).rev() {
            far = if on(y * nx + x) { far + 1.0 } else { 0.0 };
            row[x] = row[x].min(far);
        }
    });
    let columns: Vec<Vec<f64>> = (0..nx)
        .into_par_iter()
        .map(|x| {
            let f = |y: i64| if y < 0 || y >= ny as i64 { 0.0 } else { d[y as usize * nx + x].powi(2) };
            let mut hull: Vec<(i64, f64)> = vec![];
            for q in -1..=ny as i64 {
                loop {
                    let Some(&(v, z)) = hull.last() else {
                        hull.push((q, f64::NEG_INFINITY));
                        break;
                    };
                    let s = ((f(q) + (q * q) as f64) - (f(v) + (v * v) as f64)) / (2 * (q - v)) as f64;
                    if s > z {
                        hull.push((q, s));
                        break;
                    }
                    hull.pop();
                }
            }
            let mut k = 0;
            (0..ny as i64)
                .map(|y| {
                    while k + 1 < hull.len() && hull[k + 1].1 < y as f64 {
                        k += 1;
                    }
                    (((y - hull[k].0) as f64).powi(2) + f(hull[k].0)).sqrt()
                })
                .collect()
        })
        .collect();
    (0..nx * ny).map(|k| (columns[k % nx][k / nx] * step) as f32).collect()
}
