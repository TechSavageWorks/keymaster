//! Alignment keys: pegs that grow out of one piece, loose dowels, and magnet pockets.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::{CutFace, Pieces};
use crate::hinge::{self, Mover, Moving};
use crate::mesh::TriMesh;
use crate::grips::{self, Band, Line};
use crate::own::Own;
use crate::plug;
use crate::rails;
use crate::shells::tolerance;
use crate::solid::{self, Seam};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};
use std::sync::{Arc, OnceLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    None,
    Peg,
    Dowel,
    Magnet,
    /// The parts can move after printing, see `hinge`.
    Moving,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Square,
    Round,
    Hex,
    DShape,
    Slot,
    Cross,
    /// The outline of the cut itself, a little smaller: see `plug`.
    Cut,
    /// One the person brought, see `own`.
    Own(Own),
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
    /// Whether the cut has to let every part slide straight off the others.
    pub slide: bool,
    /// Whether a part that gets stuck may be cut in two.
    pub two: bool,
    /// The way a painted part has to come off, where the person picked one.
    pub way: Option<DVec3>,
    /// How far a key in the shape of the cut reaches, mm.
    pub plug_height: f64,
    /// How much its sides lean in, degrees.
    pub plug_lean: f64,
    /// How large it is, against the largest there is room for.
    pub plug_share: f64,
    pub magnet_width: f64,
    pub magnet_height: f64,
    /// Put pegs on the other piece.
    pub swap: bool,
    pub moving: Moving,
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
            slide: true,
            two: false,
            way: None,
            plug_height: 4.0,
            plug_lean: 8.0,
            plug_share: 0.8,
            magnet_width: 6.0,
            magnet_height: 2.0,
            swap: false,
            moving: Moving::default(),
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
    /// Whole length of a rail along the cut face, where there is no room for the chosen key.
    /// Zero for an ordinary key.
    pub rail: f64,
    /// Outline of a key in the shape of the cut, for a width of one, round `at`. Every point of it
    /// is seen from the middle.
    pub plug: Option<Arc<Vec<DVec2>>>,
    /// Which corners of that a person can drag, once one was.
    pub grips: Option<Arc<Vec<usize>>>,
    /// Outline of the tip, corner for corner like `plug`, once it was changed by hand.
    pub tip: Option<Arc<Vec<DVec2>>>,
    /// How much its sides lean in, in degrees, if that was chosen for this key alone.
    pub lean: Option<f64>,
    /// How round its corners are made, mm.
    pub corner: f64,
    /// A rail on the other part than usual, because only this way round there is room for it.
    pub flip: bool,
    /// How far it reaches past the cut face.
    pub length: f64,
    /// The length asked for by hand. It gets shorter where there is no room.
    pub long: Option<f64>,
    /// All about a joint that moves.
    pub mover: Option<Arc<Mover>>,
    /// Why it can't be built here, in plain words.
    pub problem: Option<&'static str>,
}

const ROOT: f64 = 0.6;
/// How far every side of a key reshaped by hand has to run past its middle, against half its width.
const SEEN: f64 = 0.4;
/// How thin a key may get toward its tip, against the thinnest a key may be at all.
const POINTED: f64 = 0.4;

