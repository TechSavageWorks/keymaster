//! Joints that move after printing: a ball that snaps into a socket, a hinge on a pin, and a ball
//! that only turns.
//!
//! Finished kits make such joints as pieces of their own, a ball on a neck with a square foot, so
//! they can be printed lying down and replaced when one breaks. Two flat faces can't bend against
//! each other, so both parts are beveled round the joint, each by half the angle: two such faces
//! meet along a line when the joint is bent all the way, and never run into each other before.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::{CutFace, Pieces};
use crate::joints::{self, Built, Joint, Kind, Settings, Shape};
use crate::mesh::TriMesh;
use crate::shells::tolerance;
use crate::slide::{spots, PLAY};
use crate::solid::{self, Seam};
use glam::{DAffine3, DQuat, DVec2, DVec3};
use rayon::prelude::*;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    /// Bends every way and turns.
    Ball,
    /// Bends one way, or that and the opposite one, on a loose pin.
    Hinge,
    /// Turns on the spot.
    Turn,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Moving {
    pub style: Style,
    /// How far it bends from straight, in degrees.
    pub bend: f64,
    /// A hinge that bends to both sides.
    pub both: bool,
    /// Gap round a ball, and round the ends of a pin. The kits this was measured on have none to
    /// speak of: the friction holds a pose.
    pub play: f64,
    /// Width of the ball or the pin; `None` for as large as fits.
    pub size: Option<f64>,
    /// Loose pieces get a flat side to print them lying down, so they don't snap between layers.
    pub lying: bool,
}

impl Default for Moving {
    fn default() -> Self {
        Moving { style: Style::Ball, bend: 25.0, both: false, play: 0.05, size: None, lying: false }
    }
}

/// Most a joint of each style bends.
pub fn most(style: Style) -> f64 {
    match style {
        Style::Ball => 40.0,
        Style::Hinge => 100.0,
        Style::Turn => 0.0,
    }
}

/// Points round a circle, and directions in which a bevel is measured.
const ROUND: usize = 64;
const RAYS: usize = 96;
/// Room between the faces themselves.
const CLEAR: f64 = 0.08;
/// How much a finger of the socket may stretch when the ball goes in. Brittle resin takes this.
const STRAIN: f64 = 0.015;
const FINGERS: usize = 6;

/// A joint that fits its spot, with all its measures. Heights count from the cut face into the part
/// with the socket or the fork.
/// How a joint turns out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reach {
    /// How far it bends each of its ways before the parts run into each other, in degrees.
    pub ways: Vec<f64>,
    /// The share of a part that goes to make room for it.
    pub spent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mover {
    pub style: Style,
    /// On the cut face, `n` into the part with the socket, `u` along the pin. It bends to -`v`.
    pub frame: Frame,
    /// Height of the point it all turns about.
    pub c: f64,
    /// Half the bend, in radians: the slope of each bevel.
    slope: f64,
    both: bool,
    /// How far the bevel of each part reaches in each direction, the one with the socket first.
    rims: [Vec<f64>; 2],
    /// The same where it starts, at the cut face: the other part leans out over it.
    lips: [Vec<f64>; 2],
    build: Build,
}

#[derive(Clone, Debug, PartialEq)]
enum Build {
    Ball { r: f64, play: f64, neck: f64, finger: f64, moat: f64, foot: f64, top: f64, long: f64, gap: f64 },
    /// `half` is half the thickness of the tongue, `disc` its radius. The pin runs from `from` to `to`.
    Pin { r: f64, play: f64, disc: f64, half: f64, from: f64, to: f64, out: f64, gap: f64 },
}

fn circle(r: f64, n: usize) -> Vec<DVec2> {
    (0..n).map(|i| DVec2::from_angle(TAU * i as f64 / n as f64) * r).collect()
}

fn stack(f: &Frame, rings: &[(f64, Vec<DVec2>)]) -> TriMesh {
    joints::loft(f, DVec2::ZERO, 0.0, rings)
}

/// A round bar from one height to another.
fn bar(f: &Frame, r: f64, from: f64, to: f64) -> TriMesh {
    stack(f, &[(from, circle(r, ROUND)), (to, circle(r, ROUND))])
}

/// A ball with its middle at height `c`.
fn sphere(f: &Frame, r: f64, c: f64) -> TriMesh {
    const N: usize = 32;
    let rings: Vec<_> = (0..=N).map(|i| PI * (i as f64).clamp(0.12, N as f64 - 0.12) / N as f64).map(|a| (c - r * a.cos(), circle(r * a.sin(), ROUND))).collect();
    stack(f, &rings)
}

/// A pipe wall.
fn pipe(f: &Frame, inner: f64, outer: f64, from: f64, to: f64) -> TriMesh {
    let n = ROUND as u32;
    let mut m = TriMesh::default();
    for (r, h) in [(outer, from), (outer, to), (inner, to), (inner, from)] {
        m.v.extend(circle(r, ROUND).into_iter().map(|p| f.at(p, h)));
    }
    for ring in 0..4 {
        let (a, b) = (ring * n, (ring + 1) % 4 * n);
        for i in 0..n {
            let j = (i + 1) % n;
            m.t.extend([[a + i, a + j, b + j], [a + i, b + j, b + i]]);
        }
    }
    m
}

