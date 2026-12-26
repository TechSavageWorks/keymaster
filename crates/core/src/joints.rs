//! Alignment keys: pegs that grow out of one piece, loose dowels, and magnet pockets.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::{CutFace, Pieces};
use crate::mesh::TriMesh;
use crate::shells::tolerance;
use crate::solid::{self, Seam};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::f64::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    None,
    Peg,
    Dowel,
    Magnet,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Square,
    Round,
    Hex,
    DShape,
    Slot,
    Cross,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub kind: Kind,
    pub shape: Shape,
    /// Keys per cut face; `None` picks by the face's size.
    pub count: Option<usize>,
    /// Width of a key; `None` fits it to each face, no larger than `largest`.
    pub size: Option<f64>,
    pub largest: f64,
    /// Narrowest key worth making: thinner ones snap or don't print.
    pub smallest: f64,
    /// Longest a key gets, as a multiple of its width. It is shorter where the part is thin.
    pub length_ratio: f64,
    /// Gap on every side.
    pub gap: f64,
    /// Percent the tip is narrower than the base.
    pub taper: f64,
    /// Thinnest wall allowed around a socket.
    pub wall: f64,
    /// Thinnest wall of a part that still prints.
    pub thinnest: f64,
    /// How deep a part is let into the other where its edge would be sharp. Zero for never.
    pub recess: f64,
    pub magnet_width: f64,
    pub magnet_height: f64,
    /// Put pegs on the other piece.
    pub swap: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            kind: Kind::Peg,
            shape: Shape::Square,
            count: None,
            size: None,
            largest: 10.0,
            smallest: 1.0,
            length_ratio: 1.5,
            gap: 0.15,
            taper: 10.0,
            wall: 1.2,
            thinnest: 0.8,
            recess: 1.2,
            magnet_width: 6.0,
            magnet_height: 2.0,
            swap: false,
        }
    }
}

/// What suits one way of printing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Material {
    pub gap: f64,
    pub wall: f64,
    pub smallest: f64,
    /// Thinnest wall of a part that still prints.
    pub thinnest: f64,
    /// Depth of a recess that gives a sharp edge some thickness.
    pub recess: f64,
}

/// Resin holds fine detail, so gaps and keys can be small. Good resin kits have shells of about
/// half a millimeter and gaps of 0.1 to 0.12.
pub const RESIN: Material = Material { gap: 0.1, wall: 1.0, smallest: 1.5, thinnest: 0.4, recess: 1.2 };
/// The usual 0.4 mm nozzle.
pub const FILAMENT: Material = Material::filament(0.4);

impl Material {
    /// Everything follows the nozzle, the width of one printed line: two lines are the least
    /// that prints as a wall, sockets get three, and pegs five so they don't snap between layers.
    pub const fn filament(nozzle: f64) -> Material {
        Material { gap: 0.2, wall: nozzle * 3.0, smallest: nozzle * 5.0, thinnest: nozzle * 2.0, recess: nozzle * 3.0 }
    }
}

/// Shortest a key gets, as a multiple of its width, before a narrower one is tried.
const STUBBY: f64 = 0.6;

#[derive(Clone, Debug, PartialEq)]
pub struct Joint {
    pub face: usize,
    pub at: DVec2,
    pub angle: f64,
    pub width: f64,
    /// How far it reaches past the cut face.
    pub length: f64,
    /// Why it can't be built here, in plain words.
    pub problem: Option<&'static str>,
}

const ROOT: f64 = 0.6;

