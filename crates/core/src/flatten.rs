//! Trimming the bottom of a part flat, and what then touches the print bed. Down is -Z.

use crate::cap;
use crate::cut::{cut_shells, plane_field, CutError, Reach};
use crate::mesh::{flood, TriMesh, NONE};
use crate::select::Surface;
use crate::shells::{tolerance, Shells};
use glam::{DVec2, DVec3};
use std::collections::HashMap;

/// What lies this close to the bed is printed right on it, mm: about one thin layer.
pub const TOUCH: f64 = 0.05;
/// The floor lies this much higher than asked for, mm. A flat side at exactly that height would
/// otherwise stay as a film with no thickness.
const CLEAR: f64 = 1e-3;
/// Heights this close are the same, mm.
const SAME: f64 = 1e-6;
/// Surfaces that face down at least this much lie on the bed, rather than rise from it.
const DOWN: f64 = 0.5;
/// Spots smaller than this don't count, mm².
const SPECK: f64 = 0.1;
/// How far a part may lean before it tips over, as a share of how high its middle lies.
const LEAN: f64 = 0.05;

/// What of a part touches the bed.
#[derive(Clone, Debug, Default)]
pub struct Foot {
    /// The surface that does, where it is on the part.
    pub patch: TriMesh,
    /// Its outline.
    pub rim: Vec<[DVec3; 2]>,
    /// How many separate spots it makes up.
    pub spots: usize,
    /// mm², counted once where shells overlap.
    pub area: f64,
    /// The part stands by itself on them.
    pub stands: bool,
}

/// A part with its bottom trimmed.
#[derive(Clone, Debug)]
pub struct Flat {
    pub mesh: TriMesh,
    pub foot: Foot,
    /// Height of the new floor.
    pub floor: f64,
    /// Thickness of a layer left on the bed that is too thin to print.
    pub layer: Option<f64>,
    /// A hollow inside the part is open at the bottom now.
    pub opened: bool,
    /// How many pieces it falls into that were held together by what is cut off.
    pub pieces: usize,
}

/// Cuts `by` mm off the bottom of a part. `thinnest` is the thinnest wall that prints.
pub fn flatten(s: &Surface, by: f64, thinnest: f64) -> Result<Flat, CutError> {
    let b = s.m.bounds();
    if by <= 0.0 {
        return Ok(Flat { foot: foot(&s.m, b.min.z), mesh: s.m.clone(), floor: b.min.z, layer: None, opened: false, pieces: 1 });
    }
    let floor = b.min.z + by + CLEAR;
    let (mesh, opened) = above(&s.m, &s.nb, floor)?;
    let mesh = mesh.without_specks(thinnest).unwrap_or(mesh);
    if mesh.t.is_empty() {
        return Err(CutError::Misses);
    }
    let foot = foot(&mesh, floor);
    let pieces = 1 + groups(&mesh, None).saturating_sub(groups(&s.m, Some(s.shells())));
    let layer = layer(s, &foot.patch, thinnest);
    Ok(Flat { mesh, foot, floor, layer, opened, pieces })
}

/// What of a closed mesh lies above a height, closed again there, and whether that opens a hollow.
/// Shells stay shells, as they do in a cut.
pub fn above(m: &TriMesh, nb: &[[u32; 3]], floor: f64) -> Result<(TriMesh, bool), CutError> {
    if nb.iter().any(|n| n.contains(&NONE)) {
        return Err(CutError::OpenMesh);
    }
    let (label, count) = m.shells(nb);
    let mut reach = vec![(f64::INFINITY, f64::NEG_INFINITY); count];
    for (t, &l) in m.t.iter().zip(&label) {
        let r = &mut reach[l as usize];
        for &k in t {
            let z = m.v[k as usize].z;
            *r = (r.0.min(z), r.1.max(z));
        }
    }
    let crossed = |t: usize| reach[label[t] as usize].0 < floor && reach[label[t] as usize].1 > floor + SAME;
    let mut out = m.subset((0..m.t.len()).filter(|&t| reach[label[t] as usize].0 >= floor));
    // Only the shells the floor runs through are worked on.
    let part = m.subset((0..m.t.len()).filter(|&t| crossed(t)));
    if part.t.is_empty() {
        return Ok((out, false));
    }
    let nb = part.neighbors();
    let (label, count) = part.shells(&nb);
    let mut volume = vec![0.0; count];
    let o = part.v[0];
    for (t, &l) in part.t.iter().zip(&label) {
        let [a, b, c] = t.map(|k| part.v[k as usize] - o);
        volume[l as usize] += a.dot(b.cross(c));
    }
    let opened = volume.iter().any(|v| *v < 0.0);
    let mut field = plane_field(&part, DVec3::Z * floor, DVec3::Z);
    // Flat tops right at the floor go with what is below them, or a film of it would stay.
    field.iter_mut().filter(|x| x.abs() < SAME).for_each(|x| *x = -SAME);
    let shells = Shells { label, count, links: vec![] };
    let p = cut_shells(&part, &nb, &shells, &field, None, true, Reach::Everywhere)?;
    p.parts.iter().zip(&p.positive).filter(|x| *x.1).for_each(|x| out.append(x.0));
    Ok((out, opened))
}