/// Outline of a key, `grow` wider on every side. The number of points depends only on the shape.
pub fn outline(shape: Shape, width: f64, grow: f64) -> Vec<DVec2> {
    let r = width / 2.0 + grow;
    let arc = |c: DVec2, r: f64, a0: f64, a1: f64, n: usize| {
        (0..=n).map(move |i| c + DVec2::from_angle(a0 + (a1 - a0) * i as f64 / n as f64) * r)
    };
    match shape {
        Shape::Round => (0..48).map(|i| DVec2::from_angle(TAU * i as f64 / 48.0) * r).collect(),
        // Where the cut's own shape makes no key, a square one goes.
        Shape::Square | Shape::Cut => {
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
        Shape::Own(l) => plug::offset(&l.line().iter().map(|p| *p * width).collect::<Vec<_>>(), grow),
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

/// Outline of a key that isn't just one of the plain shapes, before its corners are rounded.
fn own(j: &Joint, s: &Settings) -> Option<Vec<DVec2>> {
    match &j.plug {
        Some(own) => Some(own.iter().map(|p| *p * j.width).collect()),
        None if j.rail == 0.0 && j.corner > 0.0 && s.kind != Kind::Magnet => Some(Line::new(&outline(shape_of(s), j.width, 0.0)).at),
        None => None,
    }
}

/// How round the corners can be on a key this wide.
fn round(j: &Joint) -> f64 {
    j.corner.min(j.width / 2.0)
}

/// How much narrower the tip of a peg is than its foot, on each side. One reshaped by hand has a
/// tip of its own instead.
fn narrower(j: &Joint, s: &Settings) -> f64 {
    let width = j.width / 2.0;
    match j.lean {
        Some(a) => {
            let least = own(j, s).map_or(width, |l| l.iter().map(|p| p.length()).fold(f64::INFINITY, f64::min));
            (j.length * a.clamp(0.0, 60.0).to_radians().tan()).min(least * plug::LEANS)
        }
        None if j.large(s) => plug::lean(j, s),
        None => width * s.taper / 100.0,
    }
}

/// Outline of the tip of a peg, `grow` wider on every side.
fn tip(j: &Joint, s: &Settings, grow: f64) -> Vec<DVec2> {
    match (&j.tip, own(j, s)) {
        (Some(t), Some(own)) => {
            let t: Vec<DVec2> = t.iter().map(|p| *p * j.width).collect();
            plug::offset(&grips::rounded(&own, round(j), &t), grow)
        }
        _ => form(j, s, j.width - 2.0 * narrower(j, s), grow),
    }
}

/// Outline of this key, `width` wide at the height in question.
pub(crate) fn form(j: &Joint, s: &Settings, width: f64, grow: f64) -> Vec<DVec2> {
    if let Some(own) = own(j, s) {
        return plug::offset(&grips::rounded(&own, round(j), &own), (width - j.width) / 2.0 + grow);
    }
    if j.rail == 0.0 {
        return outline(shape_of(s), width, grow);
    }
    let c = (j.rail - j.width) / 2.0;
    let arc = |x: f64, a: f64| (0..=14).map(move |i| DVec2::new(x, 0.0) + DVec2::from_angle(a + PI * i as f64 / 14.0) * (width / 2.0 + grow));
    if j.rail < j.width * 1.3 {
        return arc(c, -PI / 2.0).chain(arc(-c, PI / 2.0)).collect();
    }
    // Round at one end and straight at the other, so it doesn't fit the other way round.
    let (x, y) = (-c - grow, width / 2.0 + grow);
    arc(c, -PI / 2.0).chain([DVec2::new(x, y), DVec2::new(x, -y)]).collect()
}

/// Outline of the hole for a key, at the cut face.
pub fn hole_of(j: &Joint, s: &Settings) -> Vec<DVec2> {
    form(j, s, j.width, s.gap)
}

/// A rail is always part of the piece: it is too small to be loose, or a magnet.
pub fn kind_of(j: &Joint, s: &Settings) -> Kind {
    if j.rail > 0.0 && !matches!(s.kind, Kind::None | Kind::Moving) { Kind::Peg } else { s.kind }
}

impl Joint {
    /// An ordinary key, not checked yet.
    pub(crate) fn new(face: usize, at: DVec2, angle: f64, width: f64) -> Joint {
        Joint { face, at, angle, width, rail: 0.0, plug: None, grips: None, tip: None, lean: None, corner: 0.0, flip: false, length: 0.0, long: None, mover: None, problem: None }
    }

    /// The outline with the points a person can drag, round `at` and along its own directions.
    /// None for what has a fixed shape: magnets, and the small rails.
    pub fn line(&self, s: &Settings) -> Option<Line> {
        if s.kind == Kind::Magnet || self.rail > 0.0 || self.mover.is_some() {
            return None;
        }
        Some(match (&self.plug, &self.grips) {
            (Some(l), Some(g)) => Line { at: l.iter().map(|p| *p * self.width).collect(), grips: g.to_vec() },
            (Some(l), None) => Line::new(&l.iter().map(|p| *p * self.width).collect::<Vec<_>>()),
            _ => Line::new(&outline(shape_of(s), self.width, 0.0)),
        })
    }

    /// The outlines of its foot and its tip, with those points. A dowel is the same all along.
    pub fn band(&self, s: &Settings) -> Option<Band> {
        let base = self.line(s)?;
        if s.kind != Kind::Peg {
            return Some(Band::straight(base));
        }
        let top = match &self.tip {
            Some(t) => t.iter().map(|p| *p * self.width).collect(),
            None => plug::offset(&base.at, -narrower(self, s)),
        };
        Some(Band { base, top })
    }

    /// The same key with this outline instead, or `None` if no key can have it. Its sides lean as
    /// before.
    pub fn with_line(&self, l: &Line, s: &Settings) -> Option<Joint> {
        self.remade(l, None, s)
    }

    /// The same key with these outlines of its foot and its tip.
    pub fn with_band(&self, b: &Band, s: &Settings) -> Option<Joint> {
        b.slides().then(|| self.remade(&b.base, Some(&b.top), s))?
    }

    fn remade(&self, l: &Line, top: Option<&[DVec2]>, s: &Settings) -> Option<Joint> {
        // Seen from its middle all round, a key that gets narrower toward the tip can't catch.
        let (c, past) = grips::seen_from(&l.at, top.unwrap_or_default());
        let l = l.moved(-c);
        let narrow = |l: &[DVec2]| (0..l.len()).map(|i| cap::seg_dist(DVec2::ZERO, l[i], l[(i + 1) % l.len()])).fold(f64::INFINITY, f64::min);
        let half = narrow(&l.at);
        if past < if top.is_some() { half.min(s.smallest / 2.0) } else { half } * SEEN || half * 2.0 < s.smallest || !l.good(s.smallest.min(half)) {
            return None;
        }
        let top = match top {
            Some(t) => {
                let t = Line { at: t.iter().map(|p| *p - c).collect(), grips: l.grips.clone() };
                let thin = s.thinnest.max(s.smallest * POINTED);
                if narrow(&t.at) * 2.0 < thin || !t.good(thin.min(narrow(&t.at))) {
                    return None;
                }
                Some(Arc::new(t.scaled(0.5 / half).at))
            }
            None => None,
        };
        let own = l.scaled(0.5 / half);
        Some(Joint {
            at: self.at + DVec2::from_angle(self.angle).rotate(c),
            width: half * 2.0,
            plug: Some(Arc::new(own.at)),
            grips: Some(Arc::new(own.grips)),
            tip: top,
            // The height stays what it was, however wide it gets.
            long: self.long.or(Some(self.length)),
            ..self.clone()
        })
    }

    /// How much its sides lean in, in degrees. On average, where that differs from side to side.
    pub fn leans(&self, s: &Settings) -> f64 {
        let by = match (&self.tip, self.band(s)) {
            (Some(_), Some(b)) => b.lean(),
            _ => narrower(self, s),
        };
        by.atan2(self.length.max(1e-6)).to_degrees()
    }

    /// Whether anything about its shape was changed for this key alone.
    pub fn own_shape(&self) -> bool {
        self.grips.is_some() || self.lean.is_some() || self.corner > 0.0
    }

    /// The plain shape again.
    pub fn plain(&mut self) {
        if self.grips.is_some() {
            self.plug = None;
        }
        (self.grips, self.tip, self.lean, self.corner) = (None, None, None, 0.0);
    }

    /// Whether the sides lean by an angle and the height is its own, as on a key in the shape of
    /// the cut. One that was only reshaped by hand stays what it was.
    fn large(&self, s: &Settings) -> bool {
        self.plug.is_some() && (self.grips.is_none() || shape_of(s) == Shape::Cut)
    }

    /// Whether the peg of this key belongs to the second part of its face.
    pub fn swapped(&self, s: &Settings) -> bool {
        s.swap != self.flip
    }
}

/// Radius of a circle round a key.
pub fn room_of(j: &Joint, s: &Settings) -> f64 {
    match &j.plug {
        Some(own) => own.iter().map(|p| p.length()).fold(0.0, f64::max) * j.width,
        None if j.rail > 0.0 => j.rail.max(j.width) / 2.0,
        None => reach(shape_of(s), j.width),
    }
}

fn reach(shape: Shape, width: f64) -> f64 {
    outline(shape, width, 0.0).iter().map(|p| p.length()).fold(0.0, f64::max)
}

/// Solid through a stack of (height, outline) rings, lowest first.
pub(crate) fn loft(f: &Frame, at: DVec2, angle: f64, rings: &[(f64, Vec<DVec2>)]) -> TriMesh {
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

pub(crate) struct Room<'a> {
    skin: &'a TriMesh,
    tree: &'a Bvh,
    pub face: &'a CutFace,
    tol: f64,
    /// The other cut faces, which a key must not come through.
    others: Option<(TriMesh, Bvh)>,
}

/// The cut faces of one plan but for one of them. A flat cut has them all in one plane.
fn beside(faces: &[CutFace], i: usize) -> Option<(TriMesh, Bvh)> {
    if faces.iter().all(|f| f.flat) {
        return None;
    }
    let mut m = TriMesh::default();
    faces.iter().enumerate().filter(|(k, _)| *k != i).for_each(|(_, f)| m.append(&f.skin));
    (!m.t.is_empty()).then(|| {
        let tree = Bvh::new(&m);
        (m, tree)
    })
}

impl Room<'_> {
    /// Shortest way to the model's surface straight out of the cut face, over a footprint. Measured
    /// from the height of the face in the middle, as keys are, also where it slopes.
    pub fn depth(&self, at: DVec2, around: &[DVec2], rings: &[f64], dir: f64) -> f64 {
        let f = &self.face.frame;
        let middle = self.face.height(at);
        let mut best = f64::INFINITY;
        for &ring in rings {
            for q in around.iter().take(if ring == 0.0 { 1 } else { usize::MAX }) {
                let p = at + *q * ring;
                let height = self.face.height(p);
                let (o, on) = (f.at(p, height), (height - middle) * dir);
                if self.tree.ray(self.skin, o, f.n * dir, 1e-6, best - on).is_some() {
                    // Something is in the way, but maybe only a shell sunk into this one.
                    best = best.min(on + self.tree.way_out(self.skin, o, f.n * dir, self.tol).unwrap_or(0.0));
                }
                if let Some((m, tree)) = &self.others {
                    best = tree.ray(m, o, f.n * dir, 1e-6, best - on).map_or(best, |h| on + h.t);
                }
            }
        }
        best
    }

    /// Length of a key that fits here, or why none does.
    pub fn check(&self, s: &Settings, j: &Joint, others: &[(DVec2, f64)]) -> Result<f64, &'static str> {
        // The key's own outline counts, not a circle round it: a slot fits a narrow face lengthwise.
        let (at, turn) = (j.at, DVec2::from_angle(j.angle));
        let hole: Vec<DVec2> = dense(&form(j, s, j.width, s.gap), s.wall * 0.5).into_iter().map(|p| turn.rotate(p)).collect();
        let near = |p: DVec2| cap::clearance(at + p, &self.face.outline) < s.wall;
        if cap::clearance(at, &self.face.outline) < j.width / 2.0 + s.gap + s.wall || hole.iter().any(|p| near(*p)) {
            return Err("Too close to the edge");
        }
        if self.face.covered(at).is_none() {
            return Err("Too close to the edge");
        }
        let r = room_of(j, s);
        if others.iter().any(|(p, o)| p.distance(at) < r + o + 2.0 * s.gap + s.wall) {
            return Err("Overlaps another key");
        }
        // One that covers most of the face has to be looked at all over.
        let (spots, rings): (usize, &[f64]) = if j.plug.is_some() { (40, &[0.0, 0.2, 0.4, 0.6, 0.8, 1.0]) } else { (16, &[0.0, 0.55, 1.0]) };
        let every = (hole.len() / spots).max(1);
        let around: Vec<DVec2> = hole.iter().step_by(every).map(|p| *p + p.normalize_or_zero() * s.wall).collect();
        let into = if s.swap { -1.0 } else { 1.0 };
        let both = s.kind != Kind::Peg;
        let deep = self.depth(at, &around, rings, into).min(if both { self.depth(at, &around, rings, -into) } else { f64::INFINITY });
        let (most, least) = wanted(s, j);
        let length = most.min(deep - s.gap - s.wall);
        if length < least {
            return Err("Breaks through the surface");
        }
        // The foot of a peg reaches down to the lowest spot of the face under it.
        let middle = self.face.height(at);
        let foot = hole.iter().flat_map(|q| under(self.face, j).iter().map(move |by| *q * *by)).map(|q| (middle - self.face.height(at + q)) * into).fold(0.0, f64::max);
        if !both && self.depth(at, &around, rings, -into) < foot + ROOT {
            return Err("Too thin to hold a peg");
        }
        Ok(length)
    }
}

/// The same outline with points no further apart than `step`.
pub(crate) fn dense(l: &[DVec2], step: f64) -> Vec<DVec2> {
    let step = step.max(0.05);
    (0..l.len())
        .flat_map(|i| {
            let (a, b) = (l[i], l[(i + 1) % l.len()]);
            let n = (a.distance(b) / step).ceil().max(1.0) as usize;
            (0..n).map(move |k| a.lerp(b, k as f64 / n as f64))
        })
        .collect()
}

/// Longest and shortest a key may be.
fn lengths(s: &Settings, j: &Joint) -> (f64, f64) {
    if s.kind == Kind::Magnet {
        (s.magnet_height, s.magnet_height)
    } else if j.large(s) {
        plug::lengths(s, j.width)
    } else {
        (j.width * s.length_ratio, j.width * s.length_ratio.min(STUBBY))
    }
}

/// The same for a key whose length was set by hand.
fn wanted(s: &Settings, j: &Joint) -> (f64, f64) {
    let (most, least) = lengths(s, j);
    match j.long {
        Some(l) if s.kind != Kind::Magnet => (l, least.min(l)),
        _ => (most, least),
    }
}

/// Cosine of how far apart the keys between two parts may point: about five degrees, which the
/// gap and the taper take up.
const ALONG: f64 = 0.996;

/// How many of the faces between two parts are compared at once when one of them is to get a rail.
const RIVALS: usize = 4;

/// Radius of the largest circle on a cut face.
fn roomiest(f: &CutFace) -> f64 {
    const GRID: usize = 32;
    let (lo, hi) = f.outline[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |a, p| (a.0.min(*p), a.1.max(*p)));
    let at = |k: usize| lo + (hi - lo) * DVec2::new((k % GRID) as f64 + 0.5, (k / GRID) as f64 + 0.5) / GRID as f64;
    (0..GRID * GRID).map(|k| cap::clearance(at(k), &f.outline)).fold(0.0, f64::max)
}

/// Finds places for keys on every cut face. `skin` is the solid before it was cut.
pub fn place(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], s: &Settings) -> Vec<Joint> {
    if s.kind == Kind::None {
        return Vec::new();
    }
    if s.kind == Kind::Moving {
        return hinge::place(skin, tree, faces, s);
    }
    let tol = tolerance(&skin.bounds());
    let mut all: Vec<Joint> = faces
        .par_iter()
        .enumerate()
        .filter(|(_, f)| f.keys)
        .flat_map_iter(|(i, f)| place_on(&Room { skin, tree, face: f, tol, others: beside(faces, i) }, i, s))
        .collect();
    // Where overlapping shells are cut at one spot, their faces lie over each other. One key
    // there is enough; the largest stays.
    all.sort_by(|a, b| b.width.total_cmp(&a.width).then(a.face.cmp(&b.face)));
    let spot = |j: &Joint| faces[j.face].frame.at(j.at, faces[j.face].height(j.at));
    let mut kept: Vec<Joint> = Vec::new();
    for j in all {
        let r = |j: &Joint| room_of(j, s) + s.gap;
        let near = |k: &Joint| k.face != j.face && spot(k).distance(spot(&j)) < r(k) + r(&j) + s.wall;
        // Two parts go together in one direction, so keys that point elsewhere would lock them out.
        let across = |k: &Joint| {
            let (f, g) = (&faces[k.face], &faces[j.face]);
            s.kind != Kind::Magnet && same_parts(f, g) && f.frame.n.dot(g.frame.n).abs() < ALONG
        };
        if kept.iter().any(|k| near(k) || across(k)) {
            continue;
        }
        // Keys of faces that look at each other may meet inside. Shorter ones may not.
        for by in [1.0, 0.85, 0.7, 0.55] {
            let short = |j: &Joint| Joint { length: (j.length * by).max(lengths(s, j).1.min(j.length)), ..j.clone() };
            let (own, meet): (Joint, Vec<usize>) = (short(&j), (0..kept.len()).filter(|&k| crossing(faces, &kept[k], &j, s)).collect());
            if meet.iter().all(|&k| !crossing(faces, &short(&kept[k]), &own, s)) {
                meet.iter().for_each(|&k| kept[k] = short(&kept[k]));
                kept.push(if meet.is_empty() { j } else { own });
                break;
            }
        }
    }
    // Small parts need something to line them up too. Of all spots where two parts meet, the one
    // with the widest rail and the most room round it gets one: the block in the middle of a hip,
    // not the thin plate beside it, however long that is.
    let size = |i: usize| (0..faces[i].skin.t.len()).map(|t| faces[i].skin.cross(t).length()).sum::<f64>();
    let mut bare: Vec<(f64, usize)> = (0..faces.len()).filter(|&i| faces[i].keys && !kept.iter().any(|j| same_parts(&faces[j.face], &faces[i]))).map(|i| (size(i), i)).collect();
    bare.sort_by(|a, b| b.0.total_cmp(&a.0));
    while let Some(&(_, first)) = bare.first() {
        let (own, rest): (Vec<_>, Vec<_>) = bare.into_iter().partition(|b| same_parts(&faces[b.1], &faces[first]));
        bare = rest;
        for some in own.chunks(RIVALS) {
            let best = some
                .par_iter()
                .map(|&(_, i)| (rails::place(skin, tree, &faces[i], i, s), i))
                .filter(|(l, _)| !l.is_empty() && !l.iter().any(|r| kept.iter().any(|k| crossing(faces, k, r, s))))
                .map(|(l, i)| (l[0].width * roomiest(&faces[i]), l))
                .max_by(|a, b| a.0.total_cmp(&b.0).then(b.1[0].face.cmp(&a.1[0].face)));
            if let Some((_, rails)) = best {
                kept.extend(rails);
                break;
            }
        }
    }
    kept.sort_by_key(|j| j.face);
    kept
}

