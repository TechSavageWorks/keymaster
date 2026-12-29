//! Pockets for joints whose edge is sturdy already, such as an arm that stands on a flat wall.
//!
//! The part goes on straight down into the other one, in the outline of its own end, and the other
//! one gets a pocket of just that shape. Where something is close by, such as an edge of the model
//! or a gap beside the seam, the pocket keeps clear of it and leaves a ledge there, so it has one
//! depth and a flat floor all over and no thin walls. It is worked out on a grid over the cut face.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::{CutFace, Pieces};
use crate::dent::{placed, Dent, FLAT};
use crate::grips::{Band, Line};
use crate::mesh::TriMesh;
use crate::recess::{larger, Recess, SMALL};
use crate::shells::tolerance;
use crate::solid;
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Depths tried, as shares of the full one.
const DEPTHS: [f64; 2] = [1.0, 0.6];
/// How far inside the seam the pocket starts. Nobody sees that little, and the two parts still
/// share their edge.
pub(crate) const INSET: f64 = 0.05;
/// The part goes on from this far above the cut face, so both make one solid.
const ROOT: f64 = 0.1;
/// How uneven a face may be for a flat floor, against the depth.
const LEVEL: f64 = 1.0;
/// Share of a face that has to come out level. Single dents say nothing about the rest.
const MOST: f64 = 0.96;
/// Share of the way round that the pocket has to follow. A cut through the middle of a limb has
/// nothing beside it to sink into.
const ROUND: f64 = 0.5;
/// How far the pocket may be from the seam and still follow it, more than the least there is.
const BESIDE: f64 = 0.3;
/// Shortest way round a face worth one, against the depth.
const LEAST: f64 = 8.0;
/// Finest grid, in millimeters, and about how many spots it has at most.
const CELL: f64 = 0.15;
const SPOTS: f64 = 5000.0;
/// Radius of the curves the pocket makes round what is in its way.
const SMOOTH: f64 = 2.5;
/// The most of a face that is given up for a straight side, and how much a side of the seam counts
/// for more than any other direction.
const GIVES: f64 = 0.15;
const ALONG: f64 = 0.8;
/// So little of a face that a side is always moved in for it.
const SLIGHT: f64 = 0.08;
/// Directions looked in for what is beside a spot.
const AROUND: usize = 12;
/// Corners that lie this close to a straight line are left out.
const STRAIGHT: f64 = 0.015;

/// A face less even than this gets a level one first.
const EVEN: f64 = 0.02;
/// How far round the seam that reaches, so nothing thin is left standing there.
const OVER: f64 = 0.01;

/// How far what closes the pocket again reaches into both parts.
const HAIR: f64 = 1e-3;

/// The plane of a floor: its height over the middle of the frame, and how it slopes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Plane {
    pub z: f64,
    pub by: DVec2,
}

impl Plane {
    fn at(&self, p: DVec2) -> f64 {
        self.z + self.by.dot(p)
    }
}

/// What a pocket looks like, all of which can be changed by hand.
#[derive(Clone, Debug, PartialEq)]
pub struct Form {
    /// The wall of the hole, from its rim to its floor, then of what stands in it.
    pub walls: Vec<Band>,
    /// Its own direction, along the longest straight side it had first.
    pub along: DVec2,
    /// From the rim to the floor.
    pub deep: f64,
    /// How round the corners are.
    pub corner: f64,
    /// Space on every side of what goes in.
    pub gap: f64,
}

/// Least depth of a pocket.
pub const SHALLOW: f64 = 0.3;

/// The way along the longest straight side.
fn longest(l: &Line) -> DVec2 {
    let g: Vec<DVec2> = l.grips.iter().map(|g| l.at[*g]).collect();
    let side = (0..g.len()).map(|i| g[(i + 1) % g.len()] - g[i]).max_by(|a, b| a.length().total_cmp(&b.length()));
    side.unwrap_or(DVec2::X).normalize_or(DVec2::X)
}

impl Form {
    pub(crate) fn new(walls: Vec<Band>, deep: f64, gap: f64) -> Form {
        let along = longest(&walls[0].base);
        Form { walls, along, deep, corner: 0.0, gap }
    }

    /// The outlines of the rim and of the floor.
    pub fn loops(&self) -> [Vec<Vec<DVec2>>; 2] {
        let round = self.corner.min(self.half() * 0.9);
        let l: Vec<[Vec<DVec2>; 2]> = self.walls.iter().map(|b| b.rounded(round)).collect();
        [0, 1].map(|k| l.iter().map(|l| l[k].clone()).collect())
    }

    /// The same seen in another plane, `along` being its own direction there.
    pub fn placed(&self, along: DVec2, to: impl Fn(DVec2) -> DVec2) -> Form {
        Form { walls: self.walls.iter().map(|b| b.map(&to)).collect(), along, ..self.clone() }
    }

    /// Half of its size where that is least.
    fn half(&self) -> f64 {
        let (a, b) = self.size();
        a.min(b) / 2.0
    }

    pub fn upright(&self) -> bool {
        self.walls.iter().all(|b| b.upright())
    }

    /// How much the walls lean, in degrees.
    pub fn lean(&self) -> f64 {
        self.walls.first().map_or(0.0, |b| b.lean()).atan2(self.deep).to_degrees()
    }

    /// The same with every wall as steep as this.
    pub fn leaning(&self, degrees: f64) -> Form {
        let by = self.deep * degrees.to_radians().tan();
        Form { walls: self.walls.iter().map(|b| b.leaning(by)).collect(), ..self.clone() }
    }

    /// The same with another depth, and its walls as steep as they are.
    pub fn as_deep(&self, deep: f64) -> Form {
        let by = deep / self.deep;
        let walls = self.walls.iter().map(|b| Band { base: b.base.clone(), top: b.base.at.iter().zip(&b.top).map(|(p, q)| *p + (*q - *p) * by).collect() }).collect();
        Form { walls, deep, ..self.clone() }
    }

    /// The way from this one to another with the same points, 1 being all of it.
    pub fn toward(&self, o: &Form, k: f64) -> Form {
        if k >= 1.0 {
            return o.clone();
        }
        let line = |a: &[DVec2], b: &[DVec2]| a.iter().zip(b).map(|(p, q)| p.lerp(*q, k)).collect::<Vec<_>>();
        let on = |a: f64, b: f64| a + (b - a) * k;
        let walls = self.walls.iter().zip(&o.walls).map(|(a, b)| Band { base: Line { at: line(&a.base.at, &b.base.at), grips: b.base.grips.clone() }, top: line(&a.top, &b.top) });
        Form { walls: walls.collect(), along: o.along, deep: on(self.deep, o.deep), corner: on(self.corner, o.corner), gap: on(self.gap, o.gap) }
    }

