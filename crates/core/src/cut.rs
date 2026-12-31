//! Splitting a solid along the zero line of a value given at every vertex.
//!
//! A plane cut uses the distance to the plane, a painted cut uses a smoothed version of the
//! paint, so both go through the same code: find the rings, split the triangles they cross,
//! sort the pieces, and cap both sides with the same surface.

use crate::bvh::Bvh;
use crate::cap::{self, Filled, Frame};
use crate::mesh::{Aabb, TriMesh, NONE};
use crate::pocket::Sunk;
use crate::select::Surface;
use crate::shape::Relief;
use crate::shells::{contact, tolerance, Shells};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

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

impl Ring {
    /// A triangle the ring runs over.
    pub fn triangle(&self) -> usize {
        self.tris[0] as usize
    }
    /// All of them.
    pub fn crossed(&self) -> impl Iterator<Item = usize> + '_ {
        self.tris.iter().map(|t| *t as usize)
    }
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
    /// Whether keys may go here.
    pub keys: bool,
    /// The room between both parts, where one of them is let into the other.
    pub fill: Option<TriMesh>,
    /// What was shaped by hand, on top of the cap.
    pub relief: Option<Arc<Relief>>,
    /// The pocket one part stands in, whose walls can be moved by hand.
    pub sunk: Option<Arc<Sunk>>,
}

impl CutFace {
    /// Where the face meets the outside of both parts, also when they meet in a pocket.
    pub fn seam(&self) -> Vec<Vec<DVec3>> {
        let on = |p: &DVec2| self.frame.at(*p, self.height(*p));
        match &self.sunk {
            Some(s) => s.seam(&self.frame),
            None => self.outline.iter().map(|l| l.iter().map(on).collect()).collect(),
        }
    }

    /// The pocket, once it is made so that things in it can be changed.
    pub(crate) fn worked(&self) -> Option<&Sunk> {
        self.sunk.as_deref().filter(|s| !s.raw)
    }

    /// Height of the cut face over its frame at a point.
    pub fn height(&self, p: DVec2) -> f64 {
        self.cap_height(p) + self.relief.as_ref().map_or(0.0, |r| r.at(p))
    }

    /// The same before anything was shaped by hand.
    fn cap_height(&self, p: DVec2) -> f64 {
        if self.flat {
            return 0.0;
        }
        self.found(p).unwrap_or_else(|| self.nearest(p))
    }

    /// The same, or `None` where the cap doesn't lie over the point, whatever its outline says.
    pub fn covered(&self, p: DVec2) -> Option<f64> {
        if self.flat { Some(0.0) } else { self.found(p).map(|h| h + self.relief.as_ref().map_or(0.0, |r| r.at(p))) }
    }

    /// Looks along another direction at the same face, as keys do that have to go in that way.
    pub fn turn(&mut self, n: DVec3) {
        let was = self.frame;
        let frame = Frame::new(was.o, n);
        // The outline has to come from where the rim really is. A point of it on the old plane is
        // off by as much as the face is high there.
        let mut rim: HashMap<(u32, u32), i32> = HashMap::new();
        for t in &self.skin.t {
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                *rim.entry((a.min(b), a.max(b))).or_default() += 1;
            }
        }
        let mut on: Vec<u32> = rim.into_iter().filter(|e| e.1 == 1).flat_map(|e| [e.0 .0, e.0 .1]).collect();
        on.sort_unstable();
        on.dedup();
        let rim: Vec<(DVec2, DVec3)> = on.into_iter().map(|i| self.skin.v[i as usize]).map(|p| (was.to_2d(p), p)).collect();
        let place = |q: DVec2| {
            let near = rim.iter().min_by(|a, b| a.0.distance_squared(q).total_cmp(&b.0.distance_squared(q)));
            match near {
                Some((at, p)) if at.distance(q) < 1e-6 => *p,
                _ => was.at(q, self.height(q)),
            }
        };
        self.outline = self.outline.iter().map(|l| l.iter().map(|q| frame.to_2d(place(*q))).collect()).collect();
        self.frame = frame;
        // Seen at an angle even a level face has its heights.
        self.flat = false;
    }

    fn found(&self, p: DVec2) -> Option<f64> {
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
                return Some(h[0] + (h[1] - h[0]) * w1 + (h[2] - h[0]) * w2);
            }
        }
        None
    }

    /// Height of the closest spot of the cap, for points a hair beside it.
    fn nearest(&self, p: DVec2) -> f64 {
        let mut best = (f64::INFINITY, 0.0);
        for t in &self.skin.t {
            for k in 0..3 {
                let [a, b] = [t[k], t[(k + 1) % 3]].map(|i| self.skin.v[i as usize]);
                let (q, d) = (self.frame.to_2d(a), self.frame.to_2d(b) - self.frame.to_2d(a));
                let by = ((p - q).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0);
                let far = (q + d * by).distance_squared(p);
                if far < best.0 {
                    best = (far, self.frame.height(a.lerp(b, by)));
                }
            }
        }
        best.1
    }
}