/// Whether keys of two different faces come too close to each other inside a part.
fn crossing(faces: &[CutFace], j: &Joint, k: &Joint, s: &Settings) -> bool {
    if j.face == k.face || faces[j.face].flat && faces[k.face].flat {
        return false;
    }
    let line = |j: &Joint| {
        let f = &faces[j.face];
        let (o, by) = (f.frame.at(j.at, f.height(j.at)), f.frame.n * (j.length + s.gap));
        match kind_of(j, s) {
            Kind::Peg if j.swapped(s) => (o, o - by),
            Kind::Peg => (o, o + by),
            _ => (o - by, o + by),
        }
    };
    const STEPS: usize = 12;
    let ((a, b), (c, d)) = (line(j), line(k));
    let room = room_of(j, s) + room_of(k, s) + 2.0 * s.gap + s.wall;
    (0..=STEPS).any(|i| {
        let p = a.lerp(b, i as f64 / STEPS as f64);
        let t = ((p - c).dot(d - c) / (d - c).length_squared().max(1e-12)).clamp(0.0, 1.0);
        p.distance(c.lerp(d, t)) < room
    })
}

/// Whether two cut faces lie between the same two parts.
pub fn same_parts(f: &CutFace, g: &CutFace) -> bool {
    [(f.a, f.b), (f.b, f.a)].contains(&(g.a, g.b))
}

