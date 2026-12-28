//! Finds the spikes and flecks a cut leaves on its parts, too thin to print, and gets rid of them.
//!
//! Where a seam runs into a corner at a flat angle, or crosses a groove, a sliver of the model can
//! stay on the wrong side: a spike that breaks off, or a fleck the printer leaves out. Along the
//! edge of the cut both parts are filled with small cells. What a ball as thick as the thinnest
//! wall can't reach from inside a part, though it could in the whole model, is a chip. It goes to
//! the part next to it if it gets sturdy there and doesn't hold it, and is taken off if not. What
//! is thin in the model itself stays as it is.

use crate::bvh::Bvh;
use crate::cut::Pieces;
use crate::mesh::TriMesh;
use crate::solid::{combine, common};
use glam::{DMat4, DVec3, DVec4, IVec3};
use rayon::prelude::*;
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};

/// Cells to the thinnest wall.
const FINE: f64 = 4.0;
/// How far from the edge of the cut chips are looked for, as a multiple of the thinnest wall.
const WIDE: f64 = 9.0;
/// How far a chip sticks out of what prints, as a multiple of the thinnest wall. A plain sharp
/// edge does so a little.
const OUT: f64 = 1.0;
/// Cells within this distance of a spot with room for the ball are still part of what prints.
const ROUND: u32 = 26;
/// The model may not have more cells to look at than this, or they get larger.
const MOST: usize = 24_000_000;
/// Share of a chip that has to get sturdy on the other part.
const HOLDS: f64 = 0.6;
/// Share of it that may be in the way there.
const CATCHES: f64 = 0.02;
/// Edge of the largest cube that may just be taken off, as a multiple of the thinnest wall.
const GONE: f64 = 2.6;
/// Blocks of cells.
const B: i32 = 16;
const CELLS: usize = (B * B * B) as usize;

/// A chip that was dealt with.
#[derive(Clone, Debug)]
pub struct Chip {
    pub part: usize,
    /// Where it went. `None` when it was taken off.
    pub to: Option<usize>,
    pub at: DVec3,
    /// Volume in cubic millimeters, and how far it stuck out.
    pub size: f64,
    pub out: f64,
    /// How far its cells reach from `at`.
    reach: f64,
    /// The cut face it lay at.
    face: Option<usize>,
}

/// Cells near the edge of a cut.
struct Grid {
    h: f64,
    o: DVec3,
    index: HashMap<IVec3, u32>,
    blocks: Vec<IVec3>,
}