    fn extent(&self) -> (DVec2, DVec2) {
        let x = self.along;
        let l = self.walls.first().map_or(&[][..], |b| &b.base.at);
        l.iter().map(|p| DVec2::new(p.dot(x), p.perp_dot(x))).fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(p), b.max(p)))
    }

    /// How long it is along its longest side, and how wide across that.
    pub fn size(&self) -> (f64, f64) {
        let (lo, hi) = self.extent();
        ((hi - lo).x, (hi - lo).y)
    }

    /// The same made this long and wide round its middle.
    pub fn sized(&self, long: f64, wide: f64) -> Form {
        let (x, (lo, hi)) = (self.along, self.extent());
        let (c, by) = ((lo + hi) / 2.0, DVec2::new(long, wide) / (hi - lo).max(DVec2::splat(1e-6)));
        let to = |p: DVec2| {
            let q = c + (DVec2::new(p.dot(x), p.perp_dot(x)) - c) * by;
            x * q.x - x.perp() * q.y
        };
        Form { walls: self.walls.iter().map(|b| b.map(to)).collect(), ..self.clone() }
    }
}

/// All it takes to change a pocket after it was made. Heights are over its plane, in the
/// direction it goes.
#[derive(Clone, Debug)]
pub struct Sunk {
    pub form: Form,
    /// As it was cut.
    pub first: Form,
    /// The outline of the whole cut.
    pub(crate) seam: Vec<Vec<DVec2>>,
    pub(crate) plane: Plane,
    pub(crate) into: f64,
    /// How far over the ledge the parts were apart before, and the ledge itself.
    pub(crate) top: f64,
    pub(crate) off: f64,
    /// Thinnest wall that may be left beside it.
    pub(crate) wall: f64,
    /// The face it follows where that isn't level. The plane says nothing then.
    pub(crate) dent: Option<Dent>,
    /// As `recess` made it, which is only nearly this pocket.
    pub(crate) raw: bool,
}

/// Which side of the gap: what goes into the pocket, or the hole.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Half {
    Plug,
    Hole,
}

impl Sunk {
    pub(crate) fn scaled(&self, by: f64) -> Sunk {
        let to = |f: &Form| Form { walls: f.walls.iter().map(|b| b.map(|p| p * by)).collect(), along: f.along, deep: f.deep * by, corner: f.corner * by, gap: f.gap * by };
        Sunk {
            form: to(&self.form),
            first: to(&self.first),
            seam: self.seam.iter().map(|l| l.iter().map(|p| *p * by).collect()).collect(),
            plane: Plane { z: self.plane.z * by, by: self.plane.by },
            into: self.into,
            top: self.top * by,
            off: self.off * by,
            wall: self.wall * by,
            dent: self.dent.as_ref().map(|d| d.scaled(by)),
            raw: self.raw,
        }
    }

    /// 1 where the first part goes into the second, else -1.
    pub(crate) fn ways(&self) -> f64 {
        self.into
    }

    /// Whether it still has to be made as a pocket before anything in it is changed.
    pub fn raw(&self) -> bool {
        self.raw
    }

    /// Where solids for it are worked out, before `there` takes them to the face.
    fn frame(&self, f: &Frame) -> Frame {
        if self.dent.is_some() { FLAT } else { *f }
    }

    fn there(&self, f: &Frame, m: TriMesh, form: &Form) -> TriMesh {
        match &self.dent {
            Some(d) => d.bent(m, form, self.into).transformed(&placed(f)),
            None => m,
        }
    }

    /// Everything inside the walls of the hole or of what goes in, `by` larger all round, to keep
    /// what is changed in there. `outline` is the end of what goes in.
    pub(crate) fn within(&self, f: &Frame, outline: &[Vec<DVec2>], half: Half, by: f64) -> Option<TriMesh> {
        self.inside(&self.frame(f), outline, half, by).map(|m| self.there(f, m, &self.form))
    }

    fn inside(&self, f: &Frame, outline: &[Vec<DVec2>], half: Half, by: f64) -> Option<TriMesh> {
        let far = self.seam[0].iter().map(|p| p.distance(self.seam[0][0])).fold(self.form.deep, f64::max) * 4.0;
        let [rim, floor] = self.form.loops();
        if self.form.upright() {
            let l = if half == Half::Plug { outline } else { &floor };
            return block(f, self.plane, self.into, &grown(l, by), -far, far).map(|b| b.0);
        }
        let low = self.off + self.form.deep;
        let hole = |by: f64| pit(f, self.plane, self.into, &[(-far, grown(&rim, by)), (self.off, grown(&rim, by)), (low, grown(&floor, by)), (far, grown(&floor, by))]).map(|p| p.0);
        if half == Half::Hole { hole(by) } else { shrunk(&hole(0.0)?, f, self.plane, self.into, self.form.gap - by) }
    }

    /// The edge of the whole cut round it.
    pub(crate) fn seam(&self, f: &Frame) -> Vec<Vec<DVec3>> {
        self.seam.iter().map(|l| l.iter().map(|p| f.at(*p, self.ledge(*p))).collect()).collect()
    }

    /// Height of the ledge round the hole over the frame.
    pub fn ledge(&self, p: DVec2) -> f64 {
        self.dent.as_ref().map_or_else(|| (self.plane.at(p) + self.off) * self.into, |d| d.height(p))
    }

    /// Height of the floor of the hole.
    pub fn floor(&self, p: DVec2, deep: f64) -> f64 {
        self.dent.as_ref().map_or_else(|| self.ledge(p) + deep * self.into, |d| d.floor(p, deep, self.into))
    }
}

/// How far a pocket may go.
pub struct Limits {
    sunk: Arc<Sunk>,
    /// Spots all over the cut, how deep below the ledge a pocket may be there, and how much less
    /// deep it is there than it is called, which is only with a level floor under a curved face.
    spots: Vec<(DVec2, f64, f64)>,
    cell: f64,
    /// How far the rim has to stay from the seam.
    edge: f64,
    /// How narrow it may get and how sharp its corners, where it was cut with less than usual.
    least: f64,
    sharp: f64,
}

/// Why a pocket can't be like that.
pub const THIN: &str = "a wall would get too thin";
pub const OUT: &str = "it has to stay inside the cut";
pub const NARROW: &str = "it would get too narrow or too sharp";
pub const HANGS: &str = "the parts could not slide together";
pub const LOW: &str = "a pocket needs some depth";