impl Mover {
    fn tilt(&self, k: usize) -> f64 {
        steep(self.style, self.both, k) * self.slope.tan()
    }

    /// The room a bevel takes, for the part with the socket or the other one. `None` where the faces stay flat.
    fn bevel(&self, other: bool) -> Option<TriMesh> {
        if self.slope <= 0.0 {
            return None;
        }
        let (n, s) = (RAYS as u32, if other { -1.0 } else { 1.0 });
        let (rim, lip) = (&self.rims[other as usize], &self.lips[other as usize]);
        let dir = |k: usize| DVec2::from_angle(TAU * k as f64 / RAYS as f64);
        let mut m = TriMesh::default();
        m.v.extend((0..RAYS).map(|k| self.frame.at(dir(k) * rim[k], s * (CLEAR + rim[k] * self.tilt(k)))));
        m.v.extend((0..RAYS).map(|k| self.frame.at(dir(k) * lip[k], -s)));
        m.v.extend([self.frame.at(DVec2::ZERO, s * CLEAR), self.frame.at(DVec2::ZERO, -s)]);
        for i in 0..n {
            let j = (i + 1) % n;
            m.t.extend([[2 * n, i, j], [2 * n + 1, n + j, n + i], [n + i, n + j, j], [n + i, j, i]]);
        }
        if other {
            m.flip();
        }
        Some(m)
    }

    /// The frame across: `n` along the pin, from the middle of the hinge.
    fn axle(&self) -> Frame {
        let f = &self.frame;
        Frame { o: f.at(DVec2::ZERO, self.c), n: f.u, u: f.v, v: f.n }
    }

    /// The loose piece: a ball on its foot, or the pin.
    fn piece(&self, f: &Frame) -> Vec<TriMesh> {
        match self.build {
            Build::Ball { r, neck, foot, top, long, .. } => {
                const N: usize = 32;
                let start = (neck / r).asin();
                let mut rings = vec![(top - 0.3 * long, circle(neck, ROUND))];
                rings.extend((0..=N).map(|i| start + (PI - start) * (i as f64).min(N as f64 - 0.12) / N as f64).map(|a| (self.c - r * a.cos(), circle(r * a.sin(), ROUND))));
                let lead = foot * 0.12;
                let o = |by: f64| joints::outline(Shape::Square, 2.0 * foot, -by);
                vec![stack(f, &rings), stack(f, &[(top - long, o(lead)), (top - long + lead * 2.0, o(0.0)), (top, o(0.0))])]
            }
            Build::Pin { r, from, to, .. } => {
                let lead = r * 0.25;
                vec![stack(f, &[(from, circle(r - lead, ROUND)), (from + lead, circle(r, ROUND)), (to - lead, circle(r, ROUND)), (to, circle(r - lead, ROUND))])]
            }
        }
    }

    /// The same as one solid, the way it is best printed.
    fn loose(&self, lying: bool) -> Result<TriMesh, String> {
        let [x, y, z] = [DVec3::X, DVec3::Y, DVec3::Z];
        let f = if lying { Frame { o: DVec3::ZERO, n: x, u: y, v: z } } else { Frame { o: DVec3::ZERO, n: z, u: x, v: y } };
        let l = self.piece(&f);
        let flat = match self.build {
            Build::Ball { foot, .. } => foot,
            Build::Pin { r, .. } => r * 0.8,
        };
        let far = DVec3::splat(500.0);
        let below = crate::mesh::box_mesh(-far, DVec3::new(far.x, far.y, -flat));
        solid::combine(&l[0], &l[1..], if lying { std::slice::from_ref(&below) } else { &[] })
    }

    /// What the hinge has instead of a loose ball: a tongue on the part without the fork.
    fn tongue(&self) -> Option<TriMesh> {
        match self.build {
            Build::Pin { disc, half, .. } => Some(bar(&self.axle(), disc, -half, half)),
            _ => None,
        }
    }

    /// For drawing before the cut.
    pub fn preview(&self) -> TriMesh {
        let ball = matches!(self.build, Build::Ball { .. });
        let mut m = TriMesh::default();
        self.piece(&if ball { self.frame } else { self.axle() }).iter().chain(&self.tongue()).for_each(|s| m.append(s));
        m
    }

    /// The lines at which both bevels end on the surface.
    pub fn rims(&self) -> Vec<Vec<DVec3>> {
        if self.slope <= 0.0 {
            return vec![];
        }
        let line = |i: usize| {
            let s = if i == 0 { 1.0 } else { -1.0 };
            (0..RAYS).map(|k| (k, self.rims[i][k] - 0.3)).map(|(k, r)| self.frame.at(DVec2::from_angle(TAU * k as f64 / RAYS as f64) * r, s * (CLEAR + r * self.tilt(k)))).collect()
        };
        vec![line(0), line(1)]
    }