impl Grid {
    fn new(near: &[DVec3], reach: f64, h: f64) -> Option<Grid> {
        // An odd shift, so cells don't lie right on the faces of modeled shapes.
        let o = DVec3::new(0.137, 0.219, 0.171) * h;
        let s = h * B as f64;
        let on: HashSet<IVec3> = near
            .par_iter()
            .fold(HashSet::new, |mut on, p| {
                let (lo, hi) = (((*p - o - reach) / s).floor().as_ivec3(), ((*p - o + reach) / s).floor().as_ivec3());
                for x in lo.x..=hi.x {
                    for y in lo.y..=hi.y {
                        (lo.z..=hi.z).for_each(|z| {
                            on.insert(IVec3::new(x, y, z));
                        });
                    }
                }
                on
            })
            .reduce(HashSet::new, |mut a, b| {
                a.extend(b);
                a
            });
        if on.len() * CELLS > MOST {
            return None;
        }
        let mut blocks: Vec<IVec3> = on.into_iter().collect();
        blocks.sort_unstable_by_key(|b| b.to_array());
        let index = blocks.iter().enumerate().map(|(i, b)| (*b, i as u32)).collect();
        Some(Grid { h, o, index, blocks })
    }
    fn len(&self) -> usize {
        self.blocks.len() * CELLS
    }
    fn at(&self, c: IVec3) -> DVec3 {
        self.o + (c.as_dvec3() + 0.5) * self.h
    }
    fn cell(&self, i: usize) -> IVec3 {
        let k = (i % CELLS) as i32;
        self.blocks[i / CELLS] * B + IVec3::new(k / (B * B), k / B % B, k % B)
    }
    fn find(&self, c: IVec3) -> Option<usize> {
        let b = c.div_euclid(IVec3::splat(B));
        let k = c - b * B;
        self.index.get(&b).map(|i| *i as usize * CELLS + ((k.x * B + k.y) * B + k.z) as usize)
    }
    /// The cell next to one, which is nearly always in the same block.
    fn next(&self, i: usize, d: IVec3) -> Option<usize> {
        let k = (i % CELLS) as i32;
        let c = IVec3::new(k / (B * B), k / B % B, k % B) + d;
        if c.min_element() >= 0 && c.max_element() < B {
            return Some(i - k as usize + ((c.x * B + c.y) * B + c.z) as usize);
        }
        self.find(self.blocks[i / CELLS] * B + c)
    }
    /// Which cells lie inside a solid.
    fn inside(&self, m: &TriMesh, tree: &Bvh) -> Vec<bool> {
        // Blocks over each other share their rays.
        let mut out = vec![false; self.len()];
        let low = m.bounds().min.z - 1.0;
        let mut stacks: Vec<Vec<(usize, &mut [bool])>> = Vec::new();
        for (i, c) in out.chunks_mut(CELLS).enumerate() {
            if i == 0 || self.blocks[i].truncate() != self.blocks[i - 1].truncate() {
                stacks.push(Vec::new());
            }
            stacks.last_mut().unwrap().push((i, c));
        }
        stacks.par_iter_mut().for_each(|stack| {
            for xy in 0..(B * B) as usize {
                let c = self.at(self.cell(stack[0].0 * CELLS + xy * B as usize));
                let hits = tree.hits(m, DVec3::new(c.x, c.y, low), DVec3::Z);
                let (mut k, mut n) = (0, 0);
                for (i, cells) in stack.iter_mut() {
                    let z = self.at(self.blocks[*i] * B).z - low;
                    for j in 0..B as usize {
                        while k < hits.len() && hits[k].0 < z + j as f64 * self.h {
                            n += if hits[k].1 { 1 } else { -1 };
                            k += 1;
                        }
                        cells[xy * B as usize + j] = n > 0;
                    }
                }
            }
        });
        out
    }
    /// Which cells some triangles run through.
    fn touched(&self, m: &TriMesh, tris: &[usize]) -> Vec<bool> {
        let cells: Vec<Vec<usize>> = tris
            .par_iter()
            .map(|&t| {
                let [a, b, c] = m.tri(t);
                let n = (a.distance(b).max(b.distance(c)).max(c.distance(a)) / self.h * 1.5).ceil().max(1.0) as usize;
                let mut l: Vec<usize> = (0..=n)
                    .flat_map(|i| (0..=n - i).map(move |k| (i as f64 / n as f64, k as f64 / n as f64)))
                    .filter_map(|(u, v)| self.find(((a + (b - a) * u + (c - a) * v - self.o) / self.h).floor().as_ivec3()))
                    .collect();
                l.sort_unstable();
                l.dedup();
                l
            })
            .collect();
        let mut out = vec![false; self.len()];
        cells.iter().flatten().for_each(|&i| out[i] = true);
        out
    }
    /// How far each cell of a solid is from a spot in it with room all round, in tenths of cells
    /// and up to `far`. Outside it is zero. Cells its surface runs through count too, or films
    /// thinner than a cell would go unseen.
    fn thin(&self, inside: &[bool], touched: &[bool], far: u32) -> Vec<u32> {
        let ways = ways();
        let core: Vec<bool> = (0..inside.len())
            .into_par_iter()
            .map(|i| inside[i] && ways.iter().all(|(d, _)| self.next(i, *d).is_none_or(|k| inside[k])))
            .collect();
        let mut left: Vec<u32> = (0..inside.len()).into_par_iter().map(|i| if (inside[i] || touched[i]) && !core[i] { far } else { 0 }).collect();
        let first: Vec<(u32, u32)> = (0..inside.len())
            .into_par_iter()
            .filter(|&i| left[i] > 0)
            // What goes on past the last cell isn't known to be thin.
            .filter_map(|i| ways.iter().filter(|(d, _)| self.next(i, *d).is_none_or(|k| core[k])).map(|w| w.1).min().map(|w| (w, i as u32)))
            .collect();
        let mut heap: BinaryHeap<Reverse<(u32, u32)>> = first.into_iter().map(Reverse).collect();
        heap.iter().for_each(|Reverse((w, i))| left[*i as usize] = *w);
        while let Some(Reverse((w, i))) = heap.pop() {
            if left[i as usize] < w {
                continue;
            }
            for (d, step) in &ways {
                if let Some(k) = self.next(i as usize, *d).filter(|&k| left[k] > w + step) {
                    left[k] = w + step;
                    heap.push(Reverse((w + step, k as u32)));
                }
            }
        }
        left
    }
}

