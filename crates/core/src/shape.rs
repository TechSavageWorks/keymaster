//! Changing a joint by hand after it was cut: the shape of the cut face and the keys on it.
//!
//! What is shaped is one height for every spot of the cut face, the `Relief`, which both parts
//! share. The first part ends at that height, and the second one starts where the first ends,
//! kept clear of its walls by the gap. So the two always match, and since nothing hangs over,
//! they still come apart straight along the face.
//!
//! `Bench` holds two finished parts with their keys taken out again. Every change is built from
//! those, never on top of the last one, so nothing adds up however often a joint is changed.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::{CutFace, Pieces};
use crate::joints::{self, Joint, Kind, Settings};
use crate::mesh::TriMesh;
use crate::pocket::{self, Form, Half, Limits};
use crate::solid::{self, Seam};
use glam::{DAffine3, DVec2, DVec3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// About how many cells the grid has across a face, and the smallest and largest one, mm.
const ACROSS: f64 = 130.0;
const CELL: (f64, f64) = (0.12, 0.8);
/// Steepest wall that can be made: about 63 degrees, which prints and slides.
const STEEP: f64 = 2.0;
/// Steepest rise from the edge of what can be shaped.
const RISE: f64 = 1.2;
/// A cap steeper than this is the wall of a pocket, which stays as it is.
const WALL: f64 = 1.2;
/// Changes smaller than this are none.
const SAME: f64 = 0.002;
/// How far a changed surface stays off one it doesn't change, so that none lie in one plane.
const OFF: f64 = 0.001;
/// How far the solids that change a part reach past its surface.
const PAST: f64 = 0.1;
/// Where a key was taken out, both surfaces are about this far from where they belong, the part
/// with the socket more, so they never run into each other.
const HAIR: f64 = 0.002;
const CLEAR: f64 = 0.01;
/// How far the surface of a part may be from the cap and still be its cut face, besides the gap.
const FROM: f64 = 0.12;
/// Farthest anything can be pushed or pulled, against the size of the face.
const FAR: f64 = 0.6;

/// Heights on a grid over the plane of a cut face.
#[derive(Clone, Debug, PartialEq)]
pub struct Relief {
    pub lo: DVec2,
    pub step: f64,
    pub nx: usize,
    pub ny: usize,
    pub t: Vec<f64>,
    /// Cells where the parts no longer are as they were cut, because a key was there.
    touched: Vec<bool>,
}

impl Relief {
    fn over(outline: &[Vec<DVec2>], room: f64) -> Relief {
        let (lo, hi) = extent(outline);
        let step = ((hi - lo).max_element() / ACROSS).clamp(CELL.0, CELL.1);
        let lo = lo - DVec2::splat(room);
        let n = ((hi + DVec2::splat(room) - lo) / step).ceil();
        let (nx, ny) = (n.x as usize + 1, n.y as usize + 1);
        Relief { lo, step, nx, ny, t: vec![0.0; nx * ny], touched: vec![false; nx * ny] }
    }

    pub fn node(&self, k: usize) -> DVec2 {
        self.lo + DVec2::new((k % self.nx) as f64, (k / self.nx) as f64) * self.step
    }

    pub fn at(&self, p: DVec2) -> f64 {
        self.read(&self.t, p)
    }

    /// A value between the spots of the grid, along the same triangles the parts are built of.
    pub fn read(&self, of: &[f64], p: DVec2) -> f64 {
        let q = ((p - self.lo) / self.step).clamp(DVec2::ZERO, DVec2::new(self.nx as f64 - 1.0, self.ny as f64 - 1.0));
        let (i, j) = ((q.x as usize).min(self.nx - 2), (q.y as usize).min(self.ny - 2));
        let (x, y) = (q.x - i as f64, q.y - j as f64);
        let k = j * self.nx + i;
        let [a, b, c, d] = [k, k + 1, k + self.nx + 1, k + self.nx].map(|k| of[k]);
        if x >= y { a + (b - a) * x + (c - b) * y } else { a + (c - d) * x + (d - a) * y }
    }

    /// Whether the cap was shaped at all.
    pub fn shaped(&self) -> bool {
        self.t.iter().any(|t| t.abs() > SAME)
    }

    /// Spots within `r` of a point.
    pub fn around(&self, p: DVec2, r: f64) -> impl Iterator<Item = (usize, f64)> + '_ {
        let at = |v: f64, n: usize| (v.max(0.0) as usize).min(n - 1);
        let (a, b) = ((p - self.lo - r) / self.step, (p - self.lo + r) / self.step);
        let (x0, x1, y0, y1) = (at(a.x.ceil(), self.nx), at(b.x, self.nx), at(a.y.ceil(), self.ny), at(b.y, self.ny));
        (y0..=y1).flat_map(move |j| (x0..=x1).map(move |i| j * self.nx + i)).map(move |k| (k, self.node(k).distance(p))).filter(move |s| s.1 <= r)
    }

    /// The highest within `r`, so what follows a wall keeps that far from it.
    fn spread(&self, r: f64) -> Vec<f64> {
        const WAYS: usize = 16;
        let near: Vec<DVec2> = (0..WAYS).flat_map(|i| [1.0, 0.5].map(|s| DVec2::from_angle(std::f64::consts::TAU * i as f64 / WAYS as f64) * r * s)).collect();
        (0..self.t.len())
            .into_par_iter()
            .map(|k| near.iter().fold(self.t[k], |h, d| h.max(self.at(self.node(k) + *d))))
            .collect()
    }

    /// Every spot between itself and those next to it.
    fn softer(&self, t: &[f64]) -> Vec<f64> {
        let (nx, ny) = (self.nx, self.ny);
        let mean = |a: f64, b: f64, c: f64| (a + 2.0 * b + c) / 4.0;
        let row: Vec<f64> = (0..t.len()).map(|k| mean(t[if k % nx > 0 { k - 1 } else { k }], t[k], t[if k % nx + 1 < nx { k + 1 } else { k }])).collect();
        (0..t.len()).map(|k| mean(row[if k >= nx { k - nx } else { k }], row[k], row[if k / nx + 1 < ny { k + nx } else { k }])).collect()
    }

    /// How far every spot is from the nearest one that `is`, mm.
    fn away(&self, is: impl Fn(usize) -> bool) -> Vec<f64> {
        const NONE: f64 = 1e12;
        // Squares of distances: first along every row, then along every column.
        let line = |f: &[f64]| -> Vec<f64> {
            let n = f.len();
            let (mut v, mut z) = (vec![0usize; n], vec![0.0; n + 1]);
            let mut k = 0;
            (z[0], z[1]) = (f64::NEG_INFINITY, f64::INFINITY);
            for q in 1..n {
                loop {
                    let p = v[k];
                    let s = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2.0 * (q - p) as f64);
                    if s <= z[k] {
                        k -= 1;
                        continue;
                    }
                    k += 1;
                    (v[k], z[k], z[k + 1]) = (q, s, f64::INFINITY);
                    break;
                }
            }
            k = 0;
            (0..n)
                .map(|q| {
                    while z[k + 1] < q as f64 {
                        k += 1;
                    }
                    (q as f64 - v[k] as f64).powi(2) + f[v[k]]
                })
                .collect()
        };
        let mut d: Vec<f64> = (0..self.t.len()).map(|k| if is(k) { 0.0 } else { NONE }).collect();
        d.chunks_mut(self.nx).for_each(|row| row.copy_from_slice(&line(row)));
        for x in 0..self.nx {
            let c = line(&(0..self.ny).map(|y| d[y * self.nx + x]).collect::<Vec<_>>());
            c.into_iter().enumerate().for_each(|(y, c)| d[y * self.nx + x] = c);
        }
        d.into_iter().map(|d| d.sqrt() * self.step).collect()
    }

    /// The lowest or the highest among the spots within `r`.
    fn squeezed(&self, t: &[f64], r: f64, low: bool) -> Vec<f64> {
        let n = (r / self.step).max(1.0);
        let by: Vec<(i64, i64)> = {
            let m = n as i64;
            (-m..=m).flat_map(|j| (-m..=m).map(move |i| (i, j))).filter(|(i, j)| ((i * i + j * j) as f64) <= n * n + 1e-9).collect()
        };
        (0..t.len())
            .into_par_iter()
            .map(|k| {
                let (x, y) = ((k % self.nx) as i64, (k / self.nx) as i64);
                by.iter()
                    .filter(|(i, j)| (0..self.nx as i64).contains(&(x + i)) && (0..self.ny as i64).contains(&(y + j)))
                    .map(|(i, j)| t[((y + j) * self.nx as i64 + x + i) as usize])
                    .fold(t[k], |a, b| if low { a.min(b) } else { a.max(b) })
            })
            .collect()
    }

    /// Lowers what stands up until no wall is steeper than allowed.
    fn eased(&self, t: &mut [f64]) {
        let (nx, ny) = (self.nx, self.ny);
        let (one, two) = (self.step * STEEP, self.step * STEEP * std::f64::consts::SQRT_2);
        for _ in 0..3 {
            for back in [false, true] {
                for s in 0..nx * ny {
                    let k = if back { nx * ny - 1 - s } else { s };
                    let (x, y) = (k % nx, k / nx);
                    for (i, j, by) in [(-1i64, 0i64, one), (0, -1, one), (-1, -1, two), (1, -1, two)] {
                        let (i, j) = if back { (-i, -j) } else { (i, j) };
                        let (a, b) = (x as i64 + i, y as i64 + j);
                        if (0..nx as i64).contains(&a) && (0..ny as i64).contains(&b) {
                            t[k] = t[k].min(t[(b * nx as i64 + a) as usize] + by);
                        }
                    }
                }
            }
        }
    }
}