impl Limits {
    /// `m` is the solid without the cut.
    pub fn new(f: &CutFace, m: &TriMesh, tree: &Bvh) -> Option<Limits> {
        let s = f.sunk.clone()?;
        let (lo, hi) = s.seam[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
        let size = hi - lo;
        let cell = (size.x * size.y / SPOTS).sqrt().max(CELL);
        let (w, h) = ((size.x / cell) as usize + 1, (size.y / cell) as usize + 1);
        let there = [&s.form, &s.first].map(|f| (f.loops(), f.deep));
        let beside = Beside::new(m, tree);
        let most = size.max_element();
        let spots = (0..w * h)
            .into_par_iter()
            .map(|i| lo + DVec2::new((i % w) as f64 + 0.5, (i / w) as f64 + 0.5) * cell)
            .filter(|p| cap::clearance(*p, &s.seam) > 0.0)
            // What is there already is fine, however it was judged then.
            .map(|p| {
                let less = s.form.deep - (s.floor(p, s.form.deep) - s.ledge(p)) * s.into;
                let was = there.iter().map(|(l, deep)| depth(p, l, *deep, less)).fold(0.0, f64::max);
                (p, beside.deepest(&f.frame, s.ledge(p), s.into, p, s.wall, most).max(was), less)
            })
            .collect();
        let near = s.form.loops()[0].iter().flatten().map(|p| cap::clearance(*p, &s.seam)).fold(INSET, f64::min);
        // It must be possible to change what the cut made narrow or pointed.
        let sharp = s.form.walls.iter().map(|b| b.sharpest() * 0.98).fold(f64::INFINITY, f64::min);
        let wide = s.wall.max(0.4) + s.form.gap;
        let good = |by: &f64| s.form.walls.iter().all(|b| b.as_good(wide * by, sharp));
        let least = [1.0, 0.75, 0.5, 0.25, 0.1].into_iter().find(good).map_or(0.0, |by| if by < 1.0 { wide * by } else { f64::INFINITY });
        Some(Limits { sunk: s, spots, cell, edge: near - INSET * 0.1, least, sharp })
    }

    /// Whether the pocket can be like this: inside the cut, nowhere too thin on either part, and
    /// so that they still come off each other.
    pub fn allow(&self, form: &Form) -> Result<(), &'static str> {
        let s = &self.sunk;
        let wide = (s.wall.max(0.4) + form.gap).min(self.least);
        let loops = form.loops();
        let same = |(k, b): (usize, &Band)| cap::signed_area(&b.base.at) * cap::signed_area(&s.form.walls[k].base.at) > 0.0;
        let apart = |l: &[Vec<DVec2>]| {
            (1..l.len()).all(|k| {
                let others: Vec<Vec<DVec2>> = l.iter().enumerate().filter(|(i, _)| *i != k).map(|(_, l)| l.clone()).collect();
                l[k].iter().all(|p| cap::clearance(*p, &others) > wide)
            })
        };
        if form.deep < SHALLOW.max(form.gap * 2.0) {
            return Err(LOW);
        }
        if !form.walls.iter().all(|b| b.slides()) {
            return Err(HANGS);
        }
        if !form.walls.iter().enumerate().all(same) || !form.walls.iter().all(|b| b.as_good(wide, self.sharp)) || !loops.iter().all(|l| apart(l)) {
            return Err(NARROW);
        }
        if !loops[0].iter().flatten().all(|p| cap::clearance(*p, &s.seam) > self.edge) {
            return Err(OUT);
        }
        // A spot right at the wall says nothing: it may belong to what is behind it.
        let low = |(p, _, less): &(DVec2, f64, f64)| form.deep - less < SHALLOW && cap::clearance(*p, &loops[0]) > 0.0;
        if self.spots.par_iter().any(low) {
            return Err(LOW);
        }
        let fits = |(p, most, less): &(DVec2, f64, f64)| {
            let need = depth(*p, &loops, form.deep, *less);
            need <= most + 1e-6 || cap::clearance(*p, &loops[0]) < self.cell * 0.5
        };
        if self.spots.par_iter().all(fits) { Ok(()) } else { Err(THIN) }
    }
}

impl Limits {
    /// The same pocket with the walls moved in that would get too thin, if that is not too much of
    /// it. Mostly something thin on one side is all that keeps a pocket from going deeper.
    pub fn eased(&self, form: &Form) -> Option<Form> {
        /// Most that a wall is moved, against the smaller side.
        const MOST: f64 = 0.3;
        let (long, wide) = form.size();
        let first = form.walls.first()?;
        let sides = first.base.grips.len();
        let mut by = vec![0.0; sides];
        for _ in 0..sides + 4 {
            let mut f = form.clone();
            f.walls[0] = first.moved_in(&by);
            if !f.walls[0].slides() {
                return None;
            }
            match self.allow(&f) {
                Ok(()) => return Some(f),
                Err(THIN) => {}
                Err(_) => return None,
            }
            let loops = f.loops();
            let mut more = vec![(0usize, 0.0f64); sides];
            for (p, most, less) in &self.spots {
                let r = cap::clearance(*p, &loops[0][..1]);
                if r > 0.0 && depth(*p, &loops, f.deep, *less) > most + 1e-6 {
                    let (k, r) = f.walls[0].base.side(*p);
                    more[k] = (more[k].0 + 1, more[k].1.max(r + self.cell * 0.3));
                }
            }
            // The side with the most of them first: at its ends some seem to belong to the next one.
            let k = (0..sides).max_by_key(|k| more[*k].0)?;
            by[k] += more[k].1;
            if more[k].0 == 0 || by[k] > long.min(wide) * MOST {
                return None;
            }
        }
        None
    }
}

/// How deep a pocket between these outlines is at a spot, where its floor lies `less` deep.
fn depth(p: DVec2, [rim, floor]: &[Vec<Vec<DVec2>>; 2], deep: f64, less: f64) -> f64 {
    let deep = deep - less;
    let r = cap::clearance(p, rim);
    if r <= 0.0 {
        return 0.0;
    }
    let f = cap::clearance(p, floor);
    if f >= 0.0 { deep } else { deep * r / (r - f) }
}

/// Looks round a spot for the end of the solid.
struct Beside<'a> {
    m: &'a TriMesh,
    tree: &'a Bvh,
    sides: Vec<DVec2>,
    tol: f64,
}

impl Beside<'_> {
    fn new<'a>(m: &'a TriMesh, tree: &'a Bvh) -> Beside<'a> {
        let sides = (0..AROUND).map(|k| DVec2::from_angle(k as f64 * std::f64::consts::TAU / AROUND as f64)).collect();
        Beside { m, tree, sides, tol: tolerance(&m.bounds()) }
    }

    /// Whether a pocket `d` deep below the ledge has enough round it here.
    #[allow(clippy::too_many_arguments)]
    fn free(&self, f: &Frame, plane: Plane, into: f64, p: DVec2, off: f64, d: f64, wall: f64) -> bool {
        let (m, tree, tol) = (self.m, self.tree, self.tol);
        let at = |p: DVec2, z: f64| f.at(p, (plane.at(p) + z) * into);
        let deep = [0.3, 0.6, 1.0].map(|k| k * d + off);
        deep.iter().all(|z| tree.winding(m, at(p, *z)) > 0)
            && tree.way_out(m, at(p, deep[0]), f.n * into, tol).is_none_or(|t| t > deep[2] - deep[0] + wall)
            && deep.iter().all(|z| {
                let o = at(p, *z);
                self.sides.iter().all(|s| tree.way_out(m, o, f.u * s.x + f.v * s.y, tol).is_none_or(|t| t > z.min(d) - INSET))
            })
    }
}