#[derive(Clone, Debug, Default)]
pub struct Pieces {
    pub parts: Vec<TriMesh>,
    /// True for parts on the positive side of the cut.
    pub positive: Vec<bool>,
    pub faces: Vec<CutFace>,
    /// Solids that fill the places of chips taken off a part, and the face each belongs to.
    pub mends: Vec<(usize, TriMesh)>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CutError {
    Misses,
    NoRingChosen,
    StillJoined,
    OpenMesh,
    NoWay,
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
            CutError::NoWay => "No cut face lets the part go that way.",
        })
    }
}
impl std::error::Error for CutError {}

/// How far each corner lies in front of a plane.
pub fn plane_field(m: &TriMesh, o: DVec3, n: DVec3) -> Vec<f64> {
    let mut f: Vec<f64> = m.v.par_iter().map(|p| (*p - o).dot(n)).collect();
    off_faces(m, &mut f);
    f
}

/// Where the model ends in a face right in the plane, puts all of that face on the side the model
/// is on. Two fingers on one palm are cut in the same plane, one after the other. Rounding leaves
/// the face of the first cut a hair to either side, and the second would shave a film off it.
fn off_faces(m: &TriMesh, f: &mut [f64]) {
    /// As good as in the plane, mm.
    const IN: f64 = 1e-5;
    let flat: Vec<bool> = f.iter().map(|x| x.abs() < IN).collect();
    if !flat.contains(&true) {
        return;
    }
    // Corners in the plane that hang together, and on which sides the model goes on from them.
    let mut up: HashMap<u32, u32> = HashMap::new();
    fn root(up: &mut HashMap<u32, u32>, mut v: u32) -> u32 {
        while let Some(&o) = up.get(&v) {
            // Every second step is left out next time, so long rows stay fast.
            let next = up.get(&o).copied().unwrap_or(o);
            up.insert(v, next);
            v = next;
        }
        v
    }
    let edges = || m.t.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]);
    for (a, b) in edges().filter(|e| flat[e.0 as usize] && flat[e.1 as usize]) {
        let (a, b) = (root(&mut up, a), root(&mut up, b));
        if a != b {
            up.insert(a, b);
        }
    }
    let mut sides: HashMap<u32, [bool; 2]> = HashMap::new();
    for (a, b) in edges().flat_map(|(a, b)| [(a, b), (b, a)]).filter(|e| flat[e.0 as usize] && !flat[e.1 as usize]) {
        sides.entry(root(&mut up, a)).or_default()[(f[b as usize] > 0.0) as usize] = true;
    }
    for v in (0..f.len()).filter(|&v| flat[v]) {
        match sides.get(&root(&mut up, v as u32)) {
            Some([false, true]) => f[v] = IN,
            Some([true, false]) => f[v] = -IN,
            _ => {}
        }
    }
}

/// Keeps values off zero, so a cut never runs exactly through a vertex.
fn settle(f: &[f64], scale: f64) -> Vec<f64> {
    let e = scale * 1e-9;
    f.iter().map(|&x| if x.abs() < e { if x < 0.0 { -e } else { e } } else { x }).collect()
}

/// A flat cut that leaves tiny tips on their neighbor instead of making parts of them.
/// A tip is a piece smaller than `volume` that reaches no further than `reach` past the plane.
/// It stays on the neighbor it has the largest plain face with. `None` when nothing but tips would come off.
pub fn cut_but_tips(
    s: &Surface, o: DVec3, n: DVec3, volume: f64, reach: f64,
) -> Result<Option<Pieces>, CutError> {
    Ok(but_tips(s, o, n, volume, reach)?.map(|p| p.0))
}

