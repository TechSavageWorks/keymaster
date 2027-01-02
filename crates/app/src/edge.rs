//! Moving the outer edge of a finished cut: the line where both parts meet goes somewhere else on
//! the model, and both parts are cut again along it, with their keys and pocket.

use crate::app::App;
use crate::joint::{self, Mode, Open};
use crate::model::{self, Beside, Done, Fit, Link, Part, Plan, Spec};
use crate::theme::{self, hint, slider};
use crate::tug::{Moved as Answer, Worker};
use crate::viewport::{tag, Drag};
use eframe::egui::{Painter, Pos2, Rect, Stroke, Ui, Vec2};
use keymaster_core::bvh::Bvh;
use keymaster_core::cut;
use keymaster_core::glam::{DVec2, DVec3};
use keymaster_core::joints::{self, Joint, Kind, Settings};
use keymaster_core::mesh::TriMesh;
use keymaster_core::select::{Pull, Surface};
use keymaster_core::solid;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Furthest the edge can be moved at once, against the size of the cut.
const FAR: f64 = 0.6;

/// Both parts as one solid, with the line they were cut along.
pub struct Edge {
    pub whole: Part,
    /// Above zero on the first part, as the faces of a cut have it.
    field: Vec<f64>,
    /// How far everything near the line is from it.
    far: HashMap<u32, f64>,
    pub lines: Vec<Vec<DVec3>>,
    /// The furthest it can be moved.
    pub wide: f64,
}

/// Distance to the nearest of some lines.
fn distance(p: DVec3, near: &[(DVec3, DVec3)]) -> f64 {
    let one = |(a, b): &(DVec3, DVec3)| {
        let d = *b - *a;
        p.distance(*a + d * ((p - *a).dot(d) / d.length_squared().max(1e-300)).clamp(0.0, 1.0))
    };
    near.iter().map(one).fold(f64::INFINITY, f64::min)
}

/// The lines two parts still share, over all joints between them.
fn shared(a: &Part, b: &Part, links: &[Arc<Link>]) -> Vec<Vec<DVec3>> {
    // Where a thin edge was taken off one part, only the other still ends right at the line.
    let away = |m: &Part, p: DVec3| m.surf.tree.nearest(m.mesh(), p).map_or(f64::INFINITY, |h| h.p.distance(p));
    let on = |p: DVec3| { let (x, y) = (away(a, p), away(b, p)); x.min(y) < 0.12 && x.max(y) < 1.5 };
    let mut out: Vec<Vec<DVec3>> = Vec::new();
    for r in links.iter().flat_map(|l| l.line()) {
        let step = (r.len() / 24).max(1);
        let spots: Vec<DVec3> = r.iter().step_by(step).copied().collect();
        let held = spots.par_iter().filter(|p| on(**p)).count();
        if held * 2 > spots.len() && !out.iter().any(|o| o.len() == r.len() && o[0].distance(r[0]) < 1e-6) {
            out.push(r);
        }
    }
    out
}

/// The joints between two parts, the one that is open first.
fn between(a: &Part, b: &Part, first: u64) -> Vec<Arc<Link>> {
    let mut l: Vec<Arc<Link>> = a.links.iter().filter(|l| b.links.iter().any(|k| k.contact.id == l.contact.id)).cloned().collect();
    l.sort_by_key(|l| l.contact.id != first);
    l
}

const SORRY: &str = "The edge of this cut can't be moved by itself. Use Move the whole cut.";

impl Edge {
    /// `solid` is both parts as one, `reach` how far along the line a drag is felt.
    pub fn new(solid: TriMesh, a: &Part, b: &Part, id: u64, reach: f64) -> Result<Edge, String> {
        let links = between(a, b, id);
        if shared(a, b, &links).is_empty() {
            return Err(SORRY.into());
        }
        let Done::Combined { part, .. } = model::combined(vec![a.clone(), b.clone()], &Beside::default(), Some(solid)) else { return Err(SORRY.into()) };
        let mut whole = *part;
        // Along needles nothing could be told about how far it is over the surface.
        if let Some(m) = solid::plainer(whole.mesh(), whole.bounds.size().length() * 1e-5) {
            whole = again(&whole, m);
        }
        // These are made again with the new line.
        let mine = |s: &Arc<solid::Seam>| links.iter().any(|l| Arc::ptr_eq(&l.seam, s));
        whole.seams.retain(|s| !mine(s));
        whole.links.retain(|l| !links.iter().any(|k| k.contact.id == l.contact.id));
        whole.keys.retain(|k| !links.iter().any(|l| l.keys.iter().any(|o| Arc::ptr_eq(o, k))));
        Edge::on(whole, a, b, id, reach)
    }

