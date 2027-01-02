//! What is open: parts, their history, and the work done off the interface thread.

use crate::joint::Again;
use crate::several;
use keymaster_core::chips;
use keymaster_core::color::{self, Coat, Ink};
use keymaster_core::cut::{self, Pieces};
use keymaster_core::flatten::{trimmed, Flat};
use keymaster_core::glam::{DAffine3, DVec2, DVec3};
use keymaster_core::inlay::inlay;
use keymaster_core::hinge::{self, Style};
use keymaster_core::joints::{self, Joint, Kind, Settings};
use keymaster_core::layout::{Layout, Body};
use keymaster_core::mesh::{Aabb, TriMesh};
use keymaster_core::origin::Origin;
use keymaster_core::parts::{join_places, Place};
use keymaster_core::recess::{self, recess, recess_at, Recess};
use keymaster_core::repair;
use keymaster_core::seat::{overlap, seat};
use keymaster_core::slide;
use keymaster_core::select::{Pull, Shift, Surface};
use keymaster_core::shape::Contact;
use keymaster_core::solid::Seam;
use keymaster_core::{io, solid};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone)]
pub struct Part {
    pub id: u64,
    pub name: String,
    pub color: usize,
    pub surf: Arc<Surface>,
    /// Colors of its triangles, where it has any.
    pub coat: Option<Arc<Coat>>,
    pub bounds: Aabb,
    /// How far this part stands from its place in the model with the view spread as usual, mm.
    pub spread: DVec3,
    /// The room it takes up, to keep others clear of it.
    pub body: Arc<Body>,
    pub visible: bool,
    /// A loose dowel rather than a piece of the model.
    pub pin: bool,
    /// The keys at this part's faces, to show when looking inside. Already part of the mesh.
    pub keys: Vec<Arc<TriMesh>>,
    /// Cuts this part came from, so it can be combined with the others again.
    pub seams: Vec<Arc<Seam>>,
    /// Where it met other parts when it was cut, so those joints can be changed by hand.
    pub links: Vec<Arc<Link>>,
    /// The joint a loose dowel belongs to.
    pub of: u64,
    /// Joints found on the model it was cut from, and the cuts made since. The Part tool looks
    /// for them again.
    pub places: Vec<Place>,
    /// The model it was cut from, and what a click took there.
    pub origin: Option<Origin>,
}

impl Part {
    pub fn new(name: String, color: usize, m: TriMesh) -> Part {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let bounds = m.bounds();
        let body = Arc::new(Body::new(&m));
        let surf = Arc::new(Surface::new(m));
        // Worked out here, on a background thread, rather than at the first click.
        surf.shells();
        Part {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name,
            color,
            surf,
            coat: None,
            bounds,
            spread: DVec3::ZERO,
            body,
            visible: true,
            pin: false,
            keys: vec![],
            seams: vec![],
            links: vec![],
            of: 0,
            places: vec![],
            origin: None,
        }
    }
    /// A part made from others, with their colors wherever its surface is still theirs.
    pub fn of(from: &[&Part], name: String, color: usize, m: TriMesh) -> Part {
        let (m, coat) = color::carried(&coats(from), m);
        Part { coat: coat.map(Arc::new), ..Part::new(name, color, m) }
    }
    pub fn mesh(&self) -> &TriMesh {
        &self.surf.m
    }
}

fn coats<'a>(from: &[&'a Part]) -> Vec<(&'a Surface, Option<&'a Coat>)> {
    from.iter().map(|p| (&*p.surf, p.coat.as_deref())).collect()
}

/// One joint between two parts, and what of theirs belongs to it.
pub struct Link {
    pub contact: Contact,
    pub seam: Arc<Seam>,
    /// Its keys, as the parts list them.
    pub keys: Vec<Arc<TriMesh>>,
    /// The line it was cut along.
    pub rings: Arc<Vec<Vec<DVec3>>>,
}

impl Link {
    /// The plane it was cut at, unless it was cut along paint.
    pub fn plane(&self) -> Option<(DVec3, DVec3)> {
        let f = &self.contact.face.frame;
        let near = |r: &&Vec<DVec3>| r.iter().map(|p| p.distance(f.o)).fold(f64::INFINITY, f64::min);
        let ring = self.rings.iter().min_by(|a, b| near(a).total_cmp(&near(b)));
        ring.is_none_or(|r| r.iter().all(|p| f.height(*p).abs() < 0.01)).then_some((f.o, f.n))
    }

    /// The lines it was cut along, or for one of several cuts in a row the outline of its face.
    pub fn line(&self) -> Vec<Vec<DVec3>> {
        if self.rings.is_empty() { self.contact.face.seam() } else { self.rings.to_vec() }
    }

    fn reach(&self) -> (DVec2, DVec2) {
        self.contact.face.outline[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)))
    }

    /// The longer side of its face.
    pub fn size(&self) -> f64 {
        let (lo, hi) = self.reach();
        (hi - lo).max_element()
    }

    pub fn middle(&self) -> DVec3 {
        let (lo, hi) = self.reach();
        self.contact.face.frame.at((lo + hi) / 2.0, 0.0)
    }
}

pub fn bounds<'a>(parts: impl IntoIterator<Item = &'a Part>) -> Aabb {
    parts.into_iter().fold(Aabb::EMPTY, |b, p| b.union(p.bounds))
}

/// The parts that stay as they are while one is changed.
#[derive(Clone, Default)]
pub struct Beside {
    parts: Vec<(Arc<Body>, DVec3)>,
    /// All parts where they belong, the changed one too.
    all: Option<Aabb>,
}

impl Beside {
    /// Everything but the parts with these ids.
    pub fn new(parts: &[Part], but: &[u64]) -> Beside {
        let others = parts.iter().filter(|p| !but.contains(&p.id));
        Beside { parts: others.map(|p| (p.body.clone(), p.spread)).collect(), all: Some(bounds(parts)) }
    }

    fn layout(&self, own: Aabb) -> Layout {
        let mut l = Layout::new(own.union(self.all.unwrap_or(own)).size().max_element());
        self.parts.iter().for_each(|(s, by)| l.stand(s, *by));
        l
    }
}

/// Hands each key to the part it sits in or nearest to.
fn share_keys(keys: &[Arc<TriMesh>], parts: &mut [Part]) {
    for k in keys {
        let c = k.bounds().center();
        let far = |p: &Part| match p.surf.tree.winding(p.mesh(), c) {
            0 => p.surf.tree.nearest(p.mesh(), c).map_or(f64::INFINITY, |h| h.p.distance(c)),
            _ => 0.0,
        };
        if let Some(p) = parts.iter_mut().filter(|p| !p.pin).min_by(|a, b| far(a).total_cmp(&far(b))) {
            p.keys.push(k.clone());
        }
    }
}

/// What to cut, ready for the preview.
#[derive(Clone)]
pub enum Spec {
    Plane {
        o: DVec3,
        n: DVec3,
        /// Only the cross sections nearest these points, or everything when there are none.
        only: Vec<DVec3>,
    },
    /// The flat cut at a joint `parts` found, and all the part takes off there.
    Joint {
        o: DVec3,
        n: DVec3,
        only: Vec<DVec3>,
        mask: Arc<Vec<bool>>,
        smooth: usize,
    },
    Painted {
        mask: Arc<Vec<bool>>,
        smooth: usize,
        flat: bool,
        /// Where the seam is moved to.
        shift: Shift,
    },
    /// Along a line that is known already, where this is zero.
    Line(Arc<Vec<f64>>),
    /// A shape pressed into the surface.
    Stamp(keymaster_core::stamp::Stamp),
}

const PATCH: &str = "Only a flat patch is painted. Paint the sides too, or take the whole part.";

const TIP: &str = "This cut only takes off a tip too small to print. Move it further into the part.";

/// A checked cut, waiting for the person to press Cut.
pub struct Plan {
    pub surf: Arc<Surface>,
    pub pieces: Pieces,
    pub joints: Vec<Joint>,
    pub settings: Settings,
    /// The joints are where the person put them.
    pub by_hand: bool,
    /// How each joint that moves turns out. Empty where that isn't known.
    pub reach: Vec<hinge::Reach>,
    /// Room for small keys, measured while one is dragged.
    pub room: joints::Measured,
    pub rings: Vec<Vec<DVec3>>,
    /// Average thickness of a painted piece that is only the surface peeled off.
    pub peel: Option<f64>,
    /// How far a part whose surface alone is painted goes into the model, to be solid.
    pub sunk: Option<f64>,
    /// Spots the paint missed that come off too.
    pub filled: usize,
    /// Thickness of a layer the cut leaves that is too thin to print.
    pub layer: Option<f64>,
    /// Some of the paint is no more than patches and isn't cut off.
    pub stray: bool,
    /// The triangles of those patches, as far as they are known.
    pub left: Vec<usize>,
    /// How the parts come apart.
    pub fit: Fit,
    /// Where the cut doesn't run along the edge of the paint itself.
    pub edge: Edge,
    /// What of the paint stays on the model, so that the rest comes off in one piece.
    pub stays: Option<TriMesh>,
    /// Where a part gets stuck.
    pub caught: Vec<DVec3>,
    /// How far each piece moves away from where the part stands, to be clear of everything else.
    pub apart: Vec<DVec3>,
    /// Colors of the pieces, where the part has any.
    pub inks: Vec<Vec<Ink>>,
}

/// Whether the parts of a cut can be slid apart, and what it took.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Slides,
    /// The painted part comes off in two, as it would get stuck in one.
    InTwo,
    /// A small bit of the paint stays on the body, or it would hook behind something.
    BitStays,
    Stuck,
}

impl Plan {
    /// Puts joints that move where the person had them.
    fn wish(&mut self, l: &[Joint], by: f64) {
        let faces = &self.pieces.faces;
        if l.iter().any(|j| j.face >= faces.len()) {
            return;
        }
        let s = &self.surf;
        self.joints = if by == 0.0 { joints::again(&s.m, &s.tree, faces, l, &self.settings) } else { hinge::turned(&s.m, &s.tree, faces, l, by, &self.settings) };
        self.reach = hinge::reach(&self.pieces, &self.joints, &self.settings);
        self.by_hand = true;
    }

    /// Finds where the pieces go when they are shown apart. The largest stays, or of a cut round
    /// something that was `picked` the largest of the rest: what was picked is what comes off, also
    /// when it is more than half of the model.
    pub fn lay_out(&mut self, from: DVec3, beside: &Beside, picked: bool) {
        let shapes: Vec<Body> = self.pieces.parts.iter().map(Body::new).collect();
        let size: Vec<f64> = self.pieces.parts.iter().map(|m| m.volume()).collect();
        let stays = (0..size.len()).filter(|&i| picked && !self.pieces.positive[i]).max_by(|&a, &b| size[a].total_cmp(&size[b]));
        let list: Vec<(&Body, f64, DVec3)> = shapes.iter().enumerate().map(|(i, s)| (s, if Some(i) == stays { f64::INFINITY } else { size[i] }, way_out(&self.pieces, i))).collect();
        self.apart = beside.layout(self.surf.m.bounds()).split(&list, from).into_iter().map(|by| by - from).collect();
    }

    /// Pairs of parts that get no key: those that are too small for one where they meet, and those
    /// that fit into each other, which lines them up already.
    pub fn unkeyed(&self) -> (usize, usize) {
        let faces = &self.pieces.faces;
        let mut out = (0, 0);
        for (i, f) in faces.iter().enumerate() {
            let known = faces[..i].iter().any(|g| joints::same_parts(f, g));
            if known || self.joints.iter().any(|j| j.problem.is_none() && joints::same_parts(&faces[j.face], f)) {
                continue;
            }
            if faces.iter().any(|g| g.keys && joints::same_parts(f, g)) {
                out.0 += 1;
            } else {
                out.1 += 1;
            }
        }
        out
    }
}

/// Triangles a painted cut takes otherwise than painted, with how far inside each corner is, from
/// -1 to 1. The seam crosses where that is zero.
pub type Edge = Vec<(usize, [f32; 3])>;

/// Compares a cut with the paint, from the triangles it runs over outward.
fn edge(s: &Surface, mask: &[bool], field: &[f64], crossed: Vec<usize>) -> Edge {
    let at = |t: usize| s.m.t[t].map(|k| field[k as usize]);
    let least = s.m.bounds().size().length() * 1e-9;
    let mut seen: HashSet<usize> = crossed.into_iter().collect();
    let mut todo: Vec<usize> = seen.iter().copied().collect();
    todo.sort_unstable();
    let mut out = Vec::new();
    while let Some(t) = todo.pop() {
        let f = at(t);
        let most = f.iter().fold(0.0, |a: f64, x| a.max(x.abs()));
        // On the edge of the paint a corner is zero up to rounding.
        let sides = f.map(|x| if x.abs() < (most * 1e-6).max(least) { 0.0 } else { x.signum() });
        let (inside, outside) = (sides.contains(&1.0), sides.contains(&-1.0));
        if inside && outside {
            out.push((t, f.map(|x| (x / most) as f32)));
        } else if !inside && !outside {
            // Every corner lies on the seam, so it is as painted.
            continue;
        } else if inside != mask[t] {
            out.push((t, [if inside { 1.0 } else { -1.0 }; 3]));
        } else {
            continue;
        }
        todo.extend(s.nb[t].iter().map(|n| *n as usize).filter(|n| *n < mask.len() && seen.insert(*n)));
    }
    out
}

