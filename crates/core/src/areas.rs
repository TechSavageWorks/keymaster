//! What belongs together on a surface, read from how it folds: a tree from small patches up to
//! the whole model, in which arms, plates, ears and hair are branches of their own.
//!
//! A single triangle says nothing: on a fine sculpt every fold is spread over many edges that
//! hardly bend. So the surface is divided into patches of one size first, with their borders in
//! the folds, and everything is measured between those. The same numbers then work for a robot
//! made of boxes and for a scanned figure.

use crate::mesh::{TriMesh, NONE};
use crate::select::Surface;
use crate::shells::tolerance;
use glam::DVec3;
use rayon::prelude::*;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::sync::Arc;

/// About how many patches a model is divided into.
const PATCHES: f64 = 14_000.0;
/// How far directions are evened out first, in patches, so the grain of a scan is not a fold.
const EVEN: f64 = 0.35;
/// Up to what share of a patch a triangle still counts as grain in full.
const GRAIN: f64 = 0.11;
/// How much way a full turn inward is worth, in patches, when looking for the nearest patch.
const FOLD_WAY: f64 = 1.5;
/// Folds slighter than this, in radians, count as smooth; sharper than `DEEP` they are all alike.
const SLIGHT: f64 = 0.12;
const DEEP: f64 = 1.3;
/// Where the surface bends more than this between two triangles, in radians, inward or outward, a
/// patch ends, so an area never takes a bite out of what lies round the corner.
const CREASE: f64 = 0.5;
/// Across what way, in patches, a turn still is an edge, however finely it is rounded, and how
/// little a surface may turn within that way, in radians, to be one of the faces beside it.
const ROUNDED: f64 = 0.3;
const CALM: f64 = 0.1;
/// And how far it at least turns on a rounded edge.
const ROUND: f64 = 0.2;
/// Sides that turn no more than this, in radians, are one and the same.
const FLAT: f64 = 0.002;
/// What is smaller than this, in patches, is no face of its own beside a finely rounded edge.
const CRUMB: f64 = 1.5;
/// Directions are evened out only between triangles that look about the same way, so a crease
/// stays a crease: in full up to the first angle's cosine, and not at all past the second's.
const ALIKE: (f64, f64) = (0.94, 0.7);
/// The smallest details end where the surface bends this much, in radians, at level 0; `FINEST`
/// is the level from which bends no longer count.
const BENDS: (f64, f64) = (0.35, 1.8);
const FINEST: f64 = 0.1;
/// What a border counts for that has no fold at all.
const PLAIN: f64 = 0.12;
/// How much more firmly large areas stand than small ones of the same shape.
const BY_SIZE: f64 = 0.2;
/// How much more firmly an area has to stand apart than it holds together, as a logarithm. Less
/// is chance: a smooth surface has no areas.
const SURE: f64 = 0.15;
/// How firmly a closed shell stands apart from the others.
const ALONE: f64 = 3.0;
/// The smallest and largest share of the model a brush offers as one area.
const SMALLEST: f64 = 0.0004;
const LARGEST: f64 = 0.6;

pub struct Areas {
    /// The patch each triangle is in.
    pub patch: Vec<u32>,
    /// How many patches there are. On a piece some may have no triangles left.
    count: u32,
    /// Patches first, then everything they were joined into. What an area is part of comes later
    /// in the list than the area.
    nodes: Arc<Vec<Node>>,
    /// Whether a patch is level all over.
    flat: Vec<bool>,
    /// Where patches meet.
    borders: Vec<(u32, u32, Border)>,
    /// How much surface there is, and how much there was when the folds were read.
    all: f64,
    read: f64,
}

#[derive(Clone)]
struct Node {
    /// What it was joined into.
    up: u32,
    area: f64,
    /// How firmly the firmest border inside it stood.
    held: f64,
}

/// How long a border is, and that times how far the surface folds inward along it, and bends
/// either way. `step` is the bend right there, which is slight on an edge that is finely rounded.
#[derive(Clone, Copy, Default)]
struct Border {
    long: f64,
    fold: f64,
    bend: f64,
    step: f64,
}

impl Border {
    fn add(&mut self, o: Border) {
        self.long += o.long;
        self.fold += o.fold;
        self.bend += o.bend;
        self.step += o.step;
    }

    /// How firmly it keeps two areas apart: by its fold, and by how narrow the place is where they
    /// meet next to the smaller of them.
    fn firm(&self, a: f64, b: f64, all: f64) -> f64 {
        let small = a.min(b);
        (PLAIN + self.fold / self.long.max(1e-12)) * (small / (self.long * self.long).max(1e-12)).sqrt() * (small / all).powf(BY_SIZE)
    }
}