/// Spots under a key, with its socket and a little around it.
fn beneath(g: &Relief, j: &Joint, s: &Settings) -> Vec<usize> {
    let room = s.gap + 2.0 * g.step;
    let o = [joints::form(j, s, j.width, room)];
    let back = DVec2::from_angle(-j.angle);
    let far = o[0].iter().map(|p| p.length()).fold(0.0, f64::max);
    g.around(j.at, far).map(|q| q.0).filter(|k| cap::clearance(back.rotate(g.node(*k) - j.at), &o) > 0.0).collect()
}

fn extent(outline: &[Vec<DVec2>]) -> (DVec2, DVec2) {
    outline[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)))
}

/// All it takes to open the joint of two finished parts again.
#[derive(Clone, Debug)]
pub struct Contact {
    /// The same on both parts.
    pub id: u64,
    /// Between the first part, 0, and the second, 1.
    pub face: CutFace,
    pub joints: Vec<Joint>,
    pub settings: Settings,
}

impl Contact {
    pub fn new(face: &CutFace, joints: Vec<Joint>, settings: &Settings) -> Contact {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let joints = joints.into_iter().map(|j| Joint { face: 0, ..j }).collect();
        let face = CutFace { a: 0, b: 1, ..face.clone() };
        Contact { id: NEXT.fetch_add(1, Ordering::Relaxed), face, joints, settings: settings.clone() }
    }

    /// The same joint after its parts were turned, moved or evenly resized.
    pub fn transformed(&self, m: &DAffine3) -> Contact {
        let by = m.matrix3.x_axis.length();
        let way = |d: DVec3| m.transform_vector3(d).normalize();
        let f = &self.face;
        let face = CutFace {
            frame: Frame { o: m.transform_point3(f.frame.o), n: way(f.frame.n), u: way(f.frame.u), v: way(f.frame.v) },
            outline: f.outline.iter().map(|l| l.iter().map(|p| *p * by).collect()).collect(),
            skin: f.skin.transformed(m),
            fill: f.fill.as_ref().map(|f| f.transformed(m)),
            relief: f.relief.as_ref().map(|r| Arc::new(Relief { lo: r.lo * by, step: r.step * by, t: r.t.iter().map(|t| t * by).collect(), ..(**r).clone() })),
            sunk: f.sunk.as_ref().map(|s| Arc::new(s.scaled(by))),
            ..f.clone()
        };
        let joints = self.joints.iter().map(|j| Joint { at: j.at * by, width: j.width * by, rail: j.rail * by, length: j.length * by, long: j.long.map(|l| l * by), corner: j.corner * by, ..j.clone() }).collect();
        let s = &self.settings;
        let settings = Settings { gap: s.gap * by, plug_height: s.plug_height * by, magnet_width: s.magnet_width * by, magnet_height: s.magnet_height * by, ..s.clone() };
        Contact { id: self.id, face, joints, settings }
    }