    /// What is taken from the part with the socket.
    fn socket(&self) -> Vec<TriMesh> {
        let f = &self.frame;
        let mut out: Vec<TriMesh> = self.bevel(false).into_iter().collect();
        match self.build {
            Build::Ball { r, play, finger, moat, .. } => {
                let (inner, deep) = (r + play, self.c + r);
                out.push(sphere(f, inner, self.c));
                // The wall of the socket stands free, in fingers that give way.
                out.push(pipe(f, inner + finger, inner + finger + moat, -1.0, deep));
                for k in 0..FINGERS / 2 {
                    let u = DVec2::from_angle(PI * k as f64 / (FINGERS / 2) as f64);
                    let (l, w) = (u * (inner + finger + moat * 0.5), u.perp() * moat * 0.5);
                    let o = vec![l + w, w - l, -l - w, l - w];
                    out.push(stack(f, &[(-1.0, o.clone()), (deep, o)]));
                }
            }
            Build::Pin { r, play, disc, half, from, out: to, gap, .. } => {
                let a = self.axle();
                out.push(bar(&a, disc + gap, -half - gap, half + gap));
                // As wide at the face as inside, or the tongue wouldn't go in.
                let (x, y) = (half + gap, disc + gap);
                let o = vec![DVec2::new(x, y), DVec2::new(-x, y), DVec2::new(-x, -y), DVec2::new(x, -y)];
                out.push(stack(f, &[(-1.0, o.clone()), (self.c, o)]));
                out.push(bar(&a, r + play, from - 0.2, to));
            }
        }
        out
    }

    /// The other part with its side of the joint.
    fn on_other(&self, m: &TriMesh) -> Result<TriMesh, String> {
        let bevel: Vec<TriMesh> = self.bevel(true).into_iter().collect();
        match self.build {
            Build::Ball { r, neck, foot, top, long, gap, .. } => {
                let o = joints::outline(Shape::Square, 2.0 * foot, gap);
                let hole = stack(&self.frame, &[(top - long - gap - 0.2, o.clone()), (1.0, o)]);
                debug_assert!(neck < foot);
                // The ball reaches a little way down between the faces.
                solid::combine(m, &[], &[bevel, vec![hole, sphere(&self.frame, r + gap, self.c)]].concat())
            }
            Build::Pin { r, half, gap, .. } => {
                let m = solid::combine(m, &[], &bevel)?;
                solid::combine(&m, self.tongue().as_slice(), &[bar(&self.axle(), r + gap, -half - 1.0, half + 1.0)])
            }
        }
    }

    /// How far everything here reaches: sideways, and down and up from the cut face.
    fn size(&self) -> (f64, f64, f64) {
        let bevel = |i: usize| (0..RAYS).map(|k| CLEAR + self.rims[i][k] * self.tilt(k)).fold(0.0, f64::max);
        let side = self.lips.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
        match self.build {
            Build::Ball { r, play, finger, moat, top, long, gap, .. } => {
                (side.max(r + play + finger + moat), (long - top + gap + 0.2).max(bevel(1)), (self.c + r + play).max(bevel(0)))
            }
            Build::Pin { r, disc, gap, out, .. } => (side.max(out.hypot(r + gap)), (disc - self.c).max(bevel(1)), (self.c + disc + gap).max(bevel(0))),
        }
    }

    /// A spot in each finished part next to the joint, the one with the socket first.
    fn beside(&self) -> [DVec3; 2] {
        let f = &self.frame;
        let (up, down) = match self.build {
            Build::Ball { r, play, top, long, gap, .. } => (self.c + r + play, top - long - gap - 0.2),
            Build::Pin { disc, gap, .. } => (self.c + disc + gap, self.c - disc),
        };
        [f.at(DVec2::ZERO, up + 0.3), f.at(DVec2::ZERO, down - 0.3)]
    }

    /// Whether a spot of the first or the other part is gone once the joint is built.
    fn gone(&self, p: DVec3, other: bool) -> bool {
        let (at, h) = (self.frame.to_2d(p), self.frame.height(p) * if other { -1.0 } else { 1.0 });
        let near = match self.build {
            Build::Ball { r, finger, moat, .. } => r + finger + moat + 1.0,
            Build::Pin { disc, .. } => disc * 1.3,
        };
        if p.distance(self.frame.at(DVec2::ZERO, self.c)) < near {
            return true;
        }
        let a = at.y.atan2(at.x).rem_euclid(TAU) / TAU * RAYS as f64;
        let (k, by) = (a as usize % RAYS, a.fract());
        let next = (k + 1) % RAYS;
        let mix = |x: f64, y: f64| mix_by(x, y, by);
        let rim = &self.rims[other as usize];
        let lip = &self.lips[other as usize];
        let (rim, lip, tilt) = (mix(rim[k], rim[next]), mix(lip[k], lip[next]), mix(self.tilt(k), self.tilt(next)));
        let up = ((h + 1.0) / (1.0 + CLEAR + rim * tilt)).clamp(0.0, 1.0);
        at.length() < mix_by(lip, rim, up) && h < CLEAR + at.length() * tilt
    }

    /// Directions to bend in, and the axis to turn about for each.
    fn ways(&self) -> Vec<DVec3> {
        let f = &self.frame;
        match self.style {
            Style::Turn => vec![],
            Style::Hinge if self.both => vec![-f.u, f.u],
            Style::Hinge => vec![-f.u],
            Style::Ball => (0..12).map(|i| TAU * i as f64 / 12.0).map(|a| (-f.n).cross(f.u * a.cos() + f.v * a.sin())).collect(),
        }
    }

