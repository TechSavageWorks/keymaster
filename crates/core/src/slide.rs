//! Whether a part can really be taken off and put on again: moved straight along one direction,
//! without running into what it was cut from.

use crate::bvh::Bvh;
use crate::cut::{cut_painted, cut_toward, CutError, CutFace, Pieces, Ring, Toward};
use crate::mesh::{flood, TriMesh, NONE};
use crate::recess::rims;
use crate::seat::{face, seat};
use crate::select::{Shift, Surface};
use crate::shells::tolerance;
use crate::solid;
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// A part may run into the other by this much, in millimeters. The gaps, the draft of a wall and
/// a little sanding take that up.
pub const PLAY: f64 = 0.12;
/// Directions tried all round.
const TRIES: usize = 320;
/// Spots looked at for each of them, and for the few that look best.
const FEW: usize = 350;
const MANY: usize = 2500;
/// How many of them are looked at closely.
const BEST: usize = 10;

/// A spot on a part, with the piece of its surface it stands for.
#[derive(Clone, Copy)]
pub(crate) struct Spot {
    /// A hair inside the part, so its own faces don't count as something in the way.
    pub p: DVec3,
    pub n: DVec3,
    area: f64,
}

/// The way a part comes off.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Way {
    pub d: DVec3,
    /// How much of its surface runs into the other part on that way, in square millimeters.
    pub stuck: f64,
    /// The same as a share of what both have in common.
    pub share: f64,
    /// How far it runs into it at worst, in millimeters.
    pub deep: f64,
}

/// Directions spread evenly all round.
pub fn ball(n: usize) -> impl Iterator<Item = DVec3> {
    let turn = std::f64::consts::PI * (3.0 - 5f64.sqrt());
    (0..n).map(move |i| {
        let z = 1.0 - (2 * i + 1) as f64 / n as f64;
        let (r, a) = ((1.0 - z * z).sqrt(), turn * i as f64);
        DVec3::new(r * a.cos(), r * a.sin(), z)
    })
}

/// Those, and the ones along the large flat sides of a part: between two walls there is no other way.
fn directions(m: &TriMesh, n: usize) -> Vec<DVec3> {
    const SIDES: usize = 5;
    const ROUND: usize = 28;
    let mut sides: Vec<(f64, DVec3)> = Vec::new();
    let mut by: BTreeMap<[i32; 3], DVec3> = BTreeMap::new();
    for t in 0..m.t.len() {
        // Both sides of a plate count for the same one.
        let c = m.cross(t);
        let c = if c.x + c.y * 1e-3 + c.z * 1e-6 < 0.0 { -c } else { c };
        *by.entry((c.normalize_or_zero() * 12.0).round().as_ivec3().to_array()).or_default() += c;
    }
    let mut all: Vec<(f64, DVec3)> = by.into_values().map(|c| (c.length(), c.normalize_or_zero())).filter(|c| c.1 != DVec3::ZERO).collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (area, d) in all {
        if sides.len() < SIDES && sides.iter().all(|s| s.1.dot(d).abs() < 0.95) {
            sides.push((area, d));
        }
    }
    let mut out: Vec<DVec3> = ball(n).collect();
    for (i, (_, d)) in sides.iter().enumerate() {
        let (u, v) = d.any_orthonormal_pair();
        out.extend((0..ROUND).map(|k| DVec2::from_angle(std::f64::consts::TAU * k as f64 / ROUND as f64)).map(|a| u * a.x + v * a.y));
        out.extend(sides[..i].iter().filter_map(|o| o.1.cross(*d).try_normalize()).chain([*d]).flat_map(|d| [d, -d]));
    }
    out
}

/// About `n` spots spread evenly over some triangles.
pub(crate) fn spots(m: &TriMesh, tris: impl Iterator<Item = usize>, n: usize) -> Vec<Spot> {
    let tris: Vec<(usize, f64)> = tris.map(|t| (t, m.cross(t).length() / 2.0)).collect();
    let step = tris.iter().map(|t| t.1).sum::<f64>() / n as f64;
    let (mut out, mut due) = (Vec::with_capacity(n), step / 2.0);
    if step <= 0.0 {
        return out;
    }
    for (t, area) in tris {
        due += area;
        let (q, n) = (m.tri(t), m.normal(t));
        while due >= step {
            due -= step;
            let k = out.len() as f64;
            let (mut u, mut v) = ((k * 0.754_877_666).fract(), (k * 0.569_840_291).fract());
            if u + v > 1.0 {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            out.push(Spot { p: q[0] + (q[1] - q[0]) * u + (q[2] - q[0]) * v - n * PLAY / 2.0, n, area: step });
        }
    }
    out
}

/// What a part must not run into.
struct Block<'a> {
    m: &'a TriMesh,
    tree: Bvh,
    /// Its surface without what lies inside other shells of it, where it has several.
    skin: Option<(TriMesh, Bvh)>,
}

impl<'a> Block<'a> {
    /// `near` is the part that moves: nothing further off than its own size matters.
    fn new(m: &'a TriMesh, near: &TriMesh) -> Block<'a> {
        let tree = Bvh::new(m);
        let b = near.bounds();
        let (lo, hi) = (b.min - b.size().length(), b.max + b.size().length());
        let skin = (m.shells(&m.neighbors()).1 > 1).then(|| {
            let open = |t: usize| {
                let c = m.centroid(t);
                c.cmpge(lo).all() && c.cmple(hi).all() && tree.winding(m, c + m.normal(t) * 1e-4) <= 0
            };
            let skin = m.subset((0..m.t.len()).into_par_iter().filter(|&t| open(t)).collect::<Vec<_>>());
            let tree = Bvh::new(&skin);
            (skin, tree)
        });
        Block { m, tree, skin }
    }

    /// How far a spot inside is from the surface.
    fn under(&self, p: DVec3) -> f64 {
        let (m, tree) = self.skin.as_ref().map_or((self.m, &self.tree), |s| (&s.0, &s.1));
        tree.nearest(m, p).map_or(0.0, |h| h.p.distance(p))
    }
}

/// How deep a spot gets into `b` on its way along `d`. Zero for less than the play there is.
fn hits(b: &Block, s: &Spot, d: DVec3, travel: f64) -> f64 {
    if b.tree.ray(b.m, s.p, d, 1e-7, travel).is_none() {
        return 0.0;
    }
    let hits = b.tree.hits(b.m, s.p, d);
    // Shells that overlap count as one solid.
    let mut inside: i32 = hits.iter().map(|h| if h.1 { -1 } else { 1 }).sum();
    let (mut from, mut deep) = (0.0, 0.0f64);
    for (t, enters) in hits {
        let was = inside;
        inside += if enters { 1 } else { -1 };
        if was <= 0 && inside > 0 {
            from = t;
        } else if was > 0 && inside <= 0 {
            // A slanted way in along a wall goes deep slowly.
            for k in 1..6 {
                let p = s.p + d * (from + (t - from) * k as f64 / 6.0).min(travel);
                deep = deep.max(b.under(p));
            }
        }
        if t >= travel && inside <= 0 || from >= travel {
            break;
        }
    }
    if deep > PLAY / 2.0 { deep } else { 0.0 }
}

/// How far a part has to go to be out: its own length that way.
fn travel(m: &TriMesh, d: DVec3) -> f64 {
    let (lo, hi) = m.v.iter().map(|p| p.dot(d)).fold((f64::INFINITY, f64::NEG_INFINITY), |a, h| (a.0.min(h), a.1.max(h)));
    (hi - lo).max(1.0)
}

/// Two parts and where they meet, to look for a way.
pub struct Pair<'a> {
    a: &'a TriMesh,
    b: Block<'a>,
    few: Vec<Spot>,
    many: Vec<Spot>,
    /// Size of all they have in common, and the directions out of it.
    shared: f64,
    first: Vec<DVec3>,
}