    /// Spots all over the cut face.
    fn spots(&self) -> Vec<DVec2> {
        let (lo, hi) = extent(&self.face.outline);
        const N: usize = 14;
        let all = (0..N * N).map(|k| lo + (hi - lo) * DVec2::new((k % N) as f64 + 0.5, (k / N) as f64 + 0.5) / N as f64);
        all.filter(|p| cap::clearance(*p, &self.face.outline) > 0.0).collect()
    }

    /// Whether any spot of the face is far enough from its edge to be shaped.
    pub fn roomy(&self) -> bool {
        let (lo, hi) = extent(&self.face.outline);
        let s = &self.settings;
        let step = ((hi - lo).max_element() / ACROSS).clamp(CELL.0, CELL.1);
        let need = (s.thinnest + s.gap).max(s.gap + 1.5 * step);
        let n = ((hi - lo) / step).ceil();
        let spot = |k: usize| lo + DVec2::new((k % n.x as usize) as f64 + 0.5, (k / n.x as usize) as f64 + 0.5) * step;
        (0..(n.x * n.y) as usize).into_par_iter().any(|k| cap::clearance(spot(k), &self.face.outline) > need)
    }

    /// Share of the cut face that a part has on its first or second side.
    pub fn share(&self, m: &TriMesh, tree: &Bvh, second: bool) -> f64 {
        let spots = self.spots();
        let by = (self.settings.gap + FROM) * if second { 1.0 } else { -1.0 };
        let holds = |p: &&DVec2| tree.winding(m, self.face.frame.at(**p, self.face.height(**p) + by)) > 0;
        spots.par_iter().filter(holds).count() as f64 / spots.len().max(1) as f64
    }

    /// Whether this is still the same joint in the same place.
    pub fn agrees(&self, o: &Contact) -> bool {
        let (f, g) = (&self.face.frame, &o.face.frame);
        self.id == o.id && f.o.distance(g.o) < 1e-3 && f.n.distance(g.n) < 1e-6 && f.u.distance(g.u) < 1e-6
    }
}

/// How a brush changes what is under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    /// Up out of the first part, or down into it.
    Push,
    Smooth,
    /// Toward one level.
    Flatten,
    /// Back to how it was cut.
    Restore,
}

/// Two parts opened at one joint.
pub struct Bench {
    /// Both parts without the keys of this joint.
    bare: [TriMesh; 2],
    /// The parts as one solid, for how thick walls get.
    pub whole: TriMesh,
    pub tree: Bvh,
    pub contact: Contact,
    old: Seam,
    /// The grid, as shaped when it was opened.
    pub start: Relief,
    /// Height of the cap itself.
    pub cap: Vec<f64>,
    /// Heights of both parts.
    ends: [Vec<f64>; 2],
    /// Whether a spot is on the cut face, and whether it can be shaped.
    pub on: Vec<bool>,
    pub free: Vec<bool>,
    /// Lowest and highest each spot can go, so no wall gets too thin.
    range: Vec<(f64, f64)>,
    /// Spots past the wall of a pocket. They go along with what is shaped up to it, and
    /// everything that is built is cut off at the wall.
    past: Vec<bool>,
    /// How far each spot is inside the seam, or inside the wall of a pocket.
    rim: Vec<f64>,
}

/// What a change made of both parts.
pub struct Shaped {
    pub parts: [TriMesh; 2],
    pub seam: Seam,
    pub contact: Contact,
    /// The keys, to show inside the parts.
    pub keys: Vec<TriMesh>,
    /// Loose dowels to print.
    pub pins: Vec<TriMesh>,
}