/// The same, with the lines that are cut: those of the tips are not among them.
pub fn but_tips(s: &Surface, o: DVec3, n: DVec3, volume: f64, reach: f64) -> Result<Option<(Pieces, Vec<Ring>)>, CutError> {
    let (m, nb) = (&s.m, &s.nb);
    let field = plane_field(m, o, n);
    let mut whole = cut_shells(m, nb, s.shells(), &field, None, true, Reach::Everywhere)?;
    let mut all = rings(m, nb, &field);
    // A tip that comes off leaves another piece with one face less, which may be a tip then.
    for _ in 0..4 {
        let mut keep: Vec<bool> = vec![true; all.len()];
        for (i, p) in whole.parts.iter().enumerate() {
            let far = p.v.iter().map(|v| (*v - o).dot(n).abs()).fold(0.0, f64::max);
            if p.volume() >= volume || far > reach {
                continue;
            }
            // It stays where it holds on most.
            let size = |f: &CutFace| (0..f.skin.t.len()).map(|t| f.skin.cross(t).length()).sum::<f64>();
            let on = whole.faces.iter().filter(|f| (f.a == i || f.b == i) && f.a != f.b && f.outline.len() == 1);
            let Some(f) = on.max_by(|f, g| size(f).total_cmp(&size(g))) else { continue };
            let at = f.frame.at(f.outline[0][0], 0.0);
            let near = |r: &Ring| r.p.iter().map(|q| q.distance_squared(at)).fold(f64::INFINITY, f64::min);
            if let Some(r) = (0..all.len()).min_by(|&a, &b| near(&all[a]).total_cmp(&near(&all[b]))) {
                keep[r] = false;
            }
        }
        if keep.iter().all(|k| *k) {
            return Ok(Some((whole, all)));
        }
        let chosen: Vec<usize> = (0..all.len()).filter(|&i| keep[i]).collect();
        if chosen.is_empty() {
            return Ok(None);
        }
        // Where what is left doesn't separate anything, the plain cut stands.
        let Ok(fewer) = cut_shells(m, nb, s.shells(), &field, Some(&chosen), true, Reach::Everywhere) else { return Ok(Some((whole, all))) };
        whole = fewer;
        all = chosen.into_iter().map(|i| all[i].clone()).collect();
    }
    Ok(Some((whole, all)))
}

/// Cuts along the edge of a painted area. Crumbs the paint leaves or misses at one short ring
/// stay with their neighbor instead of coming off. Also gives the rings that were cut.
pub fn cut_painted(s: &Surface, field: &[f64]) -> Result<(Pieces, Vec<Ring>), CutError> {
    cut_toward(s, field, &[])
}

/// A ring is short up to this share of the longest.
const SHORT: f64 = 0.04;

/// The way a part has to come off, for the seam that runs through a spot, or for all of them.
#[derive(Clone, Copy, Debug)]
pub struct Toward {
    pub spot: Option<DVec3>,
    /// Where the painted part goes.
    pub d: DVec3,
}

/// What a cut round a painted area needs for its faces.
#[derive(Clone, Copy)]
struct Curved<'a> {
    tree: &'a Bvh,
    toward: &'a [Toward],
    /// The faces found so far, by the size and first spot of their seams. Cutting again without the
    /// crumbs asks for most of them a second time, and a long seam takes seconds.
    known: &'a Mutex<HashMap<Vec<(usize, [u64; 3])>, (Frame, Filled)>>,
}