    /// How the part without the socket moves when the joint is bent one of its ways.
    pub fn bent(&self, way: usize, degrees: f64) -> DAffine3 {
        let o = self.frame.at(DVec2::ZERO, self.c);
        let axis = self.ways().get(way).copied().unwrap_or(self.frame.n);
        DAffine3::from_translation(o) * DAffine3::from_quat(DQuat::from_axis_angle(axis, degrees.to_radians())) * DAffine3::from_translation(-o)
    }

    /// The loose piece where it goes in the joint.
    pub fn in_place(&self) -> Result<TriMesh, String> {
        let l = self.piece(&if self.tongue().is_some() { self.axle() } else { self.frame });
        solid::combine(&l[0], &l[1..], &[])
    }

    /// The share of a part that goes to make room for the bend, for the part that loses more.
    fn spent(&self, parts: [(&TriMesh, &Bvh); 2]) -> f64 {
        const RINGS: usize = 14;
        const UP: usize = 4;
        let of = |i: usize| {
            let (m, tree) = parts[i];
            let side = if i == 0 { 1.0 } else { -1.0 };
            let gone: f64 = (0..RAYS)
                .into_par_iter()
                .map(|k| {
                    let (rim, tilt, dir) = (self.rims[i][k], self.tilt(k), DVec2::from_angle(TAU * k as f64 / RAYS as f64));
                    let spot = |j: usize| {
                        let r = rim * (j as f64 + 0.5) / RINGS as f64;
                        let inside = (0..UP).filter(|&h| tree.winding(m, self.frame.at(dir * r, side * r * tilt * (h as f64 + 0.5) / UP as f64)) > 0).count();
                        TAU / RAYS as f64 * r * (rim / RINGS as f64) * r * tilt * inside as f64 / UP as f64
                    };
                    (0..RINGS).map(spot).sum::<f64>()
                })
                .sum();
            gone / m.volume().max(1e-9)
        };
        if self.slope > 0.0 { of(0).max(of(1)) } else { 0.0 }
    }

    /// How a joint turns out in the finished parts. `socket` is the part with the socket.
    pub fn reach(&self, socket: &TriMesh, other: &TriMesh) -> Reach {
        const STEP: f64 = 5.0;
        /// Deeper than this counts as running into it.
        const DEEP: f64 = 0.2;
        let all = (self.slope * 2.0).to_degrees();
        let o = self.frame.at(DVec2::ZERO, self.c);
        let side = self.lips.iter().flatten().fold(0.0f64, |a, b| a.max(*b));
        let sample = |m: &TriMesh, own: bool| -> Vec<DVec3> {
            // Mostly near the joint, where they meet first, and corners reach furthest.
            let near: Vec<usize> = (0..m.t.len()).filter(|&t| m.tri(t).into_iter().any(|p| p.distance(o) < side * 2.0)).collect();
            let every = (near.len() / 300).max(1);
            let corners = near.iter().step_by(every).map(|&t| m.tri(t)[0].lerp(m.centroid(t), 0.05) - m.normal(t) * DEEP);
            let even = spots(m, near.iter().copied(), 900).into_iter().chain(spots(m, 0..m.t.len(), 500)).map(|s| s.p - s.n * (DEEP - PLAY / 2.0));
            even.chain(corners).filter(|p| !self.gone(*p, own)).collect()
        };
        let spots = [sample(socket, false), sample(other, true)];
        let trees = [Bvh::new(socket), Bvh::new(other)];
        let hit = |axis: DVec3, a: f64| {
            let into = |l: &[DVec3], a: f64, m: &TriMesh, tree: &Bvh, side: bool| {
                let q = DQuat::from_axis_angle(axis, a);
                l.par_iter().any(|p| {
                    let p = o + q * (*p - o);
                    tree.winding(m, p) > 0 && !self.gone(p, side)
                })
            };
            into(&spots[1], a, socket, &trees[0], false) || into(&spots[0], -a, other, &trees[1], true)
        };
        let ways = self
            .ways()
            .into_iter()
            .map(|axis| {
                let steps = (all / STEP).round().max(1.0) as usize;
                let at = |i: usize| all * i as f64 / steps as f64;
                (1..=steps).find(|&i| hit(axis, at(i).to_radians())).map_or(all, |i| at(i - 1))
            })
            .collect();
        Reach { ways, spent: self.spent([(socket, &trees[0]), (other, &trees[1])]) }
    }
}

fn mix_by(a: f64, b: f64, by: f64) -> f64 {
    a + (b - a) * by
}

/// The share of the full slope a bevel has in one direction.
fn steep(style: Style, both: bool, k: usize) -> f64 {
    let v = (TAU * k as f64 / RAYS as f64).sin();
    match style {
        Style::Ball => 1.0,
        Style::Turn => 0.0,
        Style::Hinge if both => v.abs(),
        Style::Hinge => (-v).max(0.0),
    }
}

struct Spot<'a> {
    skin: &'a TriMesh,
    tree: &'a Bvh,
    face: &'a CutFace,
    s: &'a Settings,
    tol: f64,
}