fn place_on(room: &Room, face: usize, s: &Settings) -> Vec<Joint> {
    if let Some(j) = (shape_of(s) == Shape::Cut).then(|| plug::place(room, face, s)).flatten() {
        return vec![j];
    }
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
            if let Ok(length) = room.check(s, &Joint::new(face, p, angle, width), &got) {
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
                .map(|((at, _), length)| Joint { length, ..Joint::new(face, at, angle, width) })
                .collect();
        }
    }
    Vec::new()
}

/// Direction the outline is longest in.
pub(crate) fn principal(l: &[DVec2]) -> DVec2 {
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
    check_with(skin, tree, faces, joints, s, &mut Measured::default());
}

/// The room for small keys on the cut faces of one plan, so that it isn't measured over and over.
#[derive(Default)]
pub struct Measured {
    with: Option<Settings>,
    maps: HashMap<(usize, bool), Option<rails::Map>>,
}

impl Measured {
    fn map(&mut self, skin: &TriMesh, tree: &Bvh, faces: &[CutFace], j: &Joint, s: &Settings) -> Option<&rails::Map> {
        if self.with.as_ref() != Some(s) {
            *self = Measured { with: Some(s.clone()), maps: HashMap::new() };
        }
        self.maps.entry((j.face, j.swapped(s))).or_insert_with(|| rails::Map::new(skin, tree, &faces[j.face], j.swapped(s), s)).as_ref()
    }
}