impl Bench {
    /// `others` are the seams of further joints of these parts. Where the two meet in more than
    /// one place those have to close too, or they are gaps in the solid that everything here is
    /// measured in.
    pub fn open(a: &TriMesh, b: &TriMesh, contact: &Contact, seam: &Seam, others: &[&Seam]) -> Result<Bench, String> {
        let whole = solid::rejoin(&[a, b], &[&[seam], others].concat()).map_err(|_| "These two no longer fit together here.".to_string())?;
        let tree = Bvh::new(&whole);
        let face = &contact.face;
        let s = &contact.settings;
        let f = &face.frame;
        let start = face.relief.as_deref().cloned().unwrap_or_else(|| {
            let (lo, hi) = extent(&face.outline);
            Relief::over(&face.outline, ((hi - lo).max_element() * 0.15).clamp(1.0, 5.0))
        });
        let n = start.t.len();
        let skin_tree = Bvh::new(&face.skin);
        let (low, high) = face.skin.v.iter().map(|p| f.height(*p)).fold((0.0f64, 0.0f64), |a, h| (a.0.min(h), a.1.max(h)));
        // Measured from the seam itself rather than from the grid, which would leave steps along it.
        let rim: Vec<f64> = (0..n).into_par_iter().map(|k| cap::clearance(start.node(k), &face.outline)).collect();
        let on: Vec<bool> = rim.iter().map(|r| *r > 0.0).collect();
        // The end of a part in a pocket has solid all round it, so it can be shaped right up to
        // the wall, and the brush reaches a little further to do that evenly.
        let sunk = face.worked();
        let gap = sunk.map_or(s.gap, |k| s.gap.max(k.form.gap));
        let brink = |k: usize| sunk.is_some() && !on[k] && rim[k] > -(gap + 2.0 * start.step);
        let past: Vec<bool> = (0..n).map(|k| sunk.is_some() && !on[k] && !brink(k)).collect();
        let mut cap: Vec<f64> = (0..n)
            .into_par_iter()
            .map(|k| {
                if face.flat {
                    return 0.0;
                }
                if sunk.is_some() && rim[k] < 0.05 {
                    return f64::NAN;
                }
                let o = f.at(start.node(k), low - 1.0);
                skin_tree.ray(&face.skin, o, f.n, 0.0, high - low + 2.0).map_or(f64::NAN, |h| h.t + low - 1.0)
            })
            .collect();
        diffuse(&start, &mut cap);

        // Where the parts really end, which a pocket or an earlier change puts apart.
        let mut below = vec![false; n];
        for j in contact.joints.iter().filter(|j| j.problem.is_none()) {
            beneath(&start, j, s).into_iter().for_each(|k| below[k] = true);
        }
        let under = |k: usize| below[k];
        let after = start.spread(s.gap);
        let trees = [Bvh::new(a), Bvh::new(b)];
        let measure = |i: usize| -> Vec<f64> {
            let (m, tree) = ([a, b][i], &trees[i]);
            (0..n)
                .into_par_iter()
                .map(|k| {
                    if under(k) || sunk.is_some() && rim[k] < 0.05 {
                        return f64::NAN;
                    }
                    let near = cap[k] + if i == 0 { start.t[k] } else { after[k] };
                    let from = low - 1000.0;
                    // Beside the spot rather than on it: an earlier change left corners and edges
                    // right on the grid, and a ray that meets one of those may miss the surface.
                    let mut best = f64::NAN;
                    for by in [DVec2::new(0.013, 0.0071), DVec2::new(-0.0093, 0.0172), DVec2::new(0.0061, -0.0214)] {
                        let mut inside: i32 = 0;
                        for (t, enters) in tree.hits(m, f.at(start.node(k) + by * start.step, from), f.n) {
                            let was = inside;
                            inside += if enters { 1 } else { -1 };
                            let edge = if i == 0 { was > 0 && inside <= 0 } else { was <= 0 && inside > 0 };
                            let off = t + from - near;
                            if edge && off.abs() < gap + FROM && !(off.abs() >= best.abs()) {
                                best = off;
                            }
                        }
                        if !best.is_nan() {
                            break;
                        }
                    }
                    best
                })
                .collect()
        };
        let mut off = [measure(0), measure(1)];
        let steep = |k: usize| {
            let (x, y) = (k % start.nx, k / start.nx);
            let to = |k2: usize| (cap[k] - cap[k2]).abs() > WALL * start.step;
            x > 0 && to(k - 1) || x + 1 < start.nx && to(k + 1) || y > 0 && to(k - start.nx) || y + 1 < start.ny && to(k + start.nx)
        };
        let good: Vec<bool> = (0..n).into_par_iter().map(|k| brink(k) || on[k] && !steep(k) && (under(k) || sunk.is_some() && rim[k] < 0.05 || off.iter().all(|o| !o[k].is_nan()))).collect();
        for o in &mut off {
            // Traces of earlier changes must not add up.
            o.iter_mut().filter(|o| o.abs() < 2.0 * CLEAR).for_each(|o| *o = 0.0);
            diffuse(&start, o);
        }
        let ends = [0, 1].map(|i| (0..n).map(|k| cap[k] + off[i][k] + if i == 0 { start.t[k] } else { after[k] }).collect::<Vec<f64>>());
        // The second part keeps the gap from what is shaped, so the last bit before a wall stays.
        let clear = s.gap + 1.5 * start.step;
        let walls = start.away(|k| !good[k] && rim[k] > clear);
        // `need` stays between what is shaped and the outside.
        let need = s.thinnest + s.gap;
        let inner: Vec<f64> = (0..n).map(|k| if !good[k] { 0.0 } else if sunk.is_some() { walls[k] - clear } else { (rim[k] - clear.max(need)).min(walls[k] - clear) }).collect();
        let free: Vec<bool> = inner.iter().map(|d| *d > 0.0).collect();

        // How far each spot can go.
        let most = { let (lo, hi) = extent(&face.outline); (hi - lo).max_element() * FAR };
        let range: Vec<(f64, f64)> = (0..n)
            .into_par_iter()
            .map(|k| {
                if !free[k] {
                    return (start.t[k], start.t[k]);
                }
                let at = |h: f64| f.at(start.node(k), cap[k] + start.t[k] + h);
                let way = |dir: f64| {
                    let mut t = 0.0;
                    while t < most {
                        let room = tree.nearest(&whole, at(t * dir)).map_or(0.0, |h| h.t) - need;
                        if room < 0.02 {
                            break;
                        }
                        t += room;
                    }
                    t.min(most)
                };
                // It rises gently from the edge, where it stays as it was cut.
                let edge = inner[k] * RISE * inner[k] / (inner[k] + 4.0 * start.step);
                // At the wall of a pocket it stays well below the ledge.
                let (mut down, mut up) = (edge, edge);
                if let Some(s) = sunk {
                    let deep = (cap[k] - s.ledge(start.node(k))) * s.ways();
                    let most = deep.max(0.0) * 0.7 + RISE * (rim[k] - need).max(0.0);
                    if s.ways() > 0.0 { down = down.min(most) } else { up = up.min(most) }
                }
                ((start.t[k] - way(-1.0)).max(-down).min(start.t[k]), (start.t[k] + way(1.0)).min(up).max(start.t[k]))
            })
            .collect();
        // Room that ends all at once would leave a step in what is shaped up to it.
        let (mut low, mut high): (Vec<f64>, Vec<f64>) = range.into_iter().map(|r| (-r.0, r.1)).unzip();
        for l in [&mut low, &mut high] {
            if past.contains(&true) {
                (0..n).filter(|k| past[*k]).for_each(|k| l[k] = f64::NAN);
                diffuse(&start, l);
            }
        }
        let calm = |l: &mut Vec<f64>| {
            start.eased(l);
            // Where two limits meet at a slant the grid leaves saw teeth, and what is pushed all
            // the way would show them.
            let mut s = start.squeezed(l, 2.0 * start.step, true);
            (0..6).for_each(|_| s = start.softer(&s));
            l.iter_mut().zip(s).for_each(|(l, s)| *l = l.min(s));
        };
        rayon::join(|| calm(&mut low), || calm(&mut high));
        let range = (0..n).map(|k| ((-low[k]).min(start.t[k]), high[k].max(start.t[k]))).collect();

        let mut bench = Bench { bare: [a.clone(), b.clone()], whole, tree, contact: contact.clone(), old: seam.clone(), start, cap, ends, on, free, range, past, rim };
        bench.undress()?;
        Ok(bench)
    }