/// Outline of a key, `grow` wider on every side. The number of points depends only on the shape.
pub fn outline(shape: Shape, width: f64, grow: f64) -> Vec<DVec2> {
    let r = width / 2.0 + grow;
    let arc = |c: DVec2, r: f64, a0: f64, a1: f64, n: usize| {
        (0..=n).map(move |i| c + DVec2::from_angle(a0 + (a1 - a0) * i as f64 / n as f64) * r)
    };
    match shape {
        Shape::Round => (0..48).map(|i| DVec2::from_angle(TAU * i as f64 / 48.0) * r).collect(),
        Shape::Square => {
            // Corners are lightly rounded: they print cleaner and don't start cracks.
            let c = width * 0.38;
            let round = r - c;
            [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)]
                .iter()
                .enumerate()
                .flat_map(|(i, &(x, y))| {
                    arc(DVec2::new(x, y) * c, round, PI / 2.0 * i as f64, PI / 2.0 * (i + 1) as f64, 4)
                })
                .collect()
        }
        Shape::Hex => (0..6)
            .map(|i| DVec2::from_angle(PI / 3.0 * i as f64) * (r / (PI / 6.0).cos()))
            .collect(),
        Shape::DShape => {
            let flat = width * 0.25 + grow;
            let a = (flat / r).acos();
            arc(DVec2::ZERO, r, a, TAU - a, 36).collect()
        }
        Shape::Slot => {
            // Twice as long as wide.
            let c = width / 2.0;
            arc(DVec2::new(c, 0.0), r, -PI / 2.0, PI / 2.0, 14)
                .chain(arc(DVec2::new(-c, 0.0), r, PI / 2.0, PI * 1.5, 14))
                .collect()
        }
        Shape::Cross => {
            let a = width / 6.0 + grow;
            [
                (r, -a), (r, a), (a, a), (a, r), (-a, r), (-a, a),
                (-r, a), (-r, -a), (-a, -a), (-a, -r), (a, -r), (a, -a),
            ]
            .map(|(x, y)| DVec2::new(x, y))
            .to_vec()
        }
    }
}

fn reach(shape: Shape, width: f64) -> f64 {
    outline(shape, width, 0.0).iter().map(|p| p.length()).fold(0.0, f64::max)
}

/// Solid through a stack of (height, outline) rings, lowest first.
fn loft(f: &Frame, at: DVec2, angle: f64, rings: &[(f64, Vec<DVec2>)]) -> TriMesh {
    let n = rings[0].1.len() as u32;
    let turn = DVec2::from_angle(angle);
    let mut m = TriMesh::default();
    for (h, o) in rings {
        m.v.extend(o.iter().map(|p| f.at(at + turn.rotate(*p), *h)));
    }
    let (lo, hi) = (m.v.len() as u32, m.v.len() as u32 + 1);
    m.v.push(f.at(at, rings[0].0));
    m.v.push(f.at(at, rings[rings.len() - 1].0));
    let top = (rings.len() as u32 - 1) * n;
    for i in 0..n {
        let j = (i + 1) % n;
        m.t.push([lo, j, i]);
        m.t.push([hi, top + i, top + j]);
        for r in 0..rings.len() as u32 - 1 {
            let (a, b) = (r * n, (r + 1) * n);
            m.t.push([a + i, a + j, b + j]);
            m.t.push([a + i, b + j, b + i]);
        }
    }
    m
}

/// Shape and proportions actually used for a kind of joint.
fn shape_of(s: &Settings) -> Shape {
    if s.kind == Kind::Magnet { Shape::Round } else { s.shape }
}

struct Room<'a> {
    skin: &'a TriMesh,
    tree: &'a Bvh,
    face: &'a CutFace,
    tol: f64,
}