/// The 26 cells round one, and how far off they are in tenths.
fn ways() -> Vec<(IVec3, u32)> {
    let one = -1..=1;
    one.clone()
        .flat_map(|x| one.clone().flat_map(move |y| (-1..=1).map(move |z| IVec3::new(x, y, z))))
        .filter(|d| *d != IVec3::ZERO)
        .map(|d| (d, [10, 14, 17][(d.length_squared() - 1) as usize]))
        .collect()
}

/// Spots along the edges between the surface a part had and what the cut gave it and along the
/// sharp edges of the cut itself, and the triangles the cut gave it.
fn rim(part: &TriMesh, m: &TriMesh, tree: &Bvh, step: f64) -> (Vec<DVec3>, Vec<usize>) {
    let new: Vec<bool> = (0..part.t.len()).into_par_iter().map(|t| !tree.within(m, part.centroid(t), 1e-6)).collect();
    let nb = part.neighbors();
    let mut out = Vec::new();
    for t in (0..part.t.len()).filter(|&t| new[t]) {
        for k in 0..3 {
            let o = nb[t][k] as usize;
            if o < part.t.len() && new[o] && (o < t || part.normal(t).dot(part.normal(o)) > 0.8) {
                continue;
            }
            let (a, b) = (part.v[part.t[t][k] as usize], part.v[part.t[t][(k + 1) % 3] as usize]);
            let n = (a.distance(b) / step).ceil().max(1.0) as usize;
            out.extend((0..n).map(|i| a.lerp(b, i as f64 / n as f64)));
        }
    }
    (out, (0..part.t.len()).filter(|&t| new[t]).collect())
}

/// Takes the chips off all parts of a cut. `m` is the model before it, `least` the thinnest wall
/// that prints. Solids that close the gaps again when parts are joined go to `Pieces::mends`.
pub fn clear(p: &mut Pieces, m: &TriMesh, tree: &Bvh, least: f64) -> Vec<Chip> {
    let mut done = Vec::new();
    // Taking one off can leave a smaller one beside it.
    for _ in 0..3 {
        let got = once(p, m, tree, least, &done);
        if got.is_empty() {
            break;
        }
        done.extend(got);
    }
    done
}

struct Found {
    part: usize,
    cells: Vec<usize>,
    out: u32,
}

/// The chips of each part. Those close together are one, since a film may show in dots only.
fn find(g: &Grid, thin: &[Vec<u32>], whole: &[u32], out: f64) -> Vec<Found> {
    let limit = (out / g.h * 10.0) as u32 + 10;
    let mut all = Vec::new();
    for (part, thin) in thin.iter().enumerate() {
        let on = |i: usize| thin[i] > ROUND && whole[i] <= ROUND;
        let start: Vec<usize> = (0..thin.len()).into_par_iter().filter(|&i| thin[i] > limit && on(i)).collect();
        all.extend(groups(g, start, on).into_iter().map(|cells| {
            let out = cells.iter().map(|&c| thin[c]).max().unwrap();
            Found { part, cells, out }
        }));
    }
    all
}

/// Cells that lie together, from each of `start`.
fn groups(g: &Grid, start: Vec<usize>, on: impl Fn(usize) -> bool) -> Vec<Vec<usize>> {
    let near = ball(3);
    let mut seen: HashSet<usize> = HashSet::new();
    let mut out = Vec::new();
    for i in start {
        if !seen.insert(i) {
            continue;
        }
        let (mut cells, mut k) = (vec![i], 0);
        while k < cells.len() {
            for d in &near {
                if let Some(n) = g.next(cells[k], *d).filter(|&n| on(n)) {
                    if seen.insert(n) {
                        cells.push(n);
                    }
                }
            }
            k += 1;
        }
        out.push(cells);
    }
    out
}

fn ball(r: i32) -> Vec<IVec3> {
    let one = -r..=r;
    one.clone()
        .flat_map(|x| one.clone().flat_map(move |y| (-r..=r).map(move |z| IVec3::new(x, y, z))))
        .filter(|d| d.length_squared() <= r * r)
        .collect()
}