impl Beside<'_> {
    /// How deep a pocket may be here at most: as far as solid goes on below its floor and, below
    /// its rim, on every side.
    fn deepest(&self, f: &Frame, ledge: f64, into: f64, p: DVec2, wall: f64, most: f64) -> f64 {
        const STEPS: usize = 10;
        let (m, tree, tol) = (self.m, self.tree, self.tol);
        let at = |z: f64| f.at(p, ledge + z * into);
        let first = SHALLOW * 0.5;
        if tree.winding(m, at(first)) <= 0 {
            return 0.0;
        }
        let end = tree.way_out(m, at(first), f.n * into, tol).map_or(most, |t| (t + first - wall).min(most));
        let good = |z: f64| self.sides.iter().all(|s| tree.way_out(m, at(z), f.u * s.x + f.v * s.y, tol).is_none_or(|t| t > z.min(wall) - INSET));
        if end < first || !good(first) {
            return 0.0;
        }
        // Closer together near the rim, where most pockets end.
        let step = |i: usize| first + (end - first) * (i as f64 / STEPS as f64).powi(2);
        let Some(i) = (1..=STEPS).find(|i| !good(step(*i))) else { return end };
        let (mut lo, mut hi) = (step(i - 1), step(i));
        for _ in 0..3 {
            let z = (lo + hi) / 2.0;
            if good(z) { lo = z } else { hi = z }
        }
        lo
    }
}

/// Both parts of a face with their pocket changed. `m` is the solid without the cut,
/// and `low` and `high` how far what was shaped on the floor went. The parts have no keys.
pub(crate) fn walled(f: &CutFace, [a, b]: [&TriMesh; 2], m: &TriMesh, form: &Form, (low, high): (f64, f64)) -> Option<(CutFace, TriMesh, TriMesh)> {
    /// What is filled goes on this far into what is there.
    const INTO: f64 = 0.02;
    let s = f.sunk.as_ref()?;
    let one = std::slice::from_ref;
    let own = s.frame(&f.frame);
    let there = |m: TriMesh| s.there(&f.frame, m, form);
    let ([was, _], [rim, floor]) = (s.form.loops(), form.loops());
    let (deep, end) = (s.off + s.form.deep, s.off + form.deep);
    let outline = inner(&floor, form.gap)?;
    let block = |l: &[Vec<DVec2>], top: f64, low: f64| block(&own, s.plane, s.into, l, top, low).map(|b| b.0);
    // The hole from this far over the ledge.
    let hole = |top: f64, low: f64| {
        if form.upright() {
            return block(&rim, top, end + low);
        }
        let mut l = vec![(top, rim.clone()), (s.off, rim.clone()), (end, floor.clone())];
        if low > 0.0 {
            l.push((end + low, floor.clone()));
        }
        pit(&own, s.plane, s.into, &l).map(|p| p.0)
    };
    // Something that was shaped may have been larger than the room there is elsewhere.
    // Under a slanted face it would come out beside the edge, where the part is thin.
    let within = |b: TriMesh| if s.dent.is_some() || low < 0.0 || high > 0.0 { solid::common(&b, m).ok() } else { Some(b) };
    let (goes, takes) = if s.into > 0.0 { (a, b) } else { (b, a) };
    // All that the pocket was in, or the whole of what is below a face that isn't level.
    let mut over = None;
    let old = match &s.dent {
        Some(d) => {
            let to = placed(&f.frame);
            let skin = f.skin.transformed(&to.inverse());
            over = d.over(&skin, s.into, s.form.gap + INTO).map(|m| m.transformed(&to));
            d.under(&skin, s.into, high + INTO * 5.0).transformed(&to)
        }
        None => block(&grown(&was, INTO), s.off, deep + high + INTO)?,
    };
    let plug = || {
        let top = -s.off - ROOT + low;
        if form.upright() {
            return block(&outline, top, end - form.gap);
        }
        let all = shrunk(&hole(top - 1.0, 1.0)?, &own, s.plane, s.into, form.gap)?;
        solid::common(&all, &block(&grown(&rim, 0.5), top, end - form.gap)?).ok()
    };

    let (goes, takes) = rayon::join(
        || {
            let more = over.clone().map_or(Some(vec![]), |o| within(o).map(|o| vec![o]))?;
            let level = solid::combine(goes, &more, one(&old)).ok()?;
            solid::combine(&level, &[within(there(plug()?))?], &[]).ok()
        },
        || {
            let old = within(old.clone())?;
            let full = solid::combine(takes, &[old], over.as_slice()).ok()?;
            solid::combine(&full, &[], &[there(hole(-s.top + low, 0.0)?)]).ok()
        },
    );
    let (goes, takes) = (goes?, takes?);
    let good = |m: &TriMesh| m.health().closed() && m.volume() > 0.0;
    if !good(&goes) || !good(&takes) {
        return None;
    }
    let shut = match &s.dent {
        Some(d) => solid::bridge(&d.face().transformed(&placed(&f.frame)), f.frame.n),
        None => f.fill.clone()?,
    };
    let room = swollen(&there(hole(s.off - ROOT, 0.0)?));
    let room = if s.dent.is_some() { within(room)? } else { room };
    let fill = solid::combine(&shut, &[room], &[]).ok()?;
    let skin = there(dish(&own, s.plane, s.into, &s.seam, &[(s.off, rim), (end, floor)])?);
    let sunk = Sunk { form: form.clone(), raw: false, ..(**s).clone() };
    let face = CutFace { outline, skin, flat: false, fill: Some(fill), relief: None, sunk: Some(Arc::new(sunk)), ..f.clone() };
    Some(if s.into > 0.0 { (face, goes, takes) } else { (face, takes, goes) })
}

/// What is left of a hole all round which something is this far from its walls: what lies in it
/// however it is pushed that far to the side.
fn shrunk(hole: &TriMesh, f: &Frame, plane: Plane, into: f64, by: f64) -> Option<TriMesh> {
    const WAYS: usize = 16;
    if by <= 0.0 {
        return Some(hole.clone());
    }
    let far = by / (std::f64::consts::PI / WAYS as f64).cos();
    let pushed = |k: usize| {
        let d = DVec2::from_angle((k as f64 + 0.5) * std::f64::consts::TAU / WAYS as f64) * far;
        // Along the plane, so what is level in it stays where it is.
        let d = f.u * d.x + f.v * d.y + f.n * (plane.by.dot(d) * into);
        TriMesh { v: hole.v.iter().map(|p| *p + d).collect(), t: hole.t.clone() }
    };
    let mut l: Vec<TriMesh> = (0..WAYS).map(pushed).collect();
    while l.len() > 1 {
        l = l.par_chunks(2).map(|p| solid::common(&p[0], &p[1]).ok()).collect::<Option<_>>()?;
    }
    l.pop().filter(|m| !m.t.is_empty())
}