impl Room<'_> {
    /// Shortest distance to the model's surface straight out of the cut face, over a footprint.
    fn depth(&self, at: DVec2, around: &[DVec2], dir: f64) -> f64 {
        let f = &self.face.frame;
        let mut best = f64::INFINITY;
        for ring in [0.0, 0.55, 1.0] {
            for q in around.iter().take(if ring == 0.0 { 1 } else { usize::MAX }) {
                let p = at + *q * ring;
                let o = f.at(p, self.face.height(p));
                if self.tree.ray(self.skin, o, f.n * dir, 1e-6, best).is_some() {
                    // Something is in the way, but maybe only a shell sunk into this one.
                    best = best.min(self.tree.way_out(self.skin, o, f.n * dir, self.tol).unwrap_or(0.0));
                }
            }
        }
        best
    }

    /// Length of a key that fits here, or why none does.
    fn check(&self, s: &Settings, at: DVec2, angle: f64, width: f64, others: &[(DVec2, f64)]) -> Result<f64, &'static str> {
        // The key's own outline counts, not a circle round it: a slot fits a narrow face lengthwise.
        let turn = DVec2::from_angle(angle);
        let hole: Vec<DVec2> = dense(&outline(shape_of(s), width, s.gap), s.wall * 0.5).into_iter().map(|p| turn.rotate(p)).collect();
        let near = |p: DVec2| cap::clearance(at + p, &self.face.outline) < s.wall;
        if cap::clearance(at, &self.face.outline) < width / 2.0 + s.gap + s.wall || hole.iter().any(|p| near(*p)) {
            return Err("Too close to the edge");
        }
        let r = reach(shape_of(s), width);
        if others.iter().any(|(p, o)| p.distance(at) < r + o + 2.0 * s.gap + s.wall) {
            return Err("Overlaps another key");
        }
        let every = (hole.len() / 16).max(1);
        let around: Vec<DVec2> = hole.iter().step_by(every).map(|p| *p + p.normalize_or_zero() * s.wall).collect();
        let into = if s.swap { -1.0 } else { 1.0 };
        let both = s.kind != Kind::Peg;
        let deep = self.depth(at, &around, into).min(if both { self.depth(at, &around, -into) } else { f64::INFINITY });
        let (most, least) = lengths(s, width);
        let length = most.min(deep - s.gap - s.wall);
        if length < least {
            return Err("Breaks through the surface");
        }
        if !both && self.depth(at, &around, -into) < ROOT {
            return Err("Too thin to hold a peg");
        }
        Ok(length)
    }
}

/// The same outline with points no further apart than `step`.
fn dense(l: &[DVec2], step: f64) -> Vec<DVec2> {
    let step = step.max(0.05);
    (0..l.len())
        .flat_map(|i| {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            let n = (a.distance(b) / step).ceil().max(1.0) as usize;
            (0..n).map(move |k| a.lerp(b, k as f64 / n as f64))
        })
        .collect()
}

/// Longest and shortest a key of this width may be.
fn lengths(s: &Settings, width: f64) -> (f64, f64) {
    if s.kind == Kind::Magnet { (s.magnet_height, s.magnet_height) } else { (width * s.length_ratio, width * s.length_ratio.min(STUBBY)) }
}

/// Cosine of how far apart the keys between two parts may point: about five degrees, which the
/// gap and the taper take up.
const ALONG: f64 = 0.996;

/// Finds places for keys on every cut face. `skin` is the solid before it was cut.
pub fn place(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], s: &Settings) -> Vec<Joint> {
    if s.kind == Kind::None {
        return Vec::new();
    }
    let tol = tolerance(&skin.bounds());
    let mut all: Vec<Joint> = faces
        .par_iter()
        .enumerate()
        .filter(|(_, f)| f.keys)
        .flat_map_iter(|(i, f)| place_on(&Room { skin, tree, face: f, tol }, i, s))
        .collect();
    // Where overlapping shells are cut at one spot, their faces lie over each other. One key
    // there is enough; the largest stays.
    all.sort_by(|a, b| b.width.total_cmp(&a.width).then(a.face.cmp(&b.face)));
    let spot = |j: &Joint| faces[j.face].frame.at(j.at, faces[j.face].height(j.at));
    let mut kept: Vec<Joint> = Vec::new();
    for j in all {
        let r = |j: &Joint| reach(shape_of(s), j.width) + s.gap;
        let near = |k: &Joint| k.face != j.face && spot(k).distance(spot(&j)) < r(k) + r(&j) + s.wall;
        // Two parts go together in one direction, so keys that point elsewhere would lock them out.
        let across = |k: &Joint| {
            let (f, g) = (&faces[k.face], &faces[j.face]);
            s.kind != Kind::Magnet && [(f.a, f.b), (f.b, f.a)].contains(&(g.a, g.b)) && f.frame.n.dot(g.frame.n).abs() < ALONG
        };
        if !kept.iter().any(|k| near(k) || across(k)) {
            kept.push(j);
        }
    }
    kept.sort_by_key(|j| j.face);
    kept
}