impl Spot<'_> {
    /// Whether there is solid all round a point.
    fn holds(&self, p: DVec3, wall: f64) -> bool {
        !self.tree.within(self.skin, p, wall) && self.tree.winding(self.skin, p) > 0
    }

    fn frame(&self, at: DVec2, angle: f64, swapped: bool) -> Frame {
        let f = &self.face.frame;
        let u = f.u * angle.cos() + f.v * angle.sin();
        let side = f.n.cross(u);
        let o = f.at(at, 0.0);
        if swapped { Frame { o, n: -f.n, u: -u, v: side } } else { Frame { o, n: f.n, u, v: side } }
    }

    /// The largest joint that fits here, or why none does.
    fn solve(&self, at: DVec2, angle: f64, swapped: bool) -> Result<Mover, &'static str> {
        let (s, mv) = (self.s, &self.s.moving);
        if !self.face.flat {
            return Err("It needs a flat cut face");
        }
        if self.face.fill.is_some() {
            // Walls all round would hold it still, or keep it from going in at all.
            return Err(SUNK);
        }
        // Keys can point along a slanted way off (`slide::aligned`), but a joint turns on the cut.
        let up: DVec3 = (0..self.face.skin.t.len()).map(|t| self.face.skin.cross(t)).sum();
        if up.normalize_or_zero().dot(self.face.frame.n).abs() < 0.996 {
            return Err(SLANT);
        }
        if cap::clearance(at, &self.face.outline) <= 0.0 {
            return Err("Too close to the edge");
        }
        let f = self.frame(at, angle, swapped);
        let slope = mv.bend.clamp(0.0, most(mv.style)).to_radians() / 2.0;
        let least = if mv.style == Style::Hinge { (s.thinnest * 2.0).max(1.75) } else { (s.thinnest * 7.0).max(3.6) };
        let (first, fixed) = match mv.size {
            Some(w) => (w, true),
            None if mv.style == Style::Hinge => (5.0, false),
            // Walls about as sturdy as the ball.
            None => ((cap::clearance(at, &self.face.outline) * 1.16).clamp(least, 16.0), false),
        };
        let mut width = first;
        // Rather a thinner wall round a small joint than none at all.
        let mut wall = s.wall;
        let slim = (s.wall * 0.65).max(s.thinnest * 1.5).min(s.wall);
        let (c, build) = loop {
            let r = width / 2.0;
            let got = if mv.style == Style::Hinge { self.pin(&f, r, slope, wall) } else { self.ball(&f, r, slope, wall) };
            match got {
                Ok(b) => break b,
                Err(e) if (fixed || width <= least) && wall <= slim => return Err(e),
                Err(_) if fixed || width <= least => (width, wall) = (first, slim),
                Err(_) => width = (width * 0.94).max(least),
            }
        };
        let mut m = Mover { style: mv.style, frame: f, c, slope, both: mv.both, rims: [vec![0.0; RAYS], vec![0.0; RAYS]], lips: Default::default(), build };
        m.lips = m.rims.clone();
        if slope > 0.0 {
            let ((a, b), (c, d)) = rayon::join(|| self.rim(&m, at, 1.0), || self.rim(&m, at, -1.0));
            (m.rims, m.lips) = ([a, c], [b, d]);
        }
        Ok(m)
    }

    fn ball(&self, f: &Frame, r: f64, slope: f64, wall: f64) -> Result<(f64, Build), &'static str> {
        const NARROW: &str = "Too narrow here for a ball";
        let s = self.s;
        let play = s.moving.play;
        let finger = (s.thinnest * 1.5).max(0.8);
        let moat = (s.thinnest * 0.75).max(0.5);
        let inner = r + play;
        // The mouth of the socket is as much narrower than the ball as its fingers can bend.
        let long = 1.4 * r;
        let stiff = finger + r * (1.0 - (PI / FINGERS as f64).cos());
        let snap = (STRAIN * long * long / (1.5 * stiff)).min(r * 0.07);
        let mouth = r - snap;
        let past = (inner * inner - mouth * mouth).sqrt();
        let c = past + mouth * slope.tan() + if slope > 0.0 { CLEAR } else { 0.0 };
        let bend = slope * 2.0;
        let neck = (bend.cos() * (mouth - 0.1 - past * bend.tan())).min(r * 0.66);
        if neck < r * 0.4 {
            return Err("A ball can't bend that far here");
        }
        let around = |r: f64, h: f64, n: usize| circle(r, n).into_iter().map(move |p| f.at(p, h));
        let outer = inner + finger + moat;
        let low = outer * slope.tan() + CLEAR;
        let top = c + r;
        let held = (0..5).map(|i| low + (top - low).max(0.0) * i as f64 / 4.0).all(|h| around(outer, h, 16).all(|p| self.holds(p, wall)));
        if !held || !self.holds(f.at(DVec2::ZERO, c + inner), wall) {
            return Err(NARROW);
        }
        // The foot sits below the bevel, so nothing of it is in the way.
        let foot = r * 0.8;
        let top = -(foot * 1.32 * slope.tan() + CLEAR + 0.05);
        let rim = joints::outline(Shape::Square, 2.0 * foot, s.gap);
        let turned = |h: f64| rim.iter().map(move |p| f.at(*p, h));
        let fits = |long: f64| (0..4).map(|i| top - 0.5 - (long - 0.5) * i as f64 / 3.0).all(|h| turned(h).all(|p| self.holds(p, wall.min((-h).max(0.3)))));
        let long = [2.2, 1.9, 1.6, 1.3].into_iter().map(|l| l * foot).find(|l| fits(*l)).ok_or(NARROW)?;
        Ok((c, Build::Ball { r, play, neck, finger, moat, foot, top, long, gap: s.gap }))
    }

    fn pin(&self, f: &Frame, r: f64, slope: f64, wall: f64) -> Result<(f64, Build), &'static str> {
        const NARROW: &str = "Too narrow here for a hinge";
        let (s, gap) = (self.s, self.s.gap);
        let wall = wall * 0.8;
        let c = (r + wall) / slope.cos();
        let disc = 1.4 * c;
        let steep = |v: f64| if s.moving.both { v.abs() } else { (-v).max(0.0) } * slope.tan();
        let o = f.at(DVec2::ZERO, c);
        if self.tree.winding(self.skin, o) <= 0 {
            return Err(NARROW);
        }
        // How far it is to the outside along the pin, least and most.
        let out = |d: DVec3| {
            circle(r, 8).into_iter().map(|p| o + f.v * p.x + f.n * p.y).map(|p| self.tree.way_out(self.skin, p, d, self.tol).unwrap_or(0.0)).fold((f64::INFINITY, 0.0f64), |a, t| (a.0.min(t), a.1.max(t)))
        };
        let ((near, far), (back, _)) = (out(f.u), out(-f.u));
        let half = (near.min(back) * 0.36).clamp((s.thinnest * 1.5).max(1.0), 6.0);
        let cheek = wall.max(r);
        if near < half + gap + cheek || back < half + gap + r + wall {
            return Err(NARROW);
        }
        let from = -(half + gap + (back - wall - half - gap).min(4.0 * r));
        // Solid round the slot, but for where the bevel opens it.
        let sides = (0..6).flat_map(|i| [-1.0, 1.0].map(|v| DVec2::new(v * (disc + gap), -c * i as f64 / 6.0)));
        let slot = circle(disc + gap, 32).into_iter().filter(|p| p.y >= 0.0).chain(sides).flat_map(|p| [-1.0, 0.0, 1.0].map(|x| (x * (half + gap), p.x, c + p.y)));
        for (x, v, h) in slot {
            if h > CLEAR + steep(v) + 0.3 && !self.holds(f.at(DVec2::new(x, v), h), wall) {
                return Err(NARROW);
            }
        }
        // And under the tongue, which has to grow out of something.
        let root = (disc * disc - c * c).sqrt() * 0.8;
        if ![0.0, root].iter().all(|v| [-half, half].iter().all(|x| self.holds(f.at(DVec2::new(*x, *v), -0.4), 0.3))) {
            return Err(NARROW);
        }
        Ok((c, Build::Pin { r, play: s.moving.play, disc, half, from, to: near - 0.2, out: far + 0.5, gap }))
    }

    /// How far a bevel goes in each direction: to the outside of a limb, or just clear of the other
    /// part where this one goes on.
    fn rim(&self, m: &Mover, at: DVec2, side: f64) -> (Vec<f64>, Vec<f64>) {
        const STEP: f64 = 0.3;
        let turn = |k: usize| {
            let d = m.frame.u * (TAU * k as f64 / RAYS as f64).cos() + m.frame.v * (TAU * k as f64 / RAYS as f64).sin();
            DVec2::new(d.dot(self.face.frame.u), d.dot(self.face.frame.v))
        };
        let edge = |d: DVec2| {
            let l = &self.face.outline[0];
            (0..l.len())
                .filter_map(|i| {
                    let (a, b) = (l[i] - at, l[(i + 1) % l.len()] - at);
                    let (x, y) = (d.perp_dot(a), d.perp_dot(b));
                    ((x > 0.0) != (y > 0.0)).then(|| a.lerp(b, x / (x - y)).dot(d))
                })
                .fold(0.0, f64::max)
        };
        // When bent, the rim of the other part comes round a little further out.
        let more = m.c * (2.0 * m.slope).sin() + 0.4;
        let edges: Vec<f64> = (0..RAYS).map(|k| edge(turn(k))).collect();
        let base: Vec<f64> = edges.iter().map(|e| e + more).collect();
        let far: Vec<f64> = (0..RAYS)
            .into_par_iter()
            .map(|k| {
                let d = DVec2::from_angle(TAU * k as f64 / RAYS as f64);
                let own = edges[k];
                let mut r = own;
                while r < own * 1.6 + 3.0 {
                    if self.tree.winding(self.skin, m.frame.at(d * r, side * (CLEAR + 0.02 + r * m.tilt(k)))) <= 0 {
                        return base[k].max(r + 0.5);
                    }
                    r += STEP;
                }
                base[k]
            })
            .collect();
        // Without steps in it.
        let mut out: Vec<f64> = (0..RAYS).map(|k| far[(k + RAYS - 1) % RAYS].max(far[k]).max(far[(k + 1) % RAYS])).collect();
        for _ in 0..3 {
            out = (0..RAYS).map(|k| ((out[(k + RAYS - 1) % RAYS] + out[k] * 2.0 + out[(k + 1) % RAYS]) / 4.0).max(base[k])).collect();
        }
        // At the cut face a straight limb that is bent all the way leans out this far.
        let bend = m.slope * 2.0 * if m.style == Style::Hinge { 0.7 } else { 1.0 };
        let lips = (0..RAYS)
            .map(|k| {
                let (part, e) = (m.tilt(k) / m.slope.tan(), edges[k]);
                let lean = (e / bend.min(1.0).cos() + m.c * bend.min(1.0).tan() + 0.3).min(e * 1.4 + m.c + 1.0);
                out[k].max(e + (lean - e) * part)
            })
            .collect();
        (out, lips)
    }

    fn joint(&self, face: usize, at: DVec2, angle: f64, flip: bool) -> Joint {
        let swapped = self.s.swap != flip;
        let blank = Joint { flip, ..Joint::new(face, at, angle, self.s.moving.size.unwrap_or(4.0)) };
        match self.solve(at, angle, swapped) {
            Ok(m) => {
                let r = match m.build {
                    Build::Ball { r, .. } | Build::Pin { r, .. } => r,
                };
                Joint { width: 2.0 * r, length: m.c, mover: Some(Arc::new(m)), ..blank }
            }
            Err(e) => Joint { problem: Some(e), ..blank },
        }
    }
}

