//! Cutting with a shape: a round, square or six-sided plug pressed into the surface, or a whole
//! other model.
//!
//! What lies inside the shape becomes a part of its own, or goes and leaves a hole. The part lifts
//! straight out, stands off the walls by the gap, and gets its keys on the level floor.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::cut::{CutFace, Pieces};
use crate::mesh::TriMesh;
use crate::plug::offset;
use crate::recess::rims;
use crate::seat::{area, face, into, outline, skins, spots};
use crate::shells::tolerance;
use crate::solid;
use glam::{DVec2, DVec3};

/// Pieces that a cut leaves loose count as parts from this share of the model on.
const PART: f64 = 0.002;
/// Areas of the floor smaller than this share of the largest get no face of their own.
const SLIVER: f64 = 0.02;
/// How far what closes the gap goes into both sides.
const HAIR: f64 = 1e-3;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Figure {
    Round,
    Square,
    Six,
}

/// A shape on the surface, and how far it goes in.
#[derive(Clone, PartialEq, Debug)]
pub struct Stamp {
    pub o: DVec3,
    /// Out of the model.
    pub n: DVec3,
    pub figure: Figure,
    /// Size across, and up and down.
    pub wide: f64,
    pub high: f64,
    /// Turned by this much, in degrees.
    pub turn: f64,
    pub deep: f64,
    /// What is inside stays as a part, or else it goes.
    pub keep: bool,
}

impl Stamp {
    /// Its plane, with the floor's direction as the one keys point in: out of the part.
    pub fn frame(&self) -> Frame {
        // Up on the model is up in the shape.
        let n = self.n.normalize_or(DVec3::Z);
        let up = if n.z.abs() > 0.95 { DVec3::Y } else { DVec3::Z };
        let u = up.cross(n).normalize();
        let (sin, cos) = self.turn.to_radians().sin_cos();
        let v = n.cross(u);
        Frame { o: self.o, u: u * cos + v * sin, v: v * cos - u * sin, n }
    }

    /// Its outline round the middle, counterclockwise seen from outside.
    pub fn outline(&self) -> Vec<DVec2> {
        const ROUND: usize = 96;
        let half = DVec2::new(self.wide, self.high) / 2.0;
        let round = |k: usize, by: f64| (0..k).map(|i| DVec2::from_angle((i as f64 + by) * std::f64::consts::TAU / k as f64)).collect::<Vec<_>>();
        match self.figure {
            Figure::Round => round(ROUND, 0.0).into_iter().map(|p| p * half).collect(),
            Figure::Square => [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)].map(|(x, y)| DVec2::new(x, y) * half).to_vec(),
            // As wide between two flat sides as it says.
            Figure::Six => round(6, 0.5).into_iter().map(|p| p / DVec2::new(3f64.sqrt() / 2.0, 1.0) * half).collect(),
        }
    }

    /// The solid over an outline between two heights over the surface.
    fn block(&self, l: &[DVec2], low: f64, top: f64) -> TriMesh {
        let f = self.frame();
        let ring = |z: f64| l.iter().map(|p| f.at(*p, z)).collect::<Vec<DVec3>>();
        let n = l.len() as u32;
        let ends = cap::fill(&[ring(0.0)], &f, false).t;
        let mut t: Vec<[u32; 3]> = ends.iter().map(|t| [t[0], t[2], t[1]]).chain(ends.iter().map(|t| t.map(|k| k + n))).collect();
        for a in 0..n {
            let b = (a + 1) % n;
            t.extend([[a, b, b + n], [a, b + n, a + n]]);
        }
        let mut m = TriMesh { v: ring(low).into_iter().chain(ring(top)).collect(), t };
        if m.volume() < 0.0 {
            m.flip();
        }
        m
    }
}

/// The parts, and the line where the shape goes through the surface.
pub struct Stamped {
    pub pieces: Pieces,
    pub rings: Vec<Vec<DVec3>>,
    /// It goes all the way through, so there is no floor.
    pub through: bool,
}

const MISSES: &str = "The shape doesn't reach into the model here.";
const ALL: &str = "The shape takes in the whole model. Make it smaller.";
const ODD: &str = "This shape could not be cut here. Move it a little.";

/// The volumes and heights of the shells of a solid.
fn loose(m: &TriMesh, f: &Frame) -> (Vec<u32>, Vec<(f64, f64, f64)>) {
    let (of, n) = m.shells(&m.neighbors());
    let mut l = vec![(0.0, f64::INFINITY, f64::NEG_INFINITY); n];
    for (t, s) in of.iter().enumerate() {
        let (p, l) = (m.tri(t), &mut l[*s as usize]);
        l.0 += p[0].dot(p[1].cross(p[2])) / 6.0;
        p.iter().map(|p| f.height(*p)).for_each(|h| (l.1, l.2) = (l.1.min(h), l.2.max(h)));
    }
    (of, l)
}