fn place_on(room: &Room, face: usize, s: &Settings) -> Vec<Joint> {
    let loops = &room.face.outline;
    let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
    for p in &loops[0] {
        lo = lo.min(*p);
        hi = hi.max(*p);
    }
    // Clearance over a grid, best spots first.
    let step = (hi - lo).max_element() / 48.0;
    if step <= 0.0 {
        return Vec::new();
    }
    let (nx, ny) = (((hi.x - lo.x) / step) as usize + 1, ((hi.y - lo.y) / step) as usize + 1);
    let simple: Vec<Vec<DVec2>> = loops.iter().map(|l| thin(l, step * 0.25)).collect();
    let mut spots: Vec<(f64, DVec2)> = (0..=nx * ny)
        .into_par_iter()
        .map(|k| {
            let p = lo + DVec2::new((k % nx) as f64 + 0.5, (k / nx) as f64 + 0.5) * step;
            (cap::clearance(p, &simple), p)
        })
        .filter(|s| s.0 > 0.0)
        .collect();
    spots.sort_by(|a, b| b.0.total_cmp(&a.0));
    let Some(&(widest, _)) = spots.first() else { return Vec::new() };

    let shape = shape_of(s);
    let unit = reach(shape, 1.0);
    let extent = (hi - lo).length();
    let want = s.count.unwrap_or(if extent > 5.5 * widest || widest > 22.0 { 2 } else { 1 });
    let long = principal(&loops[0]);
    let angle = long.y.atan2(long.x);

    let ladder: Vec<f64> = match (s.kind, s.size) {
        (Kind::Magnet, _) => vec![s.magnet_width],
        (_, Some(w)) => vec![w],
        _ => {
            // Half the face at most, so the walls stay as sturdy as the key.
            let top = s.largest.min(widest * 1.1 / unit.max(0.5) * 0.75);
            let mut w = top;
            let mut l = Vec::new();
            while w >= s.smallest {
                l.push(w);
                w *= 0.85;
            }
            l
        }
    };
    for (li, &width) in ladder.iter().enumerate() {
        let last = li + 1 == ladder.len();
        let mut got: Vec<(DVec2, f64)> = Vec::new();
        let mut long_as: Vec<f64> = Vec::new();
        let r = reach(shape, width);
        let mut pool = spots.clone();
        pool.truncate(spots.partition_point(|p| p.0 >= width / 2.0 + s.gap + s.wall));
        while got.len() < want && !pool.is_empty() {
            // Roomy spots first, then as far from the other keys as possible.
            let best = (0..pool.len())
                .max_by(|&a, &b| {
                    let score = |i: usize| {
                        let (c, p) = pool[i];
                        let far = got.iter().map(|g| g.0.distance(p)).fold(f64::INFINITY, f64::min);
                        if got.is_empty() && want > 1 {
                            // Start toward one end, so the second key gets the other.
                            c.min(r * 2.0) + 0.25 * p.dot(long)
                        } else if got.is_empty() {
                            c
                        } else {
                            c.min(r * 2.0) + 0.5 * far
                        }
                    };
                    score(a).total_cmp(&score(b))
                })
                .unwrap();
            let (_, p) = pool.swap_remove(best);
            if let Ok(length) = room.check(s, p, angle, width, &got) {
                got.push((p, r));
                long_as.push(length);
            } else {
                // Skip the neighborhood of a failed spot; the grid is dense.
                pool.retain(|q| q.1.distance(p) > step * 1.5);
            }
        }
        if got.len() == want || (!got.is_empty() && (last || li >= 3)) {
            return got
                .into_iter()
                .zip(long_as)
                .map(|((at, _), length)| Joint { face, at, angle, width, length, problem: None })
                .collect();
        }
    }
    Vec::new()
}

/// Direction the outline is longest in.
fn principal(l: &[DVec2]) -> DVec2 {
    let c = l.iter().sum::<DVec2>() / l.len() as f64;
    let (mut xx, mut xy, mut yy) = (0.0, 0.0, 0.0);
    for i in 0..l.len() {
        let (a, b) = (l[i], l[(i + 1) % l.len()]);
        let (d, w) = ((a + b) * 0.5 - c, a.distance(b));
        xx += d.x * d.x * w;
        xy += d.x * d.y * w;
        yy += d.y * d.y * w;
    }
    DVec2::from_angle(0.5 * (2.0 * xy).atan2(xx - yy))
}

