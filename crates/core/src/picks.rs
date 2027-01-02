//! What one click takes: the joints `parts` found, and the areas `areas` read from the folds,
//! together in one list from small to large.
//!
//! A joint is a flat cut at a narrow place, so it is best where there is one. An area needs no
//! narrow place: a shield, a shell, hair or a leg up to the hip only have a fold around them.
//! Where both mean the same part, the joint wins, for its flat cut.

use crate::gaps::Flow;
use crate::areas::Areas;
use crate::mesh::NONE;
use crate::parts::Natural;
use crate::select::Surface;
use crate::shells::tolerance;
use glam::DVec3;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// How finely the areas offered are divided, from small to large.
const LEVELS: [f64; 5] = [0.15, 0.35, 0.55, 0.8, 1.0];
/// Which of them a click takes first.
const USUAL: usize = 2;
/// From this much overlap two picks count as one part.
const SAME: f64 = 0.72;
/// Less alike than this, a joint only stands for an area whose border folds less than `CREASE`,
/// in radians.
const ALIKE: f64 = 0.9;
const CREASE: f64 = 0.6;
/// From this much overlap the joint stands for it wherever the fold is.
const EQUAL: f64 = 0.98;
/// Largest share of the surface that comes off as an area. More is the body itself. For a piece
/// it is a share of the model it was cut from: a leg is still a leg when little else is left. But
/// something has to stay, so it is never more than `NEARLY` of the piece.
const MOST: f64 = 0.3;
const NEARLY: f64 = 0.8;
const LEAST: f64 = 0.0015;
/// How clearly an area has to be a part of its own: how many times larger its surface is than its
/// opening, times how far the surface folds round it. A flat patch has 1 for the first, a half
/// ball 2.
const CLEAR: f64 = 0.8;
/// Flatter than this is a panel.
const FLAT: f64 = 1.3;
/// A part of its own is folded in, by more than `IN` radians, along at least this share of its
/// border. An open area with less is some sides of a larger thing, unless it stands out this far.
const HELD: f64 = 0.75;
const IN: f64 = 0.35;
const PROUD: f64 = 3.0;
/// Where the surface folds this far, along this share of the border, the part ends right there. A
/// joint close by only stands for it if the model gets `SURE` times larger past it, and if it leaves
/// no more than this share of the part behind.
const FIRM: f64 = 1.0;
const ROUND: f64 = 0.9;
const SURE: f64 = 3.0;
const LEFT: f64 = 0.02;
/// More of the surface than this is no first guess while a joint takes less.
const HALF: f64 = 0.5;
/// This share of a pick has to lie in the next larger one, and in the one a click took first for
/// what is offered as smaller. Something small that stands across the edge of a part is still
/// worth having.
const WITHIN: f64 = 0.9;
const MOSTLY: f64 = 0.5;

/// One thing a click can take.
pub struct Pick {
    /// The joint it comes off at, by its place in `Natural::all`, or an area to cut round.
    pub neck: Option<usize>,
    /// Share of the surface.
    pub share: f64,
    /// Surface against opening.
    pub out: f64,
    /// How far the surface folds inward along its border, in radians on average.
    pub fold: f64,
    /// Share of its border that is clearly folded in.
    pub held: f64,
    /// Patches it is made of, whole.
    on: Vec<bool>,
}

impl Pick {
    /// An area that is only some sides of a larger thing. Behind a faint fold there is often half
    /// of something: the face of a head. So it is where the border runs over open corners: the
    /// front and side of a shoulder block, with the arm below it.
    fn half(&self) -> bool {
        self.neck.is_none() && self.out.is_finite() && (self.fold < CREASE || self.held < HELD && self.out < PROUD)
    }
}

pub struct Picks {
    pub natural: Arc<Natural>,
    /// What the areas were read from.
    areas: Areas,
    /// Smallest first.
    all: Vec<Pick>,
    /// What a click on each patch takes first, if that is an area or a joint that means the same.
    first: Vec<Option<u32>>,
    /// Largest share of this surface that is a part and not the body.
    most: f64,
    /// How much surface each patch has.
    size: Vec<f64>,
}