    /// Takes the keys out: pegs off, sockets full.
    fn undress(&mut self) -> Result<(), String> {
        let Contact { face, joints, settings: s, .. } = self.contact.clone();
        let mut add = [vec![], vec![]];
        let mut cut = [vec![], vec![]];
        let mut touched = self.start.touched.clone();
        for j in joints.iter().filter(|j| j.problem.is_none()) {
            let foot = face.height(j.at);
            let tip = j.length + s.gap + 0.1;
            let around = joints::form(j, &s, j.width, s.gap + 0.04);
            beneath(&self.start, j, &s).into_iter().for_each(|k| touched[k] = true);
            let column = |of: usize, by: f64, end: f64, o: &[DVec2]| {
                let height = |p: DVec2| self.start.read(&self.ends[of], p) + by;
                column(&face.frame, j, o, self.start.step, height, end)
            };
            match joints::kind_of(j, &s) {
                // The app doesn't open those.
                Kind::None | Kind::Moving => {}
                Kind::Peg => {
                    let peg = joints::form(j, &s, j.width, 0.02);
                    if j.swapped(&s) {
                        cut[1].push(column(1, -HAIR, foot - tip, &peg));
                        add[0].push(column(0, -CLEAR, foot - tip, &around));
                    } else {
                        cut[0].push(column(0, HAIR, foot + tip, &peg));
                        add[1].push(column(1, CLEAR, foot + tip, &around));
                    }
                }
                Kind::Dowel | Kind::Magnet => {
                    add[0].push(column(0, -CLEAR / 2.0, foot - tip, &around));
                    add[1].push(column(1, CLEAR / 2.0, foot + tip, &around));
                }
            }
        }
        self.start.touched = touched;
        for i in 0..2 {
            if !add[i].is_empty() || !cut[i].is_empty() {
                let m = solid::without_pockets(solid::combine(&self.bare[i], &add[i], &cut[i])?, &self.whole);
                if !m.health().closed() || m.volume() <= 0.0 {
                    return Err("The keys here could not be taken out.".into());
                }
                self.bare[i] = m;
            }
        }
        Ok(())
    }

    /// Share of what can be shaped, away from its edge, that really can go up or down. All of a
    /// face too narrow to say.
    pub fn room(&self) -> f64 {
        let deep = self.start.away(|k| !self.free[k]);
        let far = deep.iter().fold(0.0f64, |a, d| a.max(*d));
        if far < 8.0 * self.start.step {
            return 1.0;
        }
        let inner: Vec<usize> = (0..deep.len()).filter(|k| deep[*k] > far * 0.3).collect();
        let any = |k: &&usize| self.range[**k].1 - self.range[**k].0 > 0.05;
        inner.iter().filter(any).count() as f64 / inner.len().max(1) as f64
    }

    /// One of the parts without the keys of this joint.
    pub fn bare(&self, side: usize) -> &TriMesh {
        &self.bare[side]
    }

    /// Where a part ends all over the grid when the face has this shape.
    pub fn level(&self, side: usize, t: &[f64], gap: f64) -> Vec<f64> {
        let g = &self.start;
        let ends = &self.ends[side];
        if side == 0 {
            return (0..t.len()).map(|k| ends[k] + t[k] - g.t[k]).collect();
        }
        let next = Relief { t: t.to_vec(), ..g.clone() };
        let (was, now) = rayon::join(|| g.spread(self.contact.settings.gap), || next.spread(gap));
        (0..t.len()).map(|k| ends[k] + now[k] - was[k]).collect()
    }

    /// Where the first part ends, over the plane of the face.
    pub fn height(&self, t: &[f64], k: usize) -> f64 {
        self.cap[k] + t[k]
    }

    /// One dab of a brush. `amount` is how far it pushes in the middle, or from 0 to 1 how much
    /// it smooths, flattens or restores. Returns whether anything changed.
    pub fn dab(&self, t: &mut [f64], brush: Brush, at: DVec2, radius: f64, amount: f64) -> bool {
        let fall = |d: f64| {
            let x = 1.0 - (d / radius).powi(2);
            x * x
        };
        let spots: Vec<(usize, f64)> = self.start.around(at, radius).filter(|s| self.free[s.0]).map(|(k, d)| (k, fall(d))).collect();
        let total: f64 = spots.iter().map(|s| s.1).sum();
        let level = spots.iter().map(|&(k, w)| self.height(t, k) * w).sum::<f64>() / total.max(1e-12);
        let was: Vec<f64> = if brush == Brush::Smooth { t.to_vec() } else { vec![] };
        let mut any = false;
        for (k, w) in spots {
            let to = match brush {
                Brush::Push => t[k] + amount * w,
                Brush::Flatten => t[k] + (level - self.height(t, k)) * (amount * w).min(1.0),
                Brush::Restore => t[k] * (1.0 - (amount * w).min(1.0)),
                Brush::Smooth => {
                    let reach = (radius * 0.35).max(1.5 * self.start.step);
                    // Over the grid that is a lot of spots for a large brush, so it takes a few.
                    let around = (0..12).map(|i| self.start.node(k) + DVec2::from_angle(i as f64 * 0.524) * reach * if i % 2 == 0 { 1.0 } else { 0.5 });
                    let read = |of: &[f64], p: DVec2| self.start.read(of, p);
                    let mean = around.map(|p| read(&was, p) + read(&self.cap, p)).sum::<f64>() / 12.0;
                    was[k] + (mean - self.cap[k] - was[k]) * (amount * w).min(1.0)
                }
            };
            let to = to.clamp(self.range[k].0, self.range[k].1);
            any |= (to - t[k]).abs() > 1e-6;
            t[k] = to;
        }
        any
    }