impl<'a> Pair<'a> {
    /// `faces` are those between both parts.
    pub fn new(a: &'a TriMesh, b: &'a TriMesh, faces: &[(&CutFace, bool)]) -> Pair<'a> {
        let mut faces = faces.to_vec();
        faces.sort_by_key(|(f, _)| !f.keys);
        let mut first: Vec<DVec3> = faces.iter().map(|(f, own)| if *own { -f.frame.n } else { f.frame.n }).collect();
        let mean = faces.iter().map(|(f, own)| (0..f.skin.t.len()).map(|t| f.skin.cross(t)).sum::<DVec3>() * if *own { -1.0 } else { 1.0 }).sum::<DVec3>();
        first.dedup();
        first.extend(mean.try_normalize());
        first.extend([DVec3::X, DVec3::Y, DVec3::Z].into_iter().flat_map(|d| [d, -d]));
        let shared = faces.iter().map(|(f, _)| (0..f.skin.t.len()).map(|t| f.skin.cross(t).length() / 2.0).sum::<f64>()).sum();
        // Where a key of the other part comes through a face there is nothing of this one.
        let own_tree = Bvh::new(a);
        let sample = |n: usize| {
            // Half of the spots go where both parts meet.
            let mut l = spots(a, 0..a.t.len(), n / 2);
            for (f, own) in &faces {
                let on = spots(&f.skin, 0..f.skin.t.len(), n / 2 / faces.len());
                l.extend(on.into_iter().map(|s| if *own { s } else { Spot { p: s.p + s.n * PLAY, n: -s.n, ..s } }).filter(|s| own_tree.winding(a, s.p) > 0));
            }
            l
        };
        Pair { a, b: Block::new(b, a), few: sample(FEW), many: sample(MANY), shared, first }
    }

    /// How much of the part is stuck that way, and how deep.
    fn stuck(&self, d: DVec3, l: &[Spot]) -> (f64, f64) {
        let far = travel(self.a, d);
        l.par_iter().map(|s| (s.area, hits(&self.b, s, d, far))).filter(|h| h.1 > 0.0).reduce(|| (0.0, 0.0), |a, b| (a.0 + b.0, a.1.max(b.1)))
    }

    /// Whether it is stuck mostly for lying in the other one from the start.
    fn sunk(&self, w: Way) -> bool {
        let far = travel(self.a, w.d);
        let after: f64 = self.many.par_iter().filter(|s| self.b.tree.winding(self.b.m, s.p) <= 0 && hits(&self.b, s, w.d, far) > 0.0).map(|s| s.area).sum();
        after < w.stuck * 0.5
    }

    /// How the part does along one direction.
    pub fn along(&self, d: DVec3) -> Way {
        let (stuck, deep) = self.stuck(d, &self.many);
        Way { d, stuck, share: stuck / self.shared.max(1e-12), deep }
    }

    /// The best way off: that of the keys, or of another of the faces, where the part is free to go.
    pub fn best(&self) -> Way {
        if let Some(w) = self.first.iter().take(self.first.len() - 6).map(|d| self.along(*d)).find(|w| w.free()) {
            return w;
        }
        let mut all: Vec<(f64, DVec3)> = self.first.iter().copied().chain(directions(self.a, TRIES)).map(|d| (self.stuck(d, &self.few).0, d)).collect();
        all.sort_by(|a, b| a.0.total_cmp(&b.0));
        all.iter().take(BEST).map(|x| self.along(x.1)).min_by(|a, b| a.stuck.total_cmp(&b.stuck)).unwrap()
    }
}

impl Way {
    /// Whether the part really comes off: a trace of what the spots say may be rounding, and a
    /// corner that catches by a hair gives way.
    pub fn free(&self) -> bool {
        /// How much may catch, and how deep.
        const CORNER: f64 = 0.02;
        const HAIR: f64 = 0.35;
        self.share < 0.004 || self.deep < PLAY || self.share < CORNER && self.deep < HAIR
    }
}

/// Where a part catches on its best way off, a few spots that are well apart.
pub fn caught(p: &Pieces, (a, b, w): (usize, usize, Way)) -> Vec<DVec3> {
    const MOST: usize = 6;
    let far = travel(&p.parts[a], w.d);
    let pair = Pair::new(&p.parts[a], &p.parts[b], &between(p, a, b));
    let mut l: Vec<(f64, DVec3)> = pair.many.par_iter().map(|s| (hits(&pair.b, s, w.d, far), s.p)).filter(|h| h.0 > PLAY).collect();
    l.sort_by(|a, b| b.0.total_cmp(&a.0));
    let apart = p.parts[a].bounds().size().length() * 0.15;
    let mut out: Vec<DVec3> = Vec::new();
    for (_, q) in l {
        if out.len() < MOST && out.iter().all(|o| o.distance(q) > apart) {
            out.push(q);
        }
    }
    out
}

/// The way each part on the positive side of a cut comes off the others, by pairs.
pub fn ways(p: &Pieces) -> Vec<(usize, usize, Way)> {
    let mut pairs: Vec<(usize, usize)> = p.faces.iter().filter(|f| f.a != f.b).map(|f| (f.a.min(f.b), f.a.max(f.b))).collect();
    pairs.sort_unstable();
    pairs.dedup();
    pairs
        .into_iter()
        .map(|(a, b)| {
            // The smaller one moves.
            let (a, b) = if p.parts[a].volume() <= p.parts[b].volume() { (a, b) } else { (b, a) };
            (a, b, Pair::new(&p.parts[a], &p.parts[b], &between(p, a, b)).best())
        })
        .collect()
}

/// Directions looked at for a new face, and how many of them are tried with a real cut.
const WIDE: usize = 600;
const TRIED: usize = 6;
/// Those tried are at least this far apart.
const APART: f64 = 0.94;
/// Share of the part's surface that may be behind something of the other's.
const BEHIND: f64 = 0.004;

/// Faces of the cut between two parts, and whether each is seen from the first of them.
fn between<'a>(p: &'a Pieces, a: usize, b: usize) -> Vec<(&'a CutFace, bool)> {
    p.faces.iter().filter(|f| (f.a, f.b) == (a, b) || (f.a, f.b) == (b, a)).map(|f| (f, f.a == a)).collect()
}

/// What a part had for a surface before it was cut.
fn outside(m: &TriMesh, faces: &[CutFace], i: usize) -> TriMesh {
    let key = |p: DVec3| p.to_array().map(|x| (x + 0.0).to_bits());
    let of = |q: [DVec3; 3]| {
        let mut k = q.map(key);
        k.sort_unstable();
        k
    };
    let on: HashSet<_> = faces.iter().filter(|f| f.a == i || f.b == i).flat_map(|f| (0..f.skin.t.len()).map(|t| of(f.skin.tri(t)))).collect();
    m.subset((0..m.t.len()).filter(|&t| !on.contains(&of(m.tri(t)))))
}