/// Nearest or least first.
#[derive(PartialEq)]
struct Item(f64, u32, u32);
impl Eq for Item {}
impl PartialOrd for Item {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Item {
    fn cmp(&self, o: &Self) -> Ordering {
        o.0.total_cmp(&self.0).then(o.1.cmp(&self.1)).then(o.2.cmp(&self.2))
    }
}

/// The patches whose triangles all look the same way.
fn level_patches(m: &TriMesh, patch: &[u32], count: u32) -> Vec<bool> {
    let mut way = vec![DVec3::ZERO; count as usize];
    let mut flat = vec![true; count as usize];
    for (t, p) in patch.iter().enumerate() {
        let (n, was) = (m.normal(t), &mut way[*p as usize]);
        if *was == DVec3::ZERO {
            *was = n;
        } else if was.angle_between(n) > FLAT * 2.0 && n != DVec3::ZERO {
            flat[*p as usize] = false;
        }
    }
    flat
}

/// Which way the triangles of level faces look, where such a face is too large to be grain. A level
/// face can be cut up into slivers, as between two blocks that stand on it, and each of those alone
/// would take over the direction of the wall beside it. The face would seem to fold there, and part
/// of it would go with the blocks. `None` for all others.
fn level_faces(s: &Surface, area: &[f64], way: &[DVec3], size: f64) -> Vec<Option<DVec3>> {
    /// How far a corner may lie off the face, in patches, and how far a sliver that keeps to it may
    /// be turned: the direction of a sliver is mostly chance.
    const OFF: f64 = 0.002;
    const TURNED: f64 = 0.9;
    let m = &s.m;
    let grain = size * size * GRAIN;
    let mut out = vec![None; way.len()];
    let mut seen = vec![false; way.len()];
    let mut order: Vec<usize> = (0..way.len()).collect();
    order.sort_by(|a, b| area[*b].total_cmp(&area[*a]).then(a.cmp(b)));
    for first in order {
        if std::mem::replace(&mut seen[first], true) {
            continue;
        }
        let (n, at) = (way[first], m.centroid(first));
        let on = |t: usize| {
            let by = way[t].dot(n);
            (by > FLAT.cos() || by > TURNED && area[t] < grain * 0.1) && m.tri(t).iter().all(|p| (*p - at).dot(n).abs() < size * OFF)
        };
        let mut face = vec![first];
        let mut i = 0;
        while i < face.len() {
            for o in s.nb[face[i]].into_iter().filter(|o| *o != NONE) {
                if !seen[o as usize] && on(o as usize) {
                    seen[o as usize] = true;
                    face.push(o as usize);
                }
            }
            i += 1;
        }
        if n != DVec3::ZERO && face.iter().map(|t| area[*t]).sum::<f64>() > grain * 2.0 {
            face.iter().for_each(|t| out[*t] = Some(n));
        }
    }
    out
}

/// Which way the triangles on finely rounded edges would look if the edges were sharp: as the
/// nearest face does. Every step across such an edge is slight, so without this a patch runs round
/// it from one face to the next. `None` for all others, and for what is round over more than
/// `width`.
fn sharpened(s: &Surface, area: &[f64], way: &[DVec3], width: f64) -> Vec<Option<DVec3>> {
    /// More triangles than this within so little way are grain.
    const MOST: usize = 400;
    /// Share of the width over which a face has to stay calm, so a narrow ledge is one too.
    const STEADY: f64 = 0.35;
    let across = |t: usize, k: usize| {
        let v = s.m.t[t];
        area[t] * 2.0 / s.m.v[v[k] as usize].distance(s.m.v[v[(k + 1) % 3] as usize]).max(1e-300)
    };
    // What lies within `most` of a triangle, nearest first, until `stop` says so. Sharp edges end it.
    let round = |t: usize, most: f64, stop: &mut dyn FnMut(usize) -> bool| {
        let mut heap = BinaryHeap::from([Item(0.0, t as u32, NONE)]);
        let mut seen: HashSet<u32> = HashSet::new();
        while let Some(Item(d, a, _)) = heap.pop() {
            if !seen.insert(a) {
                continue;
            }
            if stop(a as usize) || seen.len() > MOST {
                return;
            }
            for (k, &o) in s.nb[a as usize].iter().enumerate().filter(|(_, o)| **o != NONE && !seen.contains(o)) {
                let to = d + across(a as usize, k) * if a as usize == t { 1.0 / 3.0 } else { 0.5 };
                if to <= most && way[a as usize].dot(way[o as usize]) > CREASE.cos() {
                    heap.push(Item(to, o, NONE));
                }
            }
        }
    };
    // How far the surface turns that close by. What is between calm and round is neither, or a pipe
    // that gets a little thinner would be calm in one place and an edge in the next.
    let turns: Vec<f64> = (0..way.len())
        .into_par_iter()
        .map(|t| {
            let mut least: f64 = 1.0;
            round(t, width * STEADY, &mut |o| {
                least = least.min(way[t].dot(way[o]));
                least < ROUND.cos()
            });
            least.clamp(-1.0, 1.0).acos()
        })
        .collect();
    let calm = |t: usize| turns[t] <= CALM;
    (0..way.len())
        .into_par_iter()
        .map(|t| {
            let mut face = None;
            let mut edge = false;
            if turns[t] >= ROUND {
                round(t, width * 2.0, &mut |o| {
                    if calm(o) {
                        edge = way[*face.get_or_insert(o)].dot(way[o]) < CREASE.cos();
                    }
                    edge
                });
            }
            face.filter(|_| edge).map(|f| way[f])
        })
        .collect()
}

impl Areas {
    pub fn new(s: &Surface) -> Areas {
        let m = &s.m;
        let count = m.t.len();
        let area: Vec<f64> = (0..count).into_par_iter().map(|t| m.cross(t).length() / 2.0).collect();
        let mid: Vec<DVec3> = (0..count).into_par_iter().map(|t| m.centroid(t)).collect();
        let all = area.iter().sum::<f64>().max(1e-300);
        let size = (all / PATCHES).sqrt();
        let beside = |t: usize| s.nb[t].iter().filter(|o| **o != NONE).map(|o| *o as usize);

        let mut way: Vec<DVec3> = (0..count).into_par_iter().map(|t| m.normal(t)).collect();
        let level = level_faces(s, &area, &way, size);
        level.iter().enumerate().filter_map(|(t, n)| Some((t, (*n)?))).for_each(|(t, n)| way[t] = n);
        let edge = (all / count.max(1) as f64).sqrt() * 1.5;
        let rounds = if edge < size * 0.5 { (size * EVEN / edge).powi(2).ceil().min(40.0) as usize } else { 0 };
        // A triangle about as large as a patch is no grain, and next to it a sliver would only take
        // over its direction.
        let grain: Vec<f64> = area.iter().map(|a| a * (2.0 - a / (size * size * GRAIN)).clamp(0.0, 1.0)).collect();
        let kept = |t: usize, n: DVec3| level[t].unwrap_or(n);
        // The same without evening out what is a crease.
        let mut keen = way.clone();
        for _ in 0..rounds {
            let alike = |a: DVec3, b: DVec3| ((a.dot(b) - ALIKE.1) / (ALIKE.0 - ALIKE.1)).clamp(0.0, 1.0);
            keen = (0..count).into_par_iter().map(|t| beside(t).fold(keen[t] * area[t], |n, o| n + keen[o] * grain[o] * alike(keen[t], keen[o])).normalize_or(keen[t])).enumerate().map(|(t, n)| kept(t, n)).collect();
            way = (0..count).into_par_iter().map(|t| beside(t).fold(way[t] * area[t], |n, o| n + way[o] * grain[o]).normalize_or(way[t])).enumerate().map(|(t, n)| kept(t, n)).collect();
        }
        let sharp = sharpened(s, &area, &keen, size * ROUNDED);
        // How far the surface turns between two neighbors, less than zero where it folds inward.
        let turn = |a: usize, b: usize| {
            let by = way[a].dot(way[b]).clamp(-1.0, 1.0).acos();
            if (way[b] - way[a]).dot(mid[b] - mid[a]) < 0.0 { -by } else { by }
        };
        // Way and fold from one triangle to the next. Folds are far across, so patches end there.
        let step = |a: usize, b: usize| {
            let t = turn(a, b);
            (mid[a].distance(mid[b]) + size * FOLD_WAY * if t < 0.0 { -t } else { t * 0.4 }, (-t).max(0.0))
        };

        let same = |a: usize, b: usize| keen[a].dot(keen[b]) > CREASE.cos();

        // Starts one patch apart, then every triangle goes with the nearest.
        let reach = size * 0.9;
        let mut starts = Vec::new();
        let mut far = vec![f64::INFINITY; count];
        let mut heap = BinaryHeap::new();
        let mut order: Vec<usize> = (0..count).collect();
        order.sort_unstable_by_key(|&t| (t as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15));
        for t in order {
            if far[t] <= reach {
                continue;
            }
            starts.push(t);
            far[t] = 0.0;
            heap.push(Item(0.0, t as u32, 0));
            while let Some(Item(d, t, _)) = heap.pop() {
                if d > far[t as usize] {
                    continue;
                }
                for o in beside(t as usize).filter(|o| same(t as usize, *o)) {
                    let to = d + step(t as usize, o).0;
                    if to <= reach && to < far[o] {
                        far[o] = to;
                        heap.push(Item(to, o as u32, 0));
                    }
                }
            }
        }
        far.fill(f64::INFINITY);
        let mut patch = vec![NONE; count];
        let mut folded = vec![0.0f64; count];
        for (i, &t) in starts.iter().enumerate() {
            far[t] = 0.0;
            patch[t] = i as u32;
            heap.push(Item(0.0, t as u32, 0));
        }
        while let Some(Item(d, t, _)) = heap.pop() {
            let t = t as usize;
            if d > far[t] {
                continue;
            }
            for o in beside(t).filter(|o| same(t, *o)) {
                let (by, fold) = step(t, o);
                if d + by < far[o] {
                    far[o] = d + by;
                    patch[o] = patch[t];
                    folded[o] = folded[t] + fold;
                    heap.push(Item(d + by, o as u32, 0));
                }
            }
        }

        // A patch that runs round a finely rounded edge is divided there. Its pieces belong together
        // before anything else does, so only the smallest details know of them. The first piece keeps
        // the number of its patch, and all that isn't divided stays exactly as it is.
        let face = |t: usize| sharp[t].unwrap_or(keen[t]);
        let runs_on = |a: usize, b: usize| (sharp[a].is_none() && sharp[b].is_none()) || face(a).dot(face(b)) > CREASE.cos();
        let whole = std::mem::replace(&mut patch, vec![NONE; count]);
        let mut pieces = vec![Vec::new(); starts.len()];
        let mut number = starts.len() as u32;
        for t in 0..count {
            if patch[t] != NONE {
                continue;
            }
            let own = &mut pieces[whole[t] as usize];
            let id = if own.is_empty() { whole[t] } else { number };
            number += (!own.is_empty()) as u32;
            own.push(id);
            patch[t] = id;
            let mut left = vec![t];
            while let Some(t) = left.pop() {
                for o in beside(t).filter(|o| whole[*o] == whole[t] && runs_on(t, *o)) {
                    if patch[o] == NONE {
                        patch[o] = id;
                        left.push(o);
                    }
                }
            }
        }
        let mut nodes = vec![Node { up: NONE, area: 0.0, held: 0.0 }; number as usize];
        (0..count).for_each(|t| nodes[patch[t] as usize].area += area[t]);
        let top: Vec<u32> = pieces
            .iter()
            .map(|own| {
                if let [one] = own[..] {
                    return one;
                }
                let id = nodes.len() as u32;
                own.iter().for_each(|p| nodes[*p as usize].up = id);
                nodes.push(Node { up: NONE, area: own.iter().map(|p| nodes[*p as usize].area).sum(), held: 0.0 });
                id
            })
            .collect();

        let mut next: Vec<HashMap<u32, Border>> = vec![HashMap::new(); nodes.len()];
        let mut there: HashMap<(u32, u32), Border> = HashMap::new();
        for t in 0..count {
            for k in (0..3).filter(|&k| s.nb[t][k] != NONE) {
                let o = s.nb[t][k] as usize;
                if patch[o] == patch[t] {
                    continue;
                }
                let long = m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize]);
                // All the way from one middle to the other, so a groove counts too.
                let fold = (folded[t] + folded[o] + (-turn(t, o)).max(0.0) - SLIGHT).clamp(0.0, DEEP);
                let step = keen[t].angle_between(keen[o]);
                let border = Border { long, fold: long * fold, bend: long * step.max(face(t).angle_between(face(o))), step: long * step };
                if patch[t] < patch[o] {
                    there.entry((patch[t], patch[o])).or_default().add(border);
                }
                if whole[o] != whole[t] {
                    next[top[whole[t] as usize] as usize].entry(top[whole[o] as usize]).or_default().add(border);
                }
            }
        }
        // Dividing a patch never joins anything: each part of a border folds as the whole of it
        // does, and bends at least as much.
        let of: Vec<u32> = (0..number).map(|p| if nodes[p as usize].up == NONE { p } else { nodes[p as usize].up }).collect();
        let mut borders: Vec<(u32, u32, Border)> = there
            .into_iter()
            .map(|((a, b), mut e)| {
                if let Some(whole) = next[of[a as usize] as usize].get(&of[b as usize]) {
                    let share = e.long / whole.long.max(1e-300);
                    (e.fold, e.step) = (whole.fold * share, whole.step * share);
                    e.bend = e.bend.max(e.step);
                }
                (a, b, e)
            })
            .collect();
        borders.sort_unstable_by_key(|(a, b, _)| (*a, *b));