fn once(p: &mut Pieces, m: &TriMesh, tree: &Bvh, least: f64, last: &[Chip]) -> Vec<Chip> {
    let trees: Vec<Bvh> = p.parts.par_iter().map(Bvh::new).collect();
    let rims: Vec<(Vec<DVec3>, Vec<usize>)> = p.parts.par_iter().map(|q| rim(q, m, tree, least)).collect();
    // Later rounds only look round what was changed.
    let close = |p: &DVec3| last.is_empty() || last.iter().any(|c| p.distance(c.at) < c.reach + least * 4.0);
    let along: Vec<DVec3> = rims.iter().flat_map(|r| &r.0).copied().filter(close).collect();
    let mut h = least / FINE;
    let g = loop {
        if let Some(g) = Grid::new(&along, least * WIDE, h) {
            break g;
        }
        h *= 1.3;
        if h > least * 0.6 {
            return Vec::new();
        }
    };
    let inside: Vec<Vec<bool>> = p.parts.iter().zip(&trees).map(|(q, t)| g.inside(q, t)).collect();
    let touched: Vec<Vec<bool>> = p.parts.iter().zip(&rims).map(|(q, r)| g.touched(q, &r.1)).collect();
    let any = |l: &[Vec<bool>]| -> Vec<bool> { (0..g.len()).into_par_iter().map(|i| l.iter().any(|l| l[i])).collect() };
    let whole = g.thin(&any(&inside), &any(&touched), ROUND + 1);
    let far = (WIDE * FINE * 60.0) as u32;
    let thin: Vec<Vec<u32>> = inside.iter().zip(&touched).map(|(i, t)| g.thin(i, t, far)).collect();
    // One of these per chip: the plain block it is cut off with, and who gets it.
    struct Cut {
        chip: Chip,
        block: TriMesh,
        wide: TriMesh,
    }
    let mut cuts: Vec<Cut> = Vec::new();
    // What was changed in this round, so nothing is worked on twice.
    let mut busy: HashSet<usize> = HashSet::new();
    let ways = ways();
    // As far as `ROUND` goes.
    let near: Vec<IVec3> = ball(3).into_iter().filter(|d| d.length_squared() * 100 <= (ROUND * ROUND) as i32).collect();
    for f in find(&g, &thin, &whole, least * OUT) {
        let own: Vec<usize> = f.cells.iter().copied().filter(|&c| inside[f.part][c]).collect();
        let size = own.len() as f64 * h.powi(3);
        let at: Vec<DVec3> = f.cells.iter().map(|&c| g.at(g.cell(c))).collect();
        let shapes = Block::all(&g, &f, &inside[f.part], &thin[f.part], (least * OUT / h * 10.0) as u32 + 10);
        if shapes.is_empty() {
            continue;
        }
        let holds = |p: DVec3, more: f64| shapes.iter().any(|s| s.holds(p, more));
        let room: HashSet<usize> = shapes.iter().flat_map(|s| s.cells(&g, h * 2.0)).collect();
        if room.iter().any(|c| busy.contains(c)) {
            continue;
        }
        let (Some(block), Some(wide)) = (Block::joined(&shapes, 0.0), Block::joined(&shapes, h * 0.05)) else { continue };
        // Who it lies against most.
        let to = (0..p.parts.len()).filter(|&k| k != f.part).map(|k| (room.iter().filter(|&&c| inside[k][c]).count(), k)).max().filter(|o| o.0 > 0).map(|o| o.1);
        let face = to.and_then(|to| p.faces.iter().position(|q| (q.a, q.b) == (f.part, to) || (q.b, q.a) == (f.part, to)));
        let lone = (0..p.parts.len()).all(|k| k == f.part || Some(k) == to || room.iter().all(|&c| !inside[k][c]));
        // It may go to its neighbor if it gets sturdy there and lets the part out.
        let goes = to.zip(face).filter(|_| lone && !own.is_empty()).filter(|&(to, face)| {
            let q = &p.faces[face];
            let way = if q.a == f.part { -q.frame.n } else { q.frame.n };
            let taken: HashSet<usize> = room.iter().copied().filter(|&c| holds(g.at(g.cell(c)), 0.0)).collect();
            let is = |c: usize| inside[to][c] || taken.contains(&c) && inside[f.part][c];
            let core = |c: usize| is(c) && ways.iter().all(|(d, _)| g.next(c, *d).is_none_or(is));
            let sturdy = own.par_iter().filter(|&&c| near.iter().any(|d| g.next(c, *d).is_some_and(core))).count();
            if (sturdy as f64) < own.len() as f64 * HOLDS {
                return false;
            }
            let q = &p.parts[f.part];
            let caught = own.par_iter().filter(|&&c| {
                let at = g.at(g.cell(c));
                trees[f.part].hits(q, at, -way).iter().any(|x| x.0 > h * 2.0 && !holds(at - way * x.0, h))
            });
            caught.count() as f64 <= own.len() as f64 * CATCHES
        });
        let mid = at.iter().sum::<DVec3>() / at.len() as f64;
        let reach = at.iter().map(|p| p.distance(mid)).fold(0.0, f64::max);
        let chip = Chip { part: f.part, to: goes.map(|g| g.0), at: mid, reach, size, out: f.out as f64 / 10.0 * h, face };
        // Taking off much of the model would show more than a spike does.
        if goes.is_none() && size > (least * GONE).powi(3) {
            continue;
        }
        busy.extend(room);
        cuts.push(Cut { chip, block, wide });
    }
    if cuts.is_empty() {
        return Vec::new();
    }
    // All of them in one go per part. What a part gets is cut from the model, so it ends in the
    // surface the model has there.
    let all = |l: &mut dyn Iterator<Item = &TriMesh>| {
        let mut out = TriMesh::default();
        l.for_each(|m| out.append(m));
        out
    };
    let changed = |k: usize| {
        let less = all(&mut cuts.iter().filter(|c| c.chip.part == k).map(|c| &c.block));
        let more = all(&mut cuts.iter().filter(|c| c.chip.to == Some(k)).map(|c| &c.block));
        if less.t.is_empty() && more.t.is_empty() {
            return Some(p.parts[k].clone());
        }
        let more = if more.t.is_empty() { vec![] } else { vec![common(&more, m).ok()?] };
        let less = if less.t.is_empty() { vec![] } else { vec![less] };
        let q = without_crumbs(combine(&p.parts[k], &more, &less).ok()?, &p.parts[k], (least * GONE).powi(3));
        (q.health().closed() && q.volume() > p.parts[k].volume() * 0.5).then_some(q)
    };
    let mend = |f: usize| {
        let l = all(&mut cuts.iter().filter(|c| c.chip.face == Some(f)).map(|c| &c.wide));
        (!l.t.is_empty()).then(|| common(&l, m).ok()).flatten().map(|l| (f, l))
    };
    let (done, mends) = rayon::join(
        || (0..p.parts.len()).into_par_iter().map(changed).collect::<Option<Vec<TriMesh>>>(),
        || (0..p.faces.len()).into_par_iter().filter_map(mend).collect::<Vec<_>>(),
    );
    let Some(done) = done else { return Vec::new() };
    p.parts = done;
    p.mends.extend(mends);
    cuts.into_iter().map(|c| c.chip).collect()
}