/// Directions in which nothing on the outside of `b` is in the way of `a`, whatever the face between
/// them looks like. The best first: those the seam lies across, with room to all sides.
fn open(p: &Pieces, a: usize, b: usize) -> Vec<DVec3> {
    let (ma, mb) = (outside(&p.parts[a], &p.faces, a), outside(&p.parts[b], &p.faces, b));
    let tb = Bvh::new(&mb);
    let l = spots(&ma, 0..ma.t.len(), 900);
    let all: f64 = l.iter().map(|s| s.area).sum();
    // Twice the area each seam encloses, seen from every side.
    let seams: Vec<DVec3> = between(p, a, b).iter().map(|(f, own)| (0..f.skin.t.len()).map(|t| f.skin.cross(t)).sum::<DVec3>() * if *own { -1.0 } else { 1.0 }).collect();
    let most: f64 = seams.iter().map(|s| s.length()).sum::<f64>().max(1e-12);
    let dirs: Vec<DVec3> = seams.iter().filter_map(|s| s.try_normalize()).chain(directions(&ma, WIDE)).collect();
    let behind: Vec<f64> = dirs
        .par_iter()
        .map(|d| {
            let far = travel(&p.parts[a], *d);
            l.iter().filter(|s| behind(None, &mb, &tb, s, *d, far)).map(|s| s.area).sum::<f64>() / all.max(1e-12)
        })
        .collect();
    let clear: Vec<bool> = behind.iter().map(|b| *b < BEHIND).collect();
    let mut good: Vec<(f64, DVec3)> = (0..dirs.len())
        .filter(|&i| clear[i] && seams.iter().all(|s| s.dot(dirs[i]) > 0.0))
        .map(|i| {
            let room = (0..dirs.len()).filter(|&k| !clear[k]).map(|k| dirs[i].angle_between(dirs[k])).fold(0.6, f64::min);
            (seams.iter().map(|s| s.dot(dirs[i])).sum::<f64>() / most * (0.4 + room), dirs[i])
        })
        .collect();
    good.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut out: Vec<DVec3> = Vec::new();
    for (_, d) in good {
        if out.len() < TRIED && out.iter().all(|o| o.dot(d) < APART) {
            out.push(d);
        }
    }
    out
}

/// The painted outside of half a part, to look for what stands in its way.
struct Edge {
    m: TriMesh,
    tree: Bvh,
    /// What lies this close to it is at the edge of the paint, which has teeth that the seam doesn't.
    near: f64,
}

impl Edge {
    fn new(m: TriMesh) -> Edge {
        const NEAR: f64 = 0.02;
        let (tree, near) = (Bvh::new(&m), m.bounds().size().length() * NEAR);
        Edge { m, tree, near }
    }
}

/// Whether the outside of `b` stands in the way of a spot of `a`. Where both go on in one another,
/// a hair doesn't count.
fn behind(a: Option<&Edge>, b: &TriMesh, tb: &Bvh, s: &Spot, d: DVec3, travel: f64) -> bool {
    tb.ray(b, s.p, d, PLAY, travel).is_some_and(|h| {
        let slant = b.normal(h.tri).dot(d).abs();
        (h.t * slant > PLAY || slant > 0.3) && !a.is_some_and(|a| a.tree.within(&a.m, h.p, a.near))
    })
}

/// A cut along paint whose parts come apart, as far as that is possible with one part.
pub struct Cut {
    pub pieces: Pieces,
    pub rings: Vec<Ring>,
    /// Pairs of parts that still get stuck, with the best way there is.
    pub stuck: Vec<(usize, usize, Way)>,
    /// What of the paint comes off, where a small bit of it had to stay on the body.
    pub less: Option<Vec<bool>>,
    /// What stayed on the body where the part would have been caught.
    pub stays: Option<Stays>,
}

/// What of a painted part stays on the body so that the rest comes off in one piece.
#[derive(Clone)]
pub struct Stays {
    pub bits: TriMesh,
    /// The lines round what does come off.
    pub line: Vec<Vec<DVec3>>,
}

/// Lets keys point the way a part comes off.
fn aim(p: &mut Pieces, a: usize, b: usize, d: DVec3) {
    /// Close enough, as a cosine.
    const ALONG: f64 = 0.996;
    aim_within(p, a, b, d, ALONG);
}

fn aim_within(p: &mut Pieces, a: usize, b: usize, d: DVec3, along: f64) {
    for f in p.faces.iter_mut().filter(|f| (f.a, f.b) == (a, b) || (f.a, f.b) == (b, a)) {
        let n = if f.a == a { -d } else { d };
        if f.frame.n.dot(n) <= along {
            f.turn(n);
        }
    }
}

/// Turns the keys of parts that come off to the way they do, for a cut that was shaped further.
/// `way` is the one the person picked, which counts even where something catches.
pub fn aligned(p: &mut Pieces, way: Option<DVec3>) {
    if way.is_some() {
        return off(p, way).iter().for_each(|w| aim_within(p, w.0, w.1, w.2.d, 1.0 - 1e-9));
    }
    ways(p).iter().filter(|w| w.2.free()).for_each(|w| aim(p, w.0, w.1, w.2.d));
}

/// [`ways`], or how the parts on the positive side do along the one way the person picked.
pub fn off(p: &Pieces, way: Option<DVec3>) -> Vec<(usize, usize, Way)> {
    let Some(d) = way else { return ways(p) };
    let mut pairs: Vec<(usize, usize)> = p.faces.iter().filter(|f| p.positive[f.a] != p.positive[f.b]).map(|f| if p.positive[f.a] { (f.a, f.b) } else { (f.b, f.a) }).collect();
    pairs.sort_unstable();
    pairs.dedup();
    pairs.into_iter().map(|(a, b)| (a, b, Pair::new(&p.parts[a], &p.parts[b], &between(p, a, b)).along(d))).collect()
}

/// A cut whose part has to go the way the person picked, whatever another way would need. What
/// little is caught stays on the body. `p` and `rings` are the plain cut.
pub fn one_way(s: &Surface, field: &[f64], p: Pieces, rings: Vec<Ring>, d: DVec3) -> Cut {
    let free = |p: &Pieces| off(p, Some(d)).iter().all(|w| w.2.free());
    let done = |mut pieces: Pieces, rings, stays| {
        aligned(&mut pieces, Some(d));
        Cut { pieces, rings, stuck: vec![], less: None, stays }
    };
    if free(&p) || seated(&p).is_some_and(|q| free(&q)) {
        return done(p, rings, None);
    }
    let mut tried = vec![(p, rings)];
    if let Ok((q, r)) = cut_toward(s, field, &[Toward { spot: None, d }]) {
        if q.parts.len() == tried[0].0.parts.len() {
            if free(&q) {
                return done(q, r, None);
            }
            tried.insert(0, (q, r));
        }
    }
    for (q, r) in &tried {
        if q.parts.len() == 2 && q.positive[0] != q.positive[1] {
            // Nothing is taken away for a part that catches even then.
            if let Some((q, bits)) = let_go(q, usize::from(!q.positive[0]), d).filter(|(q, _)| free(seated(q).as_ref().unwrap_or(q))) {
                return done(q, r.clone(), Some(seen(s, bits)));
            }
        }
    }
    let stuck = |p: &Pieces| off(p, Some(d)).iter().map(|w| w.2.stuck).sum::<f64>();
    let (mut pieces, rings) = tried.into_iter().min_by(|a, b| stuck(&a.0).total_cmp(&stuck(&b.0))).unwrap();
    aligned(&mut pieces, Some(d));
    let stuck = off(&pieces, Some(d)).into_iter().filter(|w| !w.2.free()).collect();
    Cut { pieces, rings, stuck, less: None, stays: None }
}

