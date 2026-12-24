//! Splitting a solid along the zero line of a value given at every vertex.
//!
//! A plane cut uses the distance to the plane, a painted cut uses a smoothed version of the
//! paint, so both go through the same code: find the rings, split the triangles they cross,
//! sort the pieces, and cap both sides with the same surface.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::mesh::{TriMesh, NONE};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

/// A closed line where a cut crosses the surface.
#[derive(Clone, Debug)]
pub struct Ring {
    pub p: Vec<DVec3>,
    pub length: f64,
    /// Triangles crossed, one per ring point.
    tris: Vec<u32>,
    /// Half edge each point lies on.
    edges: Vec<u32>,
}

/// One cut face shared by two of the resulting pieces.
#[derive(Clone, Debug)]
pub struct CutFace {
    /// `n` points out of piece `a`, into piece `b`.
    pub frame: Frame,
    /// Outline first, then holes, in the frame's plane.
    pub outline: Vec<Vec<DVec2>>,
    /// The cap itself, for reading its height and drawing it.
    pub skin: TriMesh,
    pub a: usize,
    pub b: usize,
    pub flat: bool,
}

impl CutFace {
    /// Height of the cut face over its frame at a point.
    pub fn height(&self, p: DVec2) -> f64 {
        if self.flat {
            return 0.0;
        }
        for i in 0..self.skin.t.len() {
            let t = self.skin.tri(i);
            let [a, b, c] = t.map(|q| self.frame.to_2d(q));
            let d = (b - a).perp_dot(c - a);
            if d.abs() < 1e-12 {
                continue;
            }
            let w1 = (p - a).perp_dot(c - a) / d;
            let w2 = (b - a).perp_dot(p - a) / d;
            if w1 >= -1e-9 && w2 >= -1e-9 && w1 + w2 <= 1.0 + 1e-9 {
                let h = t.map(|q| self.frame.height(q));
                return h[0] + (h[1] - h[0]) * w1 + (h[2] - h[0]) * w2;
            }
        }
        0.0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pieces {
    pub parts: Vec<TriMesh>,
    /// True for parts on the positive side of the cut.
    pub positive: Vec<bool>,
    pub faces: Vec<CutFace>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutError {
    Misses,
    NoRingChosen,
    StillJoined,
    OpenMesh,
}

impl std::fmt::Display for CutError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CutError::Misses => "The cut doesn't touch this part.",
            CutError::NoRingChosen => "Choose at least one ring to cut.",
            CutError::StillJoined => {
                "The two sides are still joined somewhere else. Include the other rings too, or close the outline all the way around."
            }
            CutError::OpenMesh => "This part has holes in its surface. Repair it first.",
        })
    }
}
impl std::error::Error for CutError {}

pub fn plane_field(m: &TriMesh, o: DVec3, n: DVec3) -> Vec<f64> {
    m.v.par_iter().map(|p| (*p - o).dot(n)).collect()
}

/// Keeps values off zero, so a cut never runs exactly through a vertex.
fn settle(f: &[f64], scale: f64) -> Vec<f64> {
    let e = scale * 1e-9;
    f.iter().map(|&x| if x.abs() < e { if x < 0.0 { -e } else { e } } else { x }).collect()
}

/// A flat cut that leaves tiny tips on their neighbor instead of making parts of them.
/// A tip is a piece joined at one plain face, smaller than `volume`, that reaches no
/// further than `reach` past the plane. `None` when nothing but tips would come off.
pub fn cut_but_tips(
    m: &TriMesh, nb: &[[u32; 3]], o: DVec3, n: DVec3, volume: f64, reach: f64,
) -> Result<Option<Pieces>, CutError> {
    let field = plane_field(m, o, n);
    let whole = cut(m, nb, &field, None, true)?;
    let all = rings(m, nb, &field);
    let mut keep: Vec<bool> = vec![true; all.len()];
    for (i, p) in whole.parts.iter().enumerate() {
        let far = p.v.iter().map(|v| (*v - o).dot(n).abs()).fold(0.0, f64::max);
        let mut on = whole.faces.iter().filter(|f| f.a == i || f.b == i);
        let (Some(f), None) = (on.next(), on.next()) else { continue };
        if p.volume() >= volume || far > reach || f.outline.len() != 1 {
            continue;
        }
        let at = f.frame.at(f.outline[0][0], 0.0);
        let near = |r: &Ring| r.p.iter().map(|q| q.distance_squared(at)).fold(f64::INFINITY, f64::min);
        if let Some(r) = (0..all.len()).min_by(|&a, &b| near(&all[a]).total_cmp(&near(&all[b]))) {
            keep[r] = false;
        }
    }
    if keep.iter().all(|k| *k) {
        return Ok(Some(whole));
    }
    let chosen: Vec<usize> = (0..all.len()).filter(|&i| keep[i]).collect();
    if chosen.is_empty() {
        return Ok(None);
    }
    // Where what is left doesn't separate anything, the plain cut stands.
    Ok(Some(cut(m, nb, &field, Some(&chosen), true).unwrap_or(whole)))
}