/// What lies further inside an outline than `by`, as an outline.
fn inner(l: &[Vec<DVec2>], by: f64) -> Option<Vec<Vec<DVec2>>> {
    let (lo, hi) = l[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
    let size = hi - lo;
    let cell = (size.x * size.y / (SPOTS * 4.0)).sqrt().max(CELL / 2.0);
    let (w, h) = ((size.x / cell).ceil() as usize + 5, (size.y / cell).ceil() as usize + 5);
    let mut grid = Grid { o: lo - DVec2::splat(cell * 2.0), cell, w, h, g: vec![] };
    grid.g = (0..w * h).into_par_iter().map(|i| cap::clearance(grid.at(i), l)).collect();
    // With a real corner where the hole has none, it would run into the other part.
    let fits = |o: &Vec<Vec<DVec2>>| o.iter().flatten().all(|p| cap::clearance(*p, l) > by * 0.7);
    outlined(&grid, by, true).filter(fits).or_else(|| outlined(&grid, by, false))
}

/// The same solid a hair larger all round.
fn swollen(m: &TriMesh) -> TriMesh {
    let mut m = m.clone();
    let normals = m.vertex_normals();
    m.v.iter_mut().zip(&normals).for_each(|(v, n)| *v += *n * HAIR);
    m
}

/// The solid over an outline between two heights over a plane, and the same without its lower end.
fn block(f: &Frame, plane: Plane, into: f64, l: &[Vec<DVec2>], top: f64, low: f64) -> Option<(TriMesh, Vec<[u32; 3]>)> {
    let ring = |z: f64| l.iter().map(|l| l.iter().map(|p| f.at(*p, (plane.at(*p) + z) * into)).collect()).collect::<Vec<Vec<DVec3>>>();
    let t = cap::fill(&ring(0.0), f, false);
    if t.rough || !t.extra.is_empty() {
        return None;
    }
    let v: Vec<DVec3> = ring(low).into_iter().chain(ring(top)).flatten().collect();
    let n = v.len() as u32 / 2;
    let mut open = t.t.clone();
    let mut from = 0;
    for l in l {
        let k = l.len() as u32;
        for i in 0..k {
            let (a, b) = (from + i, from + (i + 1) % k);
            open.extend([[b, a, a + n], [b, a + n, b + n]]);
        }
        from += k;
    }
    let mut m = TriMesh { v, t: open.clone() };
    m.t.extend(t.t.iter().map(|t| [t[0] + n, t[2] + n, t[1] + n]));
    if m.volume() < 0.0 {
        m.flip();
    }
    m.health().closed().then_some((m, open))
}

/// The solid through outlines at several heights over a plane, highest first, each with the same
/// corners, and the same without its upper end.
fn pit(f: &Frame, plane: Plane, into: f64, l: &[(f64, Vec<Vec<DVec2>>)]) -> Option<(TriMesh, Vec<[u32; 3]>)> {
    let ring = |z: f64, l: &[Vec<DVec2>]| l.iter().map(|l| l.iter().map(|p| f.at(*p, (plane.at(*p) + z) * into)).collect()).collect::<Vec<Vec<DVec3>>>();
    let closed = |(z, l): &(f64, Vec<Vec<DVec2>>)| {
        let t = cap::fill(&ring(*z, l), f, false);
        (!t.rough && t.extra.is_empty()).then_some(t.t)
    };
    let (first, last) = (closed(&l[0])?, closed(&l[l.len() - 1])?);
    let v: Vec<DVec3> = l.iter().flat_map(|(z, l)| ring(*z, l)).flatten().collect();
    let n = v.len() as u32 / l.len() as u32;
    let low = n * (l.len() as u32 - 1);
    let mut open: Vec<[u32; 3]> = last.iter().map(|t| t.map(|i| i + low)).collect();
    for r in 0..l.len() as u32 - 1 {
        let mut from = r * n;
        for l in &l[0].1 {
            let k = l.len() as u32;
            for i in 0..k {
                let (a, b) = (from + i, from + (i + 1) % k);
                open.extend([[a, b, b + n], [a, b + n, a + n]]);
            }
            from += k;
        }
    }
    let mut m = TriMesh { v, t: open.clone() };
    m.t.extend(first.iter().map(|t| [t[0], t[2], t[1]]));
    if !m.health().closed() {
        return None;
    }
    if m.volume() < 0.0 {
        m.flip();
    }
    Some((m, open))
}

/// What the face looks like with a pocket in it: the ledge, the wall and the floor.
fn dish(f: &Frame, plane: Plane, into: f64, seam: &[Vec<DVec2>], hole: &[(f64, Vec<Vec<DVec2>>)]) -> Option<TriMesh> {
    let (off, rim) = &hole[0];
    let at = |p: &DVec2| f.at(*p, (plane.at(*p) + off) * into);
    let (dish, open) = pit(f, plane, into, hole)?;
    let mut skin = TriMesh { v: dish.v, t: open };
    let mut ledge: Vec<Vec<DVec3>> = seam.iter().map(|l| l.iter().map(at).collect()).collect();
    ledge.push(rim[0].iter().rev().map(at).collect());
    let t = cap::fill(&ledge, f, false);
    if !t.rough && t.extra.is_empty() {
        skin.append(&TriMesh { v: ledge.concat(), t: t.t });
    }
    skin.compact();
    Some(skin)
}

/// Lets one part of a face into the other. `None` where there is no room for it.
pub(crate) fn pocket(p: &Pieces, i: usize, r: &Recess) -> Option<(CutFace, TriMesh, TriMesh)> {
    let f = &p.faces[i];
    let (pa, pb) = (&p.parts[f.a], &p.parts[f.b]);
    let rim: f64 = (0..f.outline[0].len()).map(|k| f.outline[0][k].distance(f.outline[0][(k + 1) % f.outline[0].len()])).sum();
    let r = Recess { depth: r.depth.min(rim * SMALL * larger(r.depth)), ..*r };
    if rim < r.depth.max(0.5) * LEAST {
        return None;
    }
    let trees = (Bvh::new(pa), Bvh::new(pb));
    DEPTHS.iter().find_map(|k| {
        let r = Recess { depth: r.depth * k, ..r };
        // The part that finds more room in the other one goes in, the smaller one if both do.
        let mut both: Vec<(Plan, bool)> = [true, false]
            .into_iter()
            .filter_map(|a_goes| {
                let (goes, takes) = if a_goes { ((pa, &trees.0), (pb, &trees.1)) } else { ((pb, &trees.1), (pa, &trees.0)) };
                Some((planned(f, goes, takes, &r, if a_goes { 1.0 } else { -1.0 })?, a_goes))
            })
            .collect();
        let small = pa.volume() < pb.volume();
        both.sort_by(|a, b| {
            let near = (a.0.share - b.0.share).abs() < 0.1;
            if near { (b.1 == small).cmp(&(a.1 == small)) } else { b.0.share.total_cmp(&a.0.share) }
        });
        both.into_iter().find_map(|(plan, a_goes)| made(f, (pa, pb), &plan, a_goes))
    })
}

/// The pocket and what goes in it, each a solid that reaches over the cut face.
struct Plan {
    hole: TriMesh,
    plug: TriMesh,
    /// What goes over to the part that goes in, so that the face is level.
    slab: Option<TriMesh>,
    /// The outline of the plug.
    outline: Vec<Vec<DVec2>>,
    skin: TriMesh,
    sunk: Sunk,
    /// How much of the way round the face it follows.
    share: f64,
}

/// A grid over the face, with a number at every spot: positive inside the pocket.
struct Grid {
    o: DVec2,
    cell: f64,
    w: usize,
    h: usize,
    g: Vec<f64>,
}

impl Grid {
    fn at(&self, i: usize) -> DVec2 {
        self.o + DVec2::new((i % self.w) as f64, (i / self.w) as f64) * self.cell
    }
}

/// `into` is which way along the face's normal the pocket goes.
fn planned(f: &CutFace, goes: (&TriMesh, &Bvh), takes: (&TriMesh, &Bvh), r: &Recess, into: f64) -> Option<Plan> {
    let d = r.depth;
    let (lo, hi) = f.outline[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
    let size = hi - lo;
    let cell = (size.x * size.y / SPOTS).sqrt().max(CELL);
    let edges = (SMOOTH / cell).ceil() as usize + 2;
    let (w, h) = ((size.x / cell).ceil() as usize + 1 + edges * 2, (size.y / cell).ceil() as usize + 1 + edges * 2);
    let mut grid = Grid { o: lo - DVec2::splat(cell * edges as f64), cell, w, h, g: vec![] };
    let edge: Vec<f64> = (0..w * h).into_par_iter().map(|i| cap::clearance(grid.at(i), &f.outline)).collect();
    let on: Vec<usize> = (0..w * h).filter(|&i| edge[i] > 0.0).collect();

    // The floor is level, along the plane that fits the face best.
    let plane = level(&on.par_iter().map(|&i| (grid.at(i), f.height(grid.at(i)) * into)).collect::<Vec<_>>())?;
    let level = |p: DVec2| plane.at(p);
    let mut by: Vec<f64> = on.par_iter().map(|&i| f.height(grid.at(i)) * into - level(grid.at(i))).collect();
    by.sort_unstable_by(f64::total_cmp);
    let spot = |k: f64| by[((by.len() - 1) as f64 * k) as usize];
    // How far the face lies off that, and what stands up the most. The floor lies below all of it.
    let (off, top) = ((-spot(1.0 - MOST)).max(spot(MOST)).max(0.0), ROOT - spot(0.0).min(0.0));
    if off > d * LEVEL || top > d * LEVEL * 2.0 || spot(1.0) > off + d - r.gap {
        return None;
    }
    let at = |p: DVec2, z: f64| f.frame.at(p, (level(p) + z) * into);
    let beside = Beside::new(takes.0, takes.1);
    let free = |p: DVec2| goes.1.winding(goes.0, at(p, -off - ROOT)) > 0 && beside.free(&f.frame, plane, into, p, off, d, r.wall);
    let shut: Vec<bool> = (0..w * h).into_par_iter().map(|i| edge[i] > INSET && !free(grid.at(i))).collect();
    // A ray may graze an edge, so a single spot says nothing.
    let sure = |i: usize| shut[i] && [i - 1, i + 1, i - w, i + w, i - w - 1, i - w + 1, i + w - 1, i + w + 1].iter().filter(|&&k| shut[k]).count() > 1;
    let blocked: Vec<DVec2> = on.iter().filter(|&&i| sure(i)).map(|&i| grid.at(i)).collect();
    let (sides, blocked) = straight(&on.iter().map(|&i| grid.at(i)).collect::<Vec<_>>(), blocked, &f.outline, cell);
    let beyond = |p: DVec2| sides.iter().map(|(n, c)| c - p.dot(*n)).fold(f64::INFINITY, f64::min);
    let far = |p: DVec2, l: &[DVec2]| l.iter().map(|q| q.distance_squared(p)).fold(f64::INFINITY, f64::min).sqrt();
    // Round what is in the way the line runs smoothly, or its spots would show in it.
    let clear: Vec<f64> = (0..w * h).into_par_iter().map(|i| if edge[i] > -SMOOTH { far(grid.at(i), &blocked) } else { 0.0 }).collect();
    let open: Vec<DVec2> = (0..w * h).filter(|&i| clear[i] > SMOOTH + cell).map(|i| grid.at(i)).collect();
    grid.g = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let round = if clear[i] > SMOOTH + cell { clear[i] - cell } else { SMOOTH - far(grid.at(i), &open) };
            let edge = (edge[i] - INSET).min(beyond(grid.at(i)));
            if edge > -INSET { round.min(edge) } else { edge }
        })
        .collect();

    // Only what is wide enough to print, in one piece.
    let wide = r.wall.max(0.4) + r.gap;
    let core = largest(&grid, wide)?;
    let g: Vec<f64> = (0..w * h).into_par_iter().map(|i| if grid.g[i] > 0.0 { grid.g[i].min(wide * 2.0 - far(grid.at(i), &core)) } else { grid.g[i] }).collect();
    grid.g = g;
    let hole = outlined(&grid, 0.0, true)?;
    let plug = inner(&hole, r.gap)?;

    let (mut near, mut all) = (0.0, 0.0);
    for l in &f.outline {
        for k in 0..l.len() {
            let (a, b) = (l[k], l[(k + 1) % l.len()]);
            let n = (a.distance(b) / cell).ceil().max(1.0);
            for j in 0..n as usize {
                all += a.distance(b) / n;
                let c = cap::clearance(a.lerp(b, (j as f64 + 0.5) / n), &hole);
                near += if c.abs() < INSET + BESIDE { a.distance(b) / n } else { 0.0 };
            }
        }
    }
    let share = near / all;
    if share < ROUND {
        return None;
    }
    let block = |l: &[Vec<DVec2>], top: f64, low: f64| block(&f.frame, plane, into, l, top, low);
    let deep = off + d;
    // A face that isn't level would leave a thin rim standing round the pocket.
    // Tiny steps in the seam may leave no room for going round it.
    let slab = || [OVER, OVER * 0.3, 0.0].iter().find_map(|by| block(&grown(&f.outline, *by), -top, off));
    let slab = if (top - ROOT).max(spot(1.0)) > EVEN { Some(slab()?.0) } else { None };
    let (plug_block, _) = block(&plug, -off - ROOT, deep - r.gap)?;
    let (hole_block, _) = block(&hole, -top, deep)?;
    let skin = dish(&f.frame, plane, into, &f.outline, &[(off, hole.clone()), (deep, hole.clone())])?;
    let walls: Vec<Band> = hole.iter().map(|l| Band::straight(Line::new(l))).collect();
    let form = Form::new(walls, d, r.gap);
    let sunk = Sunk { first: form.clone(), form, seam: f.outline.clone(), plane, into, top, off, wall: r.wall, dent: None, raw: false };
    Some(Plan { hole: hole_block, plug: plug_block, slab, outline: plug, skin, share, sunk })
}