    /// The same where both parts as one are known, as after a move.
    pub fn on(mut whole: Part, a: &Part, b: &Part, id: u64, reach: f64) -> Result<Edge, String> {
        let links = between(a, b, id);
        let lines = shared(a, b, &links);
        let Some(size) = links.first().map(|l| l.size()).filter(|_| !lines.is_empty()) else { return Err(SORRY.into()) };
        let wide = (size * FAR).max(reach * 1.5);
        let ways: Vec<(DVec3, DVec3)> = lines.iter().flat_map(|r| (0..r.len()).map(|i| (r[i], r[(i + 1) % r.len()]))).collect();
        // The line can only bend at triangles, so there have to be some.
        let fine = (reach / 6.0).max(whole.bounds.size().length() / 500.0).max(size / 60.0);
        let line_mesh = threads(&lines);
        let line_tree = Bvh::new(&line_mesh);
        let near = |p: DVec3, r: f64| line_tree.nearest(&line_mesh, p).is_some_and(|h| h.p.distance(p) < r);
        let long = |m: &TriMesh, t: usize| {
            let [a, b, c] = m.tri(t);
            // Each half is asked again, so what only touches the band with a far corner stops early.
            let r = (b - a).length().max((c - b).length()).max((a - c).length());
            if near((a + b + c) / 3.0, wide + r) { if near((a + b + c) / 3.0, wide * 0.4 + r) { fine } else { fine * 3.0 } } else { f64::INFINITY }
        };
        let mut none: Vec<()> = vec![(); whole.mesh().t.len()];
        if let Some(s) = whole.surf.refined(long, &mut none) {
            whole = again(&whole, s.m.clone());
        }
        let s = &whole.surf;
        let reach_of = |part: &Part, p: DVec3| part.surf.tree.nearest(part.mesh(), p).map_or(f64::INFINITY, |h| h.p.distance(p));
        let field: Vec<f64> = s.m.v.par_iter().map(|p| {
            let away = if near(*p, wide * 1.2) { distance(*p, &ways) } else { wide * 1.2 };
            if reach_of(a, *p) <= reach_of(b, *p) { away } else { -away }
        }).collect();
        let far = s.away(&field, wide);
        let e = Edge { field, far, lines: vec![], wide, whole };
        let lines = e.rings(&e.field);
        if lines.is_empty() { Err(SORRY.into()) } else { Ok(Edge { lines, ..e }) }
    }

    fn rings(&self, f: &[f64]) -> Vec<Vec<DVec3>> {
        let s = &self.whole.surf;
        let all = cut::rings(&s.m, &s.nb, f);
        let long = all.first().map_or(0.0, |r| r.length);
        all.into_iter().filter(|r| r.length > long * 0.04).map(|r| r.p).collect()
    }

    /// The spot of the model this far across the line from one of its points: above zero over the
    /// first part.
    pub fn across(&self, from: DVec3, by: f64) -> Option<DVec3> {
        let s = &self.whole.surf;
        let step = (self.wide / 60.0).clamp(1e-3, 0.5);
        let mut way = self.uphill(from)? * by.signum();
        let (mut p, mut gone) = (from, 0.0);
        while gone < by.abs() {
            let d = step.min(by.abs() - gone);
            let h = s.tree.nearest(&s.m, p + way * d)?;
            p = h.p;
            // On over the surface, straight ahead.
            let n = s.m.normal(h.tri);
            way = (way - n * way.dot(n)).try_normalize()?;
            gone += d;
        }
        Some(p)
    }

    /// The way over the surface that goes straight away from the line, onto the first part.
    pub fn uphill(&self, p: DVec3) -> Option<DVec3> {
        let s = &self.whole.surf;
        let one = |t: usize| {
            let [a, b, c] = s.m.tri(t);
            let [x, y, z] = s.m.t[t].map(|v| self.far.get(&v).copied());
            let n = (b - a).cross(c - a);
            Some((n.cross(c - b) * x? + n.cross(a - c) * y? + n.cross(b - a) * z?) / n.length().max(1e-300))
        };
        let h = s.tree.nearest(&s.m, p)?;
        let n = s.m.normal(h.tri);
        // Single triangles may be needles.
        let near = s.tree.in_sphere(&s.m, p, self.wide / 40.0).into_iter().filter(|t| s.m.normal(*t).dot(n) > 0.7);
        let all = near.chain([h.tri]).filter_map(one).sum::<DVec3>();
        (all - n * all.dot(n)).try_normalize()
    }