impl Picks {
    /// `joints` is what `Natural::triangles` gives for this surface.
    pub fn new(s: &Surface, natural: Arc<Natural>, joints: &[Vec<u32>]) -> Picks {
        let areas = s.areas();
        let size = areas.sizes(s);
        let total: f64 = size.iter().sum::<f64>().max(1e-300);
        let most = (MOST * s.whole() / total).min(NEARLY).max(MOST);
        // How much of every patch each joint takes off.
        let necks: Vec<Vec<f64>> = joints
            .iter()
            .map(|l| {
                let mut on = vec![0.0; size.len()];
                l.iter().for_each(|&t| on[areas.patch[t as usize] as usize] += s.m.cross(t as usize).length() / 2.0);
                on
            })
            .collect();
        let mut all: Vec<Pick> = necks
            .iter()
            .enumerate()
            .map(|(i, on)| Pick { neck: Some(i), share: on.iter().sum::<f64>() / total, out: f64::INFINITY, fold: 0.0, held: 1.0, on: on.iter().zip(&size).map(|(o, s)| *o > s * 0.5).collect() })
            .collect();
        let same = |a: &Pick, on: &[bool], share: f64| {
            let both = match a.neck {
                Some(i) => necks[i].iter().zip(on).filter(|(_, on)| **on).map(|(a, _)| a).sum::<f64>(),
                None => a.on.iter().zip(on).zip(&size).filter(|((a, b), _)| **a && **b).map(|(_, s)| s).sum::<f64>(),
            } / total;
            both / (a.share + share - both).max(1e-12)
        };
        let mut next = areas.beside_each();
        for (a, b) in touching(s, size.len()) {
            next[a as usize].push(b);
            next[b as usize].push(a);
        }
        let edges = borders(s, size.len());
        let folds = areas.folds();
        let mut first = vec![None; size.len()];
        let mut larger: Vec<(usize, Vec<Option<u32>>)> = Vec::new();
        for (l, level) in LEVELS.into_iter().enumerate() {
            let of = areas.divide(level);
            let mut members: HashMap<u32, Vec<u32>> = HashMap::new();
            of.iter().enumerate().for_each(|(p, a)| members.entry(*a).or_default().push(p as u32));
            let mut members: Vec<(u32, Vec<u32>)> = members.into_iter().collect();
            members.sort_unstable_by_key(|m| m.0);
            let mut is = vec![None; size.len()];
            for (_, m) in members {
                if m.iter().map(|&p| size[p as usize]).sum::<f64>() < total * LEAST {
                    continue;
                }
                let on = steady(&folds, &next, &size, with_ends(&next, &size, &m));
                let share = on.iter().zip(&size).filter(|(on, _)| **on).map(|(_, s)| s).sum::<f64>() / total;
                if share > most {
                    continue;
                }
                // Half a chest with a whole arm on it is no part. The arm comes off at its own joint.
                let own = m.iter().map(|&p| size[p as usize]).sum::<f64>() / total;
                let mut brought = on.clone();
                m.iter().for_each(|&p| brought[p as usize] = false);
                let carries = |(k, on): (usize, &Vec<f64>)| {
                    let limb = all[k].share;
                    limb > own && on.iter().zip(&brought).filter(|(_, b)| **b).map(|(a, _)| a).sum::<f64>() > limb * total * SAME
                };
                if share > own * 2.0 && necks.iter().enumerate().any(carries) {
                    continue;
                }
                // Of two so different in size, neither can stand for the other.
                let close = |a: &Pick| a.share.min(share) > a.share.max(share) * SAME;
                let best = all.iter().enumerate().filter(|(_, a)| close(a)).map(|(i, a)| (same(a, &on, share), i)).max_by(|a, b| a.0.total_cmp(&b.0));
                let fold = areas.fold_round(&on);
                let held = areas.held_round(&on, IN);
                // A flat cut halfway down a thigh takes most of a leg too, but the fold is at the hip.
                // Nor does one stand for a part that it leaves the corners of.
                let weak = |a: &Pick| {
                    let Some(k) = a.neck.filter(|_| fold >= FIRM && held >= ROUND) else { return false };
                    let left: f64 = on.iter().zip(&size).zip(&necks[k]).filter(|((on, _), _)| **on).map(|((_, all), took)| (all - took).max(0.0)).sum();
                    natural.all()[k].clear < SURE || left > share * total * LEFT
                };
                let i = match best {
                    // Not quite the same, and the fold says which is right.
                    Some((by, i)) if by > SAME && (by > EQUAL || by > ALIKE && !weak(&all[i]) || all[i].neck.is_none() || fold < CREASE) => i,
                    _ => {
                        // A whole shell has no opening.
                        let open = opening(s, &edges, &on);
                        let out = if open > 0.0 { share * total / open } else { f64::INFINITY };
                        if open > 0.0 && (out * fold < CLEAR || out < FLAT) {
                            continue;
                        }
                        all.push(Pick { neck: None, share, out, fold, held, on });
                        all.len() - 1
                    }
                };
                m.iter().for_each(|&p| is[p as usize] = Some(i as u32));
            }
            if l >= USUAL {
                larger.push((l, is));
            }
        }
        for (_, is) in &larger {
            for (f, i) in first.iter_mut().zip(is) {
                *f = f.or(*i);
            }
        }
        // Smallest first, and what a click takes along with it.
        let mut order: Vec<usize> = (0..all.len()).collect();
        order.sort_by(|&a, &b| all[a].share.total_cmp(&all[b].share));
        let mut to = vec![0u32; all.len()];
        order.iter().enumerate().for_each(|(new, &old)| to[old] = new as u32);
        first.iter_mut().flatten().for_each(|i| *i = to[*i as usize]);
        let mut sorted: Vec<(u32, Pick)> = to.into_iter().zip(all).collect();
        sorted.sort_by_key(|p| p.0);
        Picks { natural, areas: areas.on(vec![]), all: sorted.into_iter().map(|p| p.1).collect(), first, most, size }
    }