fn made(f: &CutFace, (pa, pb): (&TriMesh, &TriMesh), p: &Plan, a_goes: bool) -> Option<(CutFace, TriMesh, TriMesh)> {
    let (goes, takes) = if a_goes { (pa, pb) } else { (pb, pa) };
    let bridge = solid::bridge(&f.skin, f.frame.n);
    let grown = swollen;
    let one = std::slice::from_ref;
    let (goes_now, takes_now, fill) = if let Some(slab) = &p.slab {
        let all = solid::combine(slab, one(&p.hole), &[]).ok()?;
        let more = solid::combine(&grown(slab), &[grown(&p.hole)], &[]).ok()?;
        let (left, goes) = rayon::join(
            || solid::combine(takes, &[], &[all]).ok(),
            || {
                let fill = solid::common(takes, &more).ok()?;
                // The bridge comes first: a film between two faces that all but agree goes wrong.
                let more = solid::combine(&solid::common(&fill, slab).ok()?, one(&p.plug), &[]).ok()?;
                let more = solid::combine(&bridge, &[more], &[]).ok()?;
                Some((solid::combine(goes, &[more], &[]).ok()?, fill))
            },
        );
        let (goes, fill) = goes?;
        (goes, left?, fill)
    } else {
        let (goes, takes) = rayon::join(|| solid::combine(goes, one(&p.plug), &[]), || solid::combine(takes, &[], one(&p.hole)));
        (goes.ok()?, takes.ok()?, solid::combine(&bridge, &[grown(&p.hole)], &[]).ok()?)
    };
    let good = |m: &TriMesh| m.health().closed() && m.volume() > 0.0;
    if !good(&goes_now) || !good(&takes_now) || goes_now.volume() <= goes.volume() || takes_now.volume() >= takes.volume() {
        return None;
    }
    let face = CutFace { outline: p.outline.clone(), skin: p.skin.clone(), flat: false, fill: Some(fill), sunk: Some(Arc::new(p.sunk.clone())), ..f.clone() };
    Some(if a_goes { (face, goes_now, takes_now) } else { (face, takes_now, goes_now) })
}