/// How many pieces a mesh makes up. Shells that touch are one.
fn groups(m: &TriMesh, known: Option<&Shells>) -> usize {
    let own;
    let s = match known {
        Some(s) => s,
        None => {
            own = Shells::new(m, &m.neighbors());
            &own
        }
    };
    let mut on: Vec<Vec<usize>> = vec![Vec::new(); s.count];
    for &(a, b, _) in &s.links {
        on[a as usize].push(b as usize);
        on[b as usize].push(a as usize);
    }
    flood(s.count, |i, f| on[i].iter().for_each(|&j| f(j))).1
}

/// What of a part touches a bed at this height.
pub fn foot(m: &TriMesh, floor: f64) -> Foot {
    let top = floor + TOUCH;
    let low = |k: u32| m.v[k as usize].z < top;
    let mut v: Vec<DVec3> = Vec::new();
    let mut names: HashMap<(u32, u32), u32> = HashMap::new();
    let mut t: Vec<[u32; 3]> = Vec::new();
    for (i, tri) in m.t.iter().enumerate() {
        if !tri.iter().any(|&k| low(k)) || m.normal(i).z > -DOWN {
            continue;
        }
        // The part of the triangle that is low enough. Both sides of an edge find the same point.
        let mut own: Vec<u32> = Vec::with_capacity(4);
        let mut add = |key: (u32, u32), p: DVec3| {
            own.push(*names.entry(key).or_insert_with(|| {
                v.push(p);
                v.len() as u32 - 1
            }))
        };
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if low(a) {
                add((a, a), m.v[a as usize]);
            }
            if low(a) != low(b) {
                let (a, b) = (a.min(b), a.max(b));
                let (p, q) = (m.v[a as usize], m.v[b as usize]);
                add((a, b), p.lerp(q, (top - p.z) / (q.z - p.z)));
            }
        }
        t.extend((2..own.len()).map(|k| [own[0], own[k - 1], own[k]]));
    }
    let patch = TriMesh { v, t };
    let mut uses: HashMap<(u32, u32), u32> = HashMap::new();
    for (a, b) in patch.t.iter().flat_map(|t| (0..3).map(|k| (t[k], t[(k + 1) % 3]))) {
        *uses.entry((a.min(b), a.max(b))).or_default() += 1;
    }
    let mut rim: Vec<(u32, u32)> = uses.into_iter().filter(|e| e.1 == 1).map(|e| e.0).collect();
    rim.sort_unstable();
    let rim = rim.into_iter().map(|(a, b)| [patch.v[a as usize], patch.v[b as usize]]).collect();
    let (spots, area) = spots(&patch);
    let spots = spots.max(!patch.t.is_empty() as usize);
    let stands = stands(m, &patch, floor);
    Foot { patch, rim, spots, area, stands }
}

/// How many spots a patch makes up, and their area seen from below. Shells pushed into each other
/// lie on the bed twice in places, which makes one spot of them.
fn spots(p: &TriMesh) -> (usize, f64) {
    const FINE: f64 = 400.0;
    let (label, n) = p.shells(&p.neighbors());
    let mut area: f64 = (0..p.t.len()).map(|t| p.cross(t).z.abs() / 2.0).sum();
    if n < 2 {
        return (n, area);
    }
    let b = p.bounds();
    let cell = (b.size().truncate().max_element() / FINE).max(1e-6);
    let mut home: Vec<u32> = (0..n as u32).collect();
    fn find(h: &[u32], mut i: u32) -> u32 {
        while h[i as usize] != i {
            i = h[i as usize];
        }
        i
    }
    let mut on: HashMap<(i32, i32), Vec<u32>> = HashMap::new();
    for (t, &l) in label.iter().enumerate() {
        let c = p.tri(t).map(|q| (q - b.min).truncate() / cell);
        let (lo, hi) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
        for y in (lo.y - 0.5).ceil() as i32..=(hi.y - 0.5).floor() as i32 {
            for x in (lo.x - 0.5).ceil() as i32..=(hi.x - 0.5).floor() as i32 {
                if cap::inside(DVec2::new(x as f64 + 0.5, y as f64 + 0.5), &c) {
                    let l0 = on.entry((x, y)).or_default();
                    if !l0.contains(&l) {
                        l0.push(l);
                    }
                }
            }
        }
    }
    for l in on.values().filter(|l| l.len() > 1) {
        area -= (l.len() - 1) as f64 * cell * cell;
        for &k in &l[1..] {
            let (a, b) = (find(&home, l[0]), find(&home, k));
            home[b as usize] = a;
        }
    }
    // Specks of the surface beside a spot aren't worth telling.
    let mut size = vec![0.0; n];
    (0..p.t.len()).for_each(|t| size[find(&home, label[t]) as usize] += p.cross(t).z.abs() / 2.0);
    (size.iter().filter(|a| **a > SPECK).count(), area.max(0.0))
}