const SUNK: &str = "This part sits inside the model, so it couldn't move";
const SLANT: &str = "This part only comes off at a slant, which no joint allows";
const TWICE: &str = "These parts meet in more than one place, so nothing could move";

/// One joint between every two parts, where they meet in one place only.
pub(crate) fn place(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], s: &Settings) -> Vec<Joint> {
    let tol = tolerance(&skin.bounds());
    let size = |f: &CutFace| cap::signed_area(&f.outline[0]).abs();
    let mut out: Vec<Joint> = Vec::new();
    let mut done: Vec<usize> = Vec::new();
    for i in 0..faces.len() {
        if done.contains(&i) || faces[i].a == faces[i].b {
            continue;
        }
        let mut own: Vec<usize> = (i..faces.len()).filter(|&k| joints::same_parts(&faces[i], &faces[k])).collect();
        own.sort_by(|a, b| size(&faces[*b]).total_cmp(&size(&faces[*a])));
        done.extend(&own);
        let spot = Spot { skin, tree, face: &faces[own[0]], s, tol };
        let mut j = spot.best(own[0]);
        if own.get(1).is_some_and(|k| size(&faces[*k]) > size(spot.face) * 0.05) {
            j.problem = Some(TWICE);
        }
        out.push(j);
    }
    out
}