/// Every closed line where the field changes sign, longest first.
pub fn rings(m: &TriMesh, nb: &[[u32; 3]], field: &[f64]) -> Vec<Ring> {
    let scale = m.bounds().size().max_element();
    rings_settled(m, nb, &settle(field, scale))
}

fn rings_settled(m: &TriMesh, nb: &[[u32; 3]], f: &[f64]) -> Vec<Ring> {
    let neg = |k: u32| f[k as usize] < 0.0;
    let crossed: Vec<u32> = (0..m.t.len() as u32)
        .into_par_iter()
        .filter(|&i| {
            let t = m.t[i as usize];
            neg(t[0]) != neg(t[1]) || neg(t[1]) != neg(t[2])
        })
        .collect();
    let mut seen: HashSet<u32> = HashSet::with_capacity(crossed.len());
    let mut out = Vec::new();
    for &s in &crossed {
        if seen.contains(&s) {
            continue;
        }
        let mut r = Ring { p: vec![], length: 0.0, tris: vec![], edges: vec![] };
        let mut t = s;
        let closed = loop {
            seen.insert(t);
            let tri = m.t[t as usize];
            // Leave over the edge that goes from the positive to the negative side, so every
            // ring runs the same way round.
            let k = (0..3).find(|&k| !neg(tri[k]) && neg(tri[(k + 1) % 3])).unwrap();
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            r.p.push(crossing(m, f, a, b));
            r.tris.push(t);
            r.edges.push(t * 3 + k as u32);
            t = nb[t as usize][k];
            if t == s {
                break true;
            }
            if t == NONE || seen.contains(&t) {
                break false;
            }
        };
        if closed && r.p.len() >= 3 {
            r.length = (0..r.p.len()).map(|i| r.p[i].distance(r.p[(i + 1) % r.p.len()])).sum();
            out.push(r);
        }
    }
    out.sort_by(|a, b| b.length.total_cmp(&a.length));
    out
}

fn crossing(m: &TriMesh, f: &[f64], a: u32, b: u32) -> DVec3 {
    // Same order for both triangles, so the point is bit for bit the same.
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let (fa, fb) = (f[a as usize], f[b as usize]);
    m.v[a as usize].lerp(m.v[b as usize], fa / (fa - fb))
}