fn check_with(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], joints: &mut [Joint], s: &Settings, room: &mut Measured) {
    if s.kind == Kind::Moving {
        return hinge::check(skin, tree, faces, joints, s);
    }
    let spots: Vec<(usize, DVec2, f64)> =
        joints.iter().map(|j| (j.face, j.at, room_of(j, s))).collect();
    let tol = tolerance(&skin.bounds());
    for (i, j) in joints.iter_mut().enumerate() {
        let others: Vec<_> = spots
            .iter()
            .enumerate()
            .filter(|(k, o)| *k != i && o.0 == j.face)
            .map(|(_, o)| (o.1, o.2))
            .collect();
        if j.rail > 0.0 {
            let near = others.iter().any(|o| o.0.distance(j.at) < o.1 + room_of(j, s) + 2.0 * s.gap);
            let fits = room.map(skin, tree, faces, j, s).ok_or("Too small for a key").and_then(|m| m.check(j, s));
            match fits {
                Ok(_) if near => j.problem = Some("Overlaps another key"),
                Ok(l) => (j.length, j.problem) = (j.long.map_or(l, |w| w.min(l)), None),
                Err(e) => j.problem = Some(e),
            }
            continue;
        }
        let room = Room { skin, tree, face: &faces[j.face], tol, others: beside(faces, j.face) };
        let side = Settings { swap: j.swapped(s), ..s.clone() };
        (j.length, j.problem) = match room.check(&side, j, &others) {
            Ok(l) => (l, None),
            Err(e) => (wanted(s, j).1, Some(e)),
        };
    }
    for i in 0..joints.len() {
        let j = &joints[i];
        let larger = |k: &Joint| (k.width, k.face) > (j.width, j.face);
        if j.problem.is_none() && joints.iter().any(|k| k.problem.is_none() && larger(k) && crossing(faces, k, j, s)) {
            joints[i].problem = Some("Runs into another key");
        }
    }
}