/// [`cut_painted`], where the faces at some seams leave their part free to go one way. Fails when
/// there is no such face.
pub fn cut_toward(s: &Surface, field: &[f64], toward: &[Toward]) -> Result<(Pieces, Vec<Ring>), CutError> {
    /// A piece smaller than this share of the whole is a crumb.
    const CRUMB: f64 = 5e-6;
    /// So is one up to this share, at a ring that is short next to the longest.
    const SMALL: f64 = 2e-3;
    let (m, nb) = (&s.m, &s.nb);
    let known = Mutex::default();
    let cut = |chosen: Option<&[usize]>| cut_within(m, nb, s.shells(), field, chosen, false, Reach::Painted, Some(Curved { tree: &s.tree, toward, known: &known }));
    let all = rings(m, nb, field);
    let whole = cut(None)?;
    let (total, long) = (m.volume(), all.first().map_or(0.0, |r| r.length));
    let mut keep = vec![true; all.len()];
    for (i, p) in whole.parts.iter().enumerate() {
        let mut on = whole.faces.iter().filter(|f| f.a == i || f.b == i);
        let (Some(f), None) = (on.next(), on.next()) else { continue };
        let volume = p.volume();
        let at = f.frame.at(f.outline[0][0], f.height(f.outline[0][0]));
        let near = |r: &Ring| r.p.iter().map(|q| q.distance_squared(at)).fold(f64::INFINITY, f64::min);
        if volume > total * SMALL || f.outline.len() != 1 {
            continue;
        }
        if let Some(r) = (0..all.len()).min_by(|&a, &b| near(&all[a]).total_cmp(&near(&all[b]))) {
            keep[r] = volume > total * CRUMB && all[r].length > long * SHORT;
        }
    }
    let chosen: Vec<usize> = (0..all.len()).filter(|&i| keep[i]).collect();
    let less = (chosen.len() < all.len() && !chosen.is_empty()).then(|| cut(Some(&chosen)).ok()).flatten();
    Ok(match less {
        Some(p) => (p, all.into_iter().zip(keep).filter(|r| r.1).map(|r| r.0).collect()),
        None => (whole, all),
    })
}

/// Every closed line where the field changes sign, longest first.
pub fn rings(m: &TriMesh, nb: &[[u32; 3]], field: &[f64]) -> Vec<Ring> {
    let scale = m.bounds().size().max_element();
    rings_settled(m, nb, &settle(field, scale))
}

/// The rings of a plane, found through the tree instead of going over every vertex.
pub fn plane_rings(s: &Surface, o: DVec3, n: DVec3) -> Vec<Ring> {
    let f = |k: u32| {
        let d = (s.m.v[k as usize] - o).dot(n);
        if d == 0.0 { 1e-12 } else { d }
    };
    let mut near = s.tree.near_plane(o, n);
    near.retain(|&i| crosses(&s.m, &f, i));
    trace(&s.m, &s.nb, &f, &near)
}

/// The ring that passes nearest to a point.
pub fn nearest_ring(rings: &[Ring], p: DVec3) -> Option<usize> {
    let d = |r: &Ring| r.p.iter().map(|q| q.distance_squared(p)).fold(f64::INFINITY, f64::min);
    (0..rings.len()).min_by(|&a, &b| d(&rings[a]).total_cmp(&d(&rings[b])))
}

/// The rings to cut for a flat cut at one spot: the whole cross section nearest to `p`.
pub fn rings_at(m: &TriMesh, rings: &[Ring], o: DVec3, n: DVec3, p: DVec3) -> Vec<usize> {
    nearest_ring(rings, p).map_or(vec![], |r| section(rings, &Frame::new(o, n), r, tolerance(&m.bounds())))
}

/// The same for several spots on one plane, such as a neck and the cord behind it.
pub fn rings_near(m: &TriMesh, rings: &[Ring], o: DVec3, n: DVec3, spots: &[DVec3]) -> Vec<usize> {
    let mut on: Vec<usize> = spots.iter().flat_map(|p| rings_at(m, rings, o, n, *p)).collect();
    on.sort_unstable();
    on.dedup();
    on
}