/// Cuts along the chosen rings (indices into [`rings`]), or along all of them.
/// Side a (positive field) is listed before side b for each cut face.
pub fn cut(
    m: &TriMesh, nb: &[[u32; 3]], field: &[f64], chosen: Option<&[usize]>, flat: bool,
) -> Result<Pieces, CutError> {
    if nb.iter().any(|n| n.contains(&NONE)) {
        return Err(CutError::OpenMesh);
    }
    let f = settle(field, m.bounds().size().max_element());
    let all = rings_settled(m, nb, &f);
    if all.is_empty() {
        return Err(CutError::Misses);
    }
    let rings: Vec<&Ring> = match chosen {
        Some(c) => c.iter().filter_map(|&i| all.get(i)).collect(),
        None => all.iter().collect(),
    };
    if rings.is_empty() {
        return Err(CutError::NoRingChosen);
    }

    // Split the crossed triangles.
    let mut v = m.v.clone();
    let mut ring_verts: Vec<Vec<u32>> = Vec::new();
    let mut on_edge: HashMap<u32, u32> = HashMap::new();
    let mut split: HashSet<u32> = HashSet::new();
    for r in &rings {
        let mut ids = Vec::with_capacity(r.p.len());
        for i in 0..r.p.len() {
            let id = v.len() as u32;
            v.push(r.p[i]);
            ids.push(id);
            on_edge.insert(r.edges[i], id);
            // The same point seen from the next triangle.
            let next = r.tris[(i + 1) % r.tris.len()];
            let here = r.edges[i] / 3;
            let k = (0..3)
                .find(|&k| {
                    nb[next as usize][k] == here && {
                        let (a, b) = (m.t[next as usize][k], m.t[next as usize][(k + 1) % 3]);
                        f[a as usize] < 0.0 && f[b as usize] >= 0.0
                    }
                })
                .unwrap();
            on_edge.insert(next * 3 + k as u32, id);
            split.insert(r.tris[i]);
        }
        ring_verts.push(ids);
    }

    let mut t = Vec::with_capacity(m.t.len() + split.len() * 2);
    for (i, tri) in m.t.iter().enumerate() {
        if !split.contains(&(i as u32)) {
            t.push(*tri);
            continue;
        }
        // The corner alone on its side.
        let s = tri.map(|k| f[k as usize] >= 0.0);
        let k = if s[1] == s[2] { 0 } else if s[0] == s[2] { 1 } else { 2 };
        let (a, b, c) = (tri[k], tri[(k + 1) % 3], tri[(k + 2) % 3]);
        let p = on_edge[&(i as u32 * 3 + k as u32)];
        let q = on_edge[&(i as u32 * 3 + ((k + 2) % 3) as u32)];
        t.push([a, p, q]);
        // Take the shorter diagonal of the remaining quad.
        let (vp, vq) = (v[p as usize], v[q as usize]);
        if vp.distance_squared(v[c as usize]) <= vq.distance_squared(v[b as usize]) {
            t.extend([[p, b, c], [p, c, q]]);
        } else {
            t.extend([[p, b, q], [b, c, q]]);
        }
    }

    // Pieces connected over anything but the cut. Every new triangle keeps at least one
    // original corner, and those are shared exactly where the surface is still joined.
    let originals = m.v.len() as u32;
    let mut up: Vec<u32> = (0..originals).collect();
    fn root(up: &mut [u32], mut i: u32) -> u32 {
        while up[i as usize] != i {
            up[i as usize] = up[up[i as usize] as usize];
            i = up[i as usize];
        }
        i
    }
    for tri in &t {
        let mut first = NONE;
        for &k in tri.iter().filter(|&&k| k < originals) {
            let r = root(&mut up, k);
            if first == NONE { first = r } else { up[r as usize] = first }
        }
    }
    let mut names: HashMap<u32, usize> = HashMap::new();
    let mut label = vec![0usize; m.v.len()];
    for tri in &t {
        for &k in tri.iter().filter(|&&k| k < originals) {
            let r = root(&mut up, k);
            let n = names.len();
            label[k as usize] = *names.entry(r).or_insert(n);
        }
    }
    let count = names.len();
    let mut comp_side = vec![0u8; count];
    for &i in &split {
        for k in m.t[i as usize] {
            comp_side[label[k as usize]] |= if f[k as usize] >= 0.0 { 1 } else { 2 };
        }
    }
    if comp_side.contains(&3) {
        return Err(CutError::StillJoined);
    }

    let mut parts: Vec<TriMesh> = (0..count).map(|_| TriMesh::default()).collect();
    for tri in &t {
        let k = tri.iter().find(|&&k| k < originals).unwrap();
        parts[label[*k as usize]].t.push(*tri);
    }

    // Cap each outline, on both sides, with the same surface.
    let mut moved_to: Vec<usize> = (0..count).collect();
    let comp_of = |moved_to: &[usize], ri: usize, positive: bool| -> usize {
        let tri = m.t[rings[ri].tris[0] as usize];
        let k = tri.iter().find(|&&k| (f[k as usize] >= 0.0) == positive).unwrap();
        let mut c = label[*k as usize];
        while moved_to[c] != c {
            c = moved_to[c];
        }
        c
    };
    let mut out = Pieces::default();
    let mut faces: Vec<CutFace> = Vec::new();
    for group in group_rings(m, &f, &rings) {
        let outer: Vec<DVec3> = rings[group[0]].p.clone();
        // Rings run the way the positive piece's cap does.
        let loops: Vec<Vec<DVec3>> = group.iter().map(|&r| rings[r].p.clone()).collect();
        let ids: Vec<u32> = group.iter().flat_map(|&r| ring_verts[r].iter().copied()).collect();
        let c = outer.iter().sum::<DVec3>() / outer.len() as f64;
        let frame = Frame::new(c, cap::loop_normal(&loops[0]));
        let filled = cap::fill(&loops, &frame, !flat);
        if filled.rough {
            out.warnings.push("One cut face folds over itself. Try moving the cut a little.".into());
        }
        let base = v.len() as u32;
        v.extend_from_slice(&filled.extra);
        let tris: Vec<[u32; 3]> = filled
            .t
            .iter()
            .map(|t| t.map(|k| ids.get(k as usize).copied().unwrap_or_else(|| base + k - ids.len() as u32)))
            .collect();
        let (a, b) = (comp_of(&moved_to, group[0], true), comp_of(&moved_to, group[0], false));
        parts[a].t.extend(&tris);
        parts[b].t.extend(tris.iter().map(|t| [t[0], t[2], t[1]]));
        let skin = TriMesh::from_shared(&v, tris);
        // Holes may belong to a separate shell (a hollow); it goes with the outline's piece.
        for &h in &group[1..] {
            for (want, to) in [(true, a), (false, b)] {
                let from = comp_of(&moved_to, h, want);
                if from != to {
                    let moved = std::mem::take(&mut parts[from].t);
                    parts[to].t.extend(moved);
                    comp_side[from] = 0;
                    moved_to[from] = to;
                    faces.iter_mut().for_each(|fc: &mut CutFace| {
                        if fc.a == from { fc.a = to }
                        if fc.b == from { fc.b = to }
                    });
                }
            }
        }
        faces.push(CutFace {
            frame,
            outline: loops.iter().map(|l| l.iter().map(|p| frame.to_2d(*p)).collect()).collect(),
            skin,
            a,
            b,
            flat,
        });
    }

    parts.par_iter_mut().for_each(|p| *p = TriMesh::from_shared(&v, std::mem::take(&mut p.t)));
    settle_shells(&mut parts, &comp_side, &mut faces, &mut out);
    Ok(out)
}