/// The same keys, each made only as much narrower as it takes to fit where it is.
pub fn fitted(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], wished: &[Joint], s: &Settings) -> Vec<Joint> {
    let mut out = wished.to_vec();
    check_all(skin, tree, faces, &mut out, s);
    for i in 0..out.len() {
        if out[i].problem.is_none() || out[i].rail > 0.0 || matches!(s.kind, Kind::Magnet | Kind::Moving) {
            continue;
        }
        let was = out[i].clone();
        while out[i].problem.is_some() && out[i].width * 0.92 >= s.smallest {
            out[i].width *= 0.92;
            check_all(skin, tree, faces, &mut out, s);
        }
        if out[i].problem.is_some() {
            out[i] = was;
            check_all(skin, tree, faces, &mut out, s);
        }
    }
    out
}

/// Moves one key to where the person drags it, and checks them all again.
pub fn drag(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], joints: &mut [Joint], i: usize, at: DVec2, s: &Settings, room: &mut Measured) {
    joints[i].at = at;
    let j = &joints[i];
    if j.rail > 0.0 {
        let others: Vec<_> = joints.iter().enumerate().filter(|(k, o)| *k != i && o.face == j.face).map(|(_, o)| (o.at, room_of(o, s))).collect();
        if let Some(near) = room.map(skin, tree, faces, j, s).and_then(|m| m.slide(j, &others, s)) {
            joints[i] = near;
        }
    }
    check_with(skin, tree, faces, joints, s, room);
}

/// The same keys with other settings, each where it was put by hand.
pub fn again(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], joints: &[Joint], s: &Settings) -> Vec<Joint> {
    if s.kind == Kind::Moving {
        let mut out = joints.to_vec();
        hinge::check(skin, tree, faces, &mut out, s);
        return out;
    }
    let mut out: Vec<Joint> = Vec::new();
    for old in joints {
        if old.rail > 0.0 {
            out.push(old.clone());
            check_all(skin, tree, faces, &mut out, s);
            if out.last().is_some_and(|j| j.problem.is_none()) {
                continue;
            }
            out.pop();
        }
        // One reshaped by hand stays that way, as a loose dowel too.
        if old.grips.is_some() && s.kind != Kind::Magnet {
            out.push(old.clone());
            check_all(skin, tree, faces, &mut out, s);
            continue;
        }
        // There is only one key in the shape of a cut.
        if out.iter().any(|j| j.plug.is_some() && j.face == old.face) {
            continue;
        }
        let j = at_spot(skin, tree, faces, old.face, old.at, &out, s);
        out.push(Joint { angle: if j.rail > 0.0 || j.plug.is_some() || old.plug.is_some() { j.angle } else { old.angle }, lean: old.lean, corner: old.corner, ..j });
    }
    out
}