/// How far up what stands at the spot goes. An arm in front of the chest is above that.
fn top(m: &TriMesh, f: &Frame) -> f64 {
    let (of, l) = loose(m, f);
    let tree = Bvh::new(m);
    let mut top = tree.nearest(m, f.o).map_or(0.0, |h| l[of[h.tri] as usize].2);
    let mut order: Vec<_> = l.iter().filter(|l| l.0 > 0.0).collect();
    order.sort_by(|a, b| a.1.total_cmp(&b.1));
    for l in order {
        if l.1 <= top + HAIR {
            top = top.max(l.2);
        }
    }
    top
}

/// A solid that a cut may have taken apart, as the parts it is in now.
fn fallen(m: TriMesh, whole: f64) -> Vec<TriMesh> {
    let (of, l) = loose(&m, &Frame::new(DVec3::ZERO, DVec3::Z));
    let big: Vec<usize> = (0..l.len()).filter(|&i| l[i].0 > whole * PART).collect();
    if big.len() < 2 {
        return vec![m];
    }
    // Hollows and crumbs stay with the largest.
    let most = *big.iter().max_by(|a, b| l[**a].0.total_cmp(&l[**b].0)).unwrap();
    let to = |t: usize| if big.contains(&(of[t] as usize)) { of[t] as usize } else { most };
    big.iter().map(|&i| m.subset((0..m.t.len()).filter(|&t| to(t) == i))).collect()
}

fn good(m: &TriMesh) -> bool {
    m.health().closed() && m.volume() > 0.0
}

/// Cuts a shape into a solid. The part stands off its walls and floor by `gap`.
pub fn stamp(m: &TriMesh, s: &Stamp, gap: f64) -> Result<Stamped, String> {
    let f = s.frame();
    let size = m.bounds().size().length();
    let line = s.outline();
    if s.wide.min(s.high) <= gap * 4.0 || s.deep <= gap * 2.0 {
        return Err("This shape is too small.".into());
    }
    let first = solid::common(m, &s.block(&line, -s.deep, size)).map_err(|_| MISSES)?;
    let top = (top(&first, &f) + 0.5).min(size);
    let hole = s.block(&line, -s.deep, top);
    let inside = solid::common(m, &hole).map_err(|_| MISSES)?;
    let whole = m.volume();
    if inside.volume() < whole * 1e-7 {
        return Err(MISSES.into());
    }
    let rest = solid::combine(m, &[], std::slice::from_ref(&hole)).map_err(|_| ALL)?;
    if rest.volume() < whole * PART {
        return Err(ALL.into());
    }
    // What of the outside of the solid inside is floor, wall, or was there before.
    let eps = tolerance(&m.bounds()).max(1e-5);
    let floor = |m: &TriMesh, t: usize| m.normal(t).dot(f.n).abs() > 0.999 && m.tri(t).iter().all(|p| (f.height(*p) + s.deep).abs() < eps);
    let flat = [line.clone()];
    let wall = |m: &TriMesh, t: usize| m.normal(t).dot(f.n).abs() < 1e-3 && m.tri(t).iter().all(|p| cap::clearance(f.to_2d(*p), &flat).abs() < eps * 10.0);
    let show = inside.subset((0..inside.t.len()).filter(|&t| !floor(&inside, t) && !wall(&inside, t)));
    let rings: Vec<Vec<DVec3>> = rims(&show).into_iter().map(|l| l.into_iter().map(|k| show.v[k as usize]).collect()).collect();
    let one = m.shells(&m.neighbors()).1 == 1;
    let rest = if one { fallen(rest, whole) } else { vec![rest] };
    let ground = inside.subset((0..inside.t.len()).filter(|&t| floor(&inside, t)));
    let through = ground.t.is_empty();
    if !s.keep {
        if !rest.iter().all(good) {
            return Err(ODD.into());
        }
        let positive = vec![false; rest.len()];
        return Ok(Stamped { pieces: Pieces { parts: rest, positive, ..Pieces::default() }, rings, through });
    }

    let less = offset(&line, -gap);
    let part = solid::common(m, &s.block(&less, gap - s.deep, top)).map_err(|_| ODD)?;
    let mut parts = vec![part];
    parts.extend(rest);
    if !parts.iter().all(good) {
        return Err(ODD.into());
    }
    // What closes the gap again, a hair into both sides.
    let (room, core) = (s.block(&offset(&line, HAIR), -s.deep - HAIR, top), s.block(&offset(&less, -HAIR), gap - s.deep + HAIR, top + 1.0));
    let mut fill = solid::common(m, &room).and_then(|m| solid::combine(&m, &[], &[core])).ok();
    let mut faces = Vec::new();
    if through {
        // The walls hold it. There is nowhere for a key.
        let skin = inside.subset((0..inside.t.len()).filter(|&t| wall(&inside, t)));
        let b = under(&parts, skin.centroid(0), skin.normal(0));
        let frame = Frame::new(f.o, -f.n);
        let outline = vec![line.iter().map(|p| frame.to_2d(f.at(*p, 0.0))).collect()];
        faces.push(CutFace { frame, outline, skin, a: 0, b, flat: false, keys: false, fill: fill.take(), relief: None, sunk: None });
    } else {
        let mut spots = spots(&ground);
        spots.sort_by(|a, b| area(b).total_cmp(&area(a)));
        let most = spots.first().map_or(0.0, area);
        for skin in spots.into_iter().filter(|s| area(s) > most * SLIVER) {
            let largest = (0..skin.t.len()).max_by(|a, b| skin.cross(*a).length().total_cmp(&skin.cross(*b).length())).unwrap_or(0);
            let b = under(&parts, skin.centroid(largest), -f.n);
            let frame = Frame::new(f.o - f.n * s.deep, -f.n);
            let Some(outline) = outline(&skin, &frame) else { continue };
            faces.push(CutFace { frame, outline, skin, a: 0, b, flat: true, keys: true, fill: fill.take(), relief: None, sunk: None });
        }
    }
    let positive = (0..parts.len()).map(|i| i == 0).collect();
    Ok(Stamped { pieces: Pieces { parts, positive, faces, ..Pieces::default() }, rings, through })
}