    /// Makes what was shaped fit to print: no walls that are too thin or too steep, on either part.
    pub fn settled(&self, t: &[f64]) -> Vec<f64> {
        let g = &self.start;
        if !t.iter().any(|t| t.abs() > SAME) && !g.shaped() {
            return vec![0.0; t.len()];
        }
        let mut t = t.to_vec();
        if self.past.contains(&true) {
            t.iter_mut().zip(&self.past).filter(|(_, p)| **p).for_each(|(t, _)| *t = f64::NAN);
            diffuse(g, &mut t);
        }
        let bound = |t: &mut [f64]| t.iter_mut().zip(&self.range).for_each(|(t, r)| *t = t.clamp(r.0, r.1));
        bound(&mut t);
        // Ridges on one part are thin walls there, narrow grooves are thin walls on the other.
        let r = self.contact.settings.thinnest / 2.0;
        t = g.squeezed(&g.squeezed(&t, r, true), r, false);
        t = g.squeezed(&g.squeezed(&t, r, false), r, true);
        bound(&mut t);
        let mut up: Vec<f64> = t.iter().map(|t| t.max(0.0)).collect();
        let mut down: Vec<f64> = t.iter().map(|t| (-t).max(0.0)).collect();
        rayon::join(|| g.eased(&mut up), || g.eased(&mut down));
        let only = |k: usize, h: f64| if self.free[k] || self.past[k] { h } else { g.t[k] };
        let mut t: Vec<f64> = (0..t.len()).map(|k| only(k, up[k] - down[k])).collect();
        // Steps of the grid would show as feathers along the edge.
        for _ in 0..3 {
            t = g.softer(&t).into_iter().enumerate().map(|(k, h)| only(k, h)).collect();
        }
        bound(&mut t);
        t.into_iter().map(|t| if t.abs() < SAME { 0.0 } else { t }).collect()
    }

    /// The cut face with this shape.
    pub fn face(&self, t: &[f64]) -> CutFace {
        CutFace { relief: Some(Arc::new(Relief { t: t.to_vec(), ..self.start.clone() })), ..self.contact.face.clone() }
    }

    /// Both parts with this shape and these keys. Keys that don't fit are left out and say why.
    pub fn build(&self, t: &[f64], joints: &[Joint], s: &Settings) -> Result<Shaped, String> {
        let t = self.settled(t);
        let g = &self.start;
        let f = &self.contact.face.frame;
        let mut face = self.face(&t);
        let next = Relief { t, ..g.clone() };
        let now = next.spread(s.gap);
        let to = [0, 1].map(|i| self.level(i, &next.t, s.gap));
        // In a pocket all of it ends at the walls: what goes on the part a hair inside its own
        // side, and the rest where the other part is solid or where there is the gap.
        let clip = |m: Option<TriMesh>, half: Half, by: f64| -> Result<Option<TriMesh>, String> {
            let (Some(m), Some(s)) = (m.as_ref(), face.worked()) else { return Ok(m) };
            let over = s.within(f, &face.outline, half, by).ok_or("The wall of the pocket could not be followed.")?;
            Ok(Some(solid::common(m, &over)?).filter(|m| !m.t.is_empty()))
        };
        let sides: Vec<Result<TriMesh, String>> = (0..2)
            .into_par_iter()
            .map(|i| {
                let (from, to) = (&self.ends[i], &to[i]);
                // Up is more of the first part and less of the second.
                let raised = grown(g, |k| to[k] > from[k] + SAME);
                let lowered = grown(g, |k| to[k] < from[k] - SAME);
                // Both follow the new surface on past their own spots, or a ridge stays between
                // what is raised and what is lowered.
                let changed = |k: usize| (to[k] - from[k]).abs() > SAME;
                let up = |k: usize| (from[k].min(to[k]) - PAST, if to[k] > from[k] + SAME { to[k] } else if changed(k) { to[k] - OFF } else { from[k] - OFF });
                let up = prism(f, g, &raised, &(0..now.len()).map(up).collect::<Vec<_>>());
                let down = |k: usize| (if to[k] < from[k] - SAME { to[k] } else if changed(k) { to[k] + OFF } else { from[k] + OFF }, from[k].max(to[k]) + PAST);
                let down = prism(f, g, &lowered, &(0..now.len()).map(down).collect::<Vec<_>>());
                let (add, cut) = if i == 0 { (up, down) } else { (down, up) };
                let goes = face.worked().is_some_and(|s| (s.ways() > 0.0) == (i == 0));
                let half = if goes { Half::Plug } else { Half::Hole };
                let (more, less) = if goes { (-OFF, (s.gap / 2.0).max(0.01)) } else { (0.02, OFF) };
                let (add, cut) = (clip(add, half, more)?, clip(cut, half, less)?);
                let some = |m: Option<TriMesh>| m.into_iter().collect::<Vec<_>>();
                let (add, cut) = (some(add), some(cut));
                if add.is_empty() && cut.is_empty() {
                    return Ok(self.bare[i].clone());
                }
                Ok(solid::without_pockets(solid::combine(&self.bare[i], &add, &cut)?, &self.bare[i]))
            })
            .collect();
        let [a, b]: [Result<TriMesh, String>; 2] = sides.try_into().map_err(|_| String::new())?;
        let (a, b) = (a?, b?);

        let mut joints: Vec<Joint> = joints.iter().map(|j| Joint { face: 0, ..j.clone() }).collect();
        joints::check_all(&self.whole, &self.tree, std::slice::from_ref(&face), &mut joints, s);
        let shaped = grown(g, |k| next.t[k].abs() > SAME || now[k].abs() > SAME || g.touched[k] || (to[0][k] - self.ends[0][k]).abs() > SAME);
        // Between both parts, a hair into each, wherever they aren't as they were cut.
        // Along the wall of a pocket that has to reach from the old floor to the new one.
        let gap = face.worked().map_or(s.gap, |k| s.gap.max(k.form.gap));
        let wall = |k: usize| face.worked().is_some() && self.rim[k] < gap + 2.0 * g.step;
        let room = |k: usize| {
            let (a, b) = (to[0][k], to[1][k]);
            let (a, b) = if wall(k) { (a.min(self.cap[k]), b.max(self.cap[k] + gap)) } else { (a, b) };
            (a - 1.5 * CLEAR, b + 1.5 * CLEAR)
        };
        let sheet = prism(f, g, &shaped, &(0..now.len()).map(room).collect::<Vec<_>>());
        let sheet = clip(sheet, Half::Hole, 0.02)?;

        let pieces = Pieces { parts: vec![a, b], positive: vec![false, true], faces: vec![face.clone()], ..Pieces::default() };
        let mut built = joints::build(&pieces, &joints, s);
        if !built.keyed {
            return Err("The keys could not be built like this.".into());
        }
        for m in &built.parts {
            if !m.health().closed() || m.volume() <= 0.0 {
                return Err("The parts could not be built like this.".into());
            }
        }
        let keys = joints.iter().filter(|j| j.problem.is_none()).map(|j| joints::preview(&face, j, s)).collect();
        let seam = Seam { keys: std::mem::take(&mut built.seams[0].keys), sheet, ..self.old.clone() };
        if !next.shaped() && !g.touched.contains(&true) {
            face.relief = None;
        }
        let [a, b]: [TriMesh; 2] = built.parts.try_into().map_err(|_| String::new())?;
        Ok(Shaped { parts: [a, b], seam, contact: Contact { face, joints, settings: s.clone(), id: self.contact.id }, keys, pins: built.pins })
    }