/// The outline of a face, a little larger all round.
fn grown(l: &[Vec<DVec2>], by: f64) -> Vec<Vec<DVec2>> {
    l.iter()
        .enumerate()
        .map(|(k, l)| {
            let mut l = l.clone();
            l.dedup_by(|a, b| a.distance(*b) < 1e-6);
            // Out of the first line, into the others.
            let by = if (cap::signed_area(&l) > 0.0) == (k == 0) { by } else { -by };
            let n = l.len();
            let out = |a: DVec2, b: DVec2| -(b - a).perp().normalize_or_zero();
            (0..n)
                .map(|i| {
                    let (u, v) = (out(l[(i + n - 1) % n], l[i]), out(l[i], l[(i + 1) % n]));
                    l[i] + (u + v) / (1.0 + u.dot(v)).max(0.3) * by
                })
                .collect()
        })
        .collect()
}

/// The plane through spots on a face, as heights.
fn level(l: &[(DVec2, f64)]) -> Option<Plane> {
    let n = l.len() as f64;
    if l.len() < 16 {
        return None;
    }
    let (c, z) = l.iter().fold((DVec2::ZERO, 0.0), |(c, z), p| (c + p.0 / n, z + p.1 / n));
    let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (p, h) in l {
        let (q, h) = (*p - c, h - z);
        (xx, xy, yy, xz, yz) = (xx + q.x * q.x, xy + q.x * q.y, yy + q.y * q.y, xz + q.x * h, yz + q.y * h);
    }
    let det = xx * yy - xy * xy;
    let by = if det > 1e-9 { DVec2::new(xz * yy - yz * xy, yz * xx - xz * xy) / det } else { DVec2::ZERO };
    Some(Plane { z: z - by.dot(c), by })
}

/// The spots deeper inside than `by`, of the largest piece they make.
fn largest(grid: &Grid, by: f64) -> Option<Vec<DVec2>> {
    let (w, g) = (grid.w, &grid.g);
    let (label, n) = crate::mesh::flood(g.len(), |i, next| {
        if g[i] > by {
            // The grid has a margin, so these are all on it.
            [i - 1, i + 1, i - w, i + w].into_iter().filter(|&k| g[k] > by).for_each(next);
        }
    });
    let mut size = vec![0usize; n];
    (0..g.len()).filter(|&i| g[i] > by).for_each(|i| size[label[i] as usize] += 1);
    let best = (0..n).max_by_key(|&k| size[k]).filter(|&k| size[k] > 0)?;
    Some((0..g.len()).filter(|&i| g[i] > by && label[i] as usize == best).map(|i| grid.at(i)).collect())
}