/// Whether a part stands by itself: its middle lies well over what touches the bed.
fn stands(m: &TriMesh, patch: &TriMesh, floor: f64) -> bool {
    let mut l: Vec<DVec2> = patch.v.iter().map(|p| p.truncate()).collect();
    let o = m.bounds().center();
    let (mut mid, mut volume) = (DVec3::ZERO, 0.0);
    for t in 0..m.t.len() {
        let [a, b, c] = m.tri(t).map(|p| p - o);
        let v = a.dot(b.cross(c));
        mid += (a + b + c) * (v / 4.0);
        volume += v;
    }
    if l.len() < 3 || volume <= 0.0 {
        return false;
    }
    let mid = o + mid / volume;
    // The hull round all spots, one side after the other.
    l.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    let half = |l: &mut dyn Iterator<Item = DVec2>| {
        let mut h: Vec<DVec2> = Vec::new();
        for p in l {
            while h.len() > 1 && (h[h.len() - 1] - h[h.len() - 2]).perp_dot(p - h[h.len() - 2]) <= 0.0 {
                h.pop();
            }
            h.push(p);
        }
        h.pop();
        h
    };
    let mut hull = half(&mut l.iter().copied());
    hull.extend(half(&mut l.iter().rev().copied()));
    let room = (0..hull.len())
        .map(|i| {
            let (a, b) = (hull[i], hull[(i + 1) % hull.len()]);
            (b - a).normalize_or_zero().perp_dot(mid.truncate() - a)
        })
        .fold(f64::INFINITY, f64::min);
    hull.len() > 2 && room > (mid.z - floor) * LEAN
}

/// Thickness of what is left over the new floor where that is a flat layer thinner than `limit`,
/// such as the rest of a base that was nearly all cut away.
fn layer(s: &Surface, patch: &TriMesh, limit: f64) -> Option<f64> {
    /// Flat tops face up at least this much. Round sides only leave an edge.
    const TOP: f64 = 0.95;
    const LEAST: f64 = 1.0;
    const EVEN: f64 = 0.15;
    let tol = tolerance(&s.m.bounds());
    let total: f64 = (0..patch.t.len()).map(|t| patch.cross(t).length() / 2.0).sum();
    let step = (total.sqrt() / 60.0).max(limit * 0.5);
    let over = |p: DVec3| {
        let near = s.tree.ray(&s.m, p, DVec3::Z, 1e-6, limit)?;
        let out = s.tree.way_out(&s.m, p, DVec3::Z, tol).filter(|t| *t < limit)?.max(near.t);
        let far = s.tree.ray(&s.m, p, DVec3::Z, out - 1e-4, out + 1e-3)?;
        (s.m.normal(far.tri).z > TOP).then_some(out)
    };
    let mut found: Vec<(f64, f64)> = Vec::new();
    for t in 0..patch.t.len() {
        let [a, b, c] = patch.tri(t);
        let own = patch.cross(t).length() / 2.0;
        let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
        let n = (long / step).ceil().clamp(1.0, 200.0) as usize;
        let each = own / (n * n) as f64;
        for i in 0..n {
            for j in 0..2 * i + 1 {
                // The middle of each of the n² small triangles.
                let (r, k) = (i as f64, (j / 2) as f64);
                let (u, w) = if j % 2 == 0 { (r + 2.0 / 3.0, k + 1.0 / 3.0) } else { (r + 1.0 / 3.0, k + 2.0 / 3.0) };
                let p = a + (b - a) * ((u - w) / n as f64) + (c - a) * (w / n as f64);
                found.extend(over(p).map(|d| (d, each)));
            }
        }
    }
    // A layer is about as thick all over. Where a gentle slope meets the floor it is any thickness.
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let all: f64 = found.iter().map(|f| f.1).sum();
    let (mut from, mut area, mut best) = (0, 0.0, (0.0, 0.0));
    for &(d, a) in &found {
        area += a;
        while d - found[from].0 > limit * EVEN {
            area -= found[from].1;
            from += 1;
        }
        if area > best.0 {
            best = (area, d);
        }
    }
    (best.0 > LEAST && best.0 > all * 0.5).then_some(best.1)
}

/// What is left above the floor of a solid that belongs to a joint of the part, if anything.
pub fn trimmed(m: &TriMesh, floor: f64) -> Option<TriMesh> {
    if m.bounds().min.z >= floor {
        return Some(m.clone());
    }
    above(m, &m.neighbors(), floor).ok().map(|r| r.0).filter(|m| !m.t.is_empty())
}
