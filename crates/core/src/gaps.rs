//! Finishing a painted area: spots that were missed, growing, shrinking and picking by a frame
//! drawn on the screen.

use crate::bvh::Bvh;
use crate::cap;
use crate::cut::{cut_shells, plane_field, rings, rings_near, CutError, Reach};
use crate::mesh::{TriMesh, NONE};
use crate::select::Surface;
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Enclosed areas and whole faces up to this share of what is painted count as missed, whatever
/// their shape.
const HOLE: f64 = 0.1;
/// A face wider than a gap needs paint along this share of its outline.
const MOST: f64 = 0.55;
/// A seam should run where the surface bends at least this much, in radians. Elsewhere every bit
/// of it counts this many times.
const FOLD: f64 = 0.35;
const OPEN: f64 = 2.0;
/// A real edge, not only a bend, in radians.
const SHARP: f64 = 1.0;
/// Share of the new seam that has to run in such bends.
const CLEAR: f64 = 0.7;
/// A face with this share of it painted was meant as a whole.
const NEARLY: f64 = 0.8;
/// How far what is left of it may reach from the paint, against how far it lies along it.
const ALONG: f64 = 0.33;
/// Times the paint is looked over again after filling.
const ROUNDS: usize = 5;

impl Surface {
    /// Unpainted spots that are all but surrounded by paint: strips and slivers up to `width`
    /// wide, open ends or not. With `holes`, also anything fully enclosed that is small next to
    /// the painted area, and small faces in a notch of the paint, see `notches`. What is left of
    /// the model is never among them.
    pub fn gaps(&self, painted: &[bool], width: f64, holes: bool) -> Vec<usize> {
        let mut on = painted.to_vec();
        // What is filled can leave the next spot surrounded. One press should get them all.
        for _ in 0..if holes { ROUNDS } else { 1 } {
            let before = on.clone();
            self.narrow_gaps(&before, width).into_iter().for_each(|t| on[t] = true);
            if holes {
                self.holes(&on).into_iter().for_each(|t| on[t] = true);
                self.notches(&on, width).into_iter().for_each(|t| on[t] = true);
            }
            if on == before {
                break;
            }
        }
        (0..on.len()).filter(|&t| on[t] && !painted[t]).collect()
    }

    /// Separate spots in a list of triangles.
    pub fn spots(&self, tris: &[usize]) -> usize {
        let mut left: HashSet<usize> = tris.iter().copied().collect();
        let mut n = 0;
        while let Some(&t) = left.iter().next() {
            n += 1;
            left.remove(&t);
            let mut stack = vec![t];
            while let Some(t) = stack.pop() {
                stack.extend(self.nb[t].iter().filter(|&&o| o != NONE && left.remove(&(o as usize))).map(|&o| o as usize));
            }
        }
        n
    }

    /// The connected areas the paint is made of, largest first.
    pub fn separate_areas(&self, on: &[bool]) -> Vec<Vec<usize>> {
        let mut seen: Vec<bool> = on.iter().map(|o| !o).collect();
        let mut out: Vec<(f64, Vec<usize>)> = Vec::new();
        for first in 0..on.len() {
            if std::mem::replace(&mut seen[first], true) {
                continue;
            }
            let (mut list, mut i) = (vec![first], 0);
            while i < list.len() {
                for &o in self.nb[list[i]].iter().filter(|o| **o != NONE) {
                    if !std::mem::replace(&mut seen[o as usize], true) {
                        list.push(o as usize);
                    }
                }
                i += 1;
            }
            out.push((self.area(&list), list));
        }
        out.sort_by(|a, b| b.0.total_cmp(&a.0));
        out.into_iter().map(|a| a.1).collect()
    }