/// The lines where the grid crosses a value: the outline, then the holes in it.
fn outlined(grid: &Grid, by: f64, corners: bool) -> Option<Vec<Vec<DVec2>>> {
    let (w, h) = (grid.w, grid.h);
    // Corners of the line lie on sides of the grid, named after their first spot.
    let mut next: HashMap<usize, usize> = HashMap::new();
    let on = |i: usize| grid.g[i] > by;
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let i = y * w + x;
            let c = [i, i + 1, i + w + 1, i + w];
            let side = [i * 2, (i + 1) * 2 + 1, (i + w) * 2, i * 2 + 1];
            let is = c.map(on);
            // Round the square, the inside on the left: from where the line goes out to where it comes in.
            let outs: Vec<usize> = (0..4).filter(|&k| is[k] && !is[(k + 1) % 4]).collect();
            for k in outs {
                let j = (1..4).map(|j| (k + j) % 4).find(|&j| !is[j] && is[(j + 1) % 4]).unwrap();
                next.insert(side[k], side[j]);
            }
        }
    }
    let place = |s: usize| {
        let (a, b) = (s / 2, if s % 2 == 0 { s / 2 + 1 } else { s / 2 + w });
        let (u, v) = (grid.g[a] - by, grid.g[b] - by);
        grid.at(a).lerp(grid.at(b), (u / (u - v)).clamp(0.02, 0.98))
    };
    let mut loops: Vec<Vec<DVec2>> = Vec::new();
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    for s in starts {
        let (mut l, mut at) = (Vec::new(), s);
        while let Some(n) = next.remove(&at) {
            l.push(place(at));
            at = n;
        }
        let l = plain(&l);
        let l = if corners { sharp(&l, grid.cell) } else { l };
        if l.len() > 2 && cap::signed_area(&l).abs() > grid.cell * grid.cell * 4.0 {
            loops.push(l);
        }
    }
    let k = (0..loops.len()).max_by(|&a, &b| cap::signed_area(&loops[a]).abs().total_cmp(&cap::signed_area(&loops[b]).abs()))?;
    let mut out = vec![loops.swap_remove(k)];
    if cap::signed_area(&out[0]) < 0.0 {
        out[0].reverse();
    }
    for mut l in loops.into_iter().filter(|l| cap::inside(l[0], &out[0])).collect::<Vec<_>>() {
        if cap::signed_area(&l) > 0.0 {
            l.reverse();
        }
        out.push(l);
    }
    Some(out)
}

/// Straight sides that keep the pocket clear of what is in its way, each a direction and how far
/// along it the pocket may go, and what is left that takes too much for one. A straight side looks
/// meant, where a bite round a few spots looks like damage.
fn straight(on: &[DVec2], blocked: Vec<DVec2>, seam: &[Vec<DVec2>], cell: f64) -> (Vec<(DVec2, f64)>, Vec<DVec2>) {
    let key = |p: DVec2| ((p.x / cell).round() as i64, (p.y / cell).round() as i64);
    let place: HashMap<(i64, i64), usize> = blocked.iter().enumerate().map(|(i, p)| (key(*p), i)).collect();
    let (label, n) = crate::mesh::flood(blocked.len(), |i, next| {
        let (x, y) = key(blocked[i]);
        (-2..=2).flat_map(|a| (-2..=2).map(move |b| (x + a, y + b))).filter_map(|k| place.get(&k).copied()).for_each(next);
    });
    let mut bites: Vec<Vec<DVec2>> = vec![vec![]; n];
    blocked.iter().zip(&label).for_each(|(p, l)| bites[*l as usize].push(*p));
    // The largest first: what it takes may hold others.
    bites.sort_by_key(|b| std::cmp::Reverse(b.len()));
    let along = seam[0].iter().zip(seam[0].iter().cycle().skip(1)).filter(|(a, b)| a.distance(**b) > cell * 8.0);
    let ways: Vec<(DVec2, f64)> = along.map(|(a, b)| (-(*b - *a).perp().normalize(), ALONG)).chain((0..72).map(|k| (DVec2::from_angle(k as f64 * std::f64::consts::TAU / 72.0), 1.0))).collect();
    let (mut sides, mut left): (Vec<(DVec2, f64)>, Vec<DVec2>) = (vec![], vec![]);
    let gone = |p: DVec2, sides: &[(DVec2, f64)]| sides.iter().any(|(n, c)| p.dot(*n) > *c);
    for b in bites {
        let b: Vec<DVec2> = b.into_iter().filter(|p| !gone(*p, &sides)).collect();
        if b.is_empty() {
            continue;
        }
        let there: Vec<DVec2> = on.iter().copied().filter(|p| !gone(*p, &sides)).collect();
        let best = ways.par_iter().map(|&(n, by)| {
            let c = b.iter().map(|p| p.dot(n)).fold(f64::INFINITY, f64::min) - cell;
            let size = there.iter().filter(|p| p.dot(n) > c).count();
            // Moving a whole side in a little looks best of all.
            let by = if by < 1.0 && (size as f64) < on.len() as f64 * SLIGHT { by * 0.1 } else { by };
            (size as f64 * by, size, (n, c))
        });
        match best.min_by(|a, b| a.0.total_cmp(&b.0)) {
            Some((_, size, side)) if (size as f64) < on.len() as f64 * GIVES => sides.push(side),
            _ => left.extend(b),
        }
    }
    (sides, left)
}

/// The line with real corners where the grid cut them off.
fn sharp(l: &[DVec2], cell: f64) -> Vec<DVec2> {
    let n = l.len();
    let long = |i: usize| l[i % n].distance(l[(i + 1) % n]) > cell * 3.0;
    let Some(first) = (0..n).find(|&i| long(i)) else { return l.to_vec() };
    let mut out = Vec::new();
    let mut i = first;
    while i < first + n {
        // Side `i` is long; the next long one is `j`, with only short ones between.
        let j = (i + 1..=first + n).find(|&j| long(j)).unwrap();
        let (a, b, c, d) = (l[i % n], l[(i + 1) % n], l[j % n], l[(j + 1) % n]);
        let (u, v) = (b - a, d - c);
        let turn = u.normalize().perp_dot(v.normalize());
        let meet = b + u * ((c - b).perp_dot(v) / u.perp_dot(v));
        if j > i + 1 && turn.abs() > 0.2 && (i + 1..=j).all(|k| l[k % n].distance(meet) < cell * 2.0) {
            out.push(meet);
        } else {
            out.extend((i + 1..=j).map(|k| l[k % n]));
        }
        i = j;
    }
    out
}

/// A closed line without the corners it doesn't need.
fn plain(l: &[DVec2]) -> Vec<DVec2> {
    fn run(l: &[DVec2], out: &mut Vec<DVec2>) {
        let (a, b) = (l[0], l[l.len() - 1]);
        let off = |p: DVec2| {
            let d = b - a;
            p.distance(a + d * ((p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0))
        };
        match (1..l.len() - 1).map(|i| (off(l[i]), i)).max_by(|a, b| a.0.total_cmp(&b.0)) {
            Some((d, i)) if d > STRAIGHT => {
                run(&l[..=i], out);
                run(&l[i..], out);
            }
            _ => out.push(a),
        }
    }
    if l.len() < 4 {
        return l.to_vec();
    }
    // It starts at a corner, the spot furthest from any other.
    let far = |p: DVec2| (0..l.len()).max_by(|&a, &b| l[a].distance_squared(p).total_cmp(&l[b].distance_squared(p))).unwrap();
    let a = far(l[0]);
    let mut l: Vec<DVec2> = [&l[a..], &l[..a]].concat();
    let b = (0..l.len()).max_by(|&i, &j| l[i].distance_squared(l[0]).total_cmp(&l[j].distance_squared(l[0]))).unwrap();
    l.push(l[0]);
    let mut out = Vec::new();
    run(&l[..=b], &mut out);
    run(&l[b..], &mut out);
    out
}