    /// The line once it runs through this spot, and the pull that takes it there.
    pub fn to(&self, at: DVec3, reach: f64) -> Option<(Pull, Vec<Vec<DVec3>>)> {
        let s = &self.whole.surf;
        let pull = s.pull_to(&self.far, at, reach).filter(|p| p.by.abs() < self.wide * 0.95)?;
        let mut f = self.field.clone();
        s.pull(&mut f, &self.far, &pull);

        Some((pull, self.rings(&f)))
    }
}

/// The same part with other triangles.
fn again(p: &Part, m: TriMesh) -> Part {
    let new = Part::of(&[p], p.name.clone(), p.color, m);
    new.surf.came_from(&p.surf);
    Part { spread: p.spread, seams: p.seams.clone(), links: p.links.clone(), keys: p.keys.clone(), places: p.places.clone(), origin: p.origin.clone(), ..new }
}

/// Lines as triangles without any width, for asking a tree about them.
fn threads(lines: &[Vec<DVec3>]) -> TriMesh {
    let mut m = TriMesh::default();
    for r in lines {
        let from = m.v.len() as u32;
        let n = r.len() as u32;
        m.v.extend(r);
        m.t.extend((0..n).map(|i| [from + i, from + (i + 1) % n, from + i]));
    }
    m
}

/// Cubic mm both parts may share: films far thinner than any gap, which grow with the face.
const OVER: f64 = 0.1;
const FILM: f64 = 1e-4;

/// Both parts after their edge was moved, and their joint opened again.
pub struct Moved {
    pub parts: [Part; 2],
    pub pins: Vec<Part>,
    /// Joints between them before, by id, and the seams those had.
    pub was: Vec<Arc<Link>>,
    pub open: Box<Open>,
    pub note: Option<String>,
    /// Both as one, which a move doesn't change.
    pub whole: Part,
}

impl Moved {
    /// Puts both among the others.
    pub fn settle(&self, parts: &mut Vec<Part>) {
        let old = |id: u64| self.was.iter().any(|l| l.contact.id == id);
        for new in &self.parts {
            if let Some(p) = parts.iter_mut().find(|p| p.id == new.id) {
                *p = Part { name: p.name.clone(), color: p.color, visible: p.visible, ..new.clone() };
            }
        }
        // Loose dowels of the joints that were made again.
        parts.retain(|p| !(p.pin && old(p.of)));
        parts.extend(self.pins.iter().cloned());
        // Other pieces may come from the same cut, and close it again with the same seam.
        let seam = self.open.now_seam(parts);
        for p in parts {
            p.links.retain(|l| !old(l.contact.id));
            for s in &mut p.seams {
                if let Some(new) = seam.as_ref().filter(|_| self.was.iter().any(|l| Arc::ptr_eq(&l.seam, s))) {
                    *s = new.clone();
                }
            }
        }
    }
}

/// The cut along a new line, with every key of the joints before where it was on the new face.
fn planned(s: &Arc<Surface>, field: Vec<f64>, was: &[Arc<Link>], k: &Settings) -> Result<(Plan, bool), String> {
    let (mut plan, ..) = model::plan_on(s, &Spec::Line(Arc::new(field)), k, false, false).map_err(|_| "The edge can't go there: the parts would hang together.")?;
    if plan.pieces.parts.len() != 2 || plan.pieces.positive.iter().filter(|p| **p).count() != 1 {
        return Err("The edge can't go there: a third piece would come off.".into());
    }
    if plan.peel.is_some() {
        return Err("The edge can't go there: too little of one part would be left.".into());
    }
    if plan.fit == Fit::Stuck && k.slide {
        return Err("The edge can't go there: the parts would no longer slide together.".into());
    }
    // Every key goes to the same place on the new face there.
    let faces = &plan.pieces.faces;
    let turned = faces.first().is_some_and(|f| !plan.pieces.positive[f.a]);
    let mut keys: Vec<Joint> = Vec::new();
    let mut fresh = Vec::new();
    for l in was {
        let g = &l.contact.face;
        for j in &l.contact.joints {
            let p = g.frame.at(j.at, g.height(j.at));
            let on = (0..faces.len()).filter(|i| faces[*i].keys && faces[*i].frame.n.dot(g.frame.n).abs() > 0.5).min_by(|x, y| {
                let d = |i: usize| (faces[i].height(faces[i].frame.to_2d(p)) - faces[i].frame.height(p)).abs();
                d(*x).total_cmp(&d(*y))
            });
            let Some(i) = on else { continue };
            let h = &faces[i].frame;
            let way = h.to_2d(p + g.frame.at(DVec2::from_angle(j.angle), 0.0) - g.frame.at(DVec2::ZERO, 0.0)) - h.to_2d(p);
            keys.push(Joint { face: i, at: h.to_2d(p), angle: way.to_angle(), flip: j.flip != turned, ..j.clone() });
        }
    }
    if k.kind != Kind::None {
        joints::check_all(&s.m, &s.tree, faces, &mut keys, k);
        let lost = keys.iter().any(|j| j.problem.is_some());
        if lost {
            fresh = joints::again(&s.m, &s.tree, faces, &keys, k);
        }
    }
    plan.joints = if good(&fresh) > good(&keys) { fresh } else { keys };
    Ok((plan, turned))
}