/// The solid without loose bits up to a volume, if `was` had fewer of them.
fn without_crumbs(m: TriMesh, was: &TriMesh, most: f64) -> TriMesh {
    let bits = |m: &TriMesh| {
        let (of, count) = m.shells(&m.neighbors());
        let mut size = vec![0.0; count];
        for (t, k) in of.iter().enumerate() {
            let [a, b, c] = m.tri(t);
            size[*k as usize] += a.dot(b.cross(c)) / 6.0;
        }
        (of, size)
    };
    let small = |v: f64| v > 0.0 && v < most;
    let (of, size) = bits(&m);
    // Bits the model has of its own keep their volume.
    let own: Vec<f64> = bits(was).1.into_iter().filter(|v| small(*v)).collect();
    let crumb: Vec<bool> = size.iter().map(|v| small(*v) && own.iter().all(|o| (o - v).abs() > o * 1e-6)).collect();
    if !crumb.contains(&true) {
        return m;
    }
    m.subset((0..m.t.len()).filter(|&t| !crumb[of[t] as usize]))
}

/// How spots spread, as what it does to a direction. Again and again it turns any direction to the
/// one they reach furthest in.
fn spread(at: &[DVec3]) -> impl Fn(DVec3) -> DVec3 {
    let mid = at.iter().sum::<DVec3>() / at.len() as f64;
    let mut c = [[0.0; 3]; 3];
    for p in at {
        let d = (*p - mid).to_array();
        (0..9).for_each(|i| c[i / 3][i % 3] += d[i / 3] * d[i % 3]);
    }
    move |x: DVec3| DVec3::from_array(c.map(|r| DVec3::from_array(r).dot(x)))
}

fn longest(at: &[DVec3]) -> DVec3 {
    let mul = spread(at);
    (0..60).fold(DVec3::new(0.61, 0.53, 0.59), |x, _| mul(x).try_normalize().unwrap_or(x))
}