    pub fn all(&self) -> &[Pick] {
        &self.all
    }

    /// What a click on a spot can take, smallest first, and which of them it takes. `n` points
    /// out of the model at `p`, on triangle `t`.
    pub fn at(&self, s: &Surface, p: DVec3, n: DVec3, t: usize) -> Option<(Vec<usize>, usize)> {
        let patch = s.areas().patch[t] as usize;
        let necks = self.natural.at(p, n);
        let list: Vec<usize> = (0..self.all.len()).filter(|&i| self.all[i].neck.map_or(self.all[i].on[patch], |k| necks.contains(&k))).collect();
        if list.is_empty() {
            return None;
        }
        let of = |i: usize| list.iter().position(|&l| l == i);
        let first = self.first[patch].and_then(|i| of(i as usize));
        let joint = || (!necks.is_empty()).then(|| necks[self.natural.first(&necks)]).and_then(|k| list.iter().position(|&l| self.all[l].neck == Some(k)));
        // A joint that takes the whole of it is the better guess then.
        let whole = |f: usize| {
            let half = self.all[list[f]].half();
            (f + 1..list.len()).find(|&i| half && self.all[list[i]].neck.is_some()).filter(|&i| self.all[list[i]].share < self.most).unwrap_or(f)
        };
        // Half a robot with the arm that was clicked is no first guess, its arm is.
        let less = |f: usize| if self.all[list[f]].share > HALF { joint().filter(|&j| self.all[list[j]].share < HALF).unwrap_or(f) } else { f };
        let first = first.map(whole).map(less).or_else(joint)?;
        // From there every step up has all of the one before it, and every step down is part of it.
        let mut out = vec![list[first]];
        for &i in &list[first + 1..] {
            if self.within(out[out.len() - 1], i) >= WITHIN {
                out.push(i);
            }
        }
        let mut below = vec![list[first]];
        for &i in list[..first].iter().rev() {
            if self.within(i, below[below.len() - 1]) >= MOSTLY {
                below.push(i);
            }
        }
        let at = below.len() - 1;
        below.reverse();
        below.extend(&out[1..]);
        Some((below, at))
    }