/// Groups rings into outlines with their holes. Outlines run one way round the direction the
/// cut faces, holes the other.
fn group_rings(m: &TriMesh, f: &[f64], rings: &[&Ring]) -> Vec<Vec<usize>> {
    struct Info {
        frame: Frame,
        poly: Vec<DVec2>,
        facing: DVec3,
        hole: bool,
        area: f64,
        size: f64,
    }
    let info: Vec<Info> = rings
        .iter()
        .map(|r| {
            // From the positive side toward the negative.
            let mut down = DVec3::ZERO;
            for &t in &r.tris {
                let tri = m.t[t as usize];
                let (mut p, mut q) = ((DVec3::ZERO, 0.0), (DVec3::ZERO, 0.0));
                for k in tri {
                    let s = if f[k as usize] >= 0.0 { &mut p } else { &mut q };
                    s.0 += m.v[k as usize];
                    s.1 += 1.0;
                }
                down += (q.0 / q.1 - p.0 / p.1).normalize_or_zero();
            }
            let n = cap::loop_normal(&r.p);
            let c = r.p.iter().sum::<DVec3>() / r.p.len() as f64;
            let hole = n.dot(down) < 0.0;
            let frame = Frame::new(c, if hole { -n } else { n });
            let poly: Vec<DVec2> = r.p.iter().map(|p| frame.to_2d(*p)).collect();
            let size = poly.iter().map(|p| p.length()).fold(0.0, f64::max);
            Info { facing: frame.n, area: n.length() * 0.5, frame, poly, hole, size }
        })
        .collect();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut at = vec![usize::MAX; rings.len()];
    for i in 0..rings.len() {
        if !info[i].hole {
            at[i] = groups.len();
            groups.push(vec![i]);
        }
    }
    for i in (0..rings.len()).filter(|&i| info[i].hole) {
        let home = (0..rings.len())
            .filter(|&j| !info[j].hole && info[j].facing.dot(info[i].facing) > 0.5)
            .filter(|&j| {
                let fr = &info[j].frame;
                info[j].area > info[i].area
                    && fr.height(rings[i].p[0]).abs() < info[j].size
                    && cap::inside(fr.to_2d(rings[i].p[0]), &info[j].poly)
            })
            .min_by(|&a, &b| info[a].area.total_cmp(&info[b].area));
        match home {
            Some(j) => groups[at[j]].push(i),
            None => groups.push(vec![i]),
        }
    }
    groups
}