/// How rough a cut face may be at its worst spot (`cap::worst_spot`) before a flat one is tried.
/// Clean faces with a few folds reach about 12, crumpled ones with spikes start at about 20.
const CRUMPLED: f64 = 16.0;

fn roughest(p: &Plan) -> f64 {
    p.pieces.faces.iter().filter(|f| f.a != f.b && !f.flat).map(|f| keymaster_core::cap::worst_spot(&f.skin)).fold(0.0, f64::max)
}

/// The plan for a cut. Paint whose edge wanders over corners and slots can only get a crumpled
/// face with spikes on both parts. A flat cut through the same seam is taken then, where it takes
/// off about as much, and the view shows where it leaves the paint.
pub fn plan(s: &Arc<Surface>, spec: &Spec, k: &Settings) -> Result<Plan, String> {
    if let (Kind::Moving, Spec::Painted { mask, smooth, shift, .. }) = (k.kind, spec) {
        // Parts only turn and bend against each other where the cut is flat.
        return planned(s, &Spec::Painted { mask: mask.clone(), smooth: *smooth, flat: true, shift: shift.clone() }, k);
    }
    if let Spec::Stamp(by) = spec {
        return crate::shape::plan(s, by, k);
    }
    if let Spec::Joint { o, n, only, mask, smooth } = spec {
        return at_joint(s, Spec::Plane { o: *o, n: *n, only: only.clone() }, (mask, *smooth), k);
    }
    plan_under(s, spec, k, CRUMPLED)
}

fn plan_under(s: &Arc<Surface>, spec: &Spec, k: &Settings, crumpled: f64) -> Result<Plan, String> {
    let as_painted = planned(s, spec, k)?;
    let Spec::Painted { mask, smooth, flat: false, shift } = spec else { return Ok(as_painted) };
    // What was dragged by hand stays where it was put.
    if as_painted.peel.is_some() || !shift.pulls.is_empty() || roughest(&as_painted) < crumpled {
        return Ok(as_painted);
    }
    let level = Spec::Painted { mask: mask.clone(), smooth: *smooth, flat: true, shift: shift.clone() };
    let least = |p: &Plan| p.pieces.parts.iter().map(|m| m.volume()).fold(f64::INFINITY, f64::min);
    match plan_area(s, &level, k, true) {
        Ok(p) if works(&p) && p.pieces.parts.len() == as_painted.pieces.parts.len() && (0.4..2.5).contains(&(least(&p) / least(&as_painted).max(1e-9))) => Ok(p),
        _ => Ok(as_painted),
    }
}

fn planned(s: &Arc<Surface>, spec: &Spec, k: &Settings) -> Result<Plan, String> {
    let all = plan_area(s, spec, k, true);
    if matches!(&all, Ok(p) if works(p)) {
        return all.map(|p| match spec {
            Spec::Painted { mask, .. } if p.stray => Plan { left: several::left_on(s, mask, &p.pieces), ..p },
            _ => p,
        });
    }
    // Along a way the person picked it is all or nothing, and what catches is shown.
    if k.way.is_some() && matches!(&all, Ok(p) if p.peel.is_none() && p.layer.is_none()) {
        return all;
    }
    // Areas that don't work out together may each by itself, and a patch painted elsewhere by
    // accident shouldn't stand in the way of the rest.
    let all = several::one_by_one(s, spec, k, all.as_ref().ok()).unwrap_or(all);
    if matches!(&all, Ok(p) if p.peel.is_none()) {
        return all;
    }
    solved(s, spec, k).map_or(all, Ok)
}

/// A flat cut can run through the short stub of an arm that stands on a flat side, where nothing is
/// beside it to sink into. The fold at the end of the arm is the better place then, if the part gets
/// a pocket there. Only a fold that is level itself will do: one that runs over steps and corners
/// gives a face with ledges and slivers, far worse than a flat one without a pocket.
fn at_joint(s: &Arc<Surface>, flat: Spec, (mask, smooth): (&Arc<Vec<bool>>, usize), k: &Settings) -> Result<Plan, String> {
    /// How much larger or smaller the part may come out.
    const ALIKE: f64 = 0.8;
    /// How far the fold may leave its level, against its size. Folds round a limb on a flat side
    /// stay within 0.03, ones over steps reach 0.2.
    const LEVEL: f64 = 0.04;
    let sunk = |p: &Plan| p.pieces.faces.iter().any(|f| f.fill.is_some());
    let least = |p: &Plan| p.pieces.parts.iter().map(|m| m.volume()).fold(f64::INFINITY, f64::min);
    let flat = plan(s, &flat, k)?;
    if k.recess == 0.0 || sunk(&flat) || flat.pieces.parts.len() != 2 {
        return Ok(flat);
    }
    // Blocks that run through each other can take minutes to fit, so those keep the flat cut.
    if cut::cut_painted(s, &s.seam_moved(mask, smooth, 0.0)).map_or(true, |(p, r)| overlap(&p) || r.iter().any(|r| unlevel(&r.p) > LEVEL)) {
        return Ok(flat);
    }
    let fold = Spec::Painted { mask: mask.clone(), smooth, flat: false, shift: Shift::default() };
    let good = |p: &Plan| works(p) && sunk(p) && p.fit == Fit::Slides && p.pieces.parts.len() == 2 && (ALIKE..1.0 / ALIKE).contains(&(least(p) / least(&flat)));
    Ok(match plan_area(s, &fold, &Settings { two: false, way: None, ..k.clone() }, false) {
        Ok(p) if good(&p) => Plan { edge: vec![], left: vec![], settings: k.clone(), ..p },
        _ => flat,
    })
}

/// How far a closed line leaves its level, against its size.
fn unlevel(line: &[DVec3]) -> f64 {
    let n = keymaster_core::cap::loop_normal(line).normalize_or(DVec3::Z);
    let size = line.iter().fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |a, p| (a.0.min(*p), a.1.max(*p)));
    let (lo, hi) = line.iter().map(|p| p.dot(n)).fold((f64::INFINITY, f64::NEG_INFINITY), |a, h| (a.0.min(h), a.1.max(h)));
    (hi - lo) / (size.1 - size.0).length().max(1e-9)
}

/// What is painted can't come off as it is, so this works out what was meant: spots that were
/// missed come off too, and what is only a surface goes into the model until it is a solid part.
fn solved(s: &Arc<Surface>, spec: &Spec, k: &Settings) -> Option<Plan> {
    /// Widest gap that is taken for a slip, as a share of the model. Larger ones are up to the
    /// person, who sees them in red.
    const SLIP: f64 = 0.01;
    let Spec::Painted { mask, smooth, flat, shift } = spec else { return None };
    if !mask.contains(&true) || !mask.contains(&false) {
        return None;
    }
    let missed = s.gaps(mask, s.m.bounds().size().length() * SLIP, true);
    let mut full = mask.to_vec();
    missed.iter().for_each(|&t| full[t] = true);
    let full = Spec::Painted { mask: Arc::new(full), smooth: *smooth, flat: *flat, shift: shift.clone() };
    // Finding a way for the parts to slide can take long, so first a look at whether it is any use.
    let quick = Settings { slide: false, recess: 0.0, ..k.clone() };
    let whole = (!missed.is_empty() && plan_all(s, &full, &quick, false, false).is_ok_and(|p| works(&p))).then(|| plan_area(s, &full, k, true).ok().filter(works)).flatten();
    let mut p = whole.or_else(|| {
        let on = |spec: &Spec| plan_all(s, spec, k, false, true).ok().filter(|p| p.sunk.is_some() && works(p));
        // A calmer edge finds room where one with teeth has none.
        on(&full).or_else(|| on(&Spec::Painted { mask: mask.clone(), smooth: (*smooth).max(PLAIN), flat: false, shift: shift.clone() }))
    })?;
    // The view shows them as painted.
    p.filled = s.spots(&missed);
    let known: HashSet<usize> = p.edge.iter().map(|e| e.0).collect();
    p.edge.extend(missed.into_iter().filter(|t| !known.contains(t)).map(|t| (t, [1.0; 3])));
    Some(p)
}

/// As smooth as seams are unless the person chooses otherwise.
const PLAIN: usize = 14;

/// Whether all of a cut comes off as parts worth having.
pub(crate) fn works(p: &Plan) -> bool {
    solid(p) && p.fit != Fit::Stuck
}

/// The same, though they may hook into each other.
pub(crate) fn solid(p: &Plan) -> bool {
    p.peel.is_none() && !dabbed(&p.pieces)
}

/// The plan for what is painted. A seam that has to keep to every corner of the paint can make a
/// part hook in or fall into thin pieces. Where a smoother one doesn't, that is taken, and the view
/// shows where it leaves the paint. `split` also looks for a way to divide a part that would get
/// stuck, which can take many seconds.
pub(crate) fn plan_area(s: &Arc<Surface>, spec: &Spec, k: &Settings, split: bool) -> Result<Plan, String> {
    /// As smooth as seams are unless the person chooses otherwise.
    const PLAIN: usize = 14;
    let exact = plan_all(s, spec, k, split, false);
    match spec {
        Spec::Painted { mask, smooth: 0 | 1, flat: false, shift } if !matches!(&exact, Ok(p) if works(p)) => {
            let spec = Spec::Painted { mask: mask.clone(), smooth: PLAIN, flat: false, shift: shift.clone() };
            plan_all(s, &spec, k, split, false).ok().filter(works).map_or(exact, Ok)
        }
        _ => exact,
    }
}

/// Whether something else than the main part would come off that is only a dab of paint.
fn dabbed(p: &Pieces) -> bool {
    dabs(p).contains(&true)
}

/// Those pieces: hardly more surface outside than their cut face has.
fn dabs(p: &Pieces) -> Vec<bool> {
    let most = p.parts.iter().zip(&p.positive).filter(|x| *x.1).map(|x| x.0.volume()).fold(0.0, f64::max);
    let dab = |i: usize| {
        let cut = cut_area(p, i);
        cut > 0.0 && area(&p.parts[i]) - cut < cut * 1.2
    };
    (0..p.parts.len()).map(|i| p.positive[i] && p.parts[i].volume() < most * 0.1 && dab(i)).collect()
}

/// Which pieces are no parts worth having, however the rest of the paint is cut.
pub(crate) fn worthless(p: &Pieces, thinnest: f64) -> Vec<bool> {
    skins(p, thinnest).into_iter().zip(dabs(p)).map(|(skin, dab)| skin.is_some() || dab).collect()
}

fn area(m: &TriMesh) -> f64 {
    (0..m.t.len()).map(|t| m.cross(t).length() / 2.0).sum()
}

/// How much of a piece is cut faces.
fn cut_area(p: &Pieces, i: usize) -> f64 {
    p.faces.iter().filter(|f| f.a == i || f.b == i).map(|f| area(&f.skin)).sum()
}

/// With `sink`, what is only a surface goes into the model.
fn plan_all(s: &Arc<Surface>, spec: &Spec, k: &Settings, split: bool, sink: bool) -> Result<Plan, String> {
    if let Spec::Painted { mask, smooth, flat, shift } = spec {
        let own = s.without_slivers(mask, k.thinnest * SLIVER).unwrap_or_else(|| mask.to_vec());
        let (on, mask, from) = ground(s, &own, *smooth);
        let spec = Spec::Painted { mask: Arc::new(mask), smooth: *smooth, flat: *flat, shift: shift.clone() };
        let (p, field, mut crossed) = plan_on(&on, &spec, k, split, sink)?;
        if let Some(from) = from {
            crossed.iter_mut().for_each(|t| *t = from[*t] as usize);
        }
        // What only peels off a skin isn't cut, so the paint stays as it is.
        let edge = if p.peel.is_none() { edge(s, &own, &field, crossed) } else { vec![] };
        return Ok(Plan { surf: s.clone(), edge, ..p });
    }
    plan_on(s, spec, k, split, sink).map(|p| p.0)
}

/// Slivers narrower than this, against the thinnest wall, can't be seen or painted on purpose.
const SLIVER: f64 = 0.1;

/// A seam that is being dragged: what it takes to follow the pointer quickly.
pub struct Dragged {
    on: Arc<Surface>,
    field: Vec<f64>,
    /// How far everything is from the seam.
    far: HashMap<u32, f64>,
}

impl Dragged {
    /// `wide` is the furthest it can be dragged.
    pub fn new(s: &Arc<Surface>, mask: &[bool], smooth: usize, shift: &Shift, thinnest: f64, wide: f64) -> Dragged {
        let own = s.without_slivers(mask, thinnest * SLIVER).unwrap_or_else(|| mask.to_vec());
        let (on, mask, _) = ground(s, &own, smooth);
        let field = on.seam_moved(&mask, smooth, shift);
        let far = on.away(&field, wide);
        Dragged { on, field, far }
    }

    pub fn rings(&self) -> Vec<Vec<DVec3>> {
        cut::rings(&self.on.m, &self.on.nb, &self.field).into_iter().map(|r| r.p).collect()
    }

    /// The seam once it runs through this spot, and the pull that takes it there.
    pub fn to(&self, at: DVec3, reach: f64) -> Option<(Pull, Vec<Vec<DVec3>>)> {
        let pull = self.on.pull_to(&self.far, at, reach)?;
        let mut f = self.field.clone();
        self.on.pull(&mut f, &self.far, &pull);
        let rings = cut::rings(&self.on.m, &self.on.nb, &f);
        Some((pull, rings.into_iter().map(|r| r.p).collect()))
    }
}