fn thin(l: &[DVec2], step: f64) -> Vec<DVec2> {
    let mut out: Vec<DVec2> = Vec::new();
    for p in l {
        if out.last().is_none_or(|q| q.distance(*p) > step) {
            out.push(*p);
        }
    }
    if out.len() < 3 { l.to_vec() } else { out }
}

/// Rechecks every joint, for example after one was dragged or resized.
pub fn check_all(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], joints: &mut [Joint], s: &Settings) {
    let spots: Vec<(usize, DVec2, f64)> =
        joints.iter().map(|j| (j.face, j.at, reach(shape_of(s), j.width))).collect();
    let tol = tolerance(&skin.bounds());
    for (i, j) in joints.iter_mut().enumerate() {
        let others: Vec<_> = spots
            .iter()
            .enumerate()
            .filter(|(k, o)| *k != i && o.0 == j.face)
            .map(|(_, o)| (o.1, o.2))
            .collect();
        let room = Room { skin, tree, face: &faces[j.face], tol };
        (j.length, j.problem) = match room.check(s, j.at, j.angle, j.width, &others) {
            Ok(l) => (l, None),
            Err(e) => (lengths(s, j.width).1, Some(e)),
        };
    }
}

/// A key at a hand-picked spot, as large as fits there.
pub fn at_spot(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], face: usize, at: DVec2, others: &[Joint], s: &Settings) -> Joint {
    let room = Room { skin, tree, face: &faces[face], tol: tolerance(&skin.bounds()) };
    let near: Vec<_> = others
        .iter()
        .filter(|o| o.face == face)
        .map(|o| (o.at, reach(shape_of(s), o.width)))
        .collect();
    let long = principal(&faces[face].outline[0]);
    let angle = long.y.atan2(long.x);
    let first = if s.kind == Kind::Magnet { s.magnet_width } else { s.size.unwrap_or(s.largest) };
    let mut w = first;
    loop {
        let (length, problem) = match room.check(s, at, angle, w, &near) {
            Ok(l) => (l, None),
            Err(e) => (lengths(s, w).1, Some(e)),
        };
        let fixed = s.kind == Kind::Magnet || s.size.is_some();
        if problem.is_none() || fixed || w * 0.85 < s.smallest {
            return Joint { face, at, angle, width: w, length, problem };
        }
        w *= 0.85;
    }
}

/// Lowest and highest point of the cut face under a key.
fn footing(face: &CutFace, j: &Joint, shape: Shape, grow: f64) -> (f64, f64) {
    let turn = DVec2::from_angle(j.angle);
    outline(shape, j.width, grow)
        .into_iter()
        .chain([DVec2::ZERO])
        .map(|p| face.height(j.at + turn.rotate(p)))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, h| (a.0.min(h), a.1.max(h)))
}

/// Body of a key: from `from` below the face to `length` above it, tapered, with a lead-in
/// at the tip. A socket is the same body `grow` larger on every side.
fn body(face: &CutFace, j: &Joint, s: &Settings, up: bool, from: f64, grow: f64, taper: f64) -> TriMesh {
    let shape = shape_of(s);
    let (lo, hi) = footing(face, j, shape, grow);
    let sign = if up { 1.0 } else { -1.0 };
    let (base, foot) = if up { (hi, lo) } else { (-lo, -hi) };
    let f = Frame { n: face.frame.n * sign, v: face.frame.v * sign, ..face.frame };
    let at = DVec2::new(j.at.x, j.at.y * sign);
    let tip = j.width * (1.0 - taper / 100.0);
    let lead = if s.kind == Kind::Magnet { 0.0 } else { (j.length * 0.12).min(tip * 0.12) };
    let end = face.height(j.at) * sign + j.length + grow;
    let base = base.min(end - lead - 0.05);
    let o = |w: f64| outline(shape, w, grow);
    let mut rings = vec![(foot - from, o(j.width))];
    if base > foot - from + 1e-6 {
        rings.push((base, o(j.width)));
    }
    if lead > 0.0 {
        rings.push((end - lead, o(tip)));
    }
    rings.push((end, o(tip - 2.0 * lead)));
    loft(&f, at, j.angle * sign, &rings)
}