/// Puts shells the cut never touched (eyes, inner hollows, loose bits) with the piece they
/// sit in, and keeps overlapping shells of one side together as one part.
fn settle_shells(parts: &mut Vec<TriMesh>, side: &[u8], faces: &mut Vec<CutFace>, out: &mut Pieces) {
    let n = parts.len();
    let mut home: Vec<usize> = (0..n).collect();
    let live: Vec<usize> = (0..n).filter(|&i| !parts[i].t.is_empty()).collect();
    let trees: HashMap<usize, Bvh> =
        live.par_iter().map(|&i| (i, Bvh::new(&parts[i]))).collect();
    let boxes: Vec<_> = parts.iter().map(|p| p.bounds()).collect();
    fn find(h: &mut [usize], mut i: usize) -> usize {
        while h[i] != i {
            h[i] = h[h[i]];
            i = h[i];
        }
        i
    }
    let cut: Vec<usize> = live.iter().copied().filter(|&i| side[i] != 0).collect();
    for (x, &i) in cut.iter().enumerate() {
        for &j in &cut[x + 1..] {
            if side[i] == side[j]
                && boxes[i].overlaps(&boxes[j])
                && find(&mut home, i) != find(&mut home, j)
                && touching(&parts[i], &trees[&i], &parts[j], &trees[&j])
            {
                let (a, b) = (find(&mut home, i), find(&mut home, j));
                home[b] = a;
            }
        }
    }
    for &i in live.iter().filter(|&&i| side[i] == 0) {
        let p = parts[i].v[0];
        let best = cut
            .iter()
            .map(|&j| {
                let d = trees[&j].nearest(&parts[j], p).map_or(f64::INFINITY, |h| h.t);
                (if trees[&j].winding(&parts[j], p) > 0 { -1.0 } else { d }, j)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((_, j)) = best {
            home[i] = find(&mut home, j);
        }
    }
    let mut index = vec![usize::MAX; n];
    // Positive side first, biggest first, so the order is steady while a cut is moved.
    let mut roots: Vec<(usize, f64)> = Vec::new();
    for &i in &live {
        let r = find(&mut home, i);
        let vol = parts[i].volume();
        match roots.iter_mut().find(|x| x.0 == r) {
            Some(x) => x.1 += vol,
            None => roots.push((r, vol)),
        }
    }
    roots.sort_by(|a, b| side[a.0].cmp(&side[b.0]).then(b.1.total_cmp(&a.1)));
    for (k, (r, _)) in roots.iter().enumerate() {
        index[*r] = k;
        out.parts.push(TriMesh::default());
        out.positive.push(side[*r] == 1);
    }
    for i in live {
        let k = index[find(&mut home, i)];
        out.parts[k].append(&parts[i]);
    }
    for fc in faces.iter_mut() {
        fc.a = index[find(&mut home, fc.a)];
        fc.b = index[find(&mut home, fc.b)];
    }
    out.faces = std::mem::take(faces);
}

/// Whether two solids overlap.
fn touching(a: &TriMesh, ta: &Bvh, b: &TriMesh, tb: &Bvh) -> bool {
    if ta.winding(a, b.v[0]) > 0 || tb.winding(b, a.v[0]) > 0 {
        return true;
    }
    let hits = |m: &TriMesh, o: &TriMesh, t: &Bvh| {
        let ob = o.bounds();
        m.t.par_iter().any(|t3| {
            (0..3).any(|k| {
                let (p, q) = (m.v[t3[k] as usize], m.v[t3[(k + 1) % 3] as usize]);
                p.min(q).cmple(ob.max).all()
                    && p.max(q).cmpge(ob.min).all()
                    && t.ray(o, p, q - p, 0.0, 1.0).is_some()
            })
        })
    };
    hits(a, b, tb) || hits(b, a, ta)
}