/// Which part of some paint can't get out along a direction, whatever the cut looks like: what
/// stands in its way is on the outside of the body.
pub struct Draft {
    on: Vec<(u32, Spot)>,
    edge: Edge,
    body: TriMesh,
    tree: Bvh,
    long: f64,
}

impl Draft {
    pub fn new(m: &TriMesh, on: &[bool]) -> Draft {
        const HAIR: f64 = 1e-3;
        let tris: Vec<usize> = (0..m.t.len()).filter(|&t| on[t]).collect();
        let body = m.subset((0..m.t.len()).filter(|&t| !on[t]));
        let spot = |t: usize| {
            let n = m.normal(t);
            (t as u32, Spot { p: m.centroid(t) - n * HAIR, n, area: 0.0 })
        };
        Draft { on: tris.par_iter().map(|&t| spot(t)).collect(), edge: Edge::new(m.subset(tris.iter().copied())), tree: Bvh::new(&body), body, long: m.bounds().size().length() }
    }

    /// The triangles that catch on something.
    pub fn caught(&self, d: DVec3) -> Vec<usize> {
        self.on.par_iter().filter(|(_, s)| behind(Some(&self.edge), &self.body, &self.tree, s, d, self.long)).map(|x| x.0 as usize).collect()
    }
}

/// Cuts along the edge of a painted area so that the parts can be slid apart: with the plainest
/// faces if those will do, and else with faces made for one direction.
pub fn cut(s: &Surface, field: &[f64]) -> Result<Cut, CutError> {
    cut_painted(s, field).map(|(p, rings)| loosened(s, field, p, rings))
}

/// The same for a cut that was made already.
pub fn loosened(s: &Surface, field: &[f64], mut p: Pieces, mut rings: Vec<Ring>) -> Cut {
    let mut w = ways(&p);
    if w.iter().any(|w| !w.2.free()) {
        // Blocks pushed into each other get their shape later, and only then does it count.
        // That can only help where they are stuck in each other from the start.
        let sunk = |&(a, b, w): &(usize, usize, Way)| w.free() || Pair::new(&p.parts[a], &p.parts[b], &between(&p, a, b)).sunk(w);
        if w.iter().all(sunk) && seated(&p).is_some_and(|q| ways(&q).iter().all(|w| w.2.free())) {
            return Cut { pieces: p, rings, stuck: vec![], less: None, stays: None };
        }
    }
    let mut toward: Vec<Toward> = Vec::new();
    for i in 0..w.len() {
        let (a, b, was) = w[i];
        if was.free() {
            continue;
        }
        let faces = between(&p, a, b);
        // Without a seam of their own they only touch, which no face can change.
        let spots: Vec<DVec3> = faces.iter().filter_map(|(f, _)| rings.iter().flat_map(|r| &r.p).copied().find(|q| f.skin.v.contains(q))).collect();
        let sign = if p.positive[a] { 1.0 } else { -1.0 };
        // What nothing on the outside allows, no face makes possible.
        let mut best = was;
        for d in open(&p, a, b) {
            let mut try_on = toward.clone();
            try_on.extend(spots.iter().map(|q| Toward { spot: Some(*q), d: d * sign }));
            let Ok((q, r)) = cut_toward(s, field, &try_on) else { continue };
            if q.parts.len() != p.parts.len() {
                continue;
            }
            let faces = between(&q, a, b);
            let now = Pair::new(&q.parts[a], &q.parts[b], &faces).along(d);
            if now.stuck < best.stuck * 0.5 {
                (best, p, rings, toward) = (now, q, r, try_on);
            }
            if best.free() {
                break;
            }
        }
        w[i].2 = best;
    }
    w.iter().filter(|w| w.2.free()).for_each(|w| aim(&mut p, w.0, w.1, w.2.d));
    Cut { pieces: p, rings, stuck: w.into_iter().filter(|w| !w.2.free()).collect(), less: None, stays: None }
}

/// The parts as they are once those that overlap make room for each other. `None` when none do.
fn seated(p: &Pieces) -> Option<Pieces> {
    let mut q = p.clone();
    seat(&mut q);
    q.parts.iter().zip(&p.parts).any(|(a, b)| a.t.len() != b.t.len()).then_some(q)
}

/// How a painted area is cut in the app: the same everywhere it is cut again.
#[derive(Clone, Debug)]
pub struct Seam {
    pub rounds: usize,
    pub shift: Shift,
}

/// Whether seams are too ragged to look for a way to divide a part, or to cut its areas one by one.
/// A loose lasso over a detailed model leaves such seams, and every try would take most of a minute.
/// The seam round something that is a part has a few hundred points.
pub fn ragged(rings: &[Ring]) -> bool {
    rings.iter().map(|r| r.p.len()).sum::<usize>() > 1500
}

/// One half of a divided part, and the directions it could go in.
struct Half {
    on: Vec<bool>,
    ways: Vec<DVec3>,
}

/// Divides a painted part that can't be slid off into two that can, each its own way. `on` is the
/// paint and `c` the cut that gets stuck. The part that comes off first is listed first. A half too
/// small to be a part of its own stays on the body instead, and without `two` only that is tried. `None` when that doesn't do it either.
pub fn divided(s: &Surface, on: &[bool], c: &Cut, seam: &Seam, two: bool) -> Option<Cut> {
    /// How many ways to divide it are tried with a real cut.
    const PLANS: usize = 10;
    /// Share of the part's surface that is worth a part of its own, and what is so little that
    /// leaving it behind beats any other way.
    const WORTH: f64 = 0.08;
    const LITTLE: f64 = 0.04;
    // One part that is stuck on what is left. More of them would have to be told apart.
    let [(a, b, _)] = c.stuck[..] else { return None };
    let (part, rest) = if c.pieces.positive[a] { (a, b) } else { (b, a) };
    if !c.pieces.positive[part] || c.pieces.positive[rest] || c.pieces.parts.len() != 2 {
        return None;
    }
    let area = |l: &[bool]| (0..l.len()).filter(|&t| l[t]).map(|t| s.m.cross(t).length() / 2.0).sum::<f64>();
    let tried = |ragged: bool| {
        let plans: Vec<[Half; 2]> = halves(s, on, c, [part, rest], ragged).into_iter().take(PLANS).collect();
        // Every plan can be cut in two orders. The first that works is taken, whichever is done first.
        let (mut first, mut jobs): (Vec<(&Half, Option<&Half>)>, Vec<_>) = Default::default();
        for [x, y] in &plans {
            let (ax, ay) = (area(&x.on), area(&y.on));
            let (large, small) = (if ax > ay { x } else { y }, ax.min(ay) / (ax + ay));
            if small < LITTLE {
                first.push((large, None));
            } else if small < WORTH {
                jobs.push((large, None));
            } else if two {
                jobs.extend([(x, Some(y)), (y, Some(x))]);
            }
        }
        first.extend(jobs);
        first.into_par_iter().with_max_len(1).find_map_first(|(x, y)| match y {
            Some(y) => in_turn(s, x, y, seam),
            None => guided(s, x, seam, None).map(|got| Cut { less: Some(x.on.clone()), ..got }),
        })
    };
    // Where a wavy seam runs along straight sides, its waves are in the way everywhere.
    tried(false).or_else(|| tried(true))
}