    /// How far the pocket may go. None where there is no pocket.
    pub fn limits(&self) -> Option<Limits> {
        Limits::new(&self.contact.face, &self.whole, &self.tree)
    }

    /// With the recess along a curved seam made a pocket that can be changed, where that is so.
    pub fn worked(self, others: &[&Seam]) -> Bench {
        let Some(s) = self.contact.face.sunk.as_ref().filter(|s| s.raw()) else { return self };
        self.walled(&s.form, &self.start.t, others).map_or_else(|_| None, |b| Some(b.0)).unwrap_or(self)
    }

    /// The same joint with its pocket changed, and what was shaped on its floor carried
    /// over. `others` as in `open`.
    pub fn walled(&self, form: &Form, t: &[f64], others: &[&Seam]) -> Result<(Bench, Vec<f64>), String> {
        const SORRY: &str = "The pocket could not be made like this.";
        let s = &self.contact.settings;
        // Both parts with an even floor and no keys, as they were first cut.
        let first = self.build(&vec![0.0; t.len()], &[], s)?;
        let left = first.contact.face.relief.as_ref().map_or((0.0, 0.0), |r| r.t.iter().fold((0.0f64, 0.0f64), |a, t| (a.0.min(*t), a.1.max(*t))));
        // Heights here are along the normal, there along the way the pocket goes.
        let [a, b] = &first.parts;
        let sink = self.contact.face.sunk.as_ref().map_or(1.0, |s| s.ways());
        let left = if sink > 0.0 { left } else { (-left.1, -left.0) };
        let face = CutFace { relief: None, ..self.contact.face.clone() };
        let (face, a, b) = pocket::walled(&face, [a, b], &self.whole, form, left).ok_or(SORRY)?;
        let contact = Contact { face: face.clone(), joints: vec![], settings: s.clone(), id: self.contact.id };
        let seam = Seam { keys: vec![], sheet: None, bridge: face.fill.clone().ok_or(SORRY)?, mends: self.old.mends.clone(), between: None };
        let next = Bench::open(&a, &b, &contact, &seam, others)?;
        let was = Relief { t: t.to_vec(), ..self.start.clone() };
        let t = (0..next.start.t.len()).map(|k| {
            let p = next.start.node(k);
            if next.free[k] && cap::clearance(p, &self.contact.face.outline) > 0.0 { was.at(p) } else { 0.0 }
        });
        let t = t.collect();
        Ok((next, t))
    }

    /// The nearest spot of the shaped face along a ray, as a point in its plane.
    pub fn hit(&self, t: &[f64], o: DVec3, d: DVec3) -> Option<DVec2> {
        let g = &self.start;
        let f = &self.contact.face.frame;
        let (dn, ho) = (d.dot(f.n), f.height(o));
        if dn.abs() < 1e-9 {
            return None;
        }
        let (lo, hi) = (0..t.len()).filter(|&k| self.on[k]).map(|k| self.height(t, k)).fold((f64::INFINITY, f64::NEG_INFINITY), |a, h| (a.0.min(h), a.1.max(h)));
        let (a, b) = ((lo - 0.01 - ho) / dn, (hi + 0.01 - ho) / dn);
        let (a, b) = (a.min(b).max(0.0), a.max(b));
        let (pa, pb) = (o + d * a, o + d * b);
        let n = ((f.to_2d(pa).distance(f.to_2d(pb)) / g.step).ceil() as usize).clamp(1, 2000);
        let over = |s: f64| {
            let p = pa.lerp(pb, s);
            let q = f.to_2d(p);
            (f.height(p) - g.read(&self.cap, q) - g.read(t, q), q)
        };
        let first = over(0.0).0;
        let mut last = 0.0;
        for i in 1..=n {
            let s = i as f64 / n as f64;
            if over(s).0 * first <= 0.0 {
                let (mut x, mut y) = (last, s);
                for _ in 0..20 {
                    let m = (x + y) / 2.0;
                    if over(m).0 * first <= 0.0 { y = m } else { x = m }
                }
                let q = over(y).1;
                return (cap::clearance(q, &self.contact.face.outline) > 0.0).then_some(q);
            }
            last = s;
        }
        None
    }
}

fn cells(g: &Relief) -> impl Iterator<Item = usize> + '_ {
    (0..g.nx * g.ny).filter(|k| k % g.nx + 1 < g.nx && k / g.nx + 1 < g.ny)
}