/// The key as it will be built, for drawing before the cut.
pub fn preview(face: &CutFace, j: &Joint, s: &Settings) -> TriMesh {
    match s.kind {
        Kind::None => TriMesh::default(),
        Kind::Peg => body(face, j, s, !s.swap, 0.0, 0.0, s.taper),
        _ => {
            let mut m = body(face, j, s, true, 0.0, 0.0, 0.0);
            m.append(&body(face, j, s, false, 0.0, 0.0, 0.0));
            m
        }
    }
}

pub struct Built {
    pub parts: Vec<TriMesh>,
    /// Loose dowels to print, standing at the origin.
    pub pins: Vec<TriMesh>,
    /// False when the keys had to be left out.
    pub keyed: bool,
    /// One per cut face, for closing it again.
    pub seams: Vec<Seam>,
    pub warnings: Vec<String>,
}

/// Builds the joints into the pieces. Joints with a problem are left out.
pub fn build(p: &Pieces, joints: &[Joint], s: &Settings) -> Built {
    let n = p.parts.len();
    let mut add: Vec<Vec<TriMesh>> = vec![vec![]; n];
    let mut sub: Vec<Vec<TriMesh>> = vec![vec![]; n];
    let mut pins = Vec::new();
    let mut seams: Vec<Seam> =
        p.faces.par_iter().map(|f| Seam { keys: vec![], bridge: f.fill.clone().unwrap_or_else(|| solid::bridge(&f.skin, f.frame.n)) }).collect();
    for j in joints.iter().filter(|j| j.problem.is_none()) {
        let f = &p.faces[j.face];
        match s.kind {
            Kind::None => {}
            Kind::Peg => {
                seams[j.face].keys.push(body(f, j, s, !s.swap, 0.6, s.gap + 0.05, s.taper));
                let (own, other) = if s.swap { (f.b, f.a) } else { (f.a, f.b) };
                add[own].push(body(f, j, s, !s.swap, ROOT * 0.8, 0.0, s.taper));
                sub[other].push(body(f, j, s, !s.swap, 0.5, s.gap, s.taper));
            }
            Kind::Dowel | Kind::Magnet => {
                let grow = s.gap + 0.05;
                seams[j.face].keys.push(body(f, j, s, true, j.length + grow, grow, 0.0));
                sub[f.b].push(body(f, j, s, true, 0.5, s.gap, 0.0));
                sub[f.a].push(body(f, j, s, false, 0.5, s.gap, 0.0));
                if s.kind == Kind::Dowel {
                    let w = j.width;
                    let l = 2.0 * j.length;
                    let c = l * 0.06;
                    pins.push(loft(
                        &Frame::new(DVec3::ZERO, DVec3::Z),
                        DVec2::ZERO,
                        0.0,
                        &[
                            (0.0, outline(s.shape, w - 2.0 * c.min(w * 0.12), 0.0)),
                            (c, outline(s.shape, w, 0.0)),
                            (l - c, outline(s.shape, w, 0.0)),
                            (l, outline(s.shape, w - 2.0 * c.min(w * 0.12), 0.0)),
                        ],
                    ));
                }
            }
        }
    }
    let done: Vec<Result<TriMesh, String>> = (0..n)
        .into_par_iter()
        .map(|i| {
            let m = solid::combine(&p.parts[i], &add[i], &sub[i])?;
            let m = if add[i].is_empty() && sub[i].is_empty() { m } else { solid::without_pockets(m, &p.parts[i]) };
            if m.health().closed() && m.volume() > 0.0 {
                Ok(m)
            } else {
                Err("A joint left the part open.".to_string())
            }
        })
        .collect();
    let mut warnings = p.warnings.clone();
    if done.iter().any(|d| d.is_err()) {
        // Half a joint is worse than none: a peg needs its socket.
        let why = done.iter().find_map(|d| d.as_ref().err()).unwrap();
        warnings.push(format!("Cut without keys. {why}"));
        return Built { parts: p.parts.clone(), pins: vec![], keyed: false, seams, warnings };
    }
    Built { parts: done.into_iter().map(|d| d.unwrap()).collect(), pins, keyed: true, seams, warnings }
}