    /// How much of the smaller of two picks lies in the larger one.
    fn within(&self, small: usize, large: usize) -> f64 {
        let on = &self.all[small].on;
        let own = |also: &dyn Fn(usize) -> bool| (0..on.len()).filter(|&p| on[p] && also(p)).map(|p| self.size[p]).sum::<f64>();
        own(&|p| self.all[large].on[p]) / own(&|_| true).max(1e-300)
    }

    /// Whether these are the picks of a surface, however its triangles were divided since.
    pub fn fits(&self, s: &Surface) -> bool {
        s.areas_known() && s.areas().same(&self.areas)
    }

    /// The triangles of an area.
    pub fn triangles(&self, s: &Surface, i: usize) -> Vec<bool> {
        s.areas().patch.iter().map(|&p| self.all[i].on[p as usize]).collect()
    }
}

/// The patches of an area, and what is left hanging on it: the hand below a forearm, the glass in
/// a visor. All but the largest of what a cut round the area leaves goes along.
fn with_ends(next: &[Vec<u32>], size: &[f64], area: &[u32]) -> Vec<bool> {
    let mut on = vec![false; size.len()];
    area.iter().for_each(|&p| on[p as usize] = true);
    let mut seen = on.clone();
    let mut left: Vec<(f64, Vec<u32>)> = Vec::new();
    for &a in area {
        for &p in &next[a as usize] {
            if std::mem::replace(&mut seen[p as usize], true) {
                continue;
            }
            let (mut piece, mut i, mut own) = (vec![p], 0, 0.0);
            while i < piece.len() {
                let q = piece[i] as usize;
                own += size[q];
                for &o in &next[q] {
                    if !std::mem::replace(&mut seen[o as usize], true) {
                        piece.push(o);
                    }
                }
                i += 1;
            }
            left.push((own, piece));
        }
    }
    let most = left.iter().enumerate().max_by(|a, b| a.1 .0.total_cmp(&b.1 .0)).map(|m| m.0);
    for (i, (_, piece)) in left.into_iter().enumerate() {
        if Some(i) != most {
            piece.into_iter().for_each(|p| on[p as usize] = true);
        }
    }
    on
}

/// The same area with its border in one fold. A short neck has a fold at either end, equally deep,
/// and its walls may be divided between both sides then, so that the seam climbs from one fold to
/// the other. Small patches beside the border change sides where that leaves less of the seam out
/// in the open.
fn steady(folds: &[(u32, u32, f64, f64)], next: &[Vec<u32>], size: &[f64], on: Vec<bool>) -> Vec<bool> {
    /// Largest patch that may change sides, and how much may in all, as shares of the area.
    const SMALL: f64 = 0.004;
    const MOVED: f64 = 0.02;
    /// How many patches away from the border.
    const DEEP: usize = 4;
    /// A fold this deep, in radians, is as good a place for a seam as any.
    const FOLD: f64 = 1.0;
    /// What an open seam costs more than a longer one, and how much it has to get better.
    const SHORT: f64 = 0.1;
    const BETTER: f64 = 0.75;
    let all: f64 = on.iter().zip(size).filter(|(on, _)| **on).map(|(_, s)| s).sum();
    let mut at: HashMap<u32, usize> = HashMap::new();
    let mut line: Vec<u32> = folds.iter().filter(|(a, b, ..)| on[*a as usize] != on[*b as usize]).flat_map(|(a, b, ..)| [*a, *b]).collect();
    for _ in 0..DEEP {
        let mut then = Vec::new();
        for p in line {
            if size[p as usize] < all * SMALL && !at.contains_key(&p) {
                at.insert(p, at.len() + 2);
                then.extend(&next[p as usize]);
            }
        }
        line = then;
    }
    if at.is_empty() {
        return on;
    }
    let cost = |long: f64, fold: f64| long * ((1.0 - fold / FOLD).max(0.0) + SHORT);
    let mut flow = Flow::new(at.len() + 2);
    for &(a, b, long, fold) in folds {
        let node = |p: u32| at.get(&p).copied().unwrap_or(if on[p as usize] { 0 } else { 1 });
        let (a, b) = (node(a), node(b));
        if a != b && a + b > 1 {
            flow.join(a, b, cost(long, fold));
        }
    }
    let with = flow.cut(0, 1);
    let mut to = on.clone();
    at.iter().for_each(|(p, i)| to[*p as usize] = with[*i]);
    // What the border costs, and how deep the fold along it is on average.
    let round = |on: &[bool]| {
        let border = folds.iter().filter(|(a, b, ..)| on[*a as usize] != on[*b as usize]);
        let (all, long, fold) = border.fold((0.0, 0.0, 0.0), |s, &(_, _, l, f)| (s.0 + cost(l, f), s.1 + l, s.2 + l * f));
        (all, fold / f64::max(long, 1e-12))
    };
    let moved: f64 = (0..on.len()).filter(|&p| on[p] != to[p]).map(|p| size[p]).sum();
    let (was, now) = (round(&on), round(&to));
    if moved <= all * MOVED && now.0 < was.0 * BETTER && now.1 >= was.1 { to } else { on }
}