impl Spot<'_> {
    /// The roomiest spot of a face.
    fn middle(&self) -> DVec2 {
        let loops = &self.face.outline;
        let (lo, hi) = loops[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
        const N: usize = 40;
        let step = (hi - lo) / N as f64;
        let mid = (lo + hi) / 2.0;
        let (_, at) = (0..=N * N + 2 * N)
            .into_par_iter()
            .map(|k| lo + step * DVec2::new((k % (N + 1)) as f64, (k / (N + 1)) as f64))
            .chain([mid])
            // Of spots as good as each other, the one in the middle.
            .map(|p| (cap::clearance(p, loops) - p.distance(mid) * 0.02, p))
            .reduce(|| (f64::NEG_INFINITY, mid), |a, b| if b.0 > a.0 { b } else { a });
        at
    }

    /// The best joint for a face, a pin along its longer side.
    fn best(&self, face: usize) -> Joint {
        let j = self.best_at(face, self.middle());
        let size = |j: &Joint| if j.problem.is_none() { j.width } else { 0.0 };
        if size(&j) >= 4.0 || self.s.moving.size.is_some() && j.problem.is_none() {
            return j;
        }
        // What lies behind the face may leave more room beside its middle.
        let far = cap::clearance(j.at, &self.face.outline).max(0.0);
        let beside = [0.25, 0.5].into_iter().flat_map(|r| circle(far * r, 8));
        let from = j.at;
        beside.map(|by| self.best_at(face, from + by)).fold(j, |a, b| if size(&b) > size(&a) * 1.1 { b } else { a })
    }

    fn best_at(&self, face: usize, at: DVec2) -> Joint {
        let outline = &self.face.outline[0];
        let (lo, hi) = outline.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |b, p| (b.0.min(*p), b.1.max(*p)));
        let long = joints::principal(outline);
        let angle = long.y.atan2(long.x);
        // Both ways round, whichever of them the person then asks for.
        let [a, b] = [false, true].map(|swapped| self.joint(face, at, angle, self.s.swap != swapped));
        // The part that is wider behind the face is the one that carries the other.
        let wide = |swapped: bool| {
            let f = self.frame(at, angle, swapped);
            let h = (hi - lo).min_element() * 0.3;
            circle(1.0, 12).into_iter().map(|d| self.tree.way_out(self.skin, f.at(DVec2::ZERO, h), f.u * d.x + f.v * d.y, self.tol).unwrap_or(0.0)).sum::<f64>()
        };
        let size = |j: &Joint| if j.problem.is_none() { j.width } else { 0.0 };
        let flip = if (size(&a) - size(&b)).abs() > 0.12 * size(&a).max(size(&b)) { size(&b) > size(&a) } else { wide(true) > wide(false) * 1.05 };
        self.forward(if self.s.swap != flip { b } else { a })
    }

    /// A hinge that bends one way sits near that side, so less has to go to make room.
    fn forward(&self, j: Joint) -> Joint {
        let Some(m) = j.mover.clone().filter(|m| m.style == Style::Hinge && !m.both) else { return j };
        let by = DVec2::new(-m.frame.v.dot(self.face.frame.u), -m.frame.v.dot(self.face.frame.v));
        let step = cap::clearance(j.at, &self.face.outline) * 0.08;
        let mut best = j;
        for i in 1..10 {
            let k = self.joint(best.face, best.at + by * step, best.angle, best.flip);
            if k.problem.is_some() || k.width < best.width * 0.97 || i > 9 {
                break;
            }
            best = k;
        }
        best
    }
}