    fn holes(&self, on: &[bool]) -> Vec<usize> {
        let area = |t: usize| self.m.cross(t).length() / 2.0;
        let all: f64 = (0..on.len()).filter(|&t| on[t]).map(area).sum();
        let mut seen = on.to_vec();
        let mut found: Vec<(f64, Vec<usize>)> = Vec::new();
        for first in 0..on.len() {
            if std::mem::replace(&mut seen[first], true) {
                continue;
            }
            let mut spot = vec![first];
            let (mut i, mut size, mut touches) = (0, 0.0, false);
            while i < spot.len() {
                let t = spot[i];
                i += 1;
                size += area(t);
                for &o in self.nb[t].iter().filter(|o| **o != NONE) {
                    touches |= on[o as usize];
                    if !std::mem::replace(&mut seen[o as usize], true) {
                        spot.push(o as usize);
                    }
                }
            }
            // A separate block nothing was painted on wasn't missed.
            if touches {
                found.push((size, spot));
            }
        }
        // The largest is the rest of the model, even where nearly all of it is painted.
        let rest = (0..found.len()).max_by(|&a, &b| found[a].0.total_cmp(&found[b].0));
        found.into_iter().enumerate().filter(|(i, (size, _))| Some(*i) != rest && *size < all * HOLE).flat_map(|(_, f)| f.1).collect()
    }