/// The edges round every patch: the patch across, and both ends.
fn borders(s: &Surface, count: usize) -> Vec<Vec<(u32, u32, u32)>> {
    let patch = &s.areas().patch;
    let mut out = vec![Vec::new(); count];
    for t in 0..s.m.t.len() {
        for k in 0..3 {
            let o = s.nb[t][k];
            if o != NONE && patch[o as usize] != patch[t] {
                out[patch[t] as usize].push((patch[o as usize], s.m.t[t][k], s.m.t[t][(k + 1) % 3]));
            }
        }
    }
    out
}

/// About how much surface it would take to close the openings of an area.
fn opening(s: &Surface, edges: &[Vec<(u32, u32, u32)>], on: &[bool]) -> f64 {
    let mut up: HashMap<u32, u32> = HashMap::new();
    fn root(up: &mut HashMap<u32, u32>, mut v: u32) -> u32 {
        while let Some(&o) = up.get(&v).filter(|o| **o != v) {
            v = o;
        }
        up.entry(v).or_insert(v);
        v
    }
    let edges: Vec<(u32, u32)> = edges.iter().zip(on).filter(|e| *e.1).flat_map(|e| e.0).filter(|e| !on[e.0 as usize]).map(|e| (e.1, e.2)).collect();
    for (a, b) in &edges {
        let (a, b) = (root(&mut up, *a), root(&mut up, *b));
        up.insert(a, b);
    }
    let mut rings: HashMap<u32, (DVec3, DVec3)> = HashMap::new();
    for (a, b) in &edges {
        let (p, q) = (s.m.v[*a as usize], s.m.v[*b as usize]);
        let r = rings.entry(root(&mut up, *a)).or_insert((p, DVec3::ZERO));
        r.1 += (p - r.0).cross(q - r.0) / 2.0;
    }
    rings.values().map(|r| r.1.length()).sum()
}