/// Paint as a seam is worked out from, on a surface that may be finer than the one painted on.
fn ground(s: &Arc<Surface>, own: &[bool], smooth: usize) -> (Arc<Surface>, Vec<bool>, Option<Vec<u32>>) {
    let mut mask = own.to_vec();
    let (on, from) = s.held(&mut mask, smooth < 2).map_or((s.clone(), None), |(on, from)| (Arc::new(on), Some(from)));
    (on, mask, from)
}

/// The plan, the field it cuts along and the triangles it runs over.
pub fn plan_on(s: &Arc<Surface>, spec: &Spec, k: &Settings, split: bool, sink: bool) -> Result<(Plan, Vec<f64>, Vec<usize>), String> {
    // A plane through one spot of a seam.
    let through = |r: &cut::Ring, o: DVec3, n: DVec3| (cut::plane_field(&s.m, o, n), Some((o, n, vec![r.p[0]])));
    let run = |field: Vec<f64>, only: Option<(DVec3, DVec3, Vec<DVec3>)>, flat: bool| {
        let rings = cut::rings(&s.m, &s.nb, &field);
        let chosen: Option<Vec<usize>> = only.as_ref().map(|(o, n, p)| cut::rings_near(&s.m, &rings, *o, *n, p));
        let reach = match (only, spec) {
            (Some(_), _) => cut::Reach::Here,
            (None, Spec::Painted { .. }) => cut::Reach::Painted,
            _ => cut::Reach::Everywhere,
        };
        let pieces = cut::cut_shells(&s.m, &s.nb, s.shells(), &field, chosen.as_deref(), flat, reach)?;
        let shown = match chosen {
            Some(c) => c.iter().map(|&i| rings[i].clone()).collect(),
            None => rings,
        };
        Ok((pieces, shown, field))
    };
    // A patch hardly deeper than its paint stays with its surroundings, which the person should know.
    let stray = std::cell::Cell::new(false);
    let fit = std::cell::Cell::new(Fit::Slides);
    let stays = std::cell::RefCell::new(None::<slide::Stays>);
    let along = |f: Vec<f64>| {
        cut::cut_painted(s, &f).map(|(p, r)| {
            stray.set(seams(&cut::rings(&s.m, &s.nb, &f)).len() > seams(&r).len());
            if let (Spec::Line(_), true) = (spec, k.slide) {
                let c = slide::loosened(s, &f, p, r);
                fit.set(if c.stuck.is_empty() { Fit::Slides } else { Fit::Stuck });
                return (c.pieces, c.rings, f);
            }
            let Spec::Painted { mask, smooth, shift, .. } = spec else { return (p, r, f) };
            if sink || !k.slide || peeled(&p, k.thinnest).is_some() {
                return (p, r, f);
            }
            if let Some(d) = k.way {
                let c = slide::one_way(s, &f, p, r, d);
                fit.set(if !c.stuck.is_empty() { Fit::Stuck } else if c.stays.is_some() { Fit::BitStays } else { Fit::Slides });
                stays.replace(c.stays);
                return (c.pieces, c.rings, f);
            }
            let c = slide::loosened(s, &f, p, r);
            if c.stuck.is_empty() {
                return (c.pieces, c.rings, f);
            }
            let seam = slide::Seam { rounds: *smooth, shift: shift.clone() };
            // One part stays one part, unless the person wants two.
            let one = || {
                let c = slide::eased(s, &f, &c)?;
                stays.replace(c.stays.clone());
                fit.set(Fit::BitStays);
                Some(c)
            };
            if let Some(c) = if split && !k.two { one() } else { None } {
                return (c.pieces, c.rings, f);
            }
            match (split && !slide::ragged(&c.rings)).then(|| slide::divided(s, mask, &c, &seam, k.two)).flatten() {
                Some(d) => {
                    fit.set(if d.less.is_some() { Fit::BitStays } else { Fit::InTwo });
                    let f = d.less.map_or(f, |mask| s.seam_moved(&mask, *smooth, shift));
                    (d.pieces, d.rings, f)
                }
                None => {
                    let c = if k.two { one() } else { None }.unwrap_or_else(|| {
                        fit.set(Fit::Stuck);
                        c
                    });
                    (c.pieces, c.rings, f)
                }
            }
        })
    };
    let done = match spec {
        // A flat cut all the way through leaves tips too small to print on their neighbor.
        Spec::Plane { o, n, only } if only.is_empty() => {
            let reach = (k.thinnest * 3.0).max(1.5);
            match cut::but_tips(s, *o, *n, 8.0 * reach.powi(3), reach) {
                Ok(Some((p, rings))) => Ok((p, rings, cut::plane_field(&s.m, *o, *n))),
                Ok(None) => return Err(TIP.into()),
                Err(e) => Err(e),
            }
        }
        Spec::Plane { o, n, only } | Spec::Joint { o, n, only, .. } => run(cut::plane_field(&s.m, *o, *n), Some((*o, *n, only.clone())), true),
        Spec::Line(f) => along(f.to_vec()),
        // Has a plan of its own.
        Spec::Stamp(_) => Err(cut::CutError::NoWay),
        Spec::Painted { mask, smooth, flat, shift } => {
            let f = s.seam_moved(mask, *smooth, shift);
            let rings = cut::rings(&s.m, &s.nb, &f);
            // Whole shells painted leave no seam to lay a plane through.
            match rings.first() {
                Some(r) if *flat => {
                    let c = r.p.iter().sum::<DVec3>() / r.p.len() as f64;
                    let (f, only) = through(r, c, -keymaster_core::cap::loop_normal(&r.p).normalize_or(DVec3::Z));
                    run(f, only, true)
                }
                // A seam that is all but flat gets a flat face, which fits and glues best, unless it
                // has to stay right on the edge of the paint.
                Some(r) => {
                    let level = (*smooth > 1 && shift.pulls.is_empty() && seams(&rings).len() == 1).then(|| keymaster_core::parts::level(s, &r.p, mask)).flatten();
                    let flat = level.and_then(|(o, n)| {
                        let (f, only) = through(r, o, n);
                        run(f, only, true).ok()
                    });
                    let long = |l: &[DVec3]| (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum::<f64>();
                    let same = |p: &(Pieces, Vec<cut::Ring>, Vec<f64>)| {
                        let [a, b] = [p.1.iter().map(|l| long(&l.p)).sum::<f64>(), long(&r.p)];
                        p.0.parts.len() == 2 && a < b * 1.25 && a > b * 0.75
                    };
                    match flat.filter(same).filter(|p| k.way.is_none() || slides(&p.0, k.way)) {
                        Some(p) => Ok(p),
                        None => along(f),
                    }
                }
                None => along(f),
            }
        }
    };
    let (mut pieces, rings, field) = done.map_err(|e| match (e, spec) {
        (cut::CutError::Misses, Spec::Painted { mask, .. }) if mask.contains(&true) => PATCH.into(),
        (cut::CutError::Misses, Spec::Painted { .. }) => "Paint the area you want to cut off.".into(),
        (cut::CutError::StillJoined, Spec::Painted { .. }) => "The paint doesn't go all the way round yet. Paint the sides you missed, or take the whole part.".into(),
        _ => e.to_string(),
    })?;
    let total: f64 = s.m.volume();
    let sunk = if sink { Some(sunk(&mut pieces, s, k).ok_or(PATCH)?) } else { None };
    if pieces.parts.iter().any(|p| p.volume() < total * 1e-7) {
        return Err(if matches!(spec, Spec::Plane { .. }) { TIP } else { PATCH }.into());
    }
    let free = matches!(spec, Spec::Painted { .. } | Spec::Line(_));
    let peel = if free { peeled(&pieces, k.thinnest) } else { None };
    let mut fit = fit.get();
    // The walls beside what stays run along its surface, which is no layer left on its own.
    let whole: Vec<cut::CutFace> = pieces.faces.iter().filter(|f| f.keys || fit != Fit::BitStays).cloned().collect();
    let layer = keymaster_core::thin::layer(&s.m, &s.tree, &whole, k.thinnest);
    if peel.is_none() {
        seat(&mut pieces);
        if k.slide && free {
            slide::aligned(&mut pieces, k.way);
        }
        if k.recess > 0.0 && sunk.is_none() {
            // Small models get a shallower one.
            let depth = k.recess.min(s.m.bounds().size().max_element() * 0.02 * recess::larger(k.recess));
            let was = (k.slide && fit != Fit::Stuck).then(|| pieces.clone());
            let by = Recess { depth, gap: k.gap, wall: k.wall };
            recess(&mut pieces, &s.m, &s.tree, &by);
            // A wall must not hold the part it is there for. Then each face is tried by itself.
            if let Some(was) = was.filter(|_| pieces.faces.iter().any(|f| f.fill.is_some()) && !slides(&pieces, k.way)) {
                if slides(&was, k.way) {
                    let many = was.faces.len() > 1;
                    pieces = was;
                    for i in (0..pieces.faces.len()).filter(|_| many) {
                        let mut next = pieces.clone();
                        if recess_at(&mut next, i, &s.m, &s.tree, &by) && slides(&next, k.way) {
                            pieces = next;
                        }
                    }
                }
            }
        }
        if k.slide && free && matches!(fit, Fit::Slides | Fit::Stuck) {
            fit = if slides(&pieces, k.way) { Fit::Slides } else { Fit::Stuck };
        }
    }
    // Nobody wants keys on a skin.
    let joints = if peel.is_some() { vec![] } else { joints::place(&s.m, &s.tree, &pieces.faces, k) };
    // The parts may have been cut on surfaces of their own, so the lines are looked up on this one.
    let crossed = match fit {
        Fit::InTwo | Fit::BitStays => cut::rings(&s.m, &s.nb, &field).iter().flat_map(|r| r.crossed()).collect(),
        _ => rings.iter().flat_map(|r| r.crossed()).collect(),
    };
    let mut rings: Vec<Vec<DVec3>> = rings.into_iter().map(|r| r.p).collect();
    let stays = stays.take().map(|s| {
        rings = s.line;
        s.bits
    });
    // A bit that stays is only worth its name if the part comes off then. On piles of blocks that
    // run through each other it may still catch, and the person has to know.
    let fit = if fit == Fit::BitStays && k.slide && !slides(&pieces, k.way) { Fit::Stuck } else { fit };
    let caught = if fit == Fit::Stuck { slide::off(&pieces, k.way).into_iter().filter(|w| !w.2.free()).flat_map(|w| slide::caught(&pieces, w)).collect() } else { vec![] };
    let reach = hinge::reach(&pieces, &joints, k);
    Ok((Plan { surf: s.clone(), pieces, joints, settings: k.clone(), by_hand: false, reach, room: Default::default(), rings, peel, sunk, filled: 0, layer, stray: stray.get(), left: vec![], fit, stays, caught, edge: vec![], apart: vec![], inks: vec![] }, field, crossed))
}

/// Whether all parts of a cut come off each other, the way the person picked if there is one.
fn slides(p: &Pieces, way: Option<DVec3>) -> bool {
    slide::off(p, way).iter().all(|w| w.2.free())
}

/// Average thickness of a painted piece that is only the surface peeled off. A wing painted all over
/// is thin too, but it comes off at a small face.
fn peeled(p: &Pieces, thinnest: f64) -> Option<f64> {
    skins(p, thinnest).into_iter().flatten().reduce(f64::min)
}

/// The same for every piece, by its own cut faces only.
fn skins(p: &Pieces, thinnest: f64) -> Vec<Option<f64>> {
    p.parts.iter().enumerate().map(|(i, m)| skin(m, thinnest).filter(|_| cut_area(p, i) > area(m) * 0.33)).collect()
}

/// Lets painted pieces that are only a surface into the model, as solid parts. Returns the least
/// any of them goes in, or `None` when there is none or no room for one.
fn sunk(p: &mut Pieces, s: &Surface, k: &Settings) -> Option<f64> {
    /// How deep against the thinnest wall that prints, and against the size of the part.
    const WALLS: f64 = 5.0;
    const SIZE: f64 = 0.1;
    const MOST: f64 = 8.0;
    let mut least: Option<f64> = None;
    for i in 0..p.parts.len() {
        let m = &p.parts[i];
        let area = (0..m.t.len()).map(|t| m.cross(t).length() / 4.0).sum::<f64>();
        if !p.positive[i] || skin(m, k.thinnest).is_none() {
            continue;
        }
        let depth = (k.thinnest * WALLS).max(area.sqrt() * SIZE).min(MOST);
        let deep = inlay(p, i, &s.m, &s.tree, &Recess { depth, gap: k.gap, wall: k.thinnest * 1.5 })?;
        least = Some(least.map_or(deep, |l| l.min(deep)));
    }
    least
}

/// The seams among the lines round a painted area. Crumbs where the brush just missed a triangle
/// aren't any.
fn seams(rings: &[cut::Ring]) -> Vec<usize> {
    let long = rings.first().map_or(0.0, |r| r.length);
    (0..rings.len()).filter(|&i| rings[i].length > long * 0.04).collect()
}

/// How thick a piece is when it is only a skin peeled off the surface, not something with a
/// body of its own. A plate or a shell can be thin next to its size and still be a part, as long as
/// it prints.
fn skin(m: &TriMesh, thinnest: f64) -> Option<f64> {
    /// Whatever is thicker than this on average, against the thinnest wall that prints, is a
    /// part. Most run out thin at their edges.
    const PLATE: f64 = 2.0;
    let area: f64 = (0..m.t.len()).map(|t| m.cross(t).length() / 2.0).sum();
    let thick = 2.0 * m.volume() / area.max(1e-12);
    (thick < ((area / 2.0).sqrt() * 0.09).min(PLATE * thinnest)).then_some(thick)
}

/// The pieces without the spikes and flecks that are too thin to print. That takes seconds on a
/// large model, so it is done once, when the cut is made.
fn cleaned(plan: &Plan) -> Pieces {
    let mut p = plan.pieces.clone();
    if plan.peel.is_none() && !p.faces.is_empty() {
        chips::clear(&mut p, &plan.surf.m, &plan.surf.tree, plan.settings.thinnest);
        if plan.fit != Fit::Stuck && plan.settings.slide && slides(&plan.pieces, plan.settings.way) && !slides(&p, plan.settings.way) {
            return plan.pieces.clone();
        }
    }
    p
}

/// Turns finished meshes into parts named after the one they came from.
pub fn finish(from: &Part, plan: &Plan, beside: &Beside) -> (Vec<Part>, Vec<String>) {
    let pieces = cleaned(plan);
    let mut keys = plan.joints.clone();
    joints::rooted(&pieces, &mut keys, &plan.settings);
    let mut b = joints::build(&pieces, &keys, &plan.settings);
    if keys.iter().any(|j| j.problem == Some(joints::LOOSE)) {
        b.warnings.push("A key was left out: its part is too thin there to hold it.".into());
    }
    let n = b.parts.len();
    let new: Vec<Arc<Seam>> = b.seams.into_iter().map(Arc::new).collect();
    let mut seams = from.seams.clone();
    seams.extend(new.iter().cloned());
    // What it takes to change these joints by hand later.
    let rings = Arc::new(plan.rings.clone());
    let mut dowel_of = Vec::new();
    let links: Vec<(usize, usize, Arc<Link>)> = pieces
        .faces
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let made = |j: &&Joint| j.face == i && j.problem.is_none();
            let own: Vec<Joint> = keys.iter().filter(|j| b.keyed && j.face == i).cloned().collect();
            let shapes = own.iter().filter(made).map(|j| Arc::new(joints::preview(f, j, &plan.settings))).collect();
            (f.a, f.b, Arc::new(Link { contact: Contact::new(f, own, &plan.settings), seam: new[i].clone(), keys: shapes, rings: rings.clone() }))
        })
        .collect();
    if matches!(plan.settings.kind, Kind::Dowel | Kind::Moving) {
        dowel_of.extend(keys.iter().filter(|j| j.problem.is_none() && j.rail == 0.0).map(|j| links[j.face].2.contact.id));
    }
    let mut places = from.places.clone();
    places.extend(plan.pieces.faces.iter().map(Place::of_cut));
    let mut out: Vec<Part> = b
        .parts
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            // No part keeps specks: loose bits smaller than the thinnest wall that prints.
            let m = m.without_specks(plan.settings.thinnest).unwrap_or(m);
            let mut p = Part::of(&[from], format!("{} {}", from.name, i + 1), if i == 0 { from.color } else { from.color + i }, m);
            p.spread = from.spread + plan.apart.get(i).copied().unwrap_or_default();
            p.seams = seams.clone();
            p.links = from.links.clone();
            p.links.extend(links.iter().filter(|l| l.0 != l.1 && (l.0 == i || l.1 == i)).map(|l| l.2.clone()));
            p.places = places.clone();
            p.origin = from.origin.clone();
            p.surf.came_from(&from.surf);
            p
        })
        .collect();
    debug_assert_eq!(out.len(), n);
    share_keys(&from.keys, &mut out);
    for (a, b, l) in &links {
        for (j, k) in l.contact.joints.iter().filter(|j| j.problem.is_none()).zip(&l.keys) {
            out[if j.swapped(&plan.settings) { *b } else { *a }].keys.push(k.clone());
        }
    }
    let mut pins = dowels(from, b.pins, &out, beside);
    pins.iter_mut().zip(dowel_of).for_each(|(p, of)| p.of = of);
    if plan.settings.kind == Kind::Moving {
        let what = if plan.settings.moving.style == Style::Hinge { "pin" } else { "ball" };
        pins.iter_mut().enumerate().for_each(|(i, p)| p.name = format!("{} {what} {}", from.name, i + 1));
    }
    out.extend(pins);
    (out, b.warnings)
}