    /// Whole faces that the edge of the paint makes a detour round, such as the floor of a groove
    /// whose one side and end are painted, or a ledge between painted walls. With them the seam
    /// gets shorter, and it ends in a clear bend. Faces wider than `width` need paint along most
    /// of their outline. One that lies along the whole edge of the paint makes the seam longer, so
    /// what lies beside the painted part stays out.
    ///
    /// The last strip of a face that is painted already counts even where the seam gets longer: a
    /// seam across a flat face was never meant, and the sharp edge behind it is where it belongs.
    /// What reaches away from the paint, such as the rest of a post, stays out.
    fn notches(&self, on: &[bool], width: f64) -> Vec<usize> {
        let m = &self.m;
        let area = |t: usize| m.cross(t).length() / 2.0;
        let most = (0..on.len()).filter(|&t| on[t]).map(area).sum::<f64>() * HOLE;
        if most <= 0.0 {
            return vec![];
        }
        let areas = self.areas();
        let (division, bends) = (areas.divide(0.0), areas.bends());
        let own = |t: usize| division[areas.patch[t] as usize];
        let long = |t: usize, k: usize| m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize]);
        let bend = |t: usize, k: usize| {
            let (a, b) = (areas.patch[t], areas.patch[self.nb[t][k] as usize]);
            bends.get(&(a.min(b), a.max(b))).copied().unwrap_or_default()
        };
        let clear = |t: usize, k: usize| bend(t, k) >= FOLD;
        let mut whole = vec![0.0; areas.patch.iter().map(|p| division[*p as usize] as usize + 1).max().unwrap_or(0)];
        let mut bare = whole.clone();
        for t in 0..on.len() {
            whole[own(t) as usize] += area(t);
            bare[own(t) as usize] += if on[t] { 0.0 } else { area(t) };
        }
        // The unpainted rest of every small face near the paint, from one to the next.
        let mut faces: Vec<Vec<usize>> = Vec::new();
        let mut ends: Vec<usize> = Vec::new();
        let mut face: HashMap<usize, usize> = HashMap::new();
        let mut done: HashSet<usize> = HashSet::new();
        let mut line: Vec<usize> = (0..on.len()).filter(|&t| !on[t] && self.nb[t].iter().any(|&o| o != NONE && on[o as usize])).collect();
        while let Some(first) = line.pop() {
            if !done.insert(first) {
                continue;
            }
            let (mut tris, mut i, mut next) = (vec![first], 0, vec![]);
            let (mut size, mut round, mut painted, mut edges) = (0.0, 0.0, 0.0, 0.0);
            while i < tris.len() {
                let t = tris[i];
                i += 1;
                size += area(t);
                for k in (0..3).filter(|&k| self.nb[t][k] != NONE) {
                    let o = self.nb[t][k] as usize;
                    if !on[o] && own(o) == own(t) {
                        if done.insert(o) {
                            tris.push(o);
                        }
                        continue;
                    }
                    round += long(t, k);
                    if on[o] {
                        painted += long(t, k);
                    } else {
                        next.push(o);
                        edges += if bend(t, k) >= SHARP { long(t, k) } else { 0.0 };
                    }
                }
            }
            // As wide as a rectangle with this area and outline.
            let half = round / 4.0;
            let wide = half - (half * half - size).max(0.0).sqrt();
            let all = own(first) as usize;
            let end = wide <= width && size <= painted * painted * ALONG && bare[all] <= whole[all] * (1.0 - NEARLY) && edges >= (round - painted) * CLEAR;
            if size <= most && (wide <= width || painted >= round * MOST) {
                if end {
                    ends.push(faces.len());
                }
                tris.iter().for_each(|&t| _ = face.insert(t, faces.len()));
                faces.push(tris);
                line.extend(next);
            }
        }
        let (paint, rest) = (faces.len(), faces.len() + 1);
        let place = |o: usize| face.get(&o).copied().unwrap_or(if on[o] { paint } else { rest });
        let mut flow = Flow::new(faces.len() + 2);
        for (i, f) in faces.iter().enumerate() {
            let mut to: BTreeMap<usize, f64> = BTreeMap::new();
            for &t in f {
                for k in (0..3).filter(|&k| self.nb[t][k] != NONE) {
                    let j = place(self.nb[t][k] as usize);
                    if j > i {
                        *to.entry(j).or_default() += long(t, k) * if clear(t, k) { 1.0 } else { OPEN };
                    }
                }
            }
            for (j, room) in to {
                let (a, b) = if j == paint { (paint, i) } else { (i, j) };
                flow.join(a, b, room);
            }
        }
        ends.into_iter().for_each(|i| flow.join(paint, i, f64::INFINITY));
        let fill = flow.cut(paint, rest);
        // Faces that go together count together: how much of the seam they bring runs in a bend.
        let mut out = Vec::new();
        let mut left: BTreeSet<usize> = (0..faces.len()).filter(|&i| fill[i]).collect();
        while let Some(first) = left.pop_first() {
            let (mut spot, mut i, mut open, mut bent, mut size) = (vec![first], 0, 0.0, 0.0, 0.0);
            while i < spot.len() {
                for &t in &faces[spot[i]] {
                    size += area(t);
                    for k in (0..3).filter(|&k| self.nb[t][k] != NONE) {
                        let j = place(self.nb[t][k] as usize);
                        if left.remove(&j) {
                            spot.push(j);
                        }
                        if j == rest || (j < paint && !fill[j]) {
                            open += long(t, k);
                            bent += if clear(t, k) { long(t, k) } else { 0.0 };
                        }
                    }
                }
                i += 1;
            }
            if bent >= open * CLEAR && size <= most {
                out.extend(spot.into_iter().flat_map(|i| faces[i].iter().copied()));
            }
        }
        out
    }

    /// The spots worth filling to make the edge of the paint shorter, where every bit of area
    /// costs something. That fills strips narrower than `width` and leaves open surface alone.
    fn narrow_gaps(&self, on: &[bool], width: f64) -> Vec<usize> {
        const MOST: usize = 300_000;
        let m = &self.m;
        let mid = |t: usize| m.tri(t).iter().sum::<DVec3>() / 3.0;
        // Only what lies near the paint, by way along the surface.
        let mut far: HashMap<usize, (f64, u32)> = HashMap::new();
        let mut line: std::collections::VecDeque<usize> = Default::default();
        let next_to_paint = |t: usize| !on[t] && self.nb[t].iter().any(|&o| o != NONE && on[o as usize]);
        for t in (0..on.len()).into_par_iter().filter(|&t| next_to_paint(t)).collect::<Vec<_>>() {
            far.insert(t, (0.0, 0));
            line.push_back(t);
        }
        while let Some(t) = line.pop_front() {
            let (d, steps) = far[&t];
            for &o in self.nb[t].iter().filter(|o| **o != NONE && !on[**o as usize]) {
                let o = o as usize;
                let to = (d + mid(t).distance(mid(o)), steps + 1);
                if (to.0 <= width || to.1 <= 3) && far.get(&o).is_none_or(|f| to.0 < f.0 * 0.999) {
                    far.insert(o, to);
                    line.push_back(o);
                }
            }
            if far.len() > MOST {
                return vec![];
            }
        }
        let mut open: Vec<usize> = far.into_keys().collect();
        open.sort_unstable();
        let place: HashMap<usize, usize> = open.iter().enumerate().map(|(i, &t)| (t, i)).collect();
        let (paint, rest) = (open.len(), open.len() + 1);
        let mut flow = Flow::new(open.len() + 2);
        for (i, &t) in open.iter().enumerate() {
            // A strip of this width saves its two long sides and costs its area.
            flow.join(i, rest, m.cross(t).length() / 2.0 * 2.0 / width.max(1e-9));
            for k in (0..3).filter(|&k| self.nb[t][k] != NONE) {
                let o = self.nb[t][k] as usize;
                let edge = m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize]);
                match place.get(&o) {
                    Some(&j) if i < j => flow.join(i, j, edge),
                    Some(_) => {}
                    None if on[o] => flow.join(paint, i, edge),
                    None => flow.join(i, rest, edge),
                }
            }
        }
        let fill = flow.cut(paint, rest);
        open.into_iter().enumerate().filter(|(i, _)| fill[*i]).map(|(_, t)| t).collect()
    }

    /// The painted area with slivers too narrow to see on whichever side makes its edge shorter.
    /// Models have them along folds, and painted or bare by accident, one leads the seam across a
    /// face that is not painted. Those as wide as `width` stay, and so does whatever many of them
    /// make up together. Returns `None` when nothing changes.
    pub fn without_slivers(&self, painted: &[bool], width: f64) -> Option<Vec<bool>> {
        const MOST: usize = 300_000;
        let m = &self.m;
        let long = |t: usize, k: usize| m.v[m.t[t][k] as usize].distance(m.v[m.t[t][(k + 1) % 3] as usize]);
        let thin = |t: usize| m.cross(t).length() < width * (0..3).map(|k| long(t, k)).fold(0.0, f64::max);
        let seam = |t: usize| self.nb[t].iter().any(|&o| o != NONE && painted[o as usize] != painted[t]);
        let mut line: Vec<usize> = (0..painted.len()).into_par_iter().filter(|&t| seam(t) && thin(t)).collect();
        let mut place: HashMap<usize, usize> = line.iter().enumerate().map(|(i, &t)| (t, i)).collect();
        let mut i = 0;
        while i < line.len() {
            for &o in self.nb[line[i]].iter().filter(|o| **o != NONE) {
                let o = o as usize;
                if !place.contains_key(&o) && thin(o) {
                    place.insert(o, line.len());
                    line.push(o);
                }
            }
            i += 1;
            if line.len() > MOST {
                return None;
            }
        }
        let (paint, rest) = (line.len(), line.len() + 1);
        let mut flow = Flow::new(line.len() + 2);
        for (i, &t) in line.iter().enumerate() {
            for k in (0..3).filter(|&k| self.nb[t][k] != NONE) {
                let o = self.nb[t][k] as usize;
                match place.get(&o) {
                    Some(&j) if i < j => flow.join(i, j, long(t, k)),
                    Some(_) => {}
                    None if painted[o] => flow.join(paint, i, long(t, k)),
                    None => flow.join(i, rest, long(t, k)),
                }
            }
        }
        let side = flow.cut(paint, rest);
        let mut out = painted.to_vec();
        let mut left: BTreeSet<usize> = line.iter().enumerate().filter(|(i, t)| side[*i] != painted[**t]).map(|x| *x.1).collect();
        let changed: HashSet<usize> = left.iter().copied().collect();
        while let Some(first) = left.pop_first() {
            let to = !painted[first];
            let (mut spot, mut i) = (vec![first], 0);
            // Its edges against the side it goes to.
            let mut edges: Vec<[DVec3; 2]> = Vec::new();
            while i < spot.len() {
                let t = spot[i];
                for k in (0..3).filter(|&k| self.nb[t][k] != NONE) {
                    let o = self.nb[t][k] as usize;
                    if painted[o] != to && left.remove(&o) {
                        spot.push(o);
                    } else if painted[o] == to && !changed.contains(&o) {
                        edges.push([m.v[m.t[t][k] as usize], m.v[m.t[t][(k + 1) % 3] as usize]]);
                    }
                }
                i += 1;
            }
            // Many side by side can be a face.
            let near = |p: DVec3| {
                edges.iter().any(|[a, b]| {
                    let d = *b - *a;
                    p.distance(*a + d * ((p - *a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0)) < width
                })
            };
            let narrow = spot.par_iter().all(|&t| {
                let [a, b, c] = m.tri(t);
                near((a + b + c) / 3.0) && near((a + b) * 0.5) && near((b + c) * 0.5) && near((c + a) * 0.5)
            });
            if narrow {
                spot.into_iter().for_each(|t| out[t] = to);
            }
        }
        (out != painted).then_some(out)
    }

    /// The painted area with its edge moved outward, along the surface. Large triangles at the
    /// edge are divided first; then there is a new mesh too.
    pub fn grow(&self, painted: &[bool], by: f64) -> (Option<TriMesh>, Vec<bool>) {
        let mut on = painted.to_vec();
        let Some(paint) = Painted::new(&self.m, painted) else { return (None, on) };
        let finer = self.refine(
            |m, t| {
                let [a, b, c] = m.tri(t);
                let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
                let near = || paint.far((a + b + c) / 3.0) < by + long;
                if long > by * 0.5 && near() { by * 0.5 } else { f64::INFINITY }
            },
            &mut on,
        );
        let own;
        let nb = match &finer {
            Some(m) => {
                own = m.neighbors();
                &own
            }
            None => &self.nb,
        };
        let m = finer.as_ref().unwrap_or(&self.m);
        let mut line: Vec<usize> = (0..on.len()).filter(|&t| on[t]).collect();
        while let Some(t) = line.pop() {
            for &o in nb[t].iter().filter(|o| **o != NONE) {
                let o = o as usize;
                if !on[o] && paint.far(m.tri(o).iter().sum::<DVec3>() / 3.0) <= by {
                    on[o] = true;
                    line.push(o);
                }
            }
        }
        (finer, on)
    }

    /// The same surface with every triangle a plane crosses divided along it.
    pub fn divided(&self, o: DVec3, n: DVec3, painted: &[bool]) -> (TriMesh, Vec<bool>) {
        let m = &self.m;
        let up: Vec<f64> = m.v.par_iter().map(|p| (*p - o).dot(n)).collect();
        let near = m.bounds().size().length() * 1e-6;
        let mut out = TriMesh { v: m.v.clone(), t: Vec::with_capacity(m.t.len()) };
        let mut on = Vec::with_capacity(m.t.len());
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        for (i, t) in m.t.iter().enumerate() {
            let e = [0, 1, 2].map(|k| {
                let (a, b) = (t[k].min(t[(k + 1) % 3]), t[k].max(t[(k + 1) % 3]));
                let (ha, hb) = (up[a as usize], up[b as usize]);
                // Not where it only just passes a corner.
                (ha.abs() > near && hb.abs() > near && (ha > 0.0) != (hb > 0.0)).then(|| {
                    *mids.entry((a, b)).or_insert_with(|| {
                        out.v.push(m.v[a as usize].lerp(m.v[b as usize], ha / (ha - hb)));
                        out.v.len() as u32 - 1
                    })
                })
            });
            crate::select::split(t, e, &out.v, &mut out.t);
            on.resize(out.t.len(), painted[i]);
        }
        (out, on)
    }

    /// The area a flat cut would take off, on a surface divided along it. Through `spots` alone,
    /// or through everything the plane crosses.
    pub fn cut_area(&self, o: DVec3, n: DVec3, spots: &[DVec3], painted: &[bool]) -> Result<(TriMesh, Vec<bool>, Vec<bool>), CutError> {
        let field = plane_field(&self.m, o, n);
        let all = rings(&self.m, &self.nb, &field);
        let chosen = (!spots.is_empty()).then(|| rings_near(&self.m, &all, o, n, spots));
        let reach = if chosen.is_some() { Reach::Here } else { Reach::Everywhere };
        let cut = cut_shells(&self.m, &self.nb, self.shells(), &field, chosen.as_deref(), true, reach)?;
        let (m, painted) = self.divided(o, n, painted);
        let side = |up: bool| {
            let mut all = TriMesh { v: vec![], t: vec![] };
            for (p, _) in cut.parts.iter().zip(&cut.positive).filter(|(_, u)| **u == up) {
                let at = all.v.len() as u32;
                all.v.extend(&p.v);
                all.t.extend(p.t.iter().map(|t| t.map(|k| k + at)));
            }
            let tree = Bvh::new(&all);
            (all, tree)
        };
        let [off, rest] = [side(true), side(false)];
        let taken = (0..m.t.len())
            .into_par_iter()
            .map(|t| {
                let p = m.tri(t).iter().sum::<DVec3>() / 3.0;
                let far = |s: &(TriMesh, Bvh)| s.1.nearest(&s.0, p).map_or(f64::INFINITY, |h| h.p.distance(p));
                let [a, b] = [far(&off), far(&rest)];
                // On both where blocks touch; then the side of the plane says it.
                if (a - b).abs() < 1e-7 { (p - o).dot(n) > 0.0 } else { a < b }
            })
            .collect();
        Ok((m, painted, taken))
    }

    /// Triangles inside an outline drawn on the screen. `flat` puts a point on the screen. With
    /// `seen`, which gives the ray that shows a point, only what isn't hidden behind anything.
    pub fn framed(&self, outline: &[DVec2], flat: impl Fn(DVec3) -> Option<DVec2> + Sync, seen: Option<Sight>) -> Vec<usize> {
        let m = &self.m;
        let near = m.bounds().size().length() * 1e-5;
        (0..m.t.len())
            .into_par_iter()
            .filter(|&t| {
                let [a, b, c] = m.tri(t);
                let mid = (a + b + c) / 3.0;
                if !flat(mid).is_some_and(|p| cap::inside(p, outline)) {
                    return false;
                }
                let Some(ray) = seen else { return true };
                [mid, mid.lerp(a, 0.7), mid.lerp(b, 0.7), mid.lerp(c, 0.7)].into_iter().any(|p| {
                    let Some((o, d)) = ray(p) else { return false };
                    d.dot(m.normal(t)) < 0.0 && self.pick(o, d).is_some_and(|h| h.tri == t || h.p.distance(p) < near)
                })
            })
            .collect()
    }
}