/// The same joints turned on their faces. A hinge moves over to the side it bends to now.
pub fn turned(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], joints: &[Joint], by: f64, s: &Settings) -> Vec<Joint> {
    let tol = tolerance(&skin.bounds());
    let mut out = joints.to_vec();
    for j in out.iter_mut().filter(|j| j.problem != Some(TWICE)) {
        let spot = Spot { skin, tree, face: &faces[j.face], s, tol };
        *j = spot.forward(spot.joint(j.face, spot.middle(), j.angle + by, j.flip));
    }
    out
}

/// Works joints out again where they are now.
pub(crate) fn check(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], joints: &mut [Joint], s: &Settings) {
    let tol = tolerance(&skin.bounds());
    for i in 0..joints.len() {
        let j = &joints[i];
        let twice = joints[..i].iter().any(|k| joints::same_parts(&faces[k.face], &faces[j.face]));
        let mut new = Spot { skin, tree, face: &faces[j.face], s, tol }.joint(j.face, j.at, j.angle, j.flip);
        if twice || j.problem == Some(TWICE) {
            new.problem = Some(TWICE);
        }
        joints[i] = new;
    }
}

/// A joint where the person clicks.
pub(crate) fn at_spot(skin: &TriMesh, tree: &Bvh, faces: &[CutFace], face: usize, at: DVec2, others: &[Joint], s: &Settings) -> Joint {
    let spot = Spot { skin, tree, face: &faces[face], s, tol: tolerance(&skin.bounds()) };
    let long = joints::principal(&faces[face].outline[0]);
    let mut j = spot.joint(face, at, long.y.atan2(long.x), false);
    if others.iter().any(|k| joints::same_parts(&faces[k.face], &faces[face])) {
        j.problem = Some("Two parts can only move on one joint");
    }
    j
}

/// The part with the socket and the other one.
pub fn sides(f: &CutFace, j: &Joint, s: &Settings) -> (usize, usize) {
    if j.swapped(s) { (f.a, f.b) } else { (f.b, f.a) }
}

pub(crate) fn build(p: &Pieces, list: &[Joint], s: &Settings, mut seams: Vec<Seam>) -> Built {
    let mut parts = p.parts.clone();
    let mut pins = Vec::new();
    let mut warnings = p.warnings.clone();
    let mut run = || -> Result<(), String> {
        for j in list.iter().filter(|j| j.problem.is_none()) {
            let Some(m) = &j.mover else { continue };
            let (a, b) = sides(&p.faces[j.face], j, s);
            let (wide, down, up) = m.size();
            // All that was there goes back in when the parts are combined again.
            let all = bar(&m.frame, wide + 0.7, -down - 0.15, up + 0.15);
            seams[j.face].mends.extend([solid::common(&parts[a], &all)?, solid::common(&parts[b], &all)?]);
            seams[j.face].between = Some(m.beside());
            let (first, other) = rayon::join(|| solid::combine(&parts[a], &[], &m.socket()), || m.on_other(&parts[b]));
            for (i, new) in [(a, first?), (b, other?)] {
                parts[i] = whole(solid::without_pockets(new, &parts[i]), &parts[i]);
                if !parts[i].health().closed() || parts[i].volume() <= 0.0 {
                    return Err("The joint left a part open.".into());
                }
            }
            pins.push(m.loose(s.moving.lying)?);
        }
        Ok(())
    };
    if let Err(why) = run() {
        warnings.push(format!("Cut without a joint. {why}"));
        seams.iter_mut().for_each(|s| (s.mends, s.between) = (vec![], None));
        return Built { parts: p.parts.clone(), pins: vec![], keyed: false, seams, warnings };
    }
    Built { parts, pins, keyed: true, seams, warnings }
}

/// Without the crumbs a bevel cut loose.
fn whole(m: TriMesh, was: &TriMesh) -> TriMesh {
    let (of, n) = m.shells(&m.neighbors());
    if n <= was.shells(&was.neighbors()).1 {
        return m;
    }
    let size: Vec<f64> = (0..n as u32).into_par_iter().map(|s| m.subset((0..m.t.len()).filter(|&t| of[t] == s)).volume()).collect();
    let most = size.iter().copied().fold(0.0, f64::max);
    let rest = m.subset((0..m.t.len()).filter(|&t| size[of[t] as usize] < 0.0 || size[of[t] as usize] > most * 0.01));
    if rest.health().closed() { rest } else { m }
}

/// How far each joint of a plan really bends, see `Mover::reach`.
pub fn reach(p: &Pieces, list: &[Joint], s: &Settings) -> Vec<Reach> {
    list.iter()
        .map(|j| match &j.mover {
            Some(m) if j.problem.is_none() && s.kind == Kind::Moving => {
                let (a, b) = sides(&p.faces[j.face], j, s);
                m.reach(&p.parts[a], &p.parts[b])
            }
            _ => Reach::default(),
        })
        .collect()
}