fn corners(g: &Relief, c: usize) -> [usize; 4] {
    [c, c + 1, c + g.nx + 1, c + g.nx]
}

/// Fills in what wasn't measured, evenly from what lies round it.
fn diffuse(g: &Relief, h: &mut [f64]) {
    let mut open: Vec<usize> = (0..h.len()).filter(|&k| h[k].is_nan()).collect();
    if open.len() == h.len() {
        h.fill(0.0);
        return;
    }
    let near = |k: usize| {
        let (x, y) = (k % g.nx, k / g.nx);
        [(x > 0).then(|| k - 1), (x + 1 < g.nx).then(|| k + 1), (y > 0).then(|| k - g.nx), (y + 1 < g.ny).then(|| k + g.nx)].into_iter().flatten()
    };
    let all = open.clone();
    while !open.is_empty() {
        let got: Vec<(usize, f64)> = open
            .iter()
            .filter_map(|&k| {
                let l: Vec<f64> = near(k).map(|j| h[j]).filter(|h| !h.is_nan()).collect();
                (!l.is_empty()).then(|| (k, l.iter().sum::<f64>() / l.len() as f64))
            })
            .collect();
        got.iter().for_each(|&(k, v)| h[k] = v);
        open.retain(|&k| h[k].is_nan());
    }
    for _ in 0..60 {
        for &k in &all {
            let (s, n) = near(k).fold((0.0, 0.0), |a, j| (a.0 + h[j], a.1 + 1.0));
            h[k] = s / n;
        }
    }
}

/// Cells with a corner that `is`, plus some, so that none touch at a corner alone.
fn grown(g: &Relief, is: impl Fn(usize) -> bool) -> Vec<usize> {
    let mut on = vec![false; g.nx * g.ny];
    cells(g).for_each(|c| on[c] = corners(g, c).iter().any(|&k| is(k)));
    loop {
        let more: Vec<usize> = cells(g)
            .filter(|&c| c % g.nx + 2 < g.nx && c / g.nx + 2 < g.ny)
            .flat_map(|c| {
                let [a, b, d, e] = corners(g, c);
                match [on[a], on[b], on[d], on[e]] {
                    [true, false, true, false] => vec![b],
                    [false, true, false, true] => vec![a],
                    _ => vec![],
                }
            })
            .collect();
        if more.is_empty() {
            return cells(g).filter(|&c| on[c]).collect();
        }
        more.into_iter().for_each(|c| on[c] = true);
    }
}

/// Solid between a lower and an upper height over some cells.
fn prism(f: &Frame, g: &Relief, cells: &[usize], h: &[(f64, f64)]) -> Option<TriMesh> {
    if cells.is_empty() {
        return None;
    }
    let mut m = TriMesh::default();
    let mut ids: HashMap<usize, u32> = HashMap::new();
    let mut edges: HashSet<(u32, u32)> = HashSet::new();
    let mut tris: Vec<[u32; 3]> = Vec::with_capacity(cells.len() * 2);
    for &c in cells {
        let [p, q, r, s] = corners(g, c).map(|k| {
            *ids.entry(k).or_insert_with(|| {
                m.v.extend([f.at(g.node(k), h[k].0), f.at(g.node(k), h[k].1)]);
                m.v.len() as u32 / 2 - 1
            })
        });
        for t in [[p, q, r], [p, r, s]] {
            edges.extend((0..3).map(|i| (t[i], t[(i + 1) % 3])));
            tris.push(t);
        }
    }
    let (lo, hi) = (|k: u32| 2 * k, |k: u32| 2 * k + 1);
    for [a, b, c] in tris {
        m.t.extend([[lo(a), lo(c), lo(b)], [hi(a), hi(b), hi(c)]]);
    }
    let mut rim: Vec<(u32, u32)> = edges.iter().filter(|(a, b)| !edges.contains(&(*b, *a))).copied().collect();
    rim.sort_unstable();
    for (a, b) in rim {
        m.t.extend([[lo(a), lo(b), hi(b)], [lo(a), hi(b), hi(a)]]);
    }
    Some(m)
}

/// A solid with the outline of a key, from a surface to a flat end above or below it.
fn column(f: &Frame, j: &Joint, o: &[DVec2], step: f64, surface: impl Fn(DVec2) -> f64, end: f64) -> TriMesh {
    let turn = DVec2::from_angle(j.angle);
    let o = joints::dense(o, step);
    let n = o.len() as u32;
    let rings = ((o.iter().map(|p| p.length()).fold(0.0, f64::max) / step).ceil() as u32).clamp(1, 24);
    let spot = |r: u32, i: u32| j.at + turn.rotate(o[i as usize] * r as f64 / rings as f64);
    let mut m = TriMesh::default();
    let foot = surface(j.at);
    m.v.push(f.at(j.at, foot));
    let up = end > foot;
    let mut reach = end;
    for r in 1..=rings {
        for i in 0..n {
            let h = surface(spot(r, i));
            reach = if up { reach.max(h + 0.05) } else { reach.min(h - 0.05) };
            m.v.push(f.at(spot(r, i), h));
        }
    }
    let id = |r: u32, i: u32| if r == 0 { 0 } else { 1 + (r - 1) * n + i % n };
    let top = m.v.len() as u32;
    m.v.push(f.at(j.at, reach));
    m.v.extend((0..n).map(|i| f.at(spot(rings, i), reach)));
    for i in 0..n {
        let k = (i + 1) % n;
        m.t.push([0, id(1, k), id(1, i)]);
        for r in 1..rings {
            m.t.extend([[id(r, i), id(r, k), id(r + 1, k)], [id(r, i), id(r + 1, k), id(r + 1, i)]]);
        }
        m.t.extend([[id(rings, i), id(rings, k), top + 1 + k], [id(rings, i), top + 1 + k, top + 1 + i]]);
        m.t.push([top, top + 1 + i, top + 1 + k]);
    }
    if !up {
        m.flip();
    }
    m
}