/// The ray that shows a point, or `None` for a point that is cut away.
pub type Sight<'a> = &'a (dyn Fn(DVec3) -> Option<(DVec3, DVec3)> + Sync);

/// The painted triangles alone, to measure from.
struct Painted {
    m: TriMesh,
    tree: Bvh,
}

impl Painted {
    fn new(m: &TriMesh, on: &[bool]) -> Option<Painted> {
        let t: Vec<[u32; 3]> = m.t.iter().zip(on).filter(|(_, on)| **on).map(|(t, _)| *t).collect();
        if t.is_empty() {
            return None;
        }
        let m = TriMesh { v: m.v.clone(), t };
        let tree = Bvh::new(&m);
        Some(Painted { m, tree })
    }
    fn far(&self, p: DVec3) -> f64 {
        self.tree.nearest(&self.m, p).map_or(f64::INFINITY, |h| h.p.distance(p))
    }
}

/// The cheapest way to separate two nodes, by filling every way between them until none is left.
pub(crate) struct Flow {
    /// Where each link goes and what still fits through it. Links come in pairs, there and back.
    links: Vec<(usize, f64)>,
    at: Vec<Vec<usize>>,
}

impl Flow {
    pub(crate) fn new(nodes: usize) -> Flow {
        Flow { links: vec![], at: vec![vec![]; nodes] }
    }