/// Ring `from` and all rings of a flat cut it touches, overlaps or lies in, and so on: the
/// whole cross section at that spot, however many shells it is made of.
pub fn section(rings: &[Ring], f: &Frame, from: usize, tol: f64) -> Vec<usize> {
    struct Flat {
        p: Vec<DVec2>,
        lo: DVec2,
        hi: DVec2,
    }
    let flat: Vec<Flat> = rings
        .iter()
        .map(|r| {
            let p: Vec<DVec2> = r.p.iter().map(|q| f.to_2d(*q)).collect();
            let lo = p.iter().copied().fold(DVec2::INFINITY, DVec2::min);
            let hi = p.iter().copied().fold(DVec2::NEG_INFINITY, DVec2::max);
            Flat { p, lo, hi }
        })
        .collect();
    let meet = |a: &Flat, b: &Flat| {
        let (lo, hi) = (a.lo.max(b.lo) - tol, a.hi.min(b.hi) + tol);
        if lo.cmpgt(hi).any() {
            return false;
        }
        if cap::inside(a.p[0], &b.p) || cap::inside(b.p[0], &a.p) {
            return true;
        }
        let near = |l: &Flat| -> Vec<(DVec2, DVec2)> {
            (0..l.p.len())
                .map(|i| (l.p[i], l.p[(i + 1) % l.p.len()]))
                .filter(|(p, q)| p.min(*q).cmple(hi).all() && p.max(*q).cmpge(lo).all())
                .collect()
        };
        let other = near(b);
        near(a).iter().any(|&(p, q)| {
            other.iter().any(|&(r, s)| {
                let side = |a: DVec2, b: DVec2, c: DVec2| (b - a).perp_dot(c - a);
                side(p, q, r) * side(p, q, s) < 0.0 && side(r, s, p) * side(r, s, q) < 0.0
                    || cap::seg_dist(p, r, s).min(cap::seg_dist(q, r, s)) <= tol
                    || cap::seg_dist(r, p, q).min(cap::seg_dist(s, p, q)) <= tol
            })
        })
    };
    let mut got = vec![from];
    let mut left: Vec<usize> = (0..rings.len()).filter(|&i| i != from).collect();
    let mut i = 0;
    while i < got.len() {
        let a = got[i];
        i += 1;
        left.retain(|&b| {
            let on = meet(&flat[a], &flat[b]);
            if on {
                got.push(b);
            }
            !on
        });
    }
    got.sort_unstable();
    got
}

fn crosses(m: &TriMesh, f: &impl Fn(u32) -> f64, i: u32) -> bool {
    let s = m.t[i as usize].map(|k| f(k) < 0.0);
    s[0] != s[1] || s[1] != s[2]
}

fn rings_settled(m: &TriMesh, nb: &[[u32; 3]], f: &[f64]) -> Vec<Ring> {
    let f = |k: u32| f[k as usize];
    let crossed: Vec<u32> = (0..m.t.len() as u32).into_par_iter().filter(|&i| crosses(m, &f, i)).collect();
    trace(m, nb, &f, &crossed)
}