/// How many keys can be made.
fn good(l: &[Joint]) -> usize {
    l.iter().filter(|j| j.problem.is_none()).count()
}

/// Cuts both parts again along the moved line. `t` is what was shaped on the open joint.
pub fn moved(e: &Edge, pull: &Pull, [a, b]: [&Part; 2], open: &joint::Kept, beside: &Beside, right: DVec3, epoch: u64) -> Result<Box<Moved>, String> {
    let was = between(a, b, open.id);
    let old = was.first().ok_or("This joint is gone.")?;
    let k = &old.contact.settings;
    let s: &Arc<Surface> = &e.whole.surf;
    let mut f = e.field.clone();
    s.pull(&mut f, &e.far, pull);
    let had = was.iter().map(|l| good(&l.contact.joints)).sum::<usize>();
    let (mut plan, mut turned) = planned(s, f.clone(), &was, k)?;
    // A recess may help a thin edge, but not where it takes the place of a key.
    if good(&plan.joints) < had && plan.pieces.faces.iter().any(|f| f.fill.is_some()) && was.iter().all(|l| l.contact.face.fill.is_none()) {
        if let Ok((mut p, t)) = planned(s, f, &was, &Settings { recess: 0.0, ..k.clone() }) {
            if good(&p.joints) > good(&plan.joints) {
                p.settings.recess = k.recess;
                (plan, turned) = (p, t);
            }
        }
    }
    let mut note = None;
    if good(&plan.joints) < had {
        note = Some("A key has no room at the new edge and was left out.".to_string());
    }
    let (made, _) = model::finish(&e.whole, &plan, beside);
    let (pins, made): (Vec<Part>, Vec<Part>) = made.into_iter().partition(|p| p.pin);
    let mut both: Vec<Part> = Vec::new();
    for (i, m) in [(true, a), (false, b)] {
        let at = plan.pieces.positive.iter().position(|p| *p == i).unwrap();
        let new = made[at].clone();
        both.push(Part { id: m.id, name: m.name.clone(), color: m.color, visible: m.visible, spread: m.spread, ..new });
    }
    let [a2, b2]: [Part; 2] = both.try_into().map_err(|_| String::new())?;
    for m in [&a2, &b2] {
        if !m.mesh().health().closed() || m.mesh().volume() <= 0.0 {
            return Err("The parts could not be built with their edge there.".into());
        }
    }
    // The joint nearest to where the open one was.
    let o = open.middle;
    // Both also carry the joints either of them has with other parts, which aren't new.
    let known = |l: &Link| a.links.iter().chain(&b.links).any(|m| m.contact.id == l.contact.id);
    let new: Vec<Arc<Link>> = a2.links.iter().filter(|l| b2.links.iter().any(|m| m.contact.id == l.contact.id) && !known(l)).cloned().collect();
    let link = new.into_iter().min_by(|x, y| x.middle().distance(o).total_cmp(&y.middle().distance(o))).ok_or("The parts no longer meet there.")?;
    // The face may look the other way now.
    let (first, second) = if turned { (b2, a2) } else { (a2, b2) };
    let most = OVER.max(old.size().powi(2) * FILM);
    let over = |l: &[Part; 2]| solid::common(l[0].mesh(), l[1].mesh()).map_or(0.0, |m| m.volume()) > most;
    let mut done = joint::carried(open, first.clone(), second.clone(), link.clone(), right, epoch);
    // What was shaped on the old face may not suit one that is quite different.
    if open.shaped() && done.as_ref().map_or(true, |d| over(&d.1)) {
        done = joint::carried(&open.plain(), first, second, link, right, epoch);
        note = Some("What you shaped with the brush doesn't fit the new edge, so the face is plain again.".into());
    }
    let (open, mut parts, kept) = done?;
    if over(&parts) {
        return Err("The edge can't go there: the parts would run into each other.".into());
    }
    if was[0].contact.face.sunk.is_some() && !open.sinks() {
        note.get_or_insert("The pocket doesn't fit the new edge, so its settings are gone. The keys still line the parts up.".into());
    } else if !kept {
        note.get_or_insert("The pocket has a new outline, to fit the new edge.".into());
    }
    if turned {
        parts.reverse();
    }
    Ok(Box::new(Moved { parts, pins, was, open, note, whole: e.whole.clone() }))
}