    pub(crate) fn join(&mut self, a: usize, b: usize, room: f64) {
        for (from, to) in [(a, b), (b, a)] {
            self.at[from].push(self.links.len());
            self.links.push((to, room));
        }
    }

    /// Steps from the start to every node that can still be reached.
    fn steps(&self, from: usize) -> Vec<u32> {
        let mut far = vec![NONE; self.at.len()];
        far[from] = 0;
        let mut line = std::collections::VecDeque::from([from]);
        while let Some(i) = line.pop_front() {
            for &l in &self.at[i] {
                let (to, room) = self.links[l];
                if room > 1e-9 && far[to] == NONE {
                    far[to] = far[i] + 1;
                    line.push_back(to);
                }
            }
        }
        far
    }

    /// Which nodes stay with the start.
    pub(crate) fn cut(&mut self, from: usize, to: usize) -> Vec<bool> {
        loop {
            let far = self.steps(from);
            if far[to] == NONE {
                return far.into_iter().map(|f| f != NONE).collect();
            }
            let mut next = vec![0usize; self.at.len()];
            let mut way: Vec<usize> = Vec::new();
            loop {
                let i = way.last().map_or(from, |&l| self.links[l].0);
                if i == to {
                    let least = way.iter().map(|&l| self.links[l].1).fold(f64::INFINITY, f64::min);
                    for &l in &way {
                        self.links[l].1 -= least;
                        self.links[l ^ 1].1 += least;
                    }
                    way.clear();
                    continue;
                }
                match self.at[i].get(next[i]) {
                    Some(&l) if self.links[l].1 > 1e-9 && far[self.links[l].0] == far[i] + 1 => way.push(l),
                    Some(_) => next[i] += 1,
                    None => match way.pop() {
                        // A dead end. The link that led here is passed over from now on.
                        Some(l) => next[self.links[l ^ 1].0] += 1,
                        None => break,
                    },
                }
            }
        }
    }
}