/// A key at a hand-picked spot, as large as fits there.
pub fn at_spot(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], face: usize, at: DVec2, others: &[Joint], s: &Settings) -> Joint {
    if s.kind == Kind::Moving {
        return hinge::at_spot(skin, tree, faces, face, at, others, s);
    }
    let room = Room { skin, tree, face: &faces[face], tol: tolerance(&skin.bounds()), others: beside(faces, face) };
    let near: Vec<_> = others
        .iter()
        .filter(|o| o.face == face)
        .map(|o| (o.at, room_of(o, s)))
        .collect();
    if let Some(j) = (shape_of(s) == Shape::Cut && near.is_empty()).then(|| plug::place(&room, face, s)).flatten() {
        return j;
    }
    let long = principal(&faces[face].outline[0]);
    let angle = long.y.atan2(long.x);
    let first = if s.kind == Kind::Magnet { s.magnet_width } else { s.size.unwrap_or(s.largest) };
    let mut w = first;
    loop {
        let key = Joint::new(face, at, angle, w);
        let (length, problem) = match room.check(s, &key, &near) {
            Ok(l) => (l, None),
            Err(e) => (lengths(s, &key).1, Some(e)),
        };
        let fixed = s.kind == Kind::Magnet || s.size.is_some();
        let key = Joint { length, problem, ..key };
        if problem.is_none() {
            return key;
        }
        if fixed || w * 0.85 < s.smallest {
            // Where no key fits, a rail may. Whoever asks for a size or a magnet gets that or nothing.
            return (!fixed).then(|| rails::near(skin, tree, &faces[face], face, at, &near, s)).flatten().unwrap_or(key);
        }
        w *= 0.85;
    }
}

/// How far inside its outline to look under a key: what was shaped by hand can be lowest anywhere.
/// So can what is under a key that covers most of the face.
fn under(face: &CutFace, j: &Joint) -> &'static [f64] {
    if face.relief.is_some() || j.plug.is_some() && !face.flat { &[1.0, 0.8, 0.6, 0.4, 0.2] } else { &[1.0] }
}

/// Lowest and highest point of the cut face under a key.
fn footing(face: &CutFace, j: &Joint, s: &Settings, grow: f64) -> (f64, f64) {
    let turn = DVec2::from_angle(j.angle);
    let mut rim = form(j, s, j.width, grow);
    if face.relief.is_some() || j.plug.is_some() {
        rim = dense(&rim, j.width / 8.0);
    }
    rim.into_iter()
        .flat_map(|p| under(face, j).iter().map(move |by| p * *by))
        .map(|p| j.at + turn.rotate(p))
        // A rail may reach past the face.
        .filter(|p| j.rail == 0.0 || cap::clearance(*p, &face.outline) > 0.0)
        .chain([j.at])
        .map(|p| face.height(p))
        .fold((f64::INFINITY, f64::NEG_INFINITY), |a, h| (a.0.min(h), a.1.max(h)))
}

/// Height of the edge round the tip of a peg over the frame of its face.
pub fn end_of(face: &CutFace, j: &Joint, s: &Settings) -> f64 {
    let end = j.length - lead(j, s, true);
    face.height(j.at) + if j.swapped(s) { -end } else { end }
}

/// How far below its end a key starts to get narrower, so it finds its way in.
fn lead(j: &Joint, s: &Settings, peg: bool) -> f64 {
    let wide = match &j.tip {
        Some(_) if peg => tip(j, s, 0.0).iter().map(|p| p.length()).fold(f64::INFINITY, f64::min) * 2.0,
        _ if peg => j.width - 2.0 * narrower(j, s),
        _ => j.width,
    };
    if kind_of(j, s) == Kind::Magnet { 0.0 } else { (j.length * 0.12).min(wide * 0.12) }
}

/// Body of a key: from `from` below the face to `length` above it, with a lead-in at the tip. A
/// `peg` gets narrower toward it. A socket is the same body `grow` larger on every side.
pub(crate) fn body(face: &CutFace, j: &Joint, s: &Settings, up: bool, from: f64, grow: f64, peg: bool) -> TriMesh {
    let (lo, hi) = footing(face, j, s, grow);
    let sign = if up { 1.0 } else { -1.0 };
    let (base, foot) = if up { (hi, lo) } else { (-lo, -hi) };
    let f = Frame { n: face.frame.n * sign, v: face.frame.v * sign, ..face.frame };
    let at = DVec2::new(j.at.x, j.at.y * sign);
    let lead = lead(j, s, peg);
    let end = face.height(j.at) * sign + j.length + grow;
    let base = base.min(end - lead - 0.05);
    // Seen from below, an outline that isn't even runs the other way round.
    let o = |mut l: Vec<DVec2>| {
        if (j.plug.is_some() || j.corner > 0.0) && !up {
            l.reverse();
            l.iter_mut().for_each(|p| p.y = -p.y);
        }
        l
    };
    let foot_line = || o(form(j, s, j.width, grow));
    let tip_line = |by: f64| o(if peg { tip(j, s, grow - by) } else { form(j, s, j.width, grow - by) });
    let mut rings = vec![(foot - from, foot_line())];
    if base > foot - from + 1e-6 {
        rings.push((base, foot_line()));
    }
    if lead > 0.0 {
        rings.push((end - lead, tip_line(0.0)));
    }
    rings.push((end, tip_line(lead)));
    loft(&f, at, j.angle * sign, &rings)
}

/// The line a key makes on the cut face.
pub fn footprint(face: &CutFace, j: &Joint, s: &Settings) -> Vec<DVec3> {
    let turn = DVec2::from_angle(j.angle);
    let rim = dense(&form(j, s, j.width, 0.0), (j.width / 8.0).max(0.2));
    rim.into_iter().map(|p| j.at + turn.rotate(p)).map(|p| face.frame.at(p, face.height(p))).collect()
}