/// Loose dowels, in a row beside the model and clear of the parts.
pub fn dowels(from: &Part, pins: Vec<TriMesh>, parts: &[Part], beside: &Beside) -> Vec<Part> {
    let mut x = beside.all.unwrap_or(from.bounds).max.x + 10.0;
    let mut row = TriMesh::default();
    let mut out = Vec::new();
    for (i, m) in pins.into_iter().enumerate() {
        let b = m.bounds();
        let to = DVec3::new(x + b.size().x / 2.0, from.bounds.center().y, from.bounds.min.z);
        let m = m.transformed(&DAffine3::from_translation(to - b.center().with_z(b.min.z)));
        x += b.size().x + 4.0;
        row.append(&m);
        let mut p = Part::new(format!("{} dowel {}", from.name, i + 1), 5, m);
        p.coat = from.coat.as_ref().map(|c| Arc::new(Coat::all(p.mesh().t.len(), c.main(from.mesh()))));
        p.pin = true;
        out.push(p);
    }
    if !out.is_empty() {
        let mut l = beside.layout(from.bounds);
        parts.iter().for_each(|p| l.stand(&p.body, p.spread));
        let row = Body::new(&row);
        let by = if l.clear(&row, DVec3::ZERO) { DVec3::ZERO } else { l.place(&row, DVec3::ZERO, DVec3::X) };
        out.iter_mut().for_each(|p| p.spread = by);
    }
    out
}

/// Which way a planned piece comes off: straight off the largest piece it meets.
pub fn way_out(p: &Pieces, i: usize) -> DVec3 {
    let other = |f: &cut::CutFace| if f.a == i { f.b } else { f.a };
    let area = |f: &cut::CutFace| (0..f.skin.t.len()).map(|t| f.skin.cross(t).length()).sum::<f64>();
    let faces: Vec<&cut::CutFace> = p.faces.iter().filter(|f| f.a != f.b && (f.a == i || f.b == i)).collect();
    let Some(from) = faces.iter().map(|f| other(f)).max_by(|a, b| p.parts[*a].volume().total_cmp(&p.parts[*b].volume())) else { return DVec3::ZERO };
    let most = faces.into_iter().filter(|f| other(f) == from).max_by(|f, g| area(f).total_cmp(&area(g)));
    most.map_or(DVec3::ZERO, |f| if f.a == i { -f.frame.n } else { f.frame.n })
}

/// Cuts along several planes in turn, with keys on every face. Tiny tips stay on their
/// neighbor where they reach no further than `spare`, the room left on each axis.
pub fn many(from: &Part, planes: &[(DVec3, DVec3)], spare: DVec3, k: &Settings, beside: &Beside) -> (Vec<Part>, Vec<String>) {
    let mut parts = vec![from.clone()];
    let mut warnings = Vec::new();
    let tiny = from.mesh().volume() * 0.005;
    for &(o, n) in planes {
        let mut next = Vec::new();
        for p in parts {
            if p.pin {
                next.push(p);
                continue;
            }
            let s = &p.surf;
            match cut::cut_but_tips(s, o, n, tiny, spare.dot(n.abs())) {
                Ok(Some(pieces)) => {
                    let joints = joints::place(&s.m, &s.tree, &pieces.faces, k);
                    let pl = Plan { surf: s.clone(), pieces, joints, settings: k.clone(), by_hand: false, reach: vec![], room: Default::default(), rings: vec![], peel: None, sunk: None, filled: 0, layer: None, stray: false, left: vec![], fit: Fit::Slides, stays: None, caught: vec![], edge: vec![], apart: vec![], inks: vec![] };
                    let (got, w) = finish(&p, &pl, &Beside::default());
                    warnings.extend(w);
                    next.extend(got);
                }
                Ok(None) | Err(cut::CutError::Misses) => next.push(p),
                Err(e) => {
                    warnings.push(e.to_string());
                    next.push(p);
                }
            }
        }
        parts = next;
    }
    let mid = from.bounds.center();
    let size = from.bounds.size().max(DVec3::splat(1.0));
    // All of them move away from the middle, so that every block can be seen.
    let far = size.max_element() * 0.32;
    let (pins, mut parts): (Vec<Part>, Vec<Part>) = parts.into_iter().partition(|p| p.pin);
    for (i, p) in parts.iter_mut().enumerate() {
        p.color = from.color + i;
        p.name = format!("{} {}", from.name, i + 1);
        p.spread = from.spread + (p.bounds.center() - mid) / size * far;
    }
    // Together they take more room than the part did.
    if let Some(out) = from.spread.try_normalize() {
        let l = beside.layout(from.bounds);
        let step = size.max_element() * 0.05;
        let more = (0..40).map(|i| out * (i as f64 * step)).find(|by| parts.iter().all(|p| l.clear(&p.body, p.spread + *by)));
        parts.iter_mut().for_each(|p| p.spread += more.unwrap_or_default());
    }
    let mut row = dowels(from, pins.iter().map(|p| p.mesh().clone()).collect(), &parts, beside);
    row.iter_mut().zip(&pins).for_each(|(p, was)| p.of = was.of);
    parts.extend(row);
    warnings.dedup();
    (parts, warnings)
}