        // The least firm border gives way first, over and over.
        for (a, n) in next.iter().enumerate() {
            for (b, e) in n.iter().filter(|(b, _)| a < **b as usize) {
                heap.push(Item(e.firm(nodes[a].area, nodes[*b as usize].area, all), a as u32, *b));
            }
        }
        while let Some(Item(firm, a, b)) = heap.pop() {
            let [na, nb] = [a, b].map(|i| nodes[i as usize].clone());
            if na.up != NONE || nb.up != NONE {
                continue;
            }
            let id = nodes.len() as u32;
            nodes[a as usize].up = id;
            nodes[b as usize].up = id;
            let own = na.area + nb.area;
            nodes.push(Node { up: NONE, area: own, held: firm.max(na.held).max(nb.held) });
            let [mut both, less] = [a, b].map(|i| std::mem::take(&mut next[i as usize]));
            less.into_iter().for_each(|(o, e)| both.entry(o).or_default().add(e));
            both.remove(&a);
            both.remove(&b);
            for (&o, &e) in &both {
                let there = &mut next[o as usize];
                there.remove(&a);
                there.remove(&b);
                there.insert(id, e);
                heap.push(Item(e.firm(own, nodes[o as usize].area, all), id, o));
            }
            next.push(both);
        }
        Areas { flat: level_patches(m, &patch, number), patch, count: number, nodes: Arc::new(nodes), borders, all, read: all }
    }

    /// Whether both were read from the same surface, however its triangles were divided since.
    pub fn same(&self, o: &Areas) -> bool {
        Arc::ptr_eq(&self.nodes, &o.nodes)
    }

    /// How much surface every patch has.
    pub fn sizes(&self, s: &Surface) -> Vec<f64> {
        let mut out = vec![0.0; self.count as usize];
        self.patch.iter().enumerate().for_each(|(t, p)| out[*p as usize] += s.m.cross(t).length() / 2.0);
        out
    }

    /// Where patches meet: how long that is, how far the surface folds inward there and how far it
    /// bends either way, on average.
    pub(crate) fn seams(&self) -> impl Iterator<Item = (u32, u32, [f64; 3])> + '_ {
        self.borders.iter().map(|(a, b, e)| (*a, *b, [e.long / 2.0, e.fold / e.long.max(1e-12), e.bend / e.long.max(1e-12)]))
    }

    /// The patches next to every patch.
    pub fn beside_each(&self) -> Vec<Vec<u32>> {
        let mut out = vec![Vec::new(); self.count as usize];
        for (a, b, _) in &self.borders {
            out[*a as usize].push(*b);
            out[*b as usize].push(*a);
        }
        out
    }

    /// Every two patches that meet, how long their border is, and how far the surface folds inward
    /// there on average, in radians.
    pub fn folds(&self) -> Vec<(u32, u32, f64, f64)> {
        self.borders.iter().map(|(a, b, e)| (*a, *b, e.long, e.fold / e.long.max(1e-12))).collect()
    }

    /// How far the surface folds inward along the border of these patches, on average.
    pub fn fold_round(&self, on: &[bool]) -> f64 {
        let mut all = Border::default();
        self.borders.iter().filter(|(a, b, _)| on[*a as usize] != on[*b as usize]).for_each(|b| all.add(b.2));
        all.fold / all.long.max(1e-12)
    }

    /// Share of that border along which the surface folds inward by more than this, in radians.
    pub fn held_round(&self, on: &[bool], least: f64) -> f64 {
        let (mut all, mut held) = (0.0, 0.0);
        for (_, _, e) in self.borders.iter().filter(|(a, b, _)| on[*a as usize] != on[*b as usize]) {
            all += e.long;
            held += if e.fold > e.long * least { e.long } else { 0.0 };
        }
        held / f64::max(all, 1e-12)
    }

    /// How far the surface bends where two patches meet, in radians, by the numbers of both, the
    /// lower one first. It counts whether the bend is an edge or a fold spread over some way.
    pub fn bends(&self) -> HashMap<(u32, u32), f64> {
        self.borders.iter().map(|(a, b, e)| ((*a, *b), e.bend.max(e.fold) / e.long.max(1e-12))).collect()
    }

    /// The same areas on a surface with other triangles.
    pub fn on(&self, patch: Vec<u32>) -> Areas {
        Areas { patch, count: self.count, nodes: self.nodes.clone(), flat: self.flat.clone(), borders: self.borders.clone(), all: self.all, read: self.read }
    }

    /// The same areas on a piece of the surface, so that cutting one part off changes nothing about
    /// the others. The faces of the cut become areas of their own. Returns `None` for a piece so
    /// small that its folds are worth reading again, more finely.
    pub fn on_piece(&self, from: &Surface, s: &Surface) -> Option<Areas> {
        /// Share of the surface that was read the first time.
        const LEFT: f64 = 0.4;
        let area: Vec<f64> = (0..s.m.t.len()).into_par_iter().map(|t| s.m.cross(t).length() / 2.0).collect();
        let all: f64 = area.iter().sum();
        if all < self.read * LEFT {
            return None;
        }
        // Most triangles are still the same.
        let key = |m: &TriMesh, t: usize| {
            let v = m.tri(t).map(|p| (p + 0.0).to_array().map(f64::to_bits));
            let k = (0..3).min_by_key(|&k| v[k]).unwrap_or(0);
            [v[k], v[(k + 1) % 3], v[(k + 2) % 3]]
        };
        let was: HashMap<_, u32> = (0..from.m.t.len()).map(|t| (key(&from.m, t), self.patch[t])).collect();
        let near = tolerance(&from.m.bounds());
        let mut patch: Vec<u32> = (0..s.m.t.len())
            .into_par_iter()
            .map(|t| {
                was.get(&key(&s.m, t)).copied().unwrap_or_else(|| {
                    let c = s.m.centroid(t);
                    let on = from.tree.nearest(&from.m, c).filter(|h| h.p.distance(c) < near && from.m.normal(h.tri).dot(s.m.normal(t)) > 0.9);
                    on.map_or(NONE, |h| self.patch[h.tri])
                })
            })
            .collect();
        // Areas joined from patches come after the patches, so those make room for the new ones.
        let old = self.count;
        let mut count = old;
        for t in 0..patch.len() {
            if patch[t] != NONE {
                continue;
            }
            patch[t] = count;
            let mut left = vec![t];
            while let Some(t) = left.pop() {
                for &o in s.nb[t].iter().filter(|o| **o != NONE) {
                    if patch[o as usize] == NONE {
                        patch[o as usize] = count;
                        left.push(o as usize);
                    }
                }
            }
            count += 1;
        }
        let new = count - old;
        let mut nodes: Vec<Node> = self.nodes[..old as usize].to_vec();
        nodes.resize(count as usize, Node { up: NONE, area: 0.0, held: 0.0 });
        nodes.extend_from_slice(&self.nodes[old as usize..]);
        for n in &mut nodes {
            n.area = 0.0;
            n.up = if n.up == NONE || n.up < old { n.up } else { n.up + new };
        }
        patch.iter().zip(&area).for_each(|(p, a)| nodes[*p as usize].area += a);
        for i in 0..nodes.len() {
            let Node { up, area, .. } = nodes[i];
            if up != NONE {
                nodes[up as usize].area += area;
            }
        }
        // Borders that are still there, and those of the new faces.
        let mut there: HashMap<(u32, u32), Border> = HashMap::new();
        for t in 0..patch.len() {
            for k in (0..3).filter(|&k| s.nb[t][k] != NONE) {
                let o = s.nb[t][k] as usize;
                if patch[t] < patch[o] {
                    let long = s.m.v[s.m.t[t][k] as usize].distance(s.m.v[s.m.t[t][(k + 1) % 3] as usize]);
                    let (a, b) = (s.m.normal(t), s.m.normal(o));
                    let inward = (b - a).dot(s.m.centroid(o) - s.m.centroid(t)) < 0.0;
                    let fold = if inward { (a.dot(b).clamp(-1.0, 1.0).acos() - SLIGHT).clamp(0.0, DEEP) } else { 0.0 };
                    // Seen from one side only, and the first time from both.
                    let bend = long * 2.0 * a.angle_between(b);
                    there.entry((patch[t], patch[o])).or_default().add(Border { long: long * 2.0, fold: long * 2.0 * fold, bend, step: bend });
                }
            }
        }
        let mut borders: Vec<(u32, u32, Border)> = self.borders.iter().filter(|(a, b, _)| there.remove(&(*a, *b)).is_some()).copied().collect();
        borders.extend(there.into_iter().map(|((a, b), e)| (a, b, e)));
        borders.sort_unstable_by_key(|(a, b, _)| (*a, *b));
        Some(Areas { flat: level_patches(&s.m, &patch, count), patch, count, nodes: Arc::new(nodes), borders, all, read: self.read })
    }

    /// Divides the model where areas stand apart most clearly, each weighed by its size. `level`
    /// runs from 0, small details, to 1, whole parts; a higher one only ever joins areas.
    /// Gives the area of every patch.
    pub fn divide(&self, level: f64) -> Vec<u32> {
        let weight = 0.7 + 0.9 * level.clamp(0.0, 1.0);
        let mut below = vec![0.0; self.nodes.len()];
        let mut whole = vec![false; self.nodes.len()];
        // What doesn't stand apart at all.
        let mut crumb = vec![false; self.nodes.len()];
        for (i, n) in self.nodes.iter().enumerate() {
            let share = n.area / self.all;
            let round = if n.up == NONE { ALONE * n.held } else { self.nodes[n.up as usize].held };
            // Any area could be halved where nothing folds, so it is held no less firmly than that.
            let plain = PLAIN * 0.5f64.sqrt() * (share / 2.0).powf(BY_SIZE);
            let stands = (round / n.held.max(plain)).max(1.0).ln();
            let stands = (stands - SURE).max(0.0);
            let own = if (SMALLEST..=LARGEST).contains(&share) { stands * share.powf(weight) } else { 0.0 };
            crumb[i] = own <= 0.0 && share <= LARGEST;
            whole[i] = share < SMALLEST || (own >= below[i] && share <= LARGEST);
            if n.up != NONE {
                below[n.up as usize] += f64::max(own, below[i]);
            }
        }
        // From the top down, the first that is better whole.
        let mut to = vec![NONE; self.nodes.len()];
        for i in (0..self.nodes.len()).rev() {
            let up = self.nodes[i].up;
            to[i] = if up != NONE && to[up as usize] != NONE {
                to[up as usize]
            } else if whole[i] {
                i as u32
            } else {
                NONE
            };
        }
        let mut out: Vec<u32> = (0..self.count as usize).map(|p| if to[p] == NONE { p as u32 } else { to[p] }).collect();
        self.sweep(&mut out, &crumb);
        if level < FINEST {
            self.by_bends(&mut out, BENDS.0 + (BENDS.1 - BENDS.0) * level.max(0.0) / FINEST);
        }
        out
    }

    /// What is too small for an area or doesn't stand apart, and is only on its own because it was
    /// joined late, goes with the area beside it that it runs on into without a bend.
    fn sweep(&self, division: &mut [u32], crumb: &[bool]) {
        let small = |a: u32| crumb[a as usize];
        let mut beside: HashMap<u32, HashMap<u32, f64>> = HashMap::new();
        for (a, b, e) in self.borders.iter().filter(|(_, _, e)| e.step <= SLIGHT * e.long && e.fold <= 0.0) {
            for (a, b) in [(*a, *b), (*b, *a)].map(|(a, b)| (division[a as usize], division[b as usize])).into_iter().filter(|(a, b)| a != b && small(*a)) {
                *beside.entry(a).or_default().entry(b).or_default() += e.long;
            }
        }
        // From one to the next until there is a real area.
        let mut goes: HashMap<u32, u32> = HashMap::new();
        loop {
            let next: Vec<(u32, u32)> = beside
                .iter()
                .filter(|(a, _)| !goes.contains_key(a))
                .filter_map(|(a, n)| {
                    let known = n.iter().filter_map(|(b, l)| if small(*b) { goes.get(b).map(|g| (*g, *l)) } else { Some((*b, *l)) });
                    known.max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0))).map(|b| (*a, b.0))
                })
                .collect();
            if next.is_empty() {
                break;
            }
            goes.extend(next);
        }
        division.iter_mut().for_each(|d| *d = goes.get(d).copied().unwrap_or(*d));
    }

    /// Divides areas further where the surface bends more than `most`, down to single flat pieces.
    /// What a finely rounded edge would leave as a crumb stays with what it runs on into, and a
    /// flat side is one piece even if its halves were joined to different sides round the corner.
    fn by_bends(&self, division: &mut [u32], most: f64) {
        let mut up: Vec<u32> = (0..self.count).collect();
        fn root(up: &mut [u32], mut i: u32) -> u32 {
            while up[i as usize] != i {
                up[i as usize] = up[up[i as usize] as usize];
                i = up[i as usize];
            }
            i
        }
        for (a, b, e) in &self.borders {
            let flat = self.flat[*a as usize] && self.flat[*b as usize] && e.bend <= FLAT * e.long && e.fold <= 0.0;
            if flat || division[*a as usize] == division[*b as usize] && e.bend <= most * e.long {
                let (a, b) = (root(&mut up, *a), root(&mut up, *b));
                up[a.max(b) as usize] = a.min(b);
            }
        }
        let mut size = vec![0.0; self.count as usize];
        (0..self.count).for_each(|p| size[root(&mut up, p) as usize] += self.nodes[p as usize].area);
        let least = self.read / PATCHES * CRUMB;
        let mut round: HashMap<u32, HashMap<u32, f64>> = HashMap::new();
        for (a, b, e) in self.borders.iter().filter(|(a, b, e)| division[*a as usize] == division[*b as usize] && e.step <= most * e.long) {
            let (a, b) = (root(&mut up, *a), root(&mut up, *b));
            for (a, b) in [(a, b), (b, a)].into_iter().filter(|(a, b)| a != b && size[*a as usize] < least) {
                *round.entry(a).or_default().entry(b).or_default() += e.long;
            }
        }
        let mut crumbs: Vec<(u32, HashMap<u32, f64>)> = round.into_iter().collect();
        crumbs.sort_unstable_by(|a, b| size[a.0 as usize].total_cmp(&size[b.0 as usize]).then(a.0.cmp(&b.0)));
        for (a, n) in crumbs {
            let Some((b, _)) = n.into_iter().max_by(|x, y| x.1.total_cmp(&y.1).then(y.0.cmp(&x.0))) else { continue };
            let (a, b) = (root(&mut up, a), root(&mut up, b));
            if a != b && size[a as usize] < least {
                let both = size[a as usize] + size[b as usize];
                up[a.max(b) as usize] = a.min(b);
                size[a.min(b) as usize] = both;
            }
        }
        // Named after one of their patches, so names stay apart from those of joined areas.
        (0..self.count).for_each(|p| division[p as usize] = root(&mut up, p));
    }
}