/// Cuts a painted part that gets stuck off in one piece all the same, where little stands in its
/// way: just what is caught stays on the body. `c` is the cut that gets stuck.
pub fn eased(s: &Surface, field: &[f64], c: &Cut) -> Option<Cut> {
    /// How many directions are tried with a real cut.
    const WAYS_TRIED: usize = 3;
    let [(a, b, _)] = c.stuck[..] else { return None };
    let (part, rest) = if c.pieces.positive[a] { (a, b) } else { (b, a) };
    if !c.pieces.positive[part] || c.pieces.positive[rest] || c.pieces.parts.len() != 2 {
        return None;
    }
    let ways: Vec<DVec3> = nearly_open(&c.pieces, part, rest).into_iter().take(WAYS_TRIED).collect();
    let tried: Vec<(f64, Cut)> = ways
        .into_par_iter()
        .with_max_len(1)
        .filter_map(|d| {
            let (p, rings) = cut_toward(s, field, &[Toward { spot: None, d }]).ok()?;
            if p.parts.len() != 2 || p.positive[0] == p.positive[1] {
                return None;
            }
            let (p, bits) = let_go(&p, usize::from(!p.positive[0]), d)?;
            let bits = seen(s, bits);
            Some((bits.bits.volume(), Cut { pieces: p, rings, stuck: vec![], less: None, stays: Some(bits) }))
        })
        .collect();
    tried.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
}