pub enum Done {
    Loaded { parts: Vec<Part>, notes: Vec<String>, errors: Vec<String> },
    /// The listed part becomes these.
    Replaced { id: u64, parts: Vec<Part>, warnings: Vec<String>, what: &'static str, was_cut: bool },
    /// The listed parts become one.
    Combined { ids: Vec<u64>, part: Box<Part>, note: String, again: Option<crate::joint::Again> },
    Saved(Result<PathBuf, String>),
    /// All parts in another size, in their order, with what to say about it.
    Resized { parts: Vec<Part>, said: String, warn: Option<String> },
    /// Two parts made apart, with keys between them now.
    Met { ids: [u64; 2], parts: Vec<Part>, said: String, warn: Vec<String> },
    /// A fit test, which says nothing about whether the parts are saved.
    Tried(Result<PathBuf, String>),
    /// A key shape from a file.
    OwnShape(Result<crate::own::Brought, String>),
    Failed(String),
    Update(Box<crate::update::State>),
    /// The natural parts of a surface, or nothing where the search failed.
    Parts(Arc<Surface>, Option<Arc<crate::natural::Found>>),
    /// The surface that was being read is known now.
    Folds,
    /// The walls of a surface thinner than this many millimeters.
    Thin(Arc<Surface>, f64, Option<crate::thinview::Found>),
    /// The paint on a surface was changed by a button or a frame. With a finer mesh, the paint is on that.
    Painted { on: Arc<Surface>, finer: Option<(Arc<Surface>, Option<Arc<Coat>>)>, mask: Vec<bool> },
    /// New colors for parts, by their ids and the surfaces they had.
    Colored(Vec<(u64, Arc<Surface>, Arc<Coat>)>),
    /// Joints that can be changed by hand, for the parts as they were at this stamp.
    Joints(Vec<usize>, Vec<crate::joint::Spot>),
    /// A joint to work on, or why it can't be.
    Opened(Result<Box<crate::joint::Open>, String>),
    /// Both parts after a change to it.
    Shaped(crate::joint::Ticket, Result<Box<crate::joint::Pair>, String>),
    /// What it takes to move the outer edge of the open joint, then both parts with it moved.
    Edge(u64, Result<Arc<crate::edge::Edge>, String>),
    Edged(u64, Result<Box<crate::edge::Moved>, String>),
    /// A part with its bottom trimmed: from which surface, what was asked for, and the outcome.
    Flat(Arc<Surface>, (usize, f64, f64), Result<Box<Flat>, String>),
    /// Slivers to close in the paint as it was at this count of changes, then spots that look missed.
    Missed { on: Arc<Surface>, changes: u64, close: Vec<usize>, missed: Vec<usize>, spots: usize },
}

pub fn load(paths: Vec<PathBuf>, first_color: usize) -> Done {
    let (mut parts, mut notes, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    for p in paths {
        let file = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        match io::load(&p) {
            Err(e) => errors.push(format!("{file}: {e}")),
            Ok(list) => {
                let from = parts.len();
                for l in list {
                    let raw = l.dyes.as_ref().map(|_| l.mesh.clone());
                    let (m, r) = repair::repair(l.mesh);
                    if m.t.is_empty() {
                        errors.push(format!("{file}: nothing solid in it."));
                        continue;
                    }
                    if !m.health().closed() {
                        errors.push(format!("{file}: the surface could not be fully closed, so some cuts may fail."));
                    }
                    if let Some(s) = r.summary() {
                        notes.push(format!("{}: {s}", l.name));
                    }
                    notes.extend(l.note.map(|n| format!("{}: {n}", l.name)));
                    let (m, coat) = match (raw, l.dyes) {
                        (Some(raw), Some(d)) => color::dressed(&raw, &d, m),
                        _ => (m, None),
                    };
                    parts.push(Part { coat: coat.map(Arc::new), ..Part::new(l.name, first_color + parts.len(), m) });
                }
                notes.extend(settled(&mut parts[from..]));
            }
        }
    }
    Done::Loaded { parts, notes, errors }
}

/// Brings the colors of a file down to as many as really look different, and says so.
fn settled(parts: &mut [Part]) -> Option<String> {
    let new = fewer(parts, None);
    if new.is_empty() {
        return None;
    }
    for (id, _, c) in new {
        parts.iter_mut().filter(|p| p.id == id).for_each(|p| p.coat = Some(c.clone()));
    }
    let n = color::used(parts.iter().filter_map(|p| Some((p.mesh(), p.coat.as_deref()?)))).len();
    Some(if n == 1 { "The model came with a color. “Color the model” changes it.".into() } else { format!("The model came with {n} colors. “Color the model” changes them.") })
}

/// New coats for the parts that have one, with so many of the colors their files had.
pub fn fewer(parts: &[Part], most: Option<usize>) -> Vec<(u64, Arc<Surface>, Arc<Coat>)> {
    let list: Vec<&Part> = parts.iter().filter(|p| p.coat.is_some()).collect();
    let on: Vec<(&Surface, &Coat)> = list.iter().map(|p| (&*p.surf, p.coat.as_deref().unwrap())).collect();
    color::fewer(&on, most).into_iter().zip(&list).map(|(c, p)| (p.id, p.surf.clone(), Arc::new(c))).collect()
}

pub fn unite(p: &Part) -> Done {
    match solid::unite(p.mesh()) {
        Ok(m) => {
            let mut q = Part::of(&[p], p.name.clone(), p.color, m);
            q.spread = p.spread;
            q.keys = p.keys.clone();
            q.seams = p.seams.clone();
            q.links = p.links.clone();
            q.places = p.places.clone();
            q.origin = p.origin.clone();
            Done::Replaced { id: p.id, parts: vec![q], warnings: vec![], what: "Shells merged into one solid.", was_cut: false }
        }
        Err(e) => Done::Failed(e),
    }
}

/// Words all the names begin with, or else the first name: "Robot 1" and "Robot 2" are
/// "Robot" again.
fn shared_name(parts: &[Part]) -> String {
    let mut same: Vec<&str> = parts[0].name.split(' ').collect();
    for p in &parts[1..] {
        let n = same.iter().zip(p.name.split(' ')).take_while(|(a, b)| **a == *b).count();
        same.truncate(n);
    }
    if same.is_empty() { parts[0].name.clone() } else { same.join(" ") }
}

/// Makes one part of several, with the color of the largest.
pub fn combine(parts: Vec<Part>, beside: &Beside) -> Done {
    combined(parts, beside, None)
}

/// The same where their one solid is known already.
pub fn combined(mut parts: Vec<Part>, beside: &Beside, solid: Option<TriMesh>) -> Done {
    let ids: Vec<u64> = parts.iter().map(|p| p.id).collect();
    parts.sort_by(|a, b| b.mesh().volume().total_cmp(&a.mesh().volume()));
    let mut seams: Vec<Arc<Seam>> = Vec::new();
    for s in parts.iter().flat_map(|p| &p.seams) {
        if !seams.iter().any(|t| Arc::ptr_eq(s, t)) {
            seams.push(s.clone());
        }
    }
    let meshes: Vec<&TriMesh> = parts.iter().map(|p| p.mesh()).collect();
    let all = bounds(&parts);
    let solid = solid.or_else(|| solid::rejoin(&meshes, &seams.iter().map(|s| s.as_ref()).collect::<Vec<_>>()).ok());
    // Overlaps count once in the result, so its reach tells more than its volume.
    let kept = |m: &TriMesh| {
        let b = m.bounds();
        (b.min - all.min).abs().max((b.max - all.max).abs()).max_element() < 0.01
    };
    let n = parts.len();
    let (m, note) = match solid.filter(kept) {
        Some(m) => (m, format!("Combined {n} parts into one.")),
        // Still one part to cut and export, even where the shapes can't be melted together.
        None => {
            let mut m = TriMesh::default();
            meshes.iter().for_each(|o| m.append(o));
            (m, format!("Combined {n} parts into one. Their surfaces couldn't be joined, so they stay separate shells inside it."))
        }
    };
    let mut q = Part::of(&parts.iter().collect::<Vec<_>>(), shared_name(&parts), parts[0].color, m);
    // It stays where the largest of them stood, unless the others got it into something's way there.
    q.spread = parts[0].spread;
    if q.spread != DVec3::ZERO {
        let mut l = beside.layout(q.bounds);
        if !l.clear(&q.body, q.spread) {
            q.spread = l.place(&q.body, q.spread, q.spread);
        }
    }
    q.seams = seams;
    for l in parts.iter().flat_map(|p| &p.links) {
        if !q.links.iter().any(|k| Arc::ptr_eq(k, l)) {
            q.links.push(l.clone());
        }
    }
    q.places = join_places(parts.iter().map(|p| p.places.clone()));
    // Pieces of one model are that model again.
    q.origin = parts[0].origin.clone().filter(|o| parts[1..].iter().all(|p| p.origin.as_ref().is_some_and(|p| p.same(o))));
    // A key with solid all around it has melted into the part.
    let open = |k: &TriMesh| {
        let c = k.bounds().center();
        k.v.iter().any(|v| q.surf.tree.winding(&q.surf.m, *v + (*v - c).normalize_or_zero() * 0.05) == 0)
    };
    q.keys = parts.iter().flat_map(|p| &p.keys).filter(|k| open(k)).cloned().collect();
    Done::Combined { ids, part: Box::new(q), note, again: None }
}

/// Puts two parts together again, with their cut set up as it was, to be changed.
pub fn reopen(parts: Vec<Part>, link: &Link, beside: &Beside) -> Done {
    let Some(small) = parts.iter().min_by(|a, b| a.mesh().volume().total_cmp(&b.mesh().volume())).cloned() else { return Done::Failed(String::new()) };
    let Done::Combined { ids, part, .. } = combine(parts, beside) else { return Done::Failed("These parts could not be put together.".into()) };
    let again = match link.plane() {
        Some((o, n)) => {
            let near = link.rings.iter().filter_map(|r| r.iter().min_by(|a, b| a.distance(o).total_cmp(&b.distance(o))).copied());
            Again::Flat(o, n, near.min_by(|a, b| a.distance(o).total_cmp(&b.distance(o))).into_iter().collect())
        }
        None => {
            // What came off is painted: all of the surface that is that of the smaller part.
            let on = |p: DVec3| small.surf.tree.nearest(small.mesh(), p).is_some_and(|h| h.p.distance(p) < 0.005);
            let cell = (part.bounds.size().length() / 400.0).max(0.2);
            let rim = |m: &TriMesh, t: usize| {
                let v = m.tri(t).map(on);
                if v[0] == v[1] && v[1] == v[2] { f64::INFINITY } else { cell }
            };
            let mut mask = vec![false; part.mesh().t.len()];
            let s = part.surf.refined(rim, &mut mask).map_or_else(|| part.surf.clone(), Arc::new);
            let mask = (0..s.m.t.len()).map(|t| on(s.m.centroid(t))).collect();
            let coat = color::matched(&coats(&[&part]), &s.m).map(Arc::new);
            Again::Painted(s, coat, mask)
        }
    };
    Done::Combined { ids, part, note: "Both parts are together again. Change the cut, then press Cut.".into(), again: Some(again) }
}

pub fn separate(p: &Part, beside: &Beside) -> Done {
    let l = repair::loose_pieces(p.mesh());
    if l.len() < 2 {
        return Done::Failed("This part is all one piece.".into());
    }
    let mut parts: Vec<Part> = l
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let mut q = Part::of(&[p], format!("{} {}", p.name, i + 1), p.color + i, m);
            q.seams = p.seams.clone();
            q.links = p.links.clone();
            q.places = p.places.clone();
            q.origin = p.origin.clone();
            q
        })
        .collect();
    let volumes: Vec<f64> = parts.iter().map(|q| q.mesh().volume()).collect();
    let mid = (0..parts.len()).max_by(|&a, &b| volumes[a].total_cmp(&volumes[b])).map_or(DVec3::ZERO, |i| parts[i].bounds.center());
    let list: Vec<(&Body, f64, DVec3)> = parts.iter().zip(&volumes).map(|(q, v)| (&*q.body, *v, q.bounds.center() - mid)).collect();
    let by = beside.layout(p.bounds).split(&list, p.spread);
    parts.iter_mut().zip(by).for_each(|(q, by)| q.spread = by);
    share_keys(&p.keys, &mut parts);
    Done::Replaced { id: p.id, parts, warnings: vec![], what: "Loose pieces separated.", was_cut: true }
}

/// The part with its bottom trimmed. What its joints have below the new floor goes too.
pub fn flattened(p: &Part, f: &Flat) -> Done {
    let low = |m: &TriMesh| m.v.iter().any(|v| v.z < f.floor);
    let some = |l: &[TriMesh]| l.iter().filter_map(|k| trimmed(k, f.floor)).collect::<Vec<_>>();
    let mut q = Part::of(&[p], p.name.clone(), p.color, f.mesh.clone());
    q.spread = p.spread;
    q.surf.came_from(&p.surf);
    q.places = p.places.clone();
    q.origin = p.origin.clone();
    q.keys = p.keys.iter().filter_map(|k| if low(k) { trimmed(k, f.floor).map(Arc::new) } else { Some(k.clone()) }).collect();
    let cut = |s: &Seam| [&s.bridge].into_iter().chain(&s.keys).chain(&s.mends).chain(&s.sheet).any(low);
    q.seams = p
        .seams
        .iter()
        .filter_map(|s| {
            if !cut(s) {
                return Some(s.clone());
            }
            // Of a joint that moves, enough has to be left to tell that both sides are there.
            if s.between.is_some_and(|l| l.iter().any(|p| p.z < f.floor)) {
                return None;
            }
            let sheet = s.sheet.as_ref().and_then(|s| trimmed(s, f.floor));
            Some(Arc::new(Seam { bridge: trimmed(&s.bridge, f.floor)?, keys: some(&s.keys), mends: some(&s.mends), sheet, between: s.between }))
        })
        .collect();
    // A joint that lost something can't be built again from what it was.
    q.links = p.links.iter().filter(|l| !cut(&l.seam) && !low(&l.contact.face.skin) && !l.keys.iter().any(|k| low(k))).cloned().collect();
    Done::Replaced { id: p.id, parts: vec![q], warnings: vec![], what: "The bottom is flat now.", was_cut: false }
}

pub fn transform(p: &Part, m: DAffine3) -> Done {
    Done::Replaced { id: p.id, parts: transformed(std::slice::from_ref(p), m), warnings: vec![], what: "", was_cut: false }
}