/// The edge round the tip of a peg.
pub fn crown(face: &CutFace, j: &Joint, s: &Settings) -> Vec<DVec3> {
    let turn = DVec2::from_angle(j.angle);
    let high = end_of(face, j, s);
    tip(j, s, 0.0).into_iter().map(|p| face.frame.at(j.at + turn.rotate(p), high)).collect()
}

/// The key as it will be built, for drawing before the cut.
pub fn preview(face: &CutFace, j: &Joint, s: &Settings) -> TriMesh {
    match kind_of(j, s) {
        Kind::None => TriMesh::default(),
        Kind::Moving => j.mover.as_ref().map_or_else(TriMesh::default, |m| m.preview()),
        Kind::Peg => body(face, j, s, !j.swapped(s), 0.0, 0.0, true),
        _ => {
            let mut m = body(face, j, s, true, 0.0, 0.0, false);
            m.append(&body(face, j, s, false, 0.0, 0.0, false));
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

/// Why a peg is left out whose part isn't where it would stand.
pub const LOOSE: &str = "Nothing there to hold it";

/// Marks pegs that would stand beside their own part, or have nothing round them on the other one.
/// The parts may have been trimmed since the keys were placed, and a loose peg inside the other
/// part keeps both from going together.
pub fn rooted(p: &Pieces, joints: &mut [Joint], s: &Settings) {
    /// Share of the foot that has to be on the part.
    const FOOT: f64 = 0.5;
    let trees: Vec<OnceLock<Bvh>> = p.parts.iter().map(|_| OnceLock::new()).collect();
    for j in joints.iter_mut().filter(|j| j.problem.is_none() && kind_of(j, s) == Kind::Peg) {
        let f = &p.faces[j.face];
        let up = !j.swapped(s);
        let own = if up { f.a } else { f.b };
        // Just under the face, wherever the foot goes. On a slope each spot has its own height.
        let by = ROOT * if up { -0.3 } else { 0.3 };
        let turn = DVec2::from_angle(j.angle);
        let rim = dense(&form(j, s, j.width, 0.0), j.width / 6.0);
        let foot: Vec<DVec2> = [0.3, 0.6, 0.9].iter().flat_map(|k| rim.iter().map(move |q| *q * *k)).map(|q| j.at + turn.rotate(q)).collect();
        let tree = trees[own].get_or_init(|| Bvh::new(&p.parts[own]));
        let held = foot.iter().filter(|q| f.covered(**q).is_some_and(|h| tree.winding(&p.parts[own], f.frame.at(**q, h + by)) > 0)).count();
        if (held as f64) < foot.len() as f64 * FOOT {
            j.problem = Some(LOOSE);
        }
    }
}

/// Builds the joints into the pieces. Joints with a problem are left out.
pub fn build(p: &Pieces, joints: &[Joint], s: &Settings) -> Built {
    let n = p.parts.len();
    let mut add: Vec<Vec<TriMesh>> = vec![vec![]; n];
    let mut sub: Vec<Vec<TriMesh>> = vec![vec![]; n];
    let mut pins = Vec::new();
    let mut seams: Vec<Seam> =
        p.faces.par_iter().map(|f| Seam { keys: vec![], mends: vec![], sheet: None, between: None, bridge: f.fill.clone().unwrap_or_else(|| solid::bridge(&f.skin, f.frame.n)) }).collect();
    p.mends.iter().for_each(|(f, fill)| seams[*f].mends.push(fill.clone()));
    if s.kind == Kind::Moving {
        return hinge::build(p, joints, s, seams);
    }
    for j in joints.iter().filter(|j| j.problem.is_none()) {
        let f = &p.faces[j.face];
        match kind_of(j, s) {
            Kind::None | Kind::Moving => {}
            Kind::Peg => {
                let up = !j.swapped(s);
                seams[j.face].keys.push(body(f, j, s, up, 0.6, s.gap + 0.05, true));
                let (own, other) = if up { (f.a, f.b) } else { (f.b, f.a) };
                add[own].push(body(f, j, s, up, ROOT * 0.8, 0.0, true));
                sub[other].push(body(f, j, s, up, 0.5, s.gap, true));
            }
            Kind::Dowel | Kind::Magnet => {
                let grow = s.gap + 0.05;
                seams[j.face].keys.push(body(f, j, s, true, j.length + grow, grow, false));
                sub[f.b].push(body(f, j, s, true, 0.5, s.gap, false));
                sub[f.a].push(body(f, j, s, false, 0.5, s.gap, false));
                if s.kind == Kind::Dowel {
                    let w = j.width;
                    let l = 2.0 * j.length;
                    let c = l * 0.06;
                    pins.push(loft(
                        &Frame::new(DVec3::ZERO, DVec3::Z),
                        DVec2::ZERO,
                        0.0,
                        &[
                            (0.0, form(j, s, w - 2.0 * c.min(w * 0.12), 0.0)),
                            (c, form(j, s, w, 0.0)),
                            (l - c, form(j, s, w, 0.0)),
                            (l, form(j, s, w - 2.0 * c.min(w * 0.12), 0.0)),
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