/// With only those lines that can be seen: on the outside, and no crumbs.
fn seen(s: &Surface, mut bits: Stays) -> Stays {
    let long = |l: &[DVec3]| (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum::<f64>();
    let most = bits.line.iter().map(|l| long(l)).fold(0.0, f64::max);
    let near = tolerance(&s.m.bounds());
    bits.line.retain(|l| long(l) > most * 0.04 && l.iter().filter(|q| s.tree.within(&s.m, **q, near)).count() * 2 > l.len());
    bits
}

/// Directions in which hardly anything on the outside of `b` is in the way of `a`, the best first.
fn nearly_open(p: &Pieces, a: usize, b: usize) -> Vec<DVec3> {
    /// Share of the part's surface that may be behind something.
    const SOME: f64 = 0.1;
    let (ma, mb) = (outside(&p.parts[a], &p.faces, a), outside(&p.parts[b], &p.faces, b));
    let tb = Bvh::new(&mb);
    let l = spots(&ma, 0..ma.t.len(), 900);
    let all: f64 = l.iter().map(|s| s.area).sum();
    let mut good: Vec<(f64, DVec3)> = directions(&ma, WIDE)
        .into_par_iter()
        .map(|d| {
            let far = travel(&p.parts[a], d);
            (l.iter().filter(|s| behind(None, &mb, &tb, s, d, far)).map(|s| s.area).sum::<f64>() / all.max(1e-12), d)
        })
        .filter(|x| x.0 < SOME)
        .collect();
    good.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<DVec3> = Vec::new();
    for (_, d) in good {
        if out.iter().all(|o| o.dot(d) < APART) {
            out.push(d);
        }
    }
    out
}

/// Lets a part go along `d`: what of it something on the body stands in the way of goes to the body.
/// Whatever is left is free by itself, since all that was behind the same thing went too. Returns
/// what the body got as well, or `None` when that is too much or breaks something.
fn let_go(p: &Pieces, part: usize, d: DVec3) -> Option<(Pieces, Stays)> {
    /// Share of the part that may stay behind.
    const MOST: f64 = 0.06;
    const ROUNDS: usize = 3;
    let rest = 1 - part;
    let was = p.parts[part].volume();
    let (mut a, mut b) = (p.parts[part].clone(), p.parts[rest].clone());
    let mut bits = TriMesh::default();
    let mut free = false;
    for _ in 0..ROUNDS {
        let Some(shadow) = shadow(&a, &b, d) else { break };
        let Ok(bit) = solid::common(&a, &shadow) else { break };
        if bits.volume() + bit.volume() > was * MOST {
            return None;
        }
        a = whole(solid::combine(&a, &[], &[shadow]).ok()?, was * MOST)?;
        b = solid::combine(&b, std::slice::from_ref(&bit), &[]).ok()?;
        bits.append(&bit);
        free = Pair::new(&a, &b, &between(p, part, rest)).along(d).free();
        if free {
            break;
        }
    }
    if !free || !a.health().closed() || !b.health().closed() {
        return None;
    }
    // The faces both have now: what is left of those there were, and the walls beside the bits.
    let near = tolerance(&b.bounds()) * 0.05;
    let tb = Bvh::new(&b);
    let meets: Vec<bool> = (0..a.t.len()).into_par_iter().map(|t| tb.nearest(&b, a.centroid(t)).is_some_and(|h| h.p.distance(a.centroid(t)) < near && b.normal(h.tri).dot(a.normal(t)) < -0.9)).collect();
    let mut old = TriMesh::default();
    p.faces.iter().for_each(|f| old.append(&f.skin));
    let to = Bvh::new(&old);
    let kept: Vec<bool> = (0..a.t.len()).into_par_iter().map(|t| meets[t] && to.within(&old, a.centroid(t), near)).collect();
    let all = a.subset((0..a.t.len()).filter(|&t| meets[t]).collect::<Vec<_>>());
    let line = rims(&all).into_iter().map(|l| l.into_iter().map(|i| all.v[i as usize]).collect()).collect();
    let mut faces = Vec::new();
    for main in [true, false] {
        let skin = a.subset((0..a.t.len()).filter(|&t| meets[t] && kept[t] == main).collect::<Vec<_>>());
        let (label, n) = skin.shells(&skin.neighbors());
        let mut l: Vec<TriMesh> = (0..n).map(|i| skin.subset((0..label.len()).filter(|&t| label[t] as usize == i))).collect();
        let size = |m: &TriMesh| (0..m.t.len()).map(|t| m.cross(t).length()).sum::<f64>();
        l.sort_by(|x, y| size(y).total_cmp(&size(x)));
        let most = l.first().map_or(0.0, size);
        l.retain(|m| size(m) > most * 0.02);
        faces.extend(l.into_iter().filter_map(|m| face(m, -d, part, rest)).map(|f| CutFace { keys: f.keys && main, ..f }));
    }
    if !faces.iter().any(|f| f.keys) {
        // A wavy face may hold keys too, they go in along the way out.
        if let Some(f) = faces.first_mut() {
            f.turn(-d);
            f.keys = true;
        }
    }
    let mut q = p.clone();
    (q.parts[part], q.parts[rest], q.faces) = (a, b, faces);
    Some((q, Stays { bits, line }))
}

/// A part without crumbs. `None` when something larger came loose.
fn whole(m: TriMesh, most: f64) -> Option<TriMesh> {
    let (label, n) = m.shells(&m.neighbors());
    let mut size = vec![0.0; n];
    (0..m.t.len()).for_each(|t| {
        let [a, b, c] = m.tri(t);
        size[label[t] as usize] += a.dot(b.cross(c)) / 6.0;
    });
    let top = size.iter().copied().fold(0.0, f64::max);
    let loose: f64 = size.iter().filter(|s| **s > 0.0 && **s < top).sum();
    (loose < most * 0.02).then(|| m.subset((0..m.t.len()).filter(|&t| size[label[t] as usize] == top || size[label[t] as usize] < 0.0)))
}

/// All the room something on `b` is in the way of, for what moves along `d` out of `a`. `None` when
/// nothing is.
fn shadow(a: &TriMesh, b: &TriMesh, d: DVec3) -> Option<TriMesh> {
    /// Distance between the spots looked at, and most of them along a side.
    const STEP: f64 = 0.4;
    const MANY: usize = 40;
    /// How far drawn out shapes reach into what they start from.
    const IN: f64 = 0.02;
    let tree = Bvh::new(a);
    let far = travel(a, d);
    let room = a.bounds();
    let caught: Vec<bool> = (0..b.t.len())
        .into_par_iter()
        .map(|t| {
            let (q, c) = (b.tri(t), b.centroid(t));
            if b.normal(t).dot(d) > -1e-3 {
                return false;
            }
            let long = q.iter().map(|x| x.distance(c)).fold(0.0, f64::max);
            // Nothing further off than the part is long.
            if c.distance(c.clamp(room.min, room.max)) > long + far {
                return false;
            }
            let k = ((long / STEP).ceil() as usize).clamp(1, MANY);
            let grid = (0..=k).flat_map(|i| (0..=k - i).map(move |j| (i as f64 / k as f64, j as f64 / k as f64)));
            grid.map(|(u, v)| (q[0] + (q[1] - q[0]) * u + (q[2] - q[0]) * v).lerp(c, 0.02) - d * PLAY).any(|x| tree.ray(a, x, -d, 0.0, far).is_some())
        })
        .collect();
    let nb = b.neighbors();
    let (label, n) = flood(caught.len(), |t, go| {
        if caught[t] {
            nb[t].iter().filter(|&&o| o != NONE && caught[o as usize]).for_each(|&o| go(o as usize));
        }
    });
    let mut by: Vec<Vec<usize>> = vec![vec![]; n];
    (0..caught.len()).filter(|&t| caught[t]).for_each(|t| by[label[t] as usize].push(t));
    let drawn: Vec<TriMesh> = by
        .into_iter()
        .filter(|l| !l.is_empty())
        .map(|l| {
            let front = b.subset(l);
            let (k, nb) = (front.v.len() as u32, front.neighbors());
            let mut m = TriMesh { v: front.v.iter().map(|x| *x + d * IN).chain(front.v.iter().map(|x| *x - d * far)).collect(), t: vec![] };
            for (i, t) in front.t.iter().enumerate() {
                m.t.extend([[t[0] + k, t[1] + k, t[2] + k], [t[0], t[2], t[1]]]);
                for e in (0..3).filter(|&e| nb[i][e] == NONE) {
                    let (x, y) = (t[e], t[(e + 1) % 3]);
                    m.t.extend([[x, y, y + k], [x, y + k, x + k]]);
                }
            }
            m
        })
        .filter(|m| m.health().closed() && m.volume() > 0.0)
        .collect();
    solid::combine(drawn.first()?, &drawn[1..], &[]).ok()
}

/// Where a new face lies in the part that is cut next: how far a spot of it is inside that, or
/// `None` elsewhere.
type Shared<'a> = &'a (dyn Fn(DVec3) -> Option<f64> + Sync);

/// Cuts one part off that is known to have a way out.
fn guided(s: &Surface, half: &Half, seam: &Seam, shared: Option<Shared>) -> Option<Cut> {
    let mut mask = half.on.clone();
    let finer = s.held(&mut mask, seam.rounds < 2);
    let s = finer.as_ref().map_or(s, |f| &f.0);
    let mut field = s.seam_moved(&mask, seam.rounds, &seam.shift);
    if let Some(shared) = shared {
        field.par_iter_mut().zip(&s.m.v).for_each(|(f, p)| *f = shared(*p).unwrap_or(*f));
    }
    half.ways.iter().find_map(|d| {
        let (mut p, rings) = cut_toward(s, &field, &[Toward { spot: None, d: *d }]).ok()?;
        if p.parts.len() != 2 || !p.positive[0] || p.positive[1] || p.faces.is_empty() {
            return None;
        }
        let way = Pair::new(&p.parts[0], &p.parts[1], &between(&p, 0, 1)).along(*d);
        aim(&mut p, 0, 1, *d);
        way.free().then_some(Cut { pieces: p, rings, stuck: vec![], less: None, stays: None })
    })
}

/// Cuts `x` off and then `y` off what is left.
fn in_turn(s: &Surface, x: &Half, y: &Half, seam: &Seam) -> Option<Cut> {
    /// How deep the wall between both halves is at most, against how long their seam is.
    const WALL: f64 = 0.3;
    // The other half is in the way as long as it is there.
    let other = s.m.subset((0..y.on.len()).filter(|&t| y.on[t]));
    let own = s.m.subset((0..x.on.len()).filter(|&t| x.on[t]));
    let tree = Bvh::new(&other);
    let l = spots(&own, 0..own.t.len(), 1200);
    let all: f64 = l.iter().map(|s| s.area).sum();
    let edge = Edge::new(own.clone());
    let clear = |d: &DVec3| {
        let far = travel(&own, *d);
        l.par_iter().filter(|s| behind(Some(&edge), &other, &tree, s, *d, far)).map(|s| s.area).sum::<f64>() < all * BEHIND
    };
    let first = guided(s, &Half { on: x.on.clone(), ways: x.ways.iter().copied().filter(clear).collect() }, seam, None)?;
    let left = Surface::new(first.pieces.parts[1].clone());
    let near = tolerance(&s.m.bounds());
    let mut cap = TriMesh::default();
    first.pieces.faces.iter().for_each(|f| cap.append(&f.skin));
    let tree = Bvh::new(&cap);
    let on_cap = |p: DVec3| tree.nearest(&cap, p).filter(|h| h.p.distance(p) < near);
    let capped: Vec<bool> = (0..left.m.t.len()).into_par_iter().map(|t| on_cap(left.m.centroid(t)).is_some_and(|h| cap.normal(h.tri).dot(left.m.normal(t)) < -0.9)).collect();
    let mut on: Vec<bool> = (0..left.m.t.len()).into_par_iter().map(|t| !capped[t] && s.tree.nearest(&s.m, left.m.centroid(t)).is_some_and(|h| y.on[h.tri])).collect();
    // Both halves share a wall along the seam between them. If each went its own way right there, the
    // body would come up to the surface in a thin blade.
    let (mut with, mut without) = (Vec::new(), Vec::new());
    for t in (0..capped.len()).filter(|&t| capped[t]) {
        for k in 0..3 {
            let o = left.nb[t][k];
            if o != NONE && !capped[o as usize] {
                let side = (left.m.v[left.m.t[t][k] as usize], left.m.v[left.m.t[t][(k + 1) % 3] as usize]);
                if on[o as usize] { with.push(side) } else { without.push(side) }
            }
        }
    }
    let long = |l: &[(DVec3, DVec3)]| l.iter().map(|(a, b)| a.distance(*b)).sum::<f64>();
    let deep = long(&with) * WALL;
    let to = |l: &[(DVec3, DVec3)], p: DVec3| {
        let far = |(a, b): &(DVec3, DVec3)| {
            let d = *b - *a;
            p.distance(*a + d * ((p - *a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0))
        };
        l.iter().map(far).fold(f64::INFINITY, f64::min)
    };
    let inside = |p: DVec3| {
        let (w, o) = (to(&with, p), to(&without, p));
        (o - w).min(deep - w)
    };
    let shared = |p: DVec3| on_cap(p).and_then(|_| (to(&with, p).min(to(&without, p)) > near).then(|| inside(p)));
    if !with.is_empty() {
        on.par_iter_mut().enumerate().filter(|(t, _)| capped[*t]).for_each(|(t, on)| *on = inside(left.m.centroid(t)) > 0.0);
    }
    let second = guided(&left, &Half { on, ways: y.ways.clone() }, seam, Some(&shared))?;
    // The body is last, whatever it lost.
    let mut parts = vec![first.pieces.parts[0].clone()];
    parts.extend(second.pieces.parts);
    // What the first part rests on belongs to two others now.
    let way = first.pieces.faces.first().map(|f| f.frame.n)?;
    let mut faces = Vec::new();
    for b in [1, 2] {
        let m = &parts[b];
        let mut skin = m.subset((0..m.t.len()).into_par_iter().filter(|&t| on_cap(m.centroid(t)).is_some_and(|h| cap.normal(h.tri).dot(m.normal(t)) < -0.9)).collect::<Vec<_>>());
        skin.flip();
        let (label, n) = skin.shells(&skin.neighbors());
        faces.extend((0..n).filter_map(|i| face(skin.subset((0..label.len()).filter(|&t| label[t] as usize == i)), way, 0, b)));
    }
    faces.extend(second.pieces.faces.into_iter().map(|f| CutFace { a: f.a + 1, b: f.b + 1, ..f }));
    let pieces = Pieces { parts, positive: vec![true, true, false], faces, mends: vec![], warnings: [first.pieces.warnings, second.pieces.warnings].concat() };
    // The first part has to pass both of the others on its one way out.
    for b in [1, 2] {
        let meet = between(&pieces, 0, b);
        if !meet.is_empty() && !Pair::new(&pieces.parts[0], &pieces.parts[b], &meet).along(-way).free() {
            return None;
        }
    }
    let rings = first.rings.into_iter().chain(second.rings).collect();
    Some(Cut { pieces, rings, stuck: vec![], less: None, stays: None })
}

/// Ways to divide a part in two, the best first. The seam between them follows folds where it can.
/// `ragged` overlooks what is in the way only right at the seam.
fn halves(s: &Surface, on: &[bool], c: &Cut, [part, rest]: [usize; 2], ragged: bool) -> Vec<[Half; 2]> {
    const WAYS: usize = 260;
    /// Of those, how many each half is tried in.
    const WAYS_EACH: usize = 4;
    /// Pairs of directions whose seam is worked out.
    const PAIRS: usize = 120;
    /// What a square millimeter in the way costs, in millimeters of seam.
    const DEAR: f64 = 4.0;
    /// Room to all sides, as an angle, that is hardly any.
    const TIGHT: f64 = 0.1;
    /// What counts as going in, as a cosine, and how much worse that makes a direction.
    const SLANT: f64 = 0.02;
    const LEAN: f64 = 40.0;
    let p = &c.pieces;
    let mb = outside(&p.parts[rest], &p.faces, rest);
    let tb = Bvh::new(&mb);
    let areas = s.areas();
    let mut id: HashMap<u32, usize> = HashMap::new();
    let tris: Vec<usize> = (0..on.len()).filter(|&t| on[t]).collect();
    for &t in &tris {
        let n = id.len();
        id.entry(areas.patch[t]).or_insert(n);
    }
    let count = id.len();
    let l: Vec<(Spot, usize)> = tagged(&s.m, &tris, &outside(&p.parts[part], &p.faces, part), 5000).into_iter().map(|(s, t)| (s, id[&areas.patch[t]])).collect();
    let whole: f64 = l.iter().map(|s| s.0.area).sum();
    let paint = s.m.subset(tris.iter().copied());
    let dirs = directions(&paint, WAYS);
    let edge = ragged.then(|| Edge::new(paint));
    let many = dirs.len();
    // How much of every patch is in the way, for every direction.
    let jam: Vec<Vec<f64>> = dirs
        .par_iter()
        .map(|d| {
            let far = travel(&p.parts[part], *d);
            let mut out = vec![0.0; count];
            l.iter().filter(|s| behind(edge.as_ref(), &mb, &tb, &s.0, *d, far)).for_each(|s| out[s.1] += s.0.area);
            out
        })
        .collect();
    // How much of it would have to go in where it moves off, so that only a deep face lets it pass.
    let lean: Vec<Vec<f64>> = dirs
        .par_iter()
        .map(|d| {
            let mut out = vec![0.0; count];
            l.iter().filter(|s| s.0.n.dot(*d) < -SLANT).for_each(|s| out[s.1] += s.0.area);
            out
        })
        .collect();
    let mut pairs: Vec<(f64, usize, usize)> = (0..many)
        .into_par_iter()
        .flat_map_iter(|i| {
            let jam = &jam;
            (0..i).map(move |j| (jam[i].iter().zip(&jam[j]).map(|(a, b)| a.min(*b)).sum::<f64>(), i, j))
        })
        .collect();
    // Of those that leave next to nothing in the way, the ones where each half is most at ease.
    let alone: Vec<f64> = jam.iter().map(|j| j.iter().sum()).collect();
    let score = |x: &(f64, usize, usize)| (x.0 - whole * BEHIND * 0.5).max(0.0) * 50.0 + alone[x.1] + alone[x.2];
    pairs.sort_by(|a, b| score(a).total_cmp(&score(b)));
    let mut tried: Vec<(usize, usize)> = Vec::new();
    for (_, i, j) in pairs {
        let like = |a: usize, b: usize| dirs[a].dot(dirs[b]) > 0.9;
        if tried.iter().all(|&(k, l)| !(like(i, k) && like(j, l) || like(i, l) && like(j, k))) {
            tried.push((i, j));
            if tried.len() == PAIRS {
                break;
            }
        }
    }
    let seams: Vec<(usize, usize, f64)> = areas
        .seams()
        .filter_map(|(a, b, [long, fold, bend])| {
            let (a, b) = (*id.get(&a)?, *id.get(&b)?);
            // Best along a fold, then along an edge, and worst across a plain side.
            let hide = (1.0 - 0.9 * (fold / 0.6).min(1.0)) * (1.0 - 0.5 * (bend / 0.8).min(1.0));
            Some((a, b, long * hide))
        })
        .collect();
    // Directions a half can go in, those with the most room to all sides first.
    let ways = |side: &[bool], which: bool| -> (f64, Vec<DVec3>) {
        let own: f64 = l.iter().filter(|s| side[s.1] == which).map(|s| s.0.area).sum();
        let clear: Vec<bool> = jam.iter().map(|j| (0..count).filter(|&k| side[k] == which).map(|k| j[k]).sum::<f64>() < own * BEHIND).collect();
        let mut good: Vec<(f64, DVec3)> = (0..many)
            .filter(|&i| clear[i])
            .map(|i| {
                let room = (0..many).filter(|&k| !clear[k]).map(|k| dirs[i].angle_between(dirs[k])).fold(1.0, f64::min);
                let lean = (0..count).filter(|&k| side[k] == which).map(|k| lean[i][k]).sum::<f64>() / own;
                ((TIGHT + room) * (-lean * LEAN).exp(), dirs[i])
            })
            .collect();
        good.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut out: Vec<DVec3> = Vec::new();
        for &(_, d) in &good {
            if out.len() < WAYS_EACH && out.iter().all(|o| o.dot(d) < APART) {
                out.push(d);
            }
        }
        (good.first().map_or(0.0, |g| g.0), out)
    };
    let mut found: Vec<(f64, Vec<bool>)> = tried
        .into_par_iter()
        .flat_map_iter(|(i, j)| {
            let costs: Vec<(f64, f64)> = (0..count).map(|k| (jam[i][k] * DEAR, jam[j][k] * DEAR)).collect();
            let mut side = divide(&costs, &seams);
            tidy(&mut side, &seams, &l, whole * 0.03);
            let seams = &seams;
            // Each half has to be one piece. Whichever is in several gives all but the largest away.
            let sides = [true, false].map(|first| {
                let mut side = side.clone();
                gather(&mut side, seams, &l, first);
                gather(&mut side, seams, &l, !first);
                side
            });
            sides.into_iter().filter(|side| side.contains(&true) && side.contains(&false)).map(move |side| {
                let cost = (0..count).map(|k| if side[k] { costs[k].0 } else { costs[k].1 }).sum::<f64>() + seams.iter().filter(|e| side[e.0] != side[e.1]).map(|e| e.2).sum::<f64>();
                (cost, side)
            })
        })
        .collect();
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut kept: Vec<(f64, Vec<bool>)> = Vec::new();
    for (cost, side) in found {
        if !kept.iter().any(|(_, k)| *k == side || k.iter().zip(&side).all(|(a, b)| a != b)) {
            kept.push((cost, side));
        }
    }
    // A short seam is worth little when a half can only just squeeze out.
    let mut out: Vec<(f64, [Half; 2])> = kept
        .into_par_iter()
        .filter_map(|(cost, side)| {
            let both = [true, false].map(|which| (which, ways(&side, which)));
            let room = both.iter().map(|b| b.1 .0).fold(f64::INFINITY, f64::min);
            let half = |(which, (_, ways))| Half { on: (0..on.len()).map(|t| on[t] && side[id[&areas.patch[t]]] == which).collect(), ways };
            (room > 0.0).then(|| (cost * (1.0 + (1.0 / room).ln().max(0.0)), both.map(half)))
        })
        .collect();
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.into_iter().map(|h| h.1).collect()
}

/// Spots on the outside of a part, with the painted triangle each belongs to.
fn tagged(m: &TriMesh, tris: &[usize], part: &TriMesh, n: usize) -> Vec<(Spot, usize)> {
    let paint = m.subset(tris.iter().copied());
    let tree = Bvh::new(&paint);
    spots(part, 0..part.t.len(), n).into_iter().filter_map(|s| tree.nearest(&paint, s.p).map(|h| (s, tris[h.tri]))).collect()
}

/// Two halves of a set of patches, the cheapest there are: `costs` are those of being in the first
/// and in the second, `seams` that of being apart. A largest flow finds them.
fn divide(costs: &[(f64, f64)], seams: &[(usize, usize, f64)]) -> Vec<bool> {
    let n = costs.len();
    let (from, to) = (n, n + 1);
    let mut arcs: Vec<(usize, f64)> = Vec::new();
    let mut out: Vec<Vec<usize>> = vec![Vec::new(); n + 2];
    let mut join = |a: usize, b: usize, there: f64, back: f64| {
        out[a].push(arcs.len());
        arcs.push((b, there));
        out[b].push(arcs.len());
        arcs.push((a, back));
    };
    for (i, (first, second)) in costs.iter().enumerate() {
        join(from, i, *second, 0.0);
        join(i, to, *first, 0.0);
    }
    seams.iter().for_each(|(a, b, w)| join(*a, *b, *w, *w));
    const LEAST: f64 = 1e-9;
    let mut level = vec![usize::MAX; n + 2];
    loop {
        level.fill(usize::MAX);
        level[from] = 0;
        let mut q = VecDeque::from([from]);
        while let Some(i) = q.pop_front() {
            for &e in &out[i] {
                let (k, room) = arcs[e];
                if room > LEAST && level[k] == usize::MAX {
                    level[k] = level[i] + 1;
                    q.push_back(k);
                }
            }
        }
        if level[to] == usize::MAX {
            break;
        }
        let mut next = vec![0; n + 2];
        // One way through after the other, kept as a list instead of calling itself.
        let mut path: Vec<usize> = Vec::new();
        let mut at = from;
        loop {
            if at == to {
                let least = path.iter().map(|&e| arcs[e].1).fold(f64::INFINITY, f64::min);
                for &e in &path {
                    arcs[e].1 -= least;
                    arcs[e ^ 1].1 += least;
                }
                path.clear();
                at = from;
            } else if let Some(&e) = out[at].get(next[at]) {
                if arcs[e].1 > LEAST && level[arcs[e].0] == level[at] + 1 {
                    path.push(e);
                    at = arcs[e].0;
                } else {
                    next[at] += 1;
                }
            } else if let Some(e) = path.pop() {
                at = arcs[e ^ 1].0;
                next[at] += 1;
            } else {
                break;
            }
        }
    }
    (0..n).map(|i| level[i] != usize::MAX).collect()
}

/// The connected bits both halves are made of, and how large each is.
fn bits(side: &[bool], beside: &[Vec<usize>], l: &[(Spot, usize)]) -> (Vec<u32>, Vec<f64>) {
    let (label, n) = flood(side.len(), |i, go| beside[i].iter().filter(|&&k| side[k] == side[i]).for_each(|&k| go(k)));
    let mut size = vec![0.0; n];
    l.iter().for_each(|s| size[label[s.1] as usize] += s.0.area);
    (label, size)
}

/// Which patches lie next to each.
fn neighbors(n: usize, seams: &[(usize, usize, f64)]) -> Vec<Vec<usize>> {
    let mut beside = vec![Vec::new(); n];
    seams.iter().for_each(|&(a, b, _)| {
        beside[a].push(b);
        beside[b].push(a);
    });
    beside
}

/// Leaves only the largest bit of one half. What touches the other half goes there.
fn gather(side: &mut [bool], seams: &[(usize, usize, f64)], l: &[(Spot, usize)], half: bool) {
    let beside = neighbors(side.len(), seams);
    let (label, size) = bits(side, &beside, l);
    let Some(most) = (0..side.len()).filter(|&i| side[i] == half).map(|i| label[i]).max_by(|a, b| size[*a as usize].total_cmp(&size[*b as usize])) else { return };
    (0..side.len()).filter(|&i| label[i] != most).for_each(|i| side[i] = !half);
}

/// Small bits that are cut off from the rest of their half go to the other one.
fn tidy(side: &mut [bool], seams: &[(usize, usize, f64)], l: &[(Spot, usize)], least: f64) {
    let beside = neighbors(side.len(), seams);
    let (label, size) = bits(side, &beside, l);
    let n = size.len();
    let alone: Vec<bool> = (0..side.len()).map(|i| !beside[i].iter().any(|&k| side[k] != side[i])).collect();
    let mut whole = vec![true; n];
    label.iter().zip(&alone).for_each(|(l, a)| whole[*l as usize] &= *a);
    for i in 0..side.len() {
        let k = label[i] as usize;
        if size[k] < least && !whole[k] {
            side[i] = !side[i];
        }
    }
}