/// Links crossed triangles into closed rings, longest first.
fn trace(m: &TriMesh, nb: &[[u32; 3]], f: &impl Fn(u32) -> f64, crossed: &[u32]) -> Vec<Ring> {
    let neg = |k: u32| f(k) < 0.0;
    let mut seen: HashSet<u32> = HashSet::with_capacity(crossed.len());
    let mut out = Vec::new();
    for &s in crossed {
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

fn crossing(m: &TriMesh, f: &impl Fn(u32) -> f64, a: u32, b: u32) -> DVec3 {
    // Same order for both triangles, so the point is bit for bit the same.
    let (a, b) = if a < b { (a, b) } else { (b, a) };
    let (fa, fb) = (f(a), f(b));
    m.v[a as usize].lerp(m.v[b as usize], fa / (fa - fb))
}

/// Which side shells go to when no chosen ring crosses them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// The cut is at one spot, so shells follow whatever they are most firmly attached to.
    Here,
    /// The cut divides everything: shells go to the side they are on.
    Everywhere,
    /// Like `Everywhere`, but shells hidden inside painted ones go with those, because
    /// nobody could have painted them.
    Painted,
}

/// Cuts along the chosen rings (indices into [`rings`]), or along all of them.
/// Side a (positive field) is listed before side b for each cut face.
pub fn cut(
    m: &TriMesh, nb: &[[u32; 3]], field: &[f64], chosen: Option<&[usize]>, flat: bool,
) -> Result<Pieces, CutError> {
    let reach = if chosen.is_some() { Reach::Here } else { Reach::Everywhere };
    cut_shells(m, nb, &Shells::new(m, nb), field, chosen, flat, reach)
}

/// [`cut`] for a mesh whose shells are known. Except with `Reach::Here`, whole shells on
/// different sides come apart even where no ring runs between them.
pub fn cut_shells(
    m: &TriMesh, nb: &[[u32; 3]], shells: &Shells, field: &[f64], chosen: Option<&[usize]>, flat: bool, reach: Reach,
) -> Result<Pieces, CutError> {
    cut_within(m, nb, shells, field, chosen, flat, reach, None)
}

/// [`cut_shells`], where curved faces keep inside the model when its tree is given.
#[allow(clippy::too_many_arguments)]
fn cut_within(
    m: &TriMesh, nb: &[[u32; 3]], shells: &Shells, field: &[f64], chosen: Option<&[usize]>, flat: bool, reach: Reach, curved: Option<Curved>,
) -> Result<Pieces, CutError> {
    if nb.iter().any(|n| n.contains(&NONE)) {
        return Err(CutError::OpenMesh);
    }
    let f = settle(field, m.bounds().size().max_element());
    let all = rings_settled(m, nb, &f);
    let divides = || f.iter().any(|x| *x < 0.0) && f.iter().any(|x| *x >= 0.0);
    if all.is_empty() && (reach == Reach::Here || !divides()) {
        return Err(CutError::Misses);
    }
    let rings: Vec<&Ring> = match chosen {
        Some(c) => c.iter().filter_map(|&i| all.get(i)).collect(),
        None => all.iter().collect(),
    };
    if rings.is_empty() && !all.is_empty() {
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
    let groups = group_rings(m, &f, &rings);
    let side = |t: usize| match m.t[t].map(|k| f[k as usize] >= 0.0) {
        [true, true, true] => 1,
        [false, false, false] => -1,
        _ => 0,
    };
    let face = |group: &Vec<usize>| -> Result<(Vec<Vec<DVec3>>, Frame, Filled), CutError> {
        // Rings run the way the positive piece's cap does.
        let loops: Vec<Vec<DVec3>> = group.iter().map(|&r| rings[r].p.clone()).collect();
        let c = loops[0].iter().sum::<DVec3>() / loops[0].len() as f64;
        let frame = Frame::new(c, cap::loop_normal(&loops[0]));
        // The face looks away from the positive piece.
        let Some(on) = curved.filter(|_| !flat) else {
            let filled = cap::fill(&loops, &frame, !flat);
            return Ok((loops, frame, filled));
        };
        let key: Vec<(usize, [u64; 3])> = loops.iter().map(|l| (l.len(), l[0].to_array().map(f64::to_bits))).collect();
        if let Some((frame, filled)) = on.known.lock().unwrap().get(&key) {
            return Ok((loops, *frame, filled.clone()));
        }
        let way = on.toward.iter().find(|w| w.spot.is_none_or(|s| loops.iter().flatten().any(|p| p.distance_squared(s) < 1e-12)));
        let led = way.and_then(|w| {
            let frame = Frame::new(c, -w.d);
            cap::along(&loops, &frame, m, on.tree, &side).map(|r| (frame, r.0))
        });
        if way.is_some() && led.is_none() && rings[group[0]].length > all[0].length * SHORT {
            return Err(CutError::NoWay);
        }
        let (frame, filled) = led.unwrap_or_else(|| cap::fitted(&loops, &frame, m, on.tree, &side));
        on.known.lock().unwrap().insert(key, (frame, filled.clone()));
        Ok((loops, frame, filled))
    };
    let filled = groups.par_iter().map(face).collect::<Result<Vec<_>, _>>()?;
    for (group, (loops, frame, filled)) in groups.iter().zip(filled) {
        let ids: Vec<u32> = group.iter().flat_map(|&r| ring_verts[r].iter().copied()).collect();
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
            keys: true,
            fill: None,
            relief: None,
            sunk: None,
        });
    }

    parts.par_iter_mut().for_each(|p| *p = TriMesh::from_shared(&v, std::mem::take(&mut p.t)));

    // Which pieces each shell became.
    let mut from: Vec<Vec<usize>> = vec![Vec::new(); shells.count];
    let mut last = (NONE, usize::MAX);
    for (tri, &s) in m.t.iter().zip(&shells.label) {
        for k in *tri {
            let mut c = label[k as usize];
            if last == (s, c) {
                continue;
            }
            last = (s, c);
            while moved_to[c] != c {
                c = moved_to[c];
            }
            if !from[s as usize].contains(&c) {
                from[s as usize].push(c);
            }
        }
    }
    let mut lean = vec![0i64; count];
    if reach != Reach::Here {
        for (k, x) in f.iter().enumerate() {
            lean[label[k]] += if *x >= 0.0 { 1 } else { -1 };
        }
    }
    let crossed: Vec<bool> = comp_side.iter().map(|s| *s != 0).collect();
    let mut g = Gather { parts, side: comp_side, crossed, trees: (0..count).map(|_| OnceLock::new()).collect(), tol: tolerance(&m.bounds()) };
    if reach != Reach::Here {
        for c in (0..count).filter(|&c| !g.crossed[c]) {
            g.side[c] = if lean[c] >= 0 { 1 } else { 2 };
        }
    }
    let pairs = g.pairs(shells, &from);
    if reach == Reach::Painted {
        g.take_hidden(&pairs);
    }
    g.settle(&pairs, faces, &mut out);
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

/// Sorts the pieces of a cut into parts.
struct Gather {
    parts: Vec<TriMesh>,
    /// 1 positive, 2 negative, 0 not known yet.
    side: Vec<u8>,
    /// Pieces the cut runs through, rather than shells it left whole.
    crossed: Vec<bool>,
    trees: Vec<OnceLock<Bvh>>,
    tol: f64,
}

impl Gather {
    fn tree(&self, i: usize) -> &Bvh {
        self.trees[i].get_or_init(|| Bvh::new(&self.parts[i]))
    }

    fn may_join(&self, i: usize, j: usize) -> bool {
        self.side[i] == self.side[j] || self.side[i] == 0 || self.side[j] == 0
    }

    /// Pieces that touch, with the size of the place, largest first. Whole shells touch
    /// where they did before; only what the cut changed is looked at again.
    fn pairs(&self, shells: &Shells, from: &[Vec<usize>]) -> Vec<(f64, usize, usize)> {
        let mut ask: Vec<(usize, usize, f64)> = Vec::new();
        for list in from {
            for (x, &i) in list.iter().enumerate() {
                ask.extend(list[x + 1..].iter().map(|&j| (i.min(j), i.max(j), 0.0)));
            }
        }
        for &(s, t, w) in &shells.links {
            for &i in &from[s as usize] {
                ask.extend(from[t as usize].iter().filter(|&&j| j != i).map(|&j| (i.min(j), i.max(j), w)));
            }
        }
        ask.sort_by_key(|a| (a.0, a.1));
        ask.dedup_by_key(|a| (a.0, a.1));
        let mut out: Vec<(f64, usize, usize)> = ask
            .into_par_iter()
            .filter_map(|(i, j, w)| {
                if !self.crossed[i] && !self.crossed[j] {
                    return Some((w, i, j));
                }
                if !self.may_join(i, j) || self.parts[i].t.is_empty() || self.parts[j].t.is_empty() {
                    return None;
                }
                contact(&self.parts[i], self.tree(i), &self.parts[j], self.tree(j), self.tol).map(|w| (w, i, j))
            })
            .collect();
        out.sort_by(|a, b| b.0.total_cmp(&a.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        out
    }

    /// Unpainted shells wholly inside painted ones change sides.
    fn take_hidden(&mut self, pairs: &[(f64, usize, usize)]) {
        loop {
            let hidden: Vec<usize> = (0..self.parts.len())
                .into_par_iter()
                .filter(|&i| self.side[i] == 2 && !self.crossed[i] && !self.parts[i].t.is_empty())
                .filter(|&i| {
                    let round: Vec<usize> = pairs
                        .iter()
                        .filter_map(|&(_, a, b)| if a == i { Some(b) } else if b == i { Some(a) } else { None })
                        .filter(|&j| self.side[j] == 1)
                        .collect();
                    !round.is_empty()
                        && some(&self.parts[i], 40).all(|p| round.iter().any(|&j| self.tree(j).winding(&self.parts[j], p) > 0))
                })
                .collect();
            if hidden.is_empty() {
                return;
            }
            hidden.into_iter().for_each(|i| self.side[i] = 1);
        }
    }

    /// Joins pieces that touch into parts, never across the cut. The firmest contacts count
    /// first, so a hand resting on a hip doesn't take the hip along. Loose shells that touch
    /// nothing stay with the nearest part.
    fn settle(mut self, pairs: &[(f64, usize, usize)], mut faces: Vec<CutFace>, out: &mut Pieces) {
        let n = self.parts.len();
        let mut home: Vec<usize> = (0..n).collect();
        fn find(h: &mut [usize], mut i: usize) -> usize {
            while h[i] != i {
                h[i] = h[h[i]];
                i = h[i];
            }
            i
        }
        // Side and crossing are kept up to date for the first piece of each group.
        let join = |g: &mut Gather, home: &mut Vec<usize>, i: usize, j: usize| {
            let (a, b) = (find(home, i), find(home, j));
            if a != b && g.may_join(a, b) {
                home[b] = a;
                g.side[a] |= g.side[b];
                g.crossed[a] |= g.crossed[b];
            }
        };
        for &(_, i, j) in pairs {
            join(&mut self, &mut home, i, j);
        }

        let live: Vec<usize> = (0..n).filter(|&i| !self.parts[i].t.is_empty()).collect();
        let mut groups: HashMap<usize, Vec<usize>> = HashMap::new();
        for &i in &live {
            groups.entry(find(&mut home, i)).or_default().push(i);
        }
        let mut heads: Vec<(usize, f64)> =
            groups.iter().map(|(&r, l)| (r, l.iter().map(|&i| self.parts[i].volume()).sum())).collect();
        heads.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        // Parts are what the cut runs through. A side it doesn't touch has its largest group.
        let mut firm: Vec<usize> = heads.iter().map(|h| h.0).filter(|&r| self.crossed[r]).collect();
        for s in [1, 2] {
            if !firm.iter().any(|&r| self.side[r] == s) {
                firm.extend(heads.iter().map(|h| h.0).find(|&r| self.side[r] == s));
            }
        }
        for &(r, _) in heads.iter().filter(|h| !firm.contains(&h.0)) {
            let mut best = (f64::INFINITY, None);
            for &q in firm.iter().filter(|&&q| self.may_join(r, q)) {
                for &j in &groups[&q] {
                    let b = self.parts[j].bounds();
                    for p in groups[&r].iter().flat_map(|&i| some(&self.parts[i], 24)) {
                        if box_gap(&b, p) < best.0 {
                            let d = self.tree(j).nearest(&self.parts[j], p).map_or(f64::INFINITY, |h| h.t);
                            if d < best.0 {
                                best = (d, Some(q));
                            }
                        }
                    }
                }
            }
            if let Some(q) = best.1 {
                join(&mut self, &mut home, q, r);
            }
        }

        // Positive side first, biggest first, so the order is steady while a cut is moved.
        let mut volume: HashMap<usize, f64> = HashMap::new();
        for &i in &live {
            *volume.entry(find(&mut home, i)).or_default() += self.parts[i].volume();
        }
        let mut roots: Vec<(usize, f64)> = volume.into_iter().collect();
        roots.sort_by(|a, b| self.side[a.0].cmp(&self.side[b.0]).then(b.1.total_cmp(&a.1)).then(a.0.cmp(&b.0)));
        let mut index = vec![usize::MAX; n];
        for (k, (r, _)) in roots.iter().enumerate() {
            index[*r] = k;
            out.parts.push(TriMesh::default());
            out.positive.push(self.side[*r] == 1);
        }
        for i in live {
            out.parts[index[find(&mut home, i)]].append(&self.parts[i]);
        }
        for fc in &mut faces {
            fc.a = index[find(&mut home, fc.a)];
            fc.b = index[find(&mut home, fc.b)];
        }
        out.faces = faces;
    }
}

/// Up to about `n` corners spread over a mesh.
fn some(m: &TriMesh, n: usize) -> impl Iterator<Item = DVec3> + '_ {
    m.v.iter().step_by(m.v.len().div_ceil(n).max(1)).copied()
}

fn box_gap(b: &Aabb, p: DVec3) -> f64 {
    (b.min - p).max(p - b.max).max(DVec3::ZERO).length()
}