/// Patches of different shells that touch or are sunk into each other.
fn touching(s: &Surface, count: usize) -> Vec<(u32, u32)> {
    /// Spots looked at on each patch.
    const SPOTS: usize = 3;
    let shells = s.shells();
    if shells.count < 2 {
        return vec![];
    }
    let patch = &s.areas().patch;
    let mut of: Vec<Vec<u32>> = vec![Vec::new(); count];
    patch.iter().enumerate().for_each(|(t, p)| of[*p as usize].push(t as u32));
    let tol = tolerance(&s.m.bounds());
    let mut out: Vec<(u32, u32)> = of
        .par_iter()
        .enumerate()
        .flat_map_iter(|(p, tris)| {
            let step = tris.len().div_ceil(SPOTS).max(1);
            tris.iter().step_by(step).flat_map(move |&t| {
                let t = t as usize;
                let (n, own) = (s.m.normal(t), shells.label[t]);
                let at = s.m.centroid(t) + n * tol;
                // How often each shell is left on the way out, and where its surface is nearest.
                let mut met: HashMap<u32, (i32, f64, usize)> = HashMap::new();
                for d in [n, -n] {
                    for (far, o) in s.tree.through(&s.m, at, d) {
                        let shell = shells.label[o];
                        if shell != own {
                            let m = met.entry(shell).or_insert((0, f64::INFINITY, o));
                            m.0 += if d != n { 0 } else if s.m.cross(o).dot(d) > 0.0 { 1 } else { -1 };
                            if far < m.1 {
                                (m.1, m.2) = (far, o);
                            }
                        }
                    }
                }
                met.into_values().filter(|m| m.0 > 0).map(move |m| (p as u32, patch[m.2])).collect::<Vec<_>>()
            })
        })
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Areas as they were measured on a robot and an ogre, and one behind a faint fold.
    #[test]
    fn some_sides_of_a_block_are_half_of_something() {
        let area = |out, fold, held| Pick { neck: None, share: 0.01, out, fold, held, on: vec![] };
        for (what, out, fold, held) in [("shoulder, front and side", 2.55, 0.90, 0.71), ("shoulder, back", 1.57, 0.64, 0.52), ("top of a head", 2.11, 0.75, 0.60), ("behind a faint fold", 2.0, 0.4, 0.9)] {
            assert!(area(out, fold, held).half(), "{what}");
        }
        for (what, out, fold, held) in [("ear", 3.24, 1.03, 0.85), ("visor", 1.73, 1.12, 0.95), ("forearm", 10.31, 1.30, 1.0), ("stands out far", 9.01, 0.64, 0.55), ("loose block", f64::INFINITY, 0.0, 0.0)] {
            assert!(!area(out, fold, held).half(), "{what}");
        }
        assert!(!Pick { neck: Some(0), ..area(2.0, 0.0, 0.0) }.half(), "a joint");
    }

    /// A head on a short neck with four walls, equally folded in at either end, as on a robot whose
    /// neck was divided between head and chest.
    #[test]
    fn the_walls_of_a_short_neck_stay_together() {
        // Head, chest, and the walls round the neck.
        let size = [5000.0, 9000.0, 2.0, 1.5, 2.0, 1.5];
        let neck = |top: f64, foot: f64| {
            let mut l = vec![];
            for k in 2..6u32 {
                l.push((0, k, 12.0, top));
                l.push((1, k, 12.0, foot));
                l.push((k.min(2 + (k - 1) % 4), k.max(2 + (k - 1) % 4), 1.5, 0.0));
            }
            l
        };
        let of = |l: &[(u32, u32, f64, f64)], on: [bool; 6]| {
            let mut next = vec![vec![]; 6];
            for &(a, b, ..) in l {
                next[a as usize].push(b);
                next[b as usize].push(a);
            }
            steady(l, &next, &size, on.to_vec())
        };
        // Which end it is doesn't matter, as long as all of them are on the same one.
        for walls in [[true, false, false, false], [true, true, false, false], [true, false, true, false], [true, true, true, false]] {
            let to = of(&neck(1.3, 1.3), [true, false, walls[0], walls[1], walls[2], walls[3]]);
            assert!(to[0] && !to[1] && to[2..].iter().all(|w| *w == to[2]), "{walls:?} became {to:?}");
        }
        // The deeper fold wins.
        assert_eq!(of(&neck(1.3, 0.3), [true, false, true, true, false, false]), [true, false, false, false, false, false]);
        assert_eq!(of(&neck(0.3, 1.3), [true, false, true, true, false, false]), [true, false, true, true, true, true]);
        // What is fine stays as it is.
        let fine = [true, false, false, false, false, false];
        assert_eq!(of(&neck(1.3, 1.3), fine), fine);
    }
}