/// The same parts somewhere else or of another size, in the same order. What they shared they
/// still share.
pub fn transformed(parts: &[Part], m: DAffine3) -> Vec<Part> {
    let mut seams: HashMap<*const Seam, Arc<Seam>> = HashMap::new();
    let mut keys: HashMap<*const TriMesh, Arc<TriMesh>> = HashMap::new();
    let mut links: HashMap<*const Link, Arc<Link>> = HashMap::new();
    let mut out = Vec::new();
    for p in parts {
        let mut seam = |s: &Arc<Seam>| seams.entry(Arc::as_ptr(s)).or_insert_with(|| Arc::new(s.transformed(&m))).clone();
        let mut key = |k: &Arc<TriMesh>| keys.entry(Arc::as_ptr(k)).or_insert_with(|| Arc::new(k.transformed(&m))).clone();
        let mut q = Part::new(p.name.clone(), p.color, p.mesh().transformed(&m));
        // Its triangles stay in the same order.
        q.coat = p.coat.clone();
        q.spread = m.transform_vector3(p.spread);
        q.visible = p.visible;
        q.pin = p.pin;
        q.of = p.of;
        q.places = p.places.iter().map(|k| k.transformed(&m)).collect();
        q.origin = p.origin.as_ref().map(|o| o.transformed(&m));
        q.keys = p.keys.iter().map(&mut key).collect();
        q.seams = p.seams.iter().map(&mut seam).collect();
        for l in &p.links {
            let new = links.entry(Arc::as_ptr(l)).or_insert_with(|| {
                let rings = l.rings.iter().map(|r| r.iter().map(|v| m.transform_point3(*v)).collect()).collect();
                Arc::new(Link { contact: l.contact.transformed(&m), seam: seam(&l.seam), keys: l.keys.iter().map(&mut key).collect(), rings: Arc::new(rings) })
            });
            q.links.push(new.clone());
        }
        out.push(q);
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Format {
    Stl,
    /// Side by side on the floor.
    ThreeMf,
    /// Where the parts belong in the model.
    Together,
    Zip,
}

/// Writes beside the target first, so a failed save never harms an existing file.
fn write(to: &PathBuf, f: &dyn Fn(&mut std::fs::File) -> Result<(), String>) -> Result<(), String> {
    let mut tmp = to.clone().into_os_string();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    let r = std::fs::File::create(&tmp)
        .map_err(|e| e.to_string())
        .and_then(|mut h| f(&mut h).and_then(|_| h.sync_all().map_err(|e| e.to_string())))
        .and_then(|_| std::fs::rename(&tmp, to).map_err(|e| e.to_string()));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// The strip and key of a fit test in one STL file, side by side as they are to be printed.
pub fn save_trial(s: Settings, resin: bool, to: PathBuf) -> Done {
    use keymaster_core::trial;
    let made = trial::trial(&s, &trial::gaps(resin)).and_then(|t| {
        let mut m = t.strip;
        if let Some(k) = &t.key {
            m.append(k);
        }
        write(&to, &|f| std::io::Write::write_all(f, &io::stl_bytes(&m)).map_err(|e| e.to_string()))
    });
    Done::Tried(made.map(|_| to).map_err(|e| format!("The fit test could not be saved: {e}")))
}

pub fn save(parts: Vec<Part>, format: Format, to: PathBuf) -> Done {
    let list: Vec<(String, &TriMesh)> = parts.iter().map(|p| (p.name.clone(), p.mesh())).collect();
    let colored: Vec<(String, &TriMesh, Option<&Coat>)> = parts.iter().map(|p| (p.name.clone(), p.mesh(), p.coat.as_deref())).collect();
    let r = match format {
        Format::ThreeMf => write(&to, &|f| io::write_3mf_colored(f, &colored, true)),
        Format::Together => write(&to, &|f| io::write_3mf_colored(f, &colored, false)),
        Format::Zip => write(&to, &|f| io::write_zip(f, &list)),
        // One part goes to the named file, several into a folder.
        Format::Stl if list.len() == 1 => write(&to, &|f| {
            use std::io::Write;
            f.write_all(&io::stl_bytes(list[0].1)).map_err(|e| e.to_string())
        }),
        Format::Stl => io::unique_names(&list).into_iter().try_for_each(|(n, m)| {
            write(&to.join(format!("{n}.stl")), &|f| {
                use std::io::Write;
                f.write_all(&io::stl_bytes(m)).map_err(|e| e.to_string())
            })
        }),
    };
    Done::Saved(r.map(|_| to).map_err(|e| format!("The file could not be saved: {e}")))
}

pub struct Request {
    pub ticket: u64,
    pub surf: Arc<Surface>,
    pub coat: Option<Arc<Coat>>,
    pub spec: Spec,
    /// The cut goes round something the person picked, rather than just across the model.
    pub picked: bool,
    pub settings: Settings,
    /// Joints that move as the person put them, and how far to turn them.
    pub wished: Option<(Vec<Joint>, f64)>,
    /// How far the part stands from its place, and what stands around it.
    pub from: DVec3,
    pub beside: Beside,
}

type Planned = (u64, Result<Plan, String>);

/// Works out previews one at a time, always the newest asked for.
pub struct Previewer {
    slot: Arc<(Mutex<Option<Request>>, Condvar)>,
    pub results: Receiver<Planned>,
}

impl Previewer {
    pub fn new(wake: impl Fn() + Send + 'static) -> Previewer {
        let slot: Arc<(Mutex<Option<Request>>, Condvar)> = Default::default();
        let (tx, results): (Sender<Planned>, _) = std::sync::mpsc::channel();
        let s = slot.clone();
        std::thread::spawn(move || loop {
            let r = {
                let mut g = s.0.lock().unwrap();
                while g.is_none() {
                    g = s.1.wait(g).unwrap();
                }
                g.take().unwrap()
            };
            let p = guarded(|| {
                let mut p = plan(&r.surf, &r.spec, &r.settings)?;
                if let Some((l, by)) = &r.wished {
                    p.wish(l, *by);
                }
                p.lay_out(r.from, &r.beside, r.picked);
                if r.coat.is_some() {
                    p.inks = p.pieces.parts.iter().map(|m| color::matched(&[(&*r.surf, r.coat.as_deref())], m).map_or(vec![], |c| c.now)).collect();
                }
                Ok(p)
            });
            let p = p.unwrap_or_else(Err);
            if tx.send((r.ticket, p)).is_err() {
                return;
            }
            wake();
        });
        Previewer { slot, results }
    }
    pub fn ask(&self, r: Request) {
        *self.slot.0.lock().unwrap() = Some(r);
        self.slot.1.notify_one();
    }
}

/// Runs geometry work so a bug in it becomes a message, never a lost session.
pub fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|_| "Something went wrong with this shape. Nothing was changed. Try moving the cut a little.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keymaster_core::mesh::box_mesh;
    use keymaster_core::parts::Was;

    /// Keys stay with the part they are in through cuts, turns and later cuts.
    #[test]
    fn parts_remember_their_keys() {
        let from = Part::new("box".into(), 0, box_mesh(DVec3::ZERO, DVec3::new(30.0, 30.0, 80.0)));
        let cut = |p: &Part, z: f64| {
            let spec = Spec::Plane { o: DVec3::new(0.0, 0.0, z), n: DVec3::Z, only: vec![] };
            finish(p, &plan(&p.surf, &spec, &Settings::default()).unwrap(), &Beside::default()).0
        };
        let parts = cut(&from, 40.0);
        let owner = parts.iter().find(|p| !p.keys.is_empty()).expect("a part with a key");
        assert_eq!(parts.iter().filter(|p| !p.keys.is_empty()).count(), 1);
        for k in &owner.keys {
            let (k, p) = (k.bounds(), owner.bounds);
            assert!(k.min.cmpge(p.min - 1e-3).all() && k.max.cmple(p.max + 1e-3).all(), "the key is part of its owner");
        }
        let Done::Combined { part: alone, .. } = combine(vec![owner.clone()], &Beside::default()) else { panic!() };
        assert_eq!(alone.keys.len(), owner.keys.len(), "a key that still sticks out stays");
        let n = owner.keys.len();
        assert!(parts.iter().all(|p| p.places.len() == 1 && p.places[0].kind == Was::Cut), "and the cut is known to both");
        let Done::Replaced { parts: turned, .. } = transform(owner, DAffine3::from_translation(DVec3::X * 5.0)) else { panic!() };
        assert!((turned[0].keys[0].bounds().center().x - owner.keys[0].bounds().center().x - 5.0).abs() < 1e-6);
        assert!((turned[0].places[0].at - owner.places[0].at - DVec3::X * 5.0).length() < 1e-6);
        let z = owner.keys[0].bounds().center().z;
        let again = cut(owner, if z > 40.0 { 20.0 } else { 60.0 });
        assert!(again.iter().map(|p| p.keys.len()).sum::<usize>() > n, "old and new keys are all kept");
        assert!(again.iter().all(|p| p.mesh().health().closed() && p.mesh().volume() > 0.0));
    }

    /// Whatever is done to a piece, it still knows the model it came from, and the model put
    /// together again or back after an undo is that model.
    #[test]
    fn pieces_know_the_model_they_came_from() {
        use crate::natural::Found;
        let mut from = Part::new("bar".into(), 0, box_mesh(DVec3::ZERO, DVec3::new(20.0, 20.0, 90.0)));
        let first = Found::on(&from, None);
        first.known_to(&mut from);
        let root = from.origin.clone().unwrap().root;
        let same = |p: &Part| p.origin.as_ref().is_some_and(|o| Arc::ptr_eq(&o.root, &root));
        assert!(Arc::ptr_eq(&root.s, &from.surf) && Arc::ptr_eq(&Found::on(&from, None).picks, &first.picks), "looked at again, it says the same");
        let spec = Spec::Plane { o: DVec3::Z * 40.0, n: DVec3::Z, only: vec![] };
        let parts = finish(&from, &plan(&from.surf, &spec, &Settings::default()).unwrap(), &Beside::default()).0;
        assert!(parts.len() == 2 && parts.iter().all(same));
        let by = DAffine3::from_scale_rotation_translation(DVec3::splat(1.5), keymaster_core::glam::DQuat::from_rotation_x(1.0), DVec3::X * 30.0);
        for p in transformed(&parts, by) {
            let side = p.surf.m.t.iter().enumerate().map(|(t, _)| t).filter(|&t| p.surf.m.normal(t).x.abs() > 0.99);
            for t in side {
                let at = p.surf.m.centroid(t);
                let (q, ..) = p.origin.as_ref().unwrap().spot(at, p.surf.m.normal(t)).expect("its side is the model's");
                assert!(by.transform_point3(q).distance(at) < 1e-6);
            }
        }
        let Done::Combined { part, .. } = combine(parts.clone(), &Beside::default()) else { panic!() };
        assert!(same(&part));
        let moved = transformed(&parts[..1], by);
        let Done::Combined { part, .. } = combine(vec![moved[0].clone(), parts[1].clone()], &Beside::default()) else { panic!() };
        assert!(part.origin.is_none(), "pieces that lie otherwise are no longer that model");
    }

    /// Every side of a box has a color of its own. Parts cut from it keep them, with keys and all,
    /// turned or not, and the box put together again looks as it did.
    #[test]
    fn colors_stay_on_the_parts() {
        let (red, blue) = (color::ink([200, 30, 30]), color::ink([30, 60, 200]));
        let m = box_mesh(DVec3::ZERO, DVec3::new(30.0, 30.0, 80.0));
        let of = |n: DVec3| if n.x.abs() > 0.9 { blue } else if n.z.abs() > 0.9 { color::BARE } else { red };
        let mut coat = Coat::all(m.t.len(), (color::BARE, color::BARE));
        for i in [red, blue] {
            coat.paint((0..m.t.len()).filter(|&t| of(m.normal(t)) == i), i);
        }
        let from = Part { coat: Some(Arc::new(coat)), ..Part::new("box".into(), 0, m) };
        let area = |p: &Part, i: Ink| color::used([(p.mesh(), p.coat.as_deref().expect("a coat"))]).iter().find(|u| u.0 == i).map_or(0.0, |u| u.1);
        assert!((area(&from, red) - 4800.0).abs() < 1e-6 && (area(&from, blue) - 4800.0).abs() < 1e-6);
        let right = |p: &Part, turned: bool| {
            let (m, c, b) = (p.mesh(), p.coat.as_ref().expect("a coat"), p.bounds);
            assert_eq!(c.now.len(), m.t.len());
            assert!(m.health().closed() && m.volume() > 0.0);
            for t in 0..m.t.len() {
                let (at, n) = (m.centroid(t), m.normal(t));
                // The outer sides, not what was cut.
                let out = [n.x.abs() > 0.99 && (at.x - b.min.x).min(b.max.x - at.x) < 1e-6, n.y.abs() > 0.99 && (at.y - b.min.y).min(b.max.y - at.y) < 1e-6];
                if out[0] || out[1] {
                    assert_eq!(c.now[t], if out[0] != turned { blue } else { red }, "at {at}");
                }
            }
        };
        let spec = Spec::Plane { o: DVec3::new(0.0, 0.0, 40.0), n: DVec3::Z, only: vec![] };
        let plan = plan(&from.surf, &spec, &Settings::default()).unwrap();
        let parts = finish(&from, &plan, &Beside::default()).0;
        assert_eq!(parts.len(), 2);
        parts.iter().for_each(|p| right(p, false));
        let turn = DAffine3::from_rotation_z(std::f64::consts::FRAC_PI_2);
        let Done::Replaced { parts: turned, .. } = transform(&parts[0], turn) else { panic!() };
        right(&turned[0], true);
        let Done::Combined { part, .. } = combine(parts, &Beside::default()) else { panic!() };
        right(&part, false);
        assert!((area(&part, red) - 4800.0).abs() < 1.0 && (area(&part, blue) - 4800.0).abs() < 1.0);
    }

    /// A joint found by a click cuts straight through the stub of an arm. The arm comes off at the
    /// wall it stands on instead, and sinks into a pocket there.
    #[test]
    fn a_joint_through_a_stub_moves_to_its_foot() {
        let v = |x: f64, y: f64, z: f64| DVec3::new(x, y, z);
        let wall = box_mesh(v(-20.0, -20.0, -20.0), v(0.0, 20.0, 20.0));
        let arm = solid::combine(&box_mesh(v(-1.0, -5.0, -5.0), v(3.0, 5.0, 5.0)), &[box_mesh(v(1.2, -9.0, -30.0), v(18.0, 9.0, 9.0))], &[]).unwrap();
        let s = Arc::new(Surface::new(solid::combine(&wall, &[arm], &[]).unwrap()));
        let mask: Arc<Vec<bool>> = Arc::new((0..s.m.t.len()).map(|t| s.m.centroid(t).x > 1e-6).collect());
        let o = v(0.6, 0.0, 0.0);
        let k = Settings::default();
        let sunk = |p: &Plan| p.pieces.faces.iter().filter(|f| f.fill.is_some()).count();
        let flat = plan(&s, &Spec::Plane { o, n: DVec3::X, only: vec![o] }, &k).unwrap();
        assert_eq!(sunk(&flat), 0, "there is nothing beside the stub");
        let joint = Spec::Joint { o, n: DVec3::X, only: vec![o], mask, smooth: 14 };
        let p = plan(&s, &joint, &k).unwrap();
        assert!(sunk(&p) == 1 && p.fit == Fit::Slides && p.pieces.parts.len() == 2);
        assert!(p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
        let arm = p.pieces.parts.iter().map(|m| m.bounds()).find(|b| b.max.x > 10.0).unwrap();
        assert!((-1.15..-0.7).contains(&arm.min.x), "it goes in to {:.2}", arm.min.x);
        // Without pockets the straight cut stays.
        let p = plan(&s, &joint, &Settings { recess: 0.0, ..k }).unwrap();
        assert!(sunk(&p) == 0 && p.pieces.faces[0].flat);
    }

    /// Where the foot of the arm runs over a step, the fold there is no place for a joint: the face
    /// gets ledges and slivers, with or without a pocket. The straight cut stays, at every setting.
    #[test]
    fn a_joint_stays_out_of_a_fold_that_runs_over_a_step() {
        let v = |x: f64, y: f64, z: f64| DVec3::new(x, y, z);
        let wall = solid::combine(&box_mesh(v(-20.0, -20.0, -20.0), v(0.0, 20.0, 20.0)), &[box_mesh(v(-1.0, -20.0, -20.0), v(1.5, 20.0, -1.0))], &[]).unwrap();
        let arm = solid::combine(&box_mesh(v(-1.0, -5.0, -5.0), v(5.0, 5.0, 5.0)), &[box_mesh(v(4.0, -9.0, -30.0), v(22.0, 9.0, 9.0))], &[]).unwrap();
        let s = Arc::new(Surface::new(solid::combine(&wall, &[arm], &[]).unwrap()));
        let on_arm = |t: usize| {
            let (c, n) = (s.m.centroid(t), s.m.normal(t));
            let step = c.x < 1.5 + 1e-6 && (n.x > 0.9 || c.y.abs() > 6.0 || (c.z + 1.0).abs() < 1e-6 || c.z < -6.0);
            c.x > 1e-6 && !step
        };
        let mask: Arc<Vec<bool>> = Arc::new((0..s.m.t.len()).map(on_arm).collect());
        let o = v(2.1, 0.0, 0.0);
        for smooth in [1, 3, 5, 14] {
            let joint = Spec::Joint { o, n: DVec3::X, only: vec![o], mask: mask.clone(), smooth };
            let p = plan(&s, &joint, &Settings::default()).unwrap();
            assert!(p.fit == Fit::Slides && p.pieces.parts.len() == 2);
            assert!(p.pieces.faces.iter().all(|f| f.flat), "smooth {smooth}");
            assert!(p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
        }
    }

    /// A flat cut that also clips the tip of something leaves that tip where it is, and one that
    /// takes nothing but a tip says so in words that fit a flat cut.
    #[test]
    fn a_flat_cut_leaves_tips_on_their_neighbor() {
        let block = box_mesh(DVec3::ZERO, DVec3::splat(40.0));
        let v = |x: f64, y: f64, z: f64| DVec3::new(x, y, z);
        // An arm that comes out of the upper half and droops to just below the cut.
        let arm = crate::review::tube(&[(v(38.0, 20.0, 30.0), 1.5), (v(48.0, 20.0, 30.0), 1.5), (v(50.0, 20.0, 24.0), 1.2), (v(50.0, 20.0, 19.4), 0.4)], 12);
        let spike = crate::review::tube(&[(v(20.0, 20.0, 38.0), 2.0), (v(20.0, 20.0, 46.0), 0.3)], 12);
        let mut all = block;
        all.append(&arm);
        all.append(&spike);
        let s = Arc::new(Surface::new(solid::unite(&all).unwrap()));
        let k = Settings::default();
        let p = plan(&s, &Spec::Plane { o: v(0.0, 0.0, 20.0), n: DVec3::Z, only: vec![] }, &k).unwrap();
        assert_eq!(p.pieces.parts.len(), 2, "the tip of the arm is no part of its own");
        assert_eq!(p.rings.len(), 1, "and no line is shown round it");
        assert!(p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 1000.0));
        let total: f64 = p.pieces.parts.iter().map(|m| m.volume()).sum();
        assert!((total - s.m.volume()).abs() < 1e-6 * total);
        let e = plan(&s, &Spec::Plane { o: v(0.0, 0.0, 45.6), n: DVec3::Z, only: vec![] }, &k).err().expect("only a tip");
        assert_eq!(e, TIP);
    }

    /// Loose paint round the corner of a block with slots in it, whose edge wanders in and out of
    /// the slots. Where a face that follows it is too crumpled, the cut comes out flat instead.
    #[test]
    fn a_part_that_still_catches_is_never_called_free() {
        // A pile of loose blocks that run through each other, with a ball of paint on it.
        let (m, _) = crate::review::made_up(24, 5);
        let (m, _) = keymaster_core::repair::repair(m);
        let s = Arc::new(Surface::new(m));
        let t = (2 * 7919 + 13) * s.m.t.len() / (3 * 7919 + 13) % s.m.t.len();
        let (c, r) = (s.m.centroid(t), s.m.bounds().size().length() * 0.16);
        let mask: Vec<bool> = (0..s.m.t.len()).map(|u| s.m.centroid(u).distance(c) < r).collect();
        let (k, _) = crate::review::settings(0);
        let p = plan(&s, &Spec::Painted { mask: Arc::new(mask), smooth: 14, flat: false, shift: Shift::default() }, &k).unwrap();
        assert!(p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
        assert!(p.fit == Fit::Stuck || slides(&p.pieces, None), "{:?} although it catches", p.fit);
    }

    #[test]
    fn loose_paint_over_slots_gets_a_flat_face() {
        let v = |x: f64, y: f64, z: f64| DVec3::new(x, y, z);
        let slots: Vec<TriMesh> = (0..4).map(|i| box_mesh(v(6.0 + i as f64 * 7.0, -1.0, 3.0), v(8.5 + i as f64 * 7.0, 12.0, 41.0))).collect();
        let block = solid::combine(&box_mesh(DVec3::ZERO, v(40.0, 30.0, 40.0)), &[], &slots).unwrap();
        let fine = Surface::new(block);
        let mut none = vec![false; fine.m.t.len()];
        let s = Arc::new(Surface::new(fine.refine(|_, _| 1.5, &mut none).unwrap()));
        let mask: Vec<bool> = (0..s.m.t.len()).map(|t| s.m.centroid(t).distance(v(0.0, 0.0, 40.0)) < 22.0).collect();
        let spec = |flat| Spec::Painted { mask: Arc::new(mask.clone()), smooth: 14, flat, shift: Shift::default() };
        // A pocket would hide how level the face is.
        let k = Settings { recess: 0.0, ..Settings::default() };
        // This one is only folded, and stays as painted.
        let kept = plan(&s, &spec(false), &k).unwrap();
        let rough = roughest(&kept);
        assert!(rough > 1.0 && rough < CRUMPLED, "folded, not crumpled: {rough:.1}");
        // Were that too much, the cut would come out flat, and the view would show where it
        // leaves the paint.
        let p = plan_under(&s, &spec(false), &k, rough * 0.5).unwrap();
        assert!(roughest(&p) < 0.01, "flat: {:.2}", roughest(&p));
        assert!(p.pieces.parts.len() == 2 && p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
        assert!(!p.edge.is_empty());
        let least = |p: &Plan| p.pieces.parts.iter().map(|m| m.volume()).fold(f64::INFINITY, f64::min);
        assert!((0.4..2.5).contains(&(least(&p) / least(&kept))), "and takes off about as much");
    }

    /// Painting one side of a block gives a part, as long as that part is thick enough to print.
    #[test]
    fn only_skins_that_do_not_print_are_refused() {
        let peel = |thick: f64, thinnest: f64| {
            let s = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(60.0, 60.0, 40.0)));
            let (p, _) = cut::cut_painted(&s, &cut::plane_field(&s.m, DVec3::Z * thick, DVec3::Z)).unwrap();
            peeled(&p, thinnest)
        };
        assert!(peel(1.9, 0.4).is_none(), "prints in resin");
        assert!(peel(0.5, 0.4).is_some());
        assert!(peel(1.0, 0.8).is_some());
        assert!(peel(1.9, 0.8).is_none());
    }

    /// Painting only a surface still gives a part, and missed spots don't stand in the way.
    #[test]
    fn what_was_meant_comes_off() {
        let block = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(40.0, 40.0, 30.0)));
        let s = Arc::new(Surface::new(block.refine(|_, _| 1.0, &mut vec![false; block.m.t.len()]).unwrap()));
        let paint = |f: &dyn Fn(DVec3) -> bool| Spec::Painted { mask: Arc::new((0..s.m.t.len()).map(|t| f(s.m.centroid(t))).collect()), smooth: 1, flat: false, shift: Shift::default() };
        let near = |c: DVec3, r: f64| (c.truncate() - DVec2::splat(20.0)).length() < r;
        let k = Settings::default();
        let p = plan(&s, &paint(&|c| c.z > 29.9 && near(c, 12.0)), &k).unwrap();
        assert!(p.peel.is_none() && p.sunk.is_some_and(|d| d > 2.0), "{:?} {:?}", p.peel, p.sunk);
        let (parts, _) = finish(&Part::new("block".into(), 0, s.m.clone()), &p, &Beside::default());
        assert_eq!(parts.len(), 2);
        assert!(parts.iter().all(|p| p.mesh().health().closed() && p.mesh().volume() > 100.0));
        // A cut that works stays as it was.
        let p = plan(&s, &paint(&|c| c.z > 20.0), &k).unwrap();
        assert!(p.sunk.is_none() && p.filled == 0);
    }

    /// What was picked comes off, also when it is the larger piece. A plain cut leaves that one.
    #[test]
    fn what_was_picked_comes_off() {
        let s = Arc::new(Surface::new(box_mesh(DVec3::ZERO, DVec3::new(20.0, 20.0, 40.0))));
        for (n, z, picked, stays_low) in [(DVec3::Z, 10.0, true, true), (DVec3::Z, 30.0, true, true), (-DVec3::Z, 30.0, true, false), (DVec3::Z, 10.0, false, false), (-DVec3::Z, 30.0, false, true)] {
            let o = DVec3::new(10.0, 10.0, z);
            let mut p = plan(&s, &Spec::Plane { o, n, only: vec![] }, &Settings::default()).unwrap();
            p.lay_out(DVec3::ZERO, &Beside::default(), picked);
            let low = (0..2).min_by(|&a, &b| p.pieces.parts[a].bounds().min.z.total_cmp(&p.pieces.parts[b].bounds().min.z)).unwrap();
            let stays = if stays_low { low } else { 1 - low };
            assert!(p.apart[stays] == DVec3::ZERO && p.apart[1 - stays] != DVec3::ZERO, "{n} at {z}, picked {picked}");
            assert!(!picked || !p.pieces.positive[stays]);
            let parts = finish(&Part::new("block".into(), 0, s.m.clone()), &p, &Beside::default()).0;
            assert!(parts.iter().all(|p| p.mesh().health().closed() && p.mesh().volume() > 0.0));
        }
    }

    /// What is shown as painted is what comes off, also where smoothing moves the cut.
    #[test]
    fn the_paint_shows_where_the_cut_runs() {
        let block = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(20.0, 20.0, 40.0)));
        let s = Arc::new(Surface::new(block.refine(|_, _| 1.0, &mut vec![false; block.m.t.len()]).unwrap()));
        let ragged = |c: DVec3| c.z > 20.0 + (c.x * 3.0).sin() + (c.y * 3.0).cos();
        let mask: Vec<bool> = (0..s.m.t.len()).map(|t| ragged(s.m.centroid(t))).collect();
        for smooth in [1, 14, 29] {
            let spec = Spec::Painted { mask: Arc::new(mask.clone()), smooth, flat: false, shift: Shift::default() };
            let p = plan(&s, &spec, &Settings { kind: keymaster_core::joints::Kind::None, ..Settings::default() }).unwrap();
            // How much of the outside is shown in blue.
            let area = |m: &TriMesh, t: usize| m.cross(t).length() / 2.0;
            let mut shown: Vec<f64> = mask.iter().map(|m| *m as u8 as f64).collect();
            for (t, f) in &p.edge {
                let mut c = s.m.t[*t].map(|k| s.m.v[k as usize]).into_iter().zip(*f).collect::<Vec<_>>();
                let cut = |a: (DVec3, f32), b: (DVec3, f32)| (a.0.lerp(b.0, (a.1 / (a.1 - b.1)) as f64), 0.0);
                c = (0..3).flat_map(|k| {
                    let (a, b) = (c[k], c[(k + 1) % 3]);
                    [(a.1 >= 0.0).then_some(a), ((a.1 >= 0.0) != (b.1 >= 0.0)).then(|| cut(a, b))]
                }).flatten().collect();
                let inside: f64 = (2..c.len()).map(|k| (c[k - 1].0 - c[0].0).cross(c[k].0 - c[0].0).length() / 2.0).sum();
                shown[*t] = inside / area(&s.m, *t);
            }
            let shown: f64 = shown.iter().enumerate().map(|(t, x)| x * area(&s.m, t)).sum();
            let i = p.pieces.positive.iter().position(|x| *x).unwrap();
            let off = &p.pieces.parts[i];
            let face: f64 = p.pieces.faces.iter().map(|f| (0..f.skin.t.len()).map(|t| area(&f.skin, t)).sum::<f64>()).sum();
            let real = (0..off.t.len()).map(|t| area(off, t)).sum::<f64>() - face;
            assert!((shown - real).abs() < real * 0.005, "smooth {smooth}: {shown:.1} mm2 shown, {real:.1} come off");
        }
    }

    /// Trimming the bottom leaves joints above it alone, and what it runs through still closes.
    #[test]
    fn a_flattened_part_keeps_its_joints() {
        let mut m = box_mesh(DVec3::new(-20.0, -15.0, 0.0), DVec3::new(20.0, 15.0, 60.0));
        m.v.iter_mut().filter(|v| v.z < 1.0 && v.x > 0.0).for_each(|v| v.z = 1.5);
        let whole = Part::new("Block".into(), 0, m);
        let k = Settings::default();
        let cut = |p: &Part, o: DVec3, n: DVec3| finish(p, &plan(&p.surf, &Spec::Plane { o, n, only: vec![] }, &k).unwrap(), &Beside::default()).0;
        let trim = |p: &Part, by: f64| {
            let f = keymaster_core::flatten::flatten(&p.surf, by, 0.4).unwrap();
            let Done::Replaced { mut parts, .. } = flattened(p, &f) else { panic!() };
            let q = parts.pop().unwrap();
            assert!(q.mesh().health().closed() && q.mesh().volume() > 0.0);
            assert!((q.bounds.min.z - p.bounds.min.z - by).abs() < 0.01);
            q
        };
        // A joint high above the floor.
        let mut parts = cut(&whole, DVec3::Z * 40.0, DVec3::Z);
        let i = parts.iter().position(|p| p.bounds.min.z < 1.0).unwrap();
        let low = trim(&parts[i], 2.0);
        assert_eq!((low.links.len(), low.seams.len(), low.keys.len()), (1, 1, parts[i].keys.len()));
        assert!(Arc::ptr_eq(&low.links[0], &parts[i].links[0]) && low.name == parts[i].name);
        parts[i] = low;
        let Done::Combined { part, .. } = combine(parts, &Beside::default()) else { panic!("not combined") };
        assert!(part.mesh().health().closed() && part.surf.shells().count == 1);
        assert!((part.mesh().volume() - 1200.0 * (60.0 - 2.001)).abs() < 1.0, "{}", part.mesh().volume());
        // One the floor runs through, on both parts.
        let parts: Vec<Part> = cut(&whole, DVec3::ZERO, DVec3::X).iter().map(|p| trim(p, 3.0 - p.bounds.min.z)).collect();
        assert!(parts.len() == 2 && parts.iter().all(|p| p.links.is_empty() && p.seams.len() == 1));
        let Done::Combined { part, .. } = combine(parts, &Beside::default()) else { panic!("not combined") };
        assert!(part.mesh().health().closed() && part.surf.shells().count == 1);
        assert!((part.mesh().volume() - 1200.0 * (60.0 - 3.001)).abs() < 1.0, "{}", part.mesh().volume());
    }

    #[test]
    fn a_cut_can_be_combined_again() {
        let whole = Part::new("Robot".into(), 3, box_mesh(DVec3::splat(-20.0), DVec3::splat(20.0)));
        let k = Settings::default();
        let cut = |p: &Part, o: DVec3, n: DVec3| {
            finish(p, &plan(&p.surf, &Spec::Plane { o, n, only: vec![] }, &k).unwrap(), &Beside::default()).0
        };
        let mut parts = cut(&whole, DVec3::Z * 3.0, DVec3::Z);
        let low = parts.pop().unwrap();
        parts.extend(cut(&low, DVec3::X * 2.0, DVec3::X));
        assert_eq!(parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Robot 1", "Robot 2 1", "Robot 2 2"]);
        let Done::Combined { ids, part, .. } = combine(parts, &Beside::default()) else { panic!("not combined") };
        assert_eq!((ids.len(), part.name.as_str()), (3, "Robot"));
        assert!(part.keys.is_empty(), "the keys melted into the part");
        assert!(part.mesh().health().closed());
        assert!((part.mesh().volume() - 64000.0).abs() < 0.1, "{}", part.mesh().volume());
        assert_eq!(part.surf.shells().count, 1);
    }

    /// Cutting parts off one after another leaves the model where it is, and what came off before.
    /// Dowels, a part cut in two and parts combined again keep clear of the rest too.
    #[test]
    fn what_comes_off_keeps_out_of_the_way() {
        let mut m = box_mesh(DVec3::new(-15.0, -10.0, 0.0), DVec3::new(15.0, 10.0, 80.0));
        m = solid::combine(&m, &[box_mesh(DVec3::new(-40.0, -5.0, 50.0), DVec3::new(40.0, 5.0, 60.0))], &[]).unwrap();
        let mut parts = vec![Part::new("Model".into(), 0, m)];
        let meet = |parts: &[Part], slider: f64| {
            let at = |p: &Part| (p.bounds.min + p.spread * slider + 0.01, p.bounds.max + p.spread * slider - 0.01);
            parts.iter().enumerate().any(|(i, a)| {
                let ((lo, hi), l) = (at(a), &parts[..i]);
                // The model's own box holds the room under its arms, so only small parts are compared.
                l.iter().filter(|b| a.id != b.id && a.mesh().volume().max(b.mesh().volume()) < 20000.0).any(|b| lo.cmplt(at(b).1).all() && at(b).0.cmplt(hi).all())
            })
        };
        let k = Settings { kind: keymaster_core::joints::Kind::Dowel, ..Settings::default() };
        let cut = |parts: &mut Vec<Part>, i: usize, o: DVec3, n: DVec3| {
            let beside = Beside::new(parts, &[parts[i].id]);
            let from = parts.remove(i);
            let mut p = plan(&from.surf, &Spec::Plane { o, n, only: vec![] }, &k).unwrap();
            p.lay_out(from.spread, &beside, false);
            assert_eq!(p.apart.iter().filter(|by| **by == DVec3::ZERO).count(), 1, "one piece stays");
            let stood: Vec<(u64, DVec3)> = parts.iter().map(|p| (p.id, p.spread)).collect();
            let new = finish(&from, &p, &beside).0;
            let big = new.iter().max_by(|a, b| a.mesh().volume().total_cmp(&b.mesh().volume())).unwrap();
            assert_eq!(big.spread, from.spread, "the largest piece stays where the part was");
            for (q, by) in new.iter().filter(|q| !q.pin).zip(&p.apart) {
                assert_eq!(q.spread, from.spread + *by, "as the preview showed it");
            }
            parts.extend(new);
            assert!(stood.iter().all(|(id, by)| parts.iter().any(|p| p.id == *id && p.spread == *by)), "nothing jumps");
            assert!([1.0, 1.4, 2.0, 1.0 / keymaster_core::layout::USUAL].iter().all(|s| !meet(parts, *s)), "nothing meets");
        };
        let whole = |parts: &[Part]| (0..parts.len()).max_by(|&a, &b| parts[a].mesh().volume().total_cmp(&parts[b].mesh().volume())).unwrap();
        cut(&mut parts, 0, DVec3::X * 16.0, DVec3::X);
        let i = whole(&parts);
        cut(&mut parts, i, DVec3::X * -16.0, DVec3::X);
        let i = whole(&parts);
        cut(&mut parts, i, DVec3::Z * 65.0, DVec3::Z);
        assert_eq!(parts[whole(&parts)].spread, DVec3::ZERO);
        // An arm that came off is cut in two, where it stands now.
        let arm = parts.iter().position(|p| !p.pin && p.bounds.min.x > 10.0).unwrap();
        let stood = parts[arm].spread;
        cut(&mut parts, arm, DVec3::X * 30.0, DVec3::X);
        let (both, rest): (Vec<Part>, Vec<Part>) = parts.into_iter().partition(|p| !p.pin && p.bounds.min.x > 10.0);
        assert_eq!(both.len(), 2);
        let ids: Vec<u64> = both.iter().map(|p| p.id).collect();
        let all: Vec<Part> = both.iter().chain(&rest).cloned().collect();
        let Done::Combined { part, .. } = combine(both, &Beside::new(&all, &ids)) else { panic!("not combined") };
        // Dowels came to stand beside it meanwhile, so it may move on a little.
        assert!(part.spread.x >= stood.x && part.spread.with_x(0.0) == DVec3::ZERO, "{} after {stood}", part.spread);
        let together: Vec<Part> = rest.into_iter().chain([*part]).collect();
        assert!([1.0, 2.0].iter().all(|s| !meet(&together, *s)), "nothing meets");
    }

    /// Blocks for the printer all move away from the middle, loose pieces away from the largest.
    #[test]
    fn blocks_and_loose_pieces_move_apart() {
        let from = Part::new("Box".into(), 0, box_mesh(DVec3::ZERO, DVec3::new(90.0, 30.0, 60.0)));
        let planes = [(DVec3::X * 30.0, DVec3::X), (DVec3::X * 60.0, DVec3::X), (DVec3::Z * 30.0, DVec3::Z)];
        let (parts, _) = many(&from, &planes, DVec3::ZERO, &Settings::default(), &Beside::new(&[from.clone()], &[from.id]));
        assert_eq!(parts.len(), 6);
        for p in &parts {
            let out = (p.bounds.center() - from.bounds.center()).normalize();
            assert!(p.spread.dot(out) > 2.0, "{} moves {}", p.name, p.spread);
        }
        let mut two = box_mesh(DVec3::ZERO, DVec3::splat(40.0));
        two.append(&box_mesh(DVec3::new(41.0, 0.0, 0.0), DVec3::new(50.0, 40.0, 40.0)));
        let p = Part::new("Two".into(), 0, two);
        let Done::Replaced { parts, .. } = separate(&p, &Beside::default()) else { panic!("not separated") };
        let by: Vec<DVec3> = parts.iter().map(|p| p.spread).collect();
        assert!(by.contains(&DVec3::ZERO) && by.iter().any(|by| by.x > 2.0), "{by:?}");
    }

    #[test]
    fn painting_a_whole_shell_takes_it_off() {
        let mut m = box_mesh(DVec3::ZERO, DVec3::splat(10.0));
        m.append(&box_mesh(DVec3::new(9.0, 2.0, 2.0), DVec3::new(20.0, 8.0, 8.0)));
        let s = Arc::new(Surface::new(m));
        for flat in [false, true] {
            let spec = |mask| Spec::Painted { mask: Arc::new(mask), smooth: 14, flat, shift: Shift::default() };
            let p = plan(&s, &spec((0..24).map(|t| t >= 12).collect()), &Settings::default()).unwrap();
            // Nothing is cut through, but the end sits in the block and gets a key there.
            assert_eq!((p.pieces.parts.len(), p.joints.len()), (2, 1));
            assert!(plan(&s, &spec(vec![true; 24]), &Settings::default()).is_err());
        }
    }

    /// An accidental dab elsewhere doesn't stop the cut, and a flat patch alone is explained.
    #[test]
    fn a_stray_dab_is_left_out() {
        let s = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(10.0, 10.0, 40.0)));
        let mut none = vec![false; s.m.t.len()];
        let s = Arc::new(Surface::new(s.refine(|_, _| 1.0, &mut none).unwrap()));
        let paint = |f: &dyn Fn(DVec3) -> bool| Spec::Painted { mask: Arc::new((0..s.m.t.len()).map(|t| f(s.m.centroid(t))).collect()), smooth: 14, flat: false, shift: Shift::default() };
        let dab = |c: DVec3| c.distance(DVec3::new(5.0, 0.0, 8.0)) < 2.5;
        let p = plan(&s, &paint(&|c| c.z > 25.0 || dab(c)), &Settings::default()).unwrap();
        assert!(p.stray && p.pieces.parts.len() == 2);
        assert!(!p.left.is_empty() && p.left.iter().all(|&t| dab(s.m.centroid(t))));
        let p = plan(&s, &paint(&|c| c.z > 25.0), &Settings::default()).unwrap();
        assert!(!p.stray && p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
        assert!(plan(&s, &paint(&|_| false), &Settings::default()).is_err());
    }

    /// A strip of large triangles has all its corners on the edge of the paint. It goes where it is
    /// painted all the same, at every smoothness, and so does a strip left bare.
    #[test]
    fn a_narrow_strip_of_large_triangles_follows_the_paint() {
        // A square column with a belt 4 mm high round its middle, two triangles to a side.
        let mut m = TriMesh::default();
        let z = [0.0, 20.0, 24.0, 60.0];
        for z in z {
            m.v.extend([(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)].map(|(x, y)| DVec3::new(x, y, z)));
        }
        for l in 0..3u32 {
            for k in 0..4u32 {
                let (a, b) = (l * 4 + k, l * 4 + (k + 1) % 4);
                m.t.extend([[a, b, b + 4], [a, b + 4, a + 4]]);
            }
        }
        m.t.extend([[0, 2, 1], [0, 3, 2], [12, 13, 14], [12, 14, 15]]);
        assert!(m.health().closed() && m.volume() > 0.0);
        let s = Arc::new(Surface::new(m));
        let front = |c: DVec3| c.y < 0.01 && c.z > 20.0 && c.z < 24.0;
        for (smooth, above) in [(1, false), (14, false), (29, false), (60, false), (1, true), (14, true), (29, true), (60, true)] {
            // Everything below the belt and its front, or everything above it but its front.
            let on = |c: DVec3| if above { c.z > 20.0 && !front(c) } else { c.z < 20.0 || front(c) };
            let mask: Vec<bool> = (0..s.m.t.len()).map(|t| on(s.m.centroid(t))).collect();
            let p = plan(&s, &Spec::Painted { mask: Arc::new(mask), smooth, flat: false, shift: Shift::default() }, &Settings { recess: 0.0, ..Default::default() }).unwrap();
            assert_eq!(p.pieces.parts.len(), 2);
            assert!(p.pieces.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
            assert!((p.pieces.parts.iter().map(|m| m.volume()).sum::<f64>() - s.m.volume()).abs() < 1e-3);
            // Just under the surface in the middle of the front and of the sides of the belt.
            for q in [DVec3::new(10.0, 0.01, 22.0), DVec3::new(10.0, 19.99, 22.5), DVec3::new(0.01, 12.0, 22.5)] {
                let holds = |i: usize| keymaster_core::bvh::Bvh::new(&p.pieces.parts[i]).winding(&p.pieces.parts[i], q) != 0;
                let i = (0..2).find(|&i| holds(i)).expect("in one of them");
                let painted = if q.y < 1.0 { !above } else { above };
                assert_eq!(p.pieces.positive[i], painted, "smooth {smooth} above {above} at {q}");
            }
        }
    }
}