/// The direction from some spots to others in which a flat face parts them best (logistic
/// regression, a few steps of Newton's method).
fn between(a: &[DVec3], b: &[DVec3]) -> Option<DVec3> {
    if a.is_empty() || b.is_empty() {
        return None;
    }
    let mid = a.iter().sum::<DVec3>() / a.len() as f64;
    let size = b.iter().map(|p| p.distance(mid)).fold(0.0, f64::max).max(1e-9);
    let (more, less) = (0.5 / a.len() as f64, 0.5 / b.len() as f64);
    let spots: Vec<(DVec4, f64, f64)> = a.iter().map(|p| (*p, 0.0, more)).chain(b.iter().map(|p| (*p, 1.0, less))).map(|(p, y, w)| (((p - mid) / size).extend(1.0), y, w)).collect();
    let mut x = DVec4::ZERO;
    for _ in 0..12 {
        // The small share of `x` itself keeps it finite where the two can be parted cleanly.
        let (mut up, mut bend) = (x * 1e-4, DMat4::from_diagonal(DVec4::splat(1e-4)));
        for (p, y, w) in &spots {
            let e = 1.0 / (1.0 + (-x.dot(*p)).exp());
            up += *p * (w * (e - y));
            bend += DMat4::from_cols(*p * p.x, *p * p.y, *p * p.z, *p * p.w) * (w * e * (1.0 - e));
        }
        let step = bend.inverse() * up;
        if !step.is_finite() {
            break;
        }
        x -= step.clamp_length_max(20.0);
    }
    x.truncate().try_normalize()
}

/// A plain block round some cells: flat sides, all of them along or halfway between three
/// directions that follow the cells.
struct Block {
    sides: Vec<(DVec3, f64)>,
}