// ---- In the app

/// How near the pointer has to be to the line, in points.
const NEAR: f32 = 10.0;

/// The outer edge of the open joint, as it is dragged.
pub struct Rim {
    /// Both parts as one, where that is known already.
    pub whole: Option<Part>,
    ready: Option<Arc<Edge>>,
    asked: bool,
    /// Why it can't be moved.
    why: Option<String>,
    /// How far along the line a drag is felt.
    pub reach: f64,
    size: f64,
    drag: Option<Tug>,
    /// Dots to show where it can be taken.
    dots: Vec<DVec3>,
}

/// The edge in hand.
struct Tug {
    from: DVec3,
    side: usize,
    /// How far a millimeter over the surface goes on the screen, and which way.
    way: Vec2,
    /// How far it is moved, above zero over the first part.
    by: f64,
    worker: Worker,
    asked: Option<DVec3>,
    got: Option<Answer>,
    released: bool,
}

impl Rim {
    pub fn new(size: f64) -> Rim {
        Rim { whole: None, ready: None, asked: false, why: None, reach: size * 0.3, size, drag: None, dots: vec![] }
    }

    pub fn let_go(&mut self) {
        self.drag = None;
    }

    /// Whether something is still being worked out.
    pub fn pending(&self) -> bool {
        let waits = |t: &Tug| t.asked.is_some() && t.got.as_ref().map(|g| g.0 .0) != t.asked;
        self.asked && self.ready.is_none() && self.why.is_none() || self.drag.as_ref().is_some_and(waits)
    }

    /// Lines to draw, and whether each is the one that counts now.
    pub fn shown(&self) -> impl Iterator<Item = (&Vec<DVec3>, bool)> {
        let new = self.drag.as_ref().and_then(|t| t.got.as_ref()?.1.as_ref()).map(|g| &g.1);
        let old = self.ready.iter().flat_map(|e| &e.lines).map(move |l| (l, new.is_none()));
        old.chain(new.into_iter().flatten().map(|l| (l, true)))
    }
}