impl Surface {
    /// The areas under a brush: the one that was hit, and others it covers a fair part of.
    /// `division` comes from `Areas::divide`.
    pub fn areas_under(&self, division: &[u32], hit: usize, brush: &[usize], r: f64) -> Vec<u32> {
        let areas = self.areas();
        let of = |t: usize| division[areas.patch[t] as usize];
        let mut size: HashMap<u32, f64> = HashMap::new();
        let mut all = 0.0;
        for &t in brush {
            let a = (self.m.cross(t).length() / 2.0).min(r * r);
            *size.entry(of(t)).or_default() += a;
            all += a;
        }
        let mut out: Vec<u32> = size.into_iter().filter(|(_, a)| *a > all * 0.2).map(|(i, _)| i).chain([of(hit)]).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Every triangle of these areas.
    pub fn in_areas(&self, division: &[u32], which: &[u32]) -> Vec<usize> {
        let areas = self.areas();
        (0..self.m.t.len()).into_par_iter().filter(|&t| which.contains(&division[areas.patch[t] as usize])).collect()
    }

    /// One step from a painted area to the one next to it that belongs to it most. An area that
    /// is only partly painted is finished first. `None` where nothing is left to add.
    pub fn next_area(&self, division: &[u32], on: &[bool]) -> Option<Vec<usize>> {
        /// One step adds at least this much of the painted area, so a press always shows.
        const STEP: f64 = 0.1;
        let area = |t: usize| self.m.cross(t).length() / 2.0;
        let own: f64 = (0..on.len()).filter(|&t| on[t]).map(area).sum();
        let (mut now, mut out, mut added) = (on.to_vec(), Vec::new(), 0.0);
        // A narrow rim may be all there is next to the paint; then what is behind it comes too.
        for _ in 0..4 {
            let Some(more) = self.beside(division, &now, own * STEP - added) else { break };
            added += more.iter().map(|&t| area(t)).sum::<f64>();
            more.iter().for_each(|&t| now[t] = true);
            out.extend(more);
            if added >= own * STEP {
                break;
            }
        }
        (!out.is_empty()).then_some(out)
    }

    /// The areas next to the paint, the one that belongs to it most first, until they add up to
    /// `least`.
    fn beside(&self, division: &[u32], on: &[bool], least: f64) -> Option<Vec<usize>> {
        let areas = self.areas();
        let mut size = vec![(0.0, 0.0); division.len()];
        for t in 0..on.len() {
            let a = self.m.cross(t).length() / 2.0;
            let s = &mut size[areas.patch[t] as usize];
            s.0 += a;
            s.1 += if on[t] { a } else { 0.0 };
        }
        let painted = |p: u32| size[p as usize].1 > size[p as usize].0 * 0.5;
        let own: f64 = size.iter().map(|s| s.1).sum();
        // What each area next to the paint still has to give, and its border with the paint.
        let mut found: HashMap<u32, (f64, f64, Border)> = HashMap::new();
        for (p, s) in size.iter().enumerate() {
            let f = found.entry(division[p]).or_default();
            f.0 += s.0 - s.1;
            f.1 += s.1;
        }
        for (a, b, e) in &areas.borders {
            for (a, b) in [(a, b), (b, a)] {
                if painted(*a) && !painted(*b) {
                    found.entry(division[*b as usize]).or_default().2.add(*e);
                }
            }
        }
        found.retain(|_, f| f.0 > (f.0 + f.1) * 0.02 && (f.2.long > 0.0 || f.1 > 0.0));
        let mut order: Vec<(f64, u32, f64)> = found
            .iter()
            .map(|(&i, f)| (if f.1 > (f.0 + f.1) * 0.02 { 0.0 } else { f.2.firm(own, f.0, areas.all) }, i, f.0))
            .collect();
        order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut added = 0.0;
        let mut take: HashSet<u32> = HashSet::new();
        for (_, i, more) in order {
            if added >= least {
                break;
            }
            added += more;
            take.insert(i);
        }
        let out: Vec<usize> = (0..on.len()).into_par_iter().filter(|&t| !on[t] && take.contains(&division[areas.patch[t] as usize])).collect();
        (!out.is_empty()).then_some(out)
    }
}