impl Block {
    /// The blocks to take a chip off with. Each may hardly take anything sturdy along. Where one
    /// round all of it would, as along an edge that runs out thin round a bend, only the tips that
    /// stick out furthest go. An even edge stays, and so does one that sticks out little and can't
    /// be taken off whole: cutting that up would leave a ragged one.
    fn all(g: &Grid, f: &Found, inside: &[bool], thin: &[u32], limit: u32) -> Vec<Block> {
        /// Sturdy cells that may go along, for each one of the chip.
        const MORE: f64 = 0.35;
        /// Cells a piece of a divided one has at least.
        const LEAST: usize = 40;
        /// How many cells wider a block is than the chip.
        const WIDER: [f64; 3] = [1.5, 2.2, 3.0];
        /// How far a thin edge may stick out and still stay, against where a chip begins.
        const EVEN: f64 = 2.5;
        let even = f.out as f64 <= limit as f64 * EVEN;
        let mut out = Vec::new();
        let mut todo = vec![(f.cells.clone(), limit, 0)];
        while let Some((cells, limit, halves)) = todo.pop() {
            // Wide of the chip is best, so no film stays outside, but not everywhere possible.
            let (block, own, also) = WIDER
                .into_iter()
                .map(|wide| {
                    let mut block = Block::over(g, &cells, inside, thin, wide);
                    let (own, also) = block.fit(g, &cells, inside, thin);
                    (block, own, also)
                })
                .max_by_key(|b| b.1 as i64 - b.2 as i64 * 2)
                .unwrap();
            if own * 2 > cells.len() && also as f64 <= own as f64 * MORE + 12.0 {
                out.push(block);
                continue;
            }
            // It hardly sticks out and lies along the edge, so it is better left whole.
            if even {
                continue;
            }
            // Halves of a bent one can be plain.
            if cells.len() >= LEAST * 2 && halves < 3 {
                let long = longest(&cells.iter().map(|&c| g.at(g.cell(c))).collect::<Vec<_>>());
                let mut cells = cells;
                cells.sort_by(|a, b| g.at(g.cell(*a)).dot(long).total_cmp(&g.at(g.cell(*b)).dot(long)));
                let rest = cells.split_off(cells.len() / 2);
                todo.extend([(cells, limit, halves + 1), (rest, limit, halves + 1)]);
                continue;
            }
            let on: HashSet<usize> = cells.iter().copied().filter(|&c| thin[c] > limit).collect();
            if on.len() < cells.len() {
                let mut start: Vec<usize> = on.iter().copied().collect();
                start.sort_unstable();
                todo.extend(groups(g, start, |c| on.contains(&c)).into_iter().filter(|l| l.len() > 3).map(|l| (l, limit * 3 / 2, halves)));
            }
        }
        out
    }
    /// Moves the sides in where they take more that is sturdy than of the chip. Returns how many
    /// cells of the chip and how many sturdy ones it then holds.
    fn fit(&mut self, g: &Grid, cells: &[usize], inside: &[bool], thin: &[u32]) -> (usize, usize) {
        let at = |c: usize| g.at(g.cell(c));
        let mut own: Vec<DVec3> = cells.iter().map(|&c| at(c)).filter(|p| self.holds(*p, 0.0)).collect();
        let mut also: Vec<DVec3> = self.cells(g, 0.0).into_iter().filter(|&c| inside[c] && thin[c] <= ROUND).map(at).collect();
        // First where a flat face parts the two best, which may lie at any slant.
        for _ in 0..3 {
            if also.len() * 8 < own.len() {
                break;
            }
            let Some(n) = between(&own, &also) else { break };
            self.sides.push((n, f64::INFINITY));
            let i = self.sides.len() - 1;
            let Some((_, d)) = self.moved(i, &own, &also, g.h) else {
                self.sides.pop();
                break;
            };
            self.sides[i].1 = d;
            own.retain(|p| p.dot(n) <= d);
            also.retain(|p| p.dot(n) <= d);
        }
        for _ in 0..40 {
            // The side and the step that save most.
            let best = (0..self.sides.len())
                .into_par_iter()
                .filter_map(|i| self.moved(i, &own, &also, g.h).map(|(sum, d)| (sum, i, d)))
                .max_by_key(|b| (b.0, b.1));
            let Some((_, i, d)) = best else { break };
            self.sides[i].1 = d;
            let n = self.sides[i].0;
            own.retain(|p| p.dot(n) <= d);
            also.retain(|p| p.dot(n) <= d);
        }
        (own.len(), also.len())
    }
    /// Where one side is best moved to, and what that saves.
    fn moved(&self, i: usize, own: &[DVec3], also: &[DVec3], h: f64) -> Option<(i32, f64)> {
        let (n, d) = self.sides[i];
        let mut l: Vec<(f64, i32)> = own.iter().map(|p| (p.dot(n), -2)).chain(also.iter().map(|p| (p.dot(n), 1))).collect();
        l.sort_by(|a, b| b.0.total_cmp(&a.0));
        let (mut sum, mut best) = (0, (0, d));
        for k in 0..l.len() {
            sum += l[k].1;
            if sum > best.0 && l.get(k + 1).is_some_and(|x| x.0 < l[k].0 - h * 0.05) {
                best = (sum, (l[k].0 + l[k + 1].0) / 2.0);
            }
        }
        (best.0 > 2).then_some(best)
    }
    fn joined(l: &[Block], more: f64) -> Option<TriMesh> {
        let l: Vec<TriMesh> = l.iter().map(|b| b.solid(more)).collect::<Option<_>>()?;
        combine(l.first()?, &l[1..], &[]).ok()
    }
    /// The block for some of a chip's cells. It gets a single flat face across the foot, if hardly
    /// more than the chip lies beyond that: one no wider than the chip leaves corners.
    fn over(g: &Grid, cells: &[usize], inside: &[bool], thin: &[u32], wide: f64) -> Block {
        let ways = ways();
        let at = |c: usize| g.at(g.cell(c));
        let mean = |l: &[usize]| l.iter().map(|&c| at(c)).sum::<DVec3>() / l.len().max(1) as f64;
        let own: HashSet<usize> = cells.iter().copied().collect();
        let mut foot: Vec<usize> = cells.iter().flat_map(|&c| ways.iter().filter_map(move |w| g.next(c, w.0))).filter(|c| inside[*c] && !own.contains(c) && thin[*c] <= ROUND).collect();
        foot.sort_unstable();
        foot.dedup();
        let spots: Vec<DVec3> = cells.iter().map(|&c| at(c)).collect();
        let plain = Block::new(&spots, None, g.h * wide);
        let Some(out) = (mean(cells) - mean(&foot)).try_normalize().filter(|_| !foot.is_empty()) else { return plain };
        let mut up: Vec<f64> = spots.iter().map(|p| p.dot(out)).collect();
        up.sort_by(f64::total_cmp);
        let base = up[up.len() / 20] - g.h * 0.6;
        let mut all: Vec<usize> = cells.iter().copied().filter(|&c| at(c).dot(out) > base).collect();
        let mut seen: HashSet<usize> = all.iter().copied().collect();
        let most = all.len() * 3 / 2 + 12;
        let mut k = 0;
        while k < all.len() && all.len() <= most {
            all.extend(ways.iter().filter_map(|w| g.next(all[k], w.0)).filter(|&c| inside[c] && at(c).dot(out) > base && seen.insert(c)).collect::<Vec<_>>());
            k += 1;
        }
        if all.len() > most {
            return plain;
        }
        Block::new(&all.iter().map(|&c| at(c)).collect::<Vec<_>>(), Some(out), g.h * wide)
    }
    /// The plainest block round some spots, so much wider than those, with a face square to `out`
    /// if there is such.
    fn new(at: &[DVec3], out: Option<DVec3>, wide: f64) -> Block {
        let mul = spread(at);
        // Longest direction first, the others square to it.
        let mut axes: Vec<DVec3> = out.into_iter().collect();
        for start in [DVec3::new(0.61, 0.53, 0.59), DVec3::new(-0.57, 0.62, 0.54), DVec3::new(0.52, -0.63, 0.57)] {
            if axes.len() == 3 {
                break;
            }
            let square = |x: DVec3| axes.iter().fold(x, |x, a| x - *a * a.dot(x));
            let mut x = square(start).normalize_or(start.any_orthonormal_vector());
            for _ in 0..60 {
                x = square(mul(x)).try_normalize().unwrap_or(x);
            }
            axes.push(x);
        }
        axes[2] = axes[0].cross(axes[1]).normalize();
        let sides = ball(1)
            .into_iter()
            .chain(ways().into_iter().map(|w| w.0).filter(|d| d.length_squared() > 1))
            .filter(|d| *d != IVec3::ZERO)
            // One face alone at the foot.
            .filter(|d| out.is_none() || d.x >= 0 || *d == IVec3::NEG_X)
            .map(|d| {
                let n = (axes[0] * d.x as f64 + axes[1] * d.y as f64 + axes[2] * d.z as f64).normalize();
                (n, at.iter().map(|p| p.dot(n)).fold(f64::NEG_INFINITY, f64::max) + if out.is_some() && d == IVec3::NEG_X { 0.0 } else { wide })
            })
            .collect();
        Block { sides }
    }
    fn holds(&self, p: DVec3, more: f64) -> bool {
        self.sides.iter().all(|(n, d)| p.dot(*n) <= d + more)
    }
    fn cells(&self, g: &Grid, more: f64) -> Vec<usize> {
        let Some(m) = self.solid(more) else { return Vec::new() };
        let b = m.bounds();
        let (lo, hi) = (((b.min - g.o) / g.h).floor().as_ivec3(), ((b.max - g.o) / g.h).floor().as_ivec3());
        (lo.x..=hi.x)
            .into_par_iter()
            .flat_map_iter(|x| (lo.y..=hi.y).flat_map(move |y| (lo.z..=hi.z).map(move |z| IVec3::new(x, y, z))))
            .filter(|c| self.holds(g.at(*c), more))
            .filter_map(|c| g.find(c))
            .collect()
    }
    /// The block as a closed solid, all sides moved out by `more`.
    fn solid(&self, more: f64) -> Option<TriMesh> {
        let near = 1e-8;
        let mut v: Vec<DVec3> = Vec::new();
        // Each side a hair further out than the one before, so no four of them meet in one spot,
        // which rounding would tear apart.
        let l: Vec<(DVec3, f64)> = self.sides.iter().enumerate().map(|(i, (n, d))| (*n, d + (i as f64 * 0.618_034).fract() * 1e-3)).collect();
        for i in 0..l.len() {
            for j in 0..i {
                for k in 0..j {
                    let (a, b, c) = (l[i].0, l[j].0, l[k].0);
                    let det = a.dot(b.cross(c));
                    if det.abs() < 1e-3 {
                        continue;
                    }
                    let p = (b.cross(c) * (l[i].1 + more) + c.cross(a) * (l[j].1 + more) + a.cross(b) * (l[k].1 + more)) / det;
                    if l.iter().all(|(n, d)| p.dot(*n) <= d + more + near) && v.iter().all(|q| q.distance(p) > near * 100.0) {
                        v.push(p);
                    }
                }
            }
        }
        let mut t = Vec::new();
        for (n, d) in &l {
            let mut on: Vec<u32> = (0..v.len() as u32).filter(|&i| (v[i as usize].dot(*n) - d - more).abs() < near * 200.0).collect();
            if on.len() < 3 {
                continue;
            }
            let mid = on.iter().map(|&i| v[i as usize]).sum::<DVec3>() / on.len() as f64;
            let (x, y) = n.any_orthonormal_pair();
            // `x`, `y` and `n` have to turn the right way round.
            let y = if x.cross(y).dot(*n) > 0.0 { y } else { -y };
            on.sort_by(|a, b| {
                let turn = |i: u32| (v[i as usize] - mid).dot(y).atan2((v[i as usize] - mid).dot(x));
                turn(*a).total_cmp(&turn(*b))
            });
            t.extend((1..on.len() - 1).map(|i| [on[0], on[i], on[i + 1]]));
        }
        let m = TriMesh { v, t };
        (m.health().closed() && m.volume() > 0.0).then_some(m)
    }
}