/// The part behind a spot of the cut, besides the first.
fn under(parts: &[TriMesh], p: DVec3, way: DVec3) -> usize {
    if parts.len() < 3 {
        return 1;
    }
    let p = p + way * 0.01;
    (1..parts.len()).find(|&i| Bvh::new(&parts[i]).winding(&parts[i], p) > 0).unwrap_or(1)
}

/// Cuts a solid with another one: what is inside it, and the rest. Both sides fit without a gap,
/// as at any other cut.
pub fn cut_by(m: &TriMesh, by: &TriMesh, keep: bool) -> Result<Stamped, String> {
    const APART: &str = "These parts don't run into each other, so there is nothing to cut.";
    let whole = m.volume();
    let inside = solid::common(m, by).map_err(|_| APART)?;
    if inside.volume() < whole * 1e-6 {
        return Err(APART.into());
    }
    let rest = solid::combine(m, &[], std::slice::from_ref(by)).ok().filter(|r| r.volume() > whole * 1e-6).ok_or("The first part lies inside the other one altogether.")?;
    let one = |m: &TriMesh| m.shells(&m.neighbors()).1 == 1;
    let split = |r: TriMesh| if one(m) { fallen(r, whole) } else { vec![r] };
    let rest = split(rest);
    let tree = Bvh::new(by);
    let marks: Vec<Vec<TriMesh>> = rest.iter().map(|r| skins(r, by, &tree, &[])).collect();
    let rings = marks.iter().flatten().flat_map(|s| rims(s).into_iter().map(|l| l.into_iter().map(|k| s.v[k as usize]).collect::<Vec<DVec3>>())).collect();
    let mut parts = if keep { split(inside) } else { vec![] };
    let n = parts.len();
    parts.extend(rest);
    if !parts.iter().all(good) {
        return Err("These parts could not be cut. Move one of them a little.".into());
    }
    let mut faces = Vec::new();
    if keep {
        for (i, l) in marks.into_iter().enumerate().filter(|l| !l.1.is_empty()) {
            // Keys go along one direction for each part.
            let way = into(&l);
            for s in l {
                let largest = (0..s.t.len()).max_by(|a, b| s.cross(*a).length().total_cmp(&s.cross(*b).length())).unwrap_or(0);
                let p = s.centroid(largest) + s.normal(largest) * 0.01;
                let a = (0..n).find(|&k| Bvh::new(&parts[k]).winding(&parts[k], p) > 0).unwrap_or(0);
                faces.extend(face(s, way, n + i, a));
            }
        }
    }
    let positive = (0..parts.len()).map(|i| i < n).collect();
    let through = faces.is_empty();
    Ok(Stamped { pieces: Pieces { parts, positive, faces, ..Pieces::default() }, rings, through })
}