/// Spots at even distances along a line.
fn spaced(l: &[DVec3], apart: f64) -> Vec<DVec3> {
    let long: f64 = (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum();
    let n = (long / apart).round().max(3.0);
    let (mut out, mut gone) = (Vec::new(), 0.0);
    for i in 0..l.len() {
        let (a, b) = (l[i], l[(i + 1) % l.len()]);
        let d = a.distance(b);
        while out.len() < n as usize && out.len() as f64 * long / n <= gone + d {
            out.push(a.lerp(b, ((out.len() as f64 * long / n - gone) / d.max(1e-12)).clamp(0.0, 1.0)));
        }
        gone += d;
    }
    out
}

impl App {
    /// To the points on the outer edge, seen from the side, or the surface it moves over is hidden.
    pub fn enter_edge(&mut self) {
        let Some(o) = &mut self.joinery.open else { return };
        o.enter(Mode::Edge);
        let n = o.look.frame.n;
        let yaw = if n.x.hypot(n.y) > 0.03 { n.x.atan2(-n.y) } else { self.cam.yaw };
        let pitch = n.z.clamp(-1.0, 1.0).asin();
        self.cam.look(yaw, if pitch > 0.6 { pitch - 0.75 } else { pitch + 0.75 });
        self.pivot = None;
        self.prepare_edge();
    }

    /// Puts both parts together in the background, to know the surface the edge can go over.
    pub fn prepare_edge(&mut self) {
        let Some(o) = self.joinery.open.as_mut().filter(|o| !o.edge.asked && o.mode == Mode::Edge) else { return };
        let part = |id: u64| self.parts.iter().find(|p| p.id == id).cloned();
        let (Some(a), Some(b)) = (part(o.parts[0]), part(o.parts[1])) else { return };
        o.edge.asked = true;
        let (id, reach, epoch) = (o.kept().id, o.edge.reach, self.joinery.epoch);
        let (whole, solid) = (o.edge.whole.take(), o.solid());
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let r = model::guarded(|| match whole {
                Some(w) => Edge::on(w, &a, &b, id, reach),
                None => Edge::new(solid.whole.clone(), &a, &b, id, reach),
            }).unwrap_or_else(Err);
            let _ = tx.send(Done::Edge(epoch, r.map(Arc::new)));
            ctx.request_repaint();
        });
    }

    pub fn edge_ready(&mut self, epoch: u64, r: Result<Arc<Edge>, String>) {
        if self.joinery.epoch != epoch {
            return;
        }
        let Some(o) = &mut self.joinery.open else { return };
        match r {
            Ok(e) => {
                o.edge.dots = e.lines.iter().flat_map(|l| spaced(l, o.edge.size * 0.16)).collect();
                o.edge.ready = Some(e);
            }
            Err(e) => o.edge.why = Some(e),
        }
    }

    /// The side and spot of the edge under the pointer, where it can be seen.
    pub fn edge_under(&self, rect: Rect, at: Pos2) -> Option<(usize, DVec3)> {
        let o = self.joinery.open.as_ref().filter(|o| o.mode == Mode::Edge && o.edge.drag.is_none())?;
        let e = o.edge.ready.as_ref().filter(|_| self.busy.is_none())?;
        let eye = self.cam.eye();
        let mut best: Option<(f32, usize, DVec3)> = None;
        for side in 0..2 {
            for l in &e.lines {
                let seen: Vec<Option<Pos2>> = l.iter().map(|p| self.cam.project(rect, o.look.seen(side, *p))).collect();
                for i in 0..l.len() {
                    let k = (i + 1) % l.len();
                    let (Some(a), Some(b)) = (seen[i], seen[k]) else { continue };
                    let d = b - a;
                    let t = if d.length_sq() > 0.0 { ((at - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                    let far = at.distance(a + d * t);
                    if far < best.map_or(NEAR, |b| b.0) {
                        let p = l[i].lerp(l[k], t as f64);
                        if !o.hidden(eye, o.look.seen(side, p)) {
                            best = Some((far, side, p));
                        }
                    }
                }
            }
        }
        best.map(|b| (b.1, b.2))
    }

    /// Where a script finds the edge on one side: this share of the dots that can be seen.
    pub fn edge_spot(&self, side: usize, share: f64) -> Option<Pos2> {
        let o = self.joinery.open.as_ref()?;
        let eye = self.cam.eye();
        let seen: Vec<Pos2> = o.edge.dots.iter().map(|p| o.look.seen(side, *p)).filter(|p| !o.hidden(eye, *p)).filter_map(|p| self.cam.project(self.view, p)).collect();
        seen.get(((seen.len() as f64 * share) as usize).min(seen.len().saturating_sub(1))).copied()
    }

    pub fn start_edge(&mut self, rect: Rect, side: usize, from: DVec3) {
        let Some(o) = &mut self.joinery.open else { return };
        let Some(e) = o.edge.ready.clone() else { return };
        // From the edge over the part it was taken on.
        let own = e.uphill(from).unwrap_or(DVec3::ZERO) * if side == 0 { 1.0 } else { -1.0 };
        let at = o.look.seen(side, from);
        let pixel = (1.0 / self.cam.pixel(rect, at)) as f32;
        let on = |p: DVec3| self.cam.project(rect, p);
        let step = 0.2 / pixel as f64;
        let mut way = on(at).zip(on(o.look.seen(side, from + own * step))).map_or(Vec2::ZERO, |(a, b)| (b - a) / step as f32);
        // Seen head on the surface hardly shows, and the edge would race off.
        if way.length() < pixel * 0.35 {
            let out = on(o.look.middle(side)).zip(on(at)).map_or(Vec2::DOWN, |(m, p)| p - m);
            let to = if way.length() > pixel * 0.08 { way } else { out };
            way = to.normalized() * pixel * 0.5;
        }
        let known = e.clone();
        let worker = Worker::new(self.ctx.clone(), move || move |w: (DVec3, f64)| known.to(w.0, w.1));
        o.edge.drag = Some(Tug { from, side, way, by: 0.0, worker, asked: None, got: None, released: false });
    }

    /// The pointer is this far from where it took the edge.
    pub fn drag_edge(&mut self, by: Vec2) {
        let Some(o) = &mut self.joinery.open else { return };
        let (reach, Some(e), Some(t)) = (o.edge.reach, o.edge.ready.clone(), &mut o.edge.drag) else { return };
        let own = (by.dot(t.way) / t.way.length_sq().max(1e-6)) as f64;
        let most = e.wide * 0.9;
        t.by = own.clamp(-most, most) * if t.side == 0 { 1.0 } else { -1.0 };
        if let Some(to) = e.across(t.from, t.by).filter(|to| t.asked != Some(*to)) {
            t.asked = Some(to);
            t.worker.ask((to, reach));
        }
        self.follow_edge();
    }

    pub fn release_edge(&mut self) {
        if let Some(t) = self.joinery.open.as_mut().and_then(|o| o.edge.drag.as_mut()) {
            t.released = true;
        }
        self.follow_edge();
    }

    /// Takes what is known of the new line, and has both parts cut along it once it is let go.
    pub fn follow_edge(&mut self) {
        let Some(o) = &mut self.joinery.open else { return };
        let Some(t) = &mut o.edge.drag else { return };
        while let Ok(m) = t.worker.results.try_recv() {
            // Where it can't go it stays where it was.
            if m.1.is_some() {
                t.got = Some(m);
            } else if let Some(g) = &mut t.got {
                g.0 = m.0;
            } else {
                t.got = Some(m);
            }
        }
        if !t.released || self.busy.is_some() {
            return;
        }
        if t.by.abs() < 0.05 {
            return o.edge.let_go();
        }
        if t.got.as_ref().map(|g| g.0 .0) != t.asked {
            return self.ctx.request_repaint();
        }
        let Some(pull) = t.got.as_ref().and_then(|g| g.1.as_ref()).map(|g| g.0) else { return o.edge.let_go() };
        let Some(e) = o.edge.ready.clone() else { return };
        let (kept, ids, right) = (o.kept(), o.parts, o.look.right);
        let part = |id: u64| self.parts.iter().find(|p| p.id == id).cloned();
        let (Some(a), Some(b)) = (part(ids[0]), part(ids[1])) else { return };
        self.joinery.epoch += 1;
        let epoch = self.joinery.epoch;
        o.renew(epoch);
        let beside = Beside::new(&self.parts, &ids);
        self.work("Moving the edge in both parts", move || Done::Edged(epoch, model::guarded(|| moved(&e, &pull, [&a, &b], &kept, &beside, right, epoch)).unwrap_or_else(Err)));
    }

    pub fn edge_tools(&mut self, ui: &mut Ui) {
        hint(ui, "The yellow line is where both parts meet on the outside. Drag any spot of it over the model. Both parts are cut again to match, with their keys and pocket.");
        let Some(o) = &mut self.joinery.open else { return };
        if let Some(w) = &o.edge.why {
            let bad = theme::of(ui).bad;
            ui.label(eframe::egui::RichText::new(w).small().color(bad));
            return;
        }
        if o.edge.ready.is_none() {
            hint(ui, "Getting the surface around it ready…");
        }
        ui.horizontal(|ui| {
            ui.label("Follows").on_hover_text("How much of the line comes along on each side of the spot you drag");
            slider(ui, &mut o.edge.reach, o.edge.size * 0.05..=o.edge.size, " mm");
        });
    }

    /// Dots where the edge can be taken, and what the pointer does there.
    pub fn edge_marks(&self, paint: &Painter, rect: Rect, h: Pos2, pal: &theme::Palette) {
        let Some(o) = &self.joinery.open else { return };
        let eye = self.cam.eye();
        let dot = |p: DVec3, hot: bool| {
            if let Some(q) = self.cam.project(rect, p).filter(|_| !o.hidden(eye, p)) {
                paint.circle(q, if hot { 7.0 } else { 5.0 }, if hot { pal.accent } else { pal.text }, Stroke::new(2.0, if hot { pal.text } else { pal.accent }));
            }
        };
        if let Some(t) = &o.edge.drag {
            if let Some(to) = t.asked {
                dot(o.look.seen(t.side, to), true);
            }
            if let Drag::JointEdge(_) = self.drag {
                tag(paint, h, &format!("Moving the edge {:.1} mm", t.by.abs()), pal.accent, pal);
            }
            return;
        }
        for side in 0..2 {
            o.edge.dots.iter().for_each(|p| dot(o.look.seen(side, *p), false));
        }
        if let Some((side, p)) = self.edge_under(rect, h).filter(|_| self.drag == Drag::None) {
            dot(o.look.seen(side, p), true);
            tag(paint, h, "Edge of the cut. Drag to move it, both parts follow", pal.accent, pal);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keymaster_core::mesh::box_mesh;

    fn sound(l: [&Part; 2], whole: f64) {
        for p in l {
            assert!(p.mesh().health().closed() && p.mesh().volume() > 0.0, "{}", p.name);
        }
        let over = solid::common(l[0].mesh(), l[1].mesh()).map_or(0.0, |m| m.volume());
        assert!(over < 0.05, "they share {over}");
        let Done::Combined { part, .. } = model::combine(l.map(|p| p.clone()).to_vec(), &Beside::default()) else { panic!("not combined") };
        assert!((part.mesh().volume() - whole).abs() < whole * 1e-3, "{} of {whole}", part.mesh().volume());
    }

    /// A spot of the edge goes up, then another one down. Both parts stay closed, share the new
    /// line, and keep the key, the pocket and what was shaped.
    #[test]
    fn the_edge_of_a_cut_can_be_moved() {
        for kind in [Kind::Peg, Kind::Dowel] {
            let p = Part::new("Box".into(), 0, box_mesh(DVec3::new(-15.0, -15.0, -40.0), DVec3::new(15.0, 15.0, 40.0)));
            let s = Settings { kind, ..Settings::default() };
            let plan = model::plan(&p.surf, &Spec::Plane { o: DVec3::Z * 5.0, n: DVec3::Z, only: vec![] }, &s).unwrap();
            let mut parts: Vec<Part> = model::finish(&p, &plan, &Beside::default()).0.into_iter().filter(|p| !p.pin).collect();
            for (at, by) in [(DVec3::new(15.0, 0.0, 5.0), 4.0), (DVec3::new(-3.0, -15.0, 5.0), -3.0)] {
                let mut o = joint::opened(&parts, at);
                o.deepen(1.6);
                let [a, b] = o.parts.map(|id| parts.iter().find(|p| p.id == id).unwrap().clone());
                let up = if a.bounds.max.z > 39.0 { 1.0 } else { -1.0 };
                let kept = o.kept();
                let e = Edge::new(o.solid().whole.clone(), &a, &b, kept.id, 6.0).unwrap();
                assert_eq!(e.lines.len(), 1);
                assert!(e.lines[0].iter().all(|p| (p.z - 5.0).abs() < 5.0));
                let to = e.across(at, by * up).unwrap();
                assert!((to.z - at.z - by).abs() < 0.3, "{to}");
                let (pull, line) = e.to(to, 6.0).unwrap();
                let ways: Vec<_> = (0..line[0].len()).map(|i| (line[0][i], line[0][(i + 1) % line[0].len()])).collect();
                assert!(distance(to, &ways) < 0.3, "{}", distance(to, &ways));
                let m = moved(&e, &pull, [&a, &b], &kept, &Beside::default(), DVec3::X, 1).unwrap();
                sound([&m.parts[0], &m.parts[1]], 72000.0);
                for p in &m.parts {
                    assert!(p.surf.tree.nearest(p.mesh(), to).unwrap().p.distance(to) < 0.05);
                }
                assert_eq!(m.parts[0].links.len(), 1);
                assert!(m.open.joints.iter().any(|j| j.problem.is_none()), "{kind:?} lost its key");
                parts = m.parts.to_vec();
            }
        }
    }

    /// A part in the middle has a joint at both ends. Moving the edge of one leaves the other alone.
    #[test]
    fn the_joint_at_the_other_end_stays() {
        let cut = |p: &Part, z: f64| {
            let plan = model::plan(&p.surf, &Spec::Plane { o: DVec3::Z * z, n: DVec3::Z, only: vec![] }, &Settings::default()).unwrap();
            model::finish(p, &plan, &Beside::default()).0
        };
        let mut parts = cut(&Part::new("Box".into(), 0, box_mesh(DVec3::new(-15.0, -15.0, -40.0), DVec3::new(15.0, 15.0, 40.0))), 20.0);
        let i = parts.iter().position(|p| p.bounds.min.z < -39.0).unwrap();
        let low = parts.remove(i);
        parts.extend(cut(&low, -15.0));
        // First the joint that was made first, then the other.
        for (z, by) in [(20.0, 4.0), (-15.0, -4.0)] {
            let at = DVec3::new(15.0, 0.0, z);
            let o = joint::opened(&parts, at);
            let [a, b] = o.parts.map(|id| parts.iter().find(|p| p.id == id).unwrap().clone());
            let up = if a.bounds.center().z > b.bounds.center().z { 1.0 } else { -1.0 };
            let kept = o.kept();
            let e = Edge::new(o.solid().whole.clone(), &a, &b, kept.id, 6.0).unwrap();
            let (pull, _) = e.to(e.across(at, by * up).unwrap(), 6.0).unwrap();
            let m = moved(&e, &pull, [&a, &b], &kept, &Beside::default(), DVec3::X, 1).unwrap();
            sound([&m.parts[0], &m.parts[1]], o.solid().whole.volume());
            m.settle(&mut parts);
            assert_eq!(joint::find(&parts).len(), 2, "both can still be opened");
        }
        let Done::Combined { part, .. } = model::combine(parts, &Beside::default()) else { panic!("not combined") };
        assert!((part.mesh().volume() - 72000.0).abs() < 5.0, "{}", part.mesh().volume());
        assert_eq!(part.surf.shells().count, 1);
    }
}
