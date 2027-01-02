//! Changing a joint by hand after the cut: both faces laid open, brushes on them, and their keys.
//! Whatever is done on one part, the other one follows.

use crate::app::{App, Tool, SHAPES};
use crate::camera::Camera;
use crate::edge::{self as rim, Moved, Rim};
use crate::model::{self, Beside, Done, Link, Part};
use crate::render::{rgba, Act, GpuMesh, Item, ItemKind, Line, View};
use crate::theme::{self, bold, hint, number, primary, row, segmented, slider, PARTS};
use crate::viewport::{tag, Drag};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::cap;
use keymaster_core::cap::Frame;
use keymaster_core::cut::CutFace;
use keymaster_core::glam::{DVec2, DVec3};
use keymaster_core::grips::{Edge, Hold};
use keymaster_core::joints::{self, Joint, Kind, Settings};
use keymaster_core::laid::{Look, Shown};
use keymaster_core::mesh::TriMesh;
use keymaster_core::pocket::{Form, Limits, SHALLOW};
use keymaster_core::select::Surface;
use keymaster_core::shape::{Bench, Brush, Relief};
use keymaster_core::solid::Seam;
use std::sync::Arc;

/// Two parts that meet in a joint.
pub struct Spot {
    pub parts: [u64; 2],
    /// Middle of the cut face, on the first part.
    pub at: DVec3,
    pub link: Arc<Link>,
    /// Why it can't be changed.
    pub why: Option<&'static str>,
}

/// Which change of which joint a result belongs to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Ticket {
    epoch: u64,
    want: u64,
}

/// Both parts as made by one change.
pub struct Made {
    surfs: [Arc<Surface>; 2],
    t: Vec<f64>,
    joints: Vec<Joint>,
    settings: Settings,
    shown: [Arc<Shown>; 2],
    bench: Arc<Bench>,
    /// Without the keys, for while they are moved.
    bare: [Arc<Shown>; 2],
}

/// A point of an outline to drag.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grip {
    /// Of a key, at its foot or its tip.
    Key(usize, Edge, Hold),
    /// Of the wall of a pocket, or of what stands in it, at the rim or the floor.
    Wall(usize, Edge, Hold),
}

impl Grip {
    /// The same one while it is dragged: what was between two points is one itself by then.
    fn now(self) -> Grip {
        let is = |h: Hold| if let Hold::After(k) = h { Hold::Point(k + 1) } else { h };
        match self {
            Grip::Key(i, e, h) => Grip::Key(i, e, is(h)),
            Grip::Wall(i, e, h) => Grip::Wall(i, e, is(h)),
        }
    }
}

/// What a point belonged to when it was taken, so that a drag is always one step from there.
struct Held {
    from: DVec2,
    joint: Option<Joint>,
    form: Option<Form>,
}

/// A point on the screen.
struct Dot {
    grip: Grip,
    side: usize,
    at: Pos2,
}

pub struct Pair {
    parts: [Part; 2],
    pins: Vec<TriMesh>,
    link: Arc<Link>,
    made: Made,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Face,
    /// The line where the cut meets the outside.
    Edge,
    Pocket,
    Keys,
}

#[derive(Clone, Copy, PartialEq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Hand {
    Raise,
    Carve,
    Smooth,
    Flatten,
    Restore,
}

/// Where to go once the parts are ready.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Next {
    List,
    Tool(Tool),
    /// Join both parts and set the cut up again.
    Recut,
}

/// A joint being worked on.
pub struct Open {
    pub parts: [u64; 2],
    id: u64,
    bench: Arc<Bench>,
    pub look: Look,
    t: Vec<f64>,
    pub joints: Vec<Joint>,
    settings: Settings,
    /// The keys as they were last set by hand. What is shaped or moved may make them narrower,
    /// and they get their size back where there is room again.
    wished: Vec<Joint>,
    /// From the pointer to the middle of the key it moves.
    grab: DVec2,
    held: Option<Held>,
    /// What the pocket looks like, and how far it may go.
    form: Option<Form>,
    limits: Option<Arc<Limits>>,
    /// Why the last change stopped before it got where it was to go.
    stop: Option<&'static str>,
    /// Whether a wall of the pocket was moved in to make it deeper.
    eased: bool,
    /// Seams of other joints between these two parts.
    others: Vec<Arc<Seam>>,
    /// The cut face as it is now, for placing keys on it.
    face: CutFace,
    room: joints::Measured,
    /// Every state the parts were in, for going back. The last entry isn't always the current one.
    made: Vec<Arc<Made>>,
    now: Arc<Made>,
    epoch: u64,
    want: u64,
    done: u64,
    working: bool,
    next: Option<Next>,
    pub mode: Mode,
    pub picked: Option<usize>,
    pub edge: Rim,
    meshes: Option<Meshes>,
}

/// What is on the graphics card, and what it was made from.
struct Meshes {
    bare: bool,
    of: Arc<Made>,
    body: [GpuMesh; 2],
    face: [GpuMesh; 2],
    keys: Vec<(GpuMesh, usize, bool)>,
}

/// A cut to set up again.
pub enum Again {
    /// At this plane, only at these spots.
    Flat(DVec3, DVec3, Vec<DVec3>),
    /// The surface, its colors, and what is painted.
    Painted(Arc<Surface>, Option<Arc<keymaster_core::color::Coat>>, Vec<bool>),
}

#[derive(Default)]
pub struct Joinery {
    stamp: Vec<usize>,
    pub known: bool,
    seeking: bool,
    pub list: Vec<Spot>,
    pub open: Option<Box<Open>>,
    /// Open the only joint there is right away.
    alone: bool,
    /// Joint in the list under the pointer.
    over: Option<usize>,
    before: Option<Camera>,
    /// The joint to go on with once it is found again, as after undo.
    back: Option<(DVec3, Mode)>,
    pub epoch: u64,
}

const MOVING: &str = "Changing the pocket in both parts";
const NOTHING_HERE: &str = "The keys here were made too close to something else.";

/// The joints between parts that can be opened.
pub fn find(parts: &[Part]) -> Vec<Spot> {
    let mut out: Vec<Spot> = Vec::new();
    let mut seen: Vec<u64> = Vec::new();
    for l in parts.iter().rev().flat_map(|p| p.links.iter().rev()) {
        let id = l.contact.id;
        if seen.contains(&id) {
            continue;
        }
        seen.push(id);
        // Later cuts leave the joint on every piece, but only some of them still have the face.
        let has: Vec<(&Part, &Arc<Link>)> = parts.iter().filter(|p| !p.pin).filter_map(|p| Some((p, p.links.iter().rev().find(|k| k.contact.id == id)?))).collect();
        let share = |second: bool| -> Vec<f64> { has.iter().map(|(p, l)| l.contact.share(p.mesh(), &p.surf.tree, second)).collect() };
        let all = [share(false), share(true)];
        // The two that hold most of it, one on each side.
        let pairs = (0..has.len()).flat_map(|i| (0..has.len()).map(move |j| (i, j))).filter(|&(i, j)| i != j && all[0][i] > 0.2 && all[1][j] > 0.2);
        let Some((i, j)) = pairs.max_by(|p, q| (all[0][p.0] + all[1][p.1]).total_cmp(&(all[0][q.0] + all[1][q.1]))) else { continue };
        // Pegs reach over to the other side, so the two don't count for each other.
        let more = |k: usize, not: [usize; 2]| (0..has.len()).filter(|i| !not.contains(i)).any(|i| all[k][i] > 0.04);
        let split = more(0, [i, j]) || more(1, [i, j]);
        let ((a, l), (b, k)) = (has[i], has[j]);
        let why = if l.contact.settings.kind == Kind::Moving {
            Some("A joint that moves can't be shaped by hand. Combine both parts to change it, then cut again.")
        } else if !l.contact.agrees(&k.contact) {
            Some("One of these was turned or resized by itself. Undo that to change the joint.")
        } else if split {
            Some("A later cut runs through this joint. Combine those parts first.")
        } else {
            None
        };
        let f = &l.contact.face;
        let c = f.outline[0].iter().sum::<DVec2>() / f.outline[0].len() as f64;
        out.push(Spot { parts: [a.id, b.id], at: f.frame.at(c, f.height(c)), link: l.clone(), why });
    }
    out.reverse();
    // One cut can leave a strip beside the real joint that is too narrow for anything. It goes
    // along with the other one, and on its own in the list it would only be in the way.
    let bare = |s: &Spot| s.link.contact.joints.is_empty() && !s.link.contact.roomy();
    let real: Vec<[u64; 2]> = out.iter().filter(|s| !bare(s)).map(|s| s.parts).collect();
    out.retain(|s| !bare(s) || !real.iter().any(|p| *p == s.parts || [p[1], p[0]] == s.parts));
    out
}

fn longest(joints: &[Joint]) -> f64 {
    joints.iter().map(|j| j.length).fold(0.0, f64::max)
}

fn plain(l: &[Arc<Seam>]) -> Vec<&Seam> {
    l.iter().map(|s| s.as_ref()).collect()
}

fn form(f: &CutFace) -> Option<Form> {
    f.sunk.as_ref().filter(|s| !s.raw()).map(|s| s.form.clone())
}

fn open(a: Part, b: Part, link: Arc<Link>, right: DVec3, epoch: u64) -> Result<Box<Open>, String> {
    let c = &link.contact;
    let mut others: Vec<Arc<Seam>> = Vec::new();
    for s in a.seams.iter().chain(&b.seams) {
        if !Arc::ptr_eq(s, &link.seam) && !others.iter().any(|o| Arc::ptr_eq(s, o)) {
            others.push(s.clone());
        }
    }
    let bench = Arc::new(Bench::open(a.mesh(), b.mesh(), c, &link.seam, &plain(&others))?.worked(&plain(&others)));
    let face = &bench.contact.face;
    let look = Look::new(face, longest(&c.joints), right);
    let t = bench.start.t.clone();
    let view = |m: &TriMesh, i: usize| Arc::new(Shown::new(m, i, &bench, &t, c.settings.gap, &look));
    let bare = [0, 1].map(|i| view(bench.bare(i), i));
    let shown = [view(a.mesh(), 0), view(b.mesh(), 1)];
    let now = Arc::new(Made { surfs: [a.surf.clone(), b.surf.clone()], t: t.clone(), joints: c.joints.clone(), settings: c.settings.clone(), shown, bench: bench.clone(), bare });
    Ok(Box::new(Open {
        parts: [a.id, b.id],
        id: c.id,
        face: bench.face(&t),
        look,
        t,
        joints: c.joints.clone(),
        settings: c.settings.clone(),
        wished: c.joints.clone(),
        grab: DVec2::ZERO,
        held: None,
        form: form(face),
        limits: bench.limits().map(Arc::new),
        stop: None,
        eased: false,
        others,
        room: Default::default(),
        made: vec![now.clone()],
        now,
        epoch,
        want: 0,
        done: 0,
        working: false,
        next: None,
        mode: Mode::Face,
        picked: None,
        edge: Rim::new(link.size()),
        meshes: None,
        bench,
    }))
}

/// What was done to a joint by hand, to do it again on a cut that is a little different.
pub struct Kept {
    pub id: u64,
    /// Middle of the face.
    pub middle: DVec3,
    frame: Frame,
    shape: Option<Relief>,
    /// The pocket, and whether it is another one than was cut.
    form: Option<(Form, bool)>,
}

impl Kept {
    pub fn shaped(&self) -> bool {
        self.shape.is_some()
    }

    /// The same without what was shaped with the brush.
    pub fn plain(&self) -> Kept {
        Kept { shape: None, form: self.form.clone(), ..*self }
    }
}

/// Opens the joint of two parts that were cut again, with what was done to the one before.
/// Says whether the pocket could stay as it was.
pub fn carried(k: &Kept, a: Part, b: Part, link: Arc<Link>, right: DVec3, epoch: u64) -> Result<(Box<Open>, [Part; 2], bool), String> {
    let mut o = open(a.clone(), b.clone(), link.clone(), right, epoch)?;
    let f = o.look.frame;
    let mut same = true;
    let mut any = false;
    if let (Some((was, true)), Some(now)) = (&k.form, o.form.clone()) {
        let along = f.to_2d(f.o + k.frame.at(was.along, 0.0) - k.frame.at(DVec2::ZERO, 0.0)) - f.to_2d(f.o);
        let there = was.placed(along.normalize_or(DVec2::X), |p| f.to_2d(k.frame.at(p, k.frame.height(f.o))));
        let fits = |l: &Form| o.limits.as_ref().is_some_and(|m| m.allow(l).is_ok());
        if fits(&there) {
            o.form = Some(there);
        } else if let Some(l) = o.limits.as_ref().and_then(|m| m.eased(&there)) {
            o.form = Some(l);
        } else {
            same = false;
            o.deepen(was.deep);
            let f = o.form.clone().unwrap_or(now);
            o.reform(|k| Form { corner: was.corner * k, gap: f.gap + (was.gap - f.gap) * k, ..f.leaning(was.lean() * k) });
        }
        any = o.pocket_changed();
    }
    if let Some(r) = &k.shape {
        let up = f.n.dot(k.frame.n);
        for i in (0..o.t.len()).filter(|i| o.bench.free[*i]) {
            let p = k.frame.to_2d(f.at(o.bench.start.node(i), o.bench.cap[i]));
            o.t[i] = r.at(p) * up;
        }
        o.t = o.bench.settled(&o.t);
        any = true;
    }
    if !any {
        return Ok((o, [a, b], same));
    }
    let p = build(o.change(), &link, [&a, &b])?;
    let made = Arc::new(p.made);
    o.go_to(made.clone());
    o.made = vec![made];
    Ok((o, p.parts, same))
}

/// A joint whose keys and gaps were made again.
pub struct Refit {
    pub parts: [Part; 2],
    pub pins: Vec<TriMesh>,
    pub link: Arc<Link>,
    /// Keys that no longer fit.
    pub lost: usize,
}

/// After both parts were resized: the gap goes back to what it was before, magnets keep their
/// real size, and keys get at least as thick as prints. None where there is no gap to keep.
pub fn refit(a: Part, b: Part, link: &Arc<Link>, by: f64) -> Result<Option<Refit>, String> {
    let c = &link.contact;
    if c.joints.is_empty() && c.face.sunk.is_none() && c.face.fill.is_none() && c.face.relief.is_none() {
        return Ok(None);
    }
    let mut o = open(a.clone(), b.clone(), link.clone(), DVec3::X, 0)?;
    let s = &mut o.settings;
    s.gap /= by;
    if s.kind == Kind::Magnet {
        (s.magnet_width, s.magnet_height) = (s.magnet_width / by, s.magnet_height / by);
    }
    for j in o.wished.iter_mut().filter(|j| j.rail == 0.0) {
        match s.kind {
            Kind::Magnet => (j.width, j.length) = (s.magnet_width, s.magnet_height),
            _ => j.width = j.width.max(s.smallest),
        }
    }
    match &mut o.form {
        Some(f) => f.gap /= by,
        None if c.face.sunk.is_some() || c.face.fill.is_some() => return Err("The pocket here can't be made again.".into()),
        None => {}
    }
    o.reshape();
    // What no longer fits where it was may still fit somewhere else, or as a smaller kind.
    let good = |l: &[Joint]| l.iter().filter(|j| j.problem.is_none()).count();
    let had = good(&c.joints);
    if good(&o.joints) < had {
        let fresh = joints::place(&o.bench.whole, &o.bench.tree, std::slice::from_ref(&o.face), &o.settings);
        if good(&fresh) > good(&o.joints) {
            (o.wished, o.joints) = (fresh.clone(), fresh);
        }
    }
    let p = build(o.change(), link, [&a, &b])?;
    let has = good(&p.made.joints);
    Ok(Some(Refit { parts: p.parts, pins: p.pins, link: p.link, lost: had.saturating_sub(has) }))
}

/// The joint nearest to a spot, opened.
#[cfg(test)]
pub fn opened(parts: &[Part], near: DVec3) -> Box<Open> {
    let l = find(parts).into_iter().min_by(|a, b| a.at.distance(near).total_cmp(&b.at.distance(near))).unwrap();
    assert!(l.why.is_none(), "{:?}", l.why);
    let [a, b] = l.parts.map(|id| parts.iter().find(|p| p.id == id).unwrap().clone());
    open(a, b, l.link.clone(), DVec3::X, 1).unwrap()
}

/// A change to a joint, to be worked out.
struct Change {
    bench: Arc<Bench>,
    bare: [Arc<Shown>; 2],
    look: Look,
    t: Vec<f64>,
    joints: Vec<Joint>,
    settings: Settings,
    form: Option<Form>,
    others: Vec<Arc<Seam>>,
}

/// Both parts with a new shape and keys, from the ones that are there now.
fn build(mut c: Change, old: &Link, [a, b]: [&Part; 2]) -> Result<Box<Pair>, String> {
    if let Some(f) = c.form.as_ref().filter(|f| Some(*f) != form(&c.bench.contact.face).as_ref()) {
        let (next, t) = c.bench.walled(f, &c.t, &plain(&c.others))?;
        let face = next.face(&next.settled(&t));
        c.joints = joints::fitted(&next.whole, &next.tree, std::slice::from_ref(&face), &c.joints, &c.settings);
        c.bare = [0, 1].map(|i| Arc::new(Shown::new(next.bare(i), i, &next, &next.start.t, c.settings.gap, &c.look)));
        (c.bench, c.t) = (Arc::new(next), t);
    }
    let Change { bench, bare, look, t, joints, settings, .. } = c;
    let (look, s) = (&look, &settings);
    let made = bench.build(&t, &joints, s)?;
    let seam = Arc::new(made.seam);
    let keys: Vec<Arc<TriMesh>> = made.keys.into_iter().map(Arc::new).collect();
    let link = Arc::new(Link { contact: made.contact, seam: seam.clone(), keys: keys.clone(), rings: old.rings.clone() });
    let c = &link.contact;
    let mut i = 0;
    let parts = made.parts.map(|m| {
        let was = [a, b][i];
        let m = m.without_specks(s.thinnest).unwrap_or(m);
        let mut p = Part::of(&[was], was.name.clone(), was.color, m);
        p.surf.came_from(&was.surf);
        p.id = was.id;
        p.spread = was.spread;
        p.visible = was.visible;
        p.places = was.places.clone();
        p.origin = was.origin.clone();
        p.links = was.links.iter().map(|l| if l.contact.id == c.id { link.clone() } else { l.clone() }).collect();
        p.seams = was.seams.iter().map(|s| if Arc::ptr_eq(s, &old.seam) { seam.clone() } else { s.clone() }).collect();
        p.keys = was.keys.iter().filter(|k| !old.keys.iter().any(|o| Arc::ptr_eq(o, k))).cloned().collect();
        let own = |j: &Joint| j.swapped(s) == (i == 1);
        p.keys.extend(c.joints.iter().filter(|j| j.problem.is_none()).zip(&keys).filter(|(j, _)| own(j)).map(|(_, k)| k.clone()));
        i += 1;
        p
    });
    let t = c.face.relief.as_ref().map_or_else(|| vec![0.0; t.len()], |r| r.t.clone());
    let shown = [0, 1].map(|i| Arc::new(Shown::new(parts[i].mesh(), i, &bench, &t, s.gap, look)));
    let made_now = Made { surfs: [parts[0].surf.clone(), parts[1].surf.clone()], t, joints: c.joints.clone(), settings: s.clone(), shown, bench, bare };
    Ok(Box::new(Pair { parts, pins: made.pins, link, made: made_now }))
}

/// Changes every joint of finished parts as a person might: strokes that raise, carve and smooth,
/// then a key that is moved, turned and reshaped, then the pocket. Twice, with the joint closed in between. For
/// `--review` and tests. Says what couldn't be done.
pub fn tried(mut parts: Vec<Part>, seed: usize, edges: bool) -> (Vec<Part>, Vec<String>) {
    let mut said = Vec::new();
    let mut k = seed as f64 * 0.37;
    let mut dice = || {
        k += 0.618_033_988_75;
        (k * 7.31).fract()
    };
    for round in 0..2 {
        let list = find(&parts);
        said.push(format!("{} joints, {} open", list.len(), list.iter().filter(|s| s.why.is_none()).count()));
        for s in list.into_iter().filter(|s| s.why.is_none()).take(4) {
            let at = s.parts.map(|id| parts.iter().position(|p| p.id == id).unwrap());
            let [a, b] = at.map(|i| parts[i].clone());
            let t = std::time::Instant::now();
            let mut o = match open(a.clone(), b.clone(), s.link.clone(), DVec3::X, 1) {
                Ok(o) => o,
                Err(e) => {
                    said.push(format!("NOT OPENED {e}"));
                    continue;
                }
            };
            let opened = t.elapsed().as_secs_f64();
            // Which kind of joint it is: one that follows a curved seam is made a pocket on opening.
            let face = &s.link.contact.face;
            let kind = match (&face.sunk, &o.form) {
                (Some(k), Some(_)) if k.raw() => "CURVED pocket",
                (Some(k), None) if k.raw() => "CURVED, NOT MADE",
                (Some(_), _) => "flat pocket",
                (None, _) if face.fill.is_some() => "recess without a pocket",
                _ => "plain",
            };
            let why = |o: &Open| o.joints.iter().map(|j| format!("{:.1} wide {:.1} long {}", j.width, j.length, j.problem.unwrap_or("good"))).collect::<Vec<_>>().join(", ");
            let was = why(&o);
            o.reshape();
            let stuck = |o: &Open| o.limits.as_ref().zip(o.form.as_ref()).and_then(|(l, f)| l.allow(f).err());
            if let Some(why) = stuck(&o) {
                said.push(format!("STUCK from the start: {why}"));
            }
            said.push(format!("{kind}, opened {opened:.1}s, keys {was} then {}", why(&o)));
            let room = o.bench.room();
            if room < 0.9 {
                said.push(format!("NO ROOM on {:.0}% of the face", 100.0 - room * 100.0));
            }
            let free: Vec<usize> = (0..o.t.len()).filter(|k| o.bench.free[*k]).collect();
            let size = o.look.size;
            // EDIT=edge moves only the outer edges.
            let only = std::env::var("EDIT").is_ok_and(|e| e == "edge");
            let calm = std::env::var("CALM").is_ok();
            for i in 0..if only || calm { 0 } else { 6 } {
                if free.is_empty() {
                    said.push("nothing to shape".into());
                    break;
                }
                let c = o.bench.start.node(free[(dice() * free.len() as f64) as usize % free.len()]);
                let way = DVec2::from_angle(dice() * 6.3) * size * 0.02;
                let r = size * (0.08 + 0.25 * dice());
                let (brush, by) = match i % 3 {
                    0 => (Brush::Push, r * 0.09),
                    1 => (Brush::Push, -r * 0.09),
                    _ => (Brush::Smooth, 0.2),
                };
                for n in 0..12 {
                    o.bench.dab(&mut o.t, brush, c + way * n as f64, r, by);
                }
            }
            o.reshape();
            let keep = o.joints.iter().filter(|j| j.problem.is_none()).count();
            if !o.joints.is_empty() && !only {
                let at = o.joints[0].at + DVec2::from_angle(dice() * 6.3) * size * 0.1;
                o.move_key(0, at);
                o.joints[0].angle += 0.3;
                o.wished = o.joints.clone();
                o.reshape();
            }
            // Two points of a key, then the pocket's numbers and two of its points.
            let mut pulled = (0, 0);
            if let Some(j) = o.joints.first_mut().filter(|j| j.rail == 0.0 && !only) {
                (j.lean, j.corner) = (Some(dice() * 20.0), dice() * j.width * 0.3);
                o.wished = o.joints.clone();
                o.reshape();
            }
            if let Some(f) = o.form.clone().filter(|_| !only) {
                let (long, wide) = f.size();
                let (deep, lean, corner) = (f.deep * (0.6 + 2.0 * dice()), dice() * 30.0, dice() * 0.3 * wide);
                let by = (0.8 + 0.3 * dice(), 0.8 + 0.3 * dice());
                o.deepen(deep);
                let f = o.form.clone().unwrap();
                o.reform(|k| f.sized(long * (1.0 + (by.0 - 1.0) * k), wide * (1.0 + (by.1 - 1.0) * k)));
                let f = o.form.clone().unwrap();
                o.reform(|k| Form { corner: corner * k, ..f.leaning(lean * k) });
                let f = o.form.as_ref().unwrap();
                said.push(format!("pocket {:.2} deep, {:.0} degrees, {:.2} round, {:.1} by {:.1} of {long:.1} by {wide:.1}", f.deep, f.lean(), f.corner, f.size().0, f.size().1));
            }
            for i in 0..if only { 0 } else { 4 } {
                let k = (dice() * 97.0) as usize;
                let way = DVec2::from_angle(dice() * 6.3) * size * (0.03 + 0.12 * dice());
                let (edge, alone) = (if dice() < 0.5 { Edge::Base } else { Edge::Top }, dice() < 0.3);
                let g = if i < 2 {
                    let Some(b) = o.joints.first().filter(|j| j.problem.is_none()).and_then(|j| j.band(&o.settings)) else { continue };
                    let edge = if o.settings.kind == Kind::Peg { edge } else { Edge::Base };
                    let h = b.holds(edge);
                    Grip::Key(0, edge, h[k % h.len()].0)
                } else {
                    let Some(f) = &o.form else { continue };
                    let w = k % f.walls.len();
                    let h = f.walls[w].holds(edge);
                    Grip::Wall(w, edge, h[k % h.len()].0)
                };
                let was = (o.joints.clone(), o.form.clone());
                o.hold(g, DVec2::ZERO);
                o.pull(g, way, alone);
                o.held = None;
                pulled.0 += (was.0 != o.joints) as usize;
                pulled.1 += (was.1 != o.form) as usize;
            }
            said.push(format!("pulled {} on the key, {} on the walls{}", pulled.0, pulled.1, if o.form.is_none() { ", no walls" } else { "" }));
            let t = std::time::Instant::now();
            match (!only).then(|| build(o.change(), &s.link, [&a, &b])).transpose() {
                Err(e) => said.push(format!("NOT BUILT {e}")),
                Ok(None) => {}
                Ok(Some(p)) => {
                    let high = p.made.t.iter().fold((0.0f64, 0.0f64), |r, t| (r.0.min(*t), r.1.max(*t)));
                    let kept = p.made.joints.iter().filter(|j| j.problem.is_none()).count();
                    said.push(format!("{round}: shaped {:.2} to {:.2}, keys {} then {keep} then {kept}, opened {opened:.1}s built {:.1}s", high.0, high.1, s.link.contact.joints.len(), t.elapsed().as_secs_f64()));
                    let lap = keymaster_core::solid::common(p.parts[0].mesh(), p.parts[1].mesh()).unwrap_or_default();
                    said.push(format!("in each other {:.4} at {:.1} over {:.2}, face {:?}", lap.volume(), lap.bounds().center(), lap.bounds().size(), o.look.frame));
                    let [a, b] = p.parts;
                    (parts[at[0]], parts[at[1]]) = (a, b);
                }
            }
            // Then the outer edge, from any spot of it.
            if !edges {
                continue;
            }
            let list = find(&parts);
            let Some(s) = list.iter().filter(|x| x.why.is_none() && x.parts == s.parts).min_by(|x, y| x.at.distance(s.at).total_cmp(&y.at.distance(s.at))) else { continue };
            let [a, b] = at.map(|i| parts[i].clone());
            let Ok(o) = open(a.clone(), b.clone(), s.link.clone(), DVec3::X, 1) else { continue };
            let (t, reach) = (std::time::Instant::now(), size * (0.1 + 0.4 * dice()));
            let e = match rim::Edge::new(o.bench.whole.clone(), &a, &b, o.id, reach) {
                Ok(e) => e,
                Err(e) => {
                    said.push(format!("NO EDGE {e}"));
                    continue;
                }
            };
            let ready = t.elapsed().as_secs_f64();
            let l = &e.lines[(dice() * 97.0) as usize % e.lines.len()];
            let (p, by) = (l[(dice() * 9973.0) as usize % l.len()], (dice() - 0.5) * size * 0.4);
            let Some((pull, _)) = e.across(p, by).and_then(|q| e.to(q, reach)) else {
                said.push(format!("edge can't follow {by:.1}"));
                continue;
            };
            let t = std::time::Instant::now();
            match rim::moved(&e, &pull, [&a, &b], &o.kept(), &Beside::new(&parts, &s.parts), DVec3::X, 1) {
                Err(e) => said.push(format!("edge {by:.1} mm: {e}")),
                Ok(m) => {
                    let lap = keymaster_core::solid::common(m.parts[0].mesh(), m.parts[1].mesh()).map_or(0.0, |c| c.volume());
                    said.push(format!("edge {by:.1} mm along {reach:.1} of {size:.1}, ready {ready:.1}s moved {:.1}s, in each other {lap:.4}, pocket {} then {}, {}", t.elapsed().as_secs_f64(), o.sinks(), m.open.sinks(), m.note.as_deref().unwrap_or_default()));
                    m.settle(&mut parts);
                }
            }
        }
    }
    (parts, said)
}

/// The largest share of a step that works, up to all of it.
fn furthest<T>(at: impl Fn(f64) -> Option<T>) -> Option<T> {
    let all = at(1.0);
    if all.is_some() {
        return all;
    }
    let (mut lo, mut hi, mut best) = (0.0, 1.0, None);
    for _ in 0..6 {
        let m = (lo + hi) / 2.0;
        match at(m) {
            Some(x) => (lo, best) = (m, Some(x)),
            None => hi = m,
        }
    }
    best
}

impl Open {
    fn pending(&self) -> bool {
        self.working || self.want != self.done
    }

    /// Keys were changed and the parts still have the old ones.
    fn keys_moved(&self) -> bool {
        self.joints != self.now.joints || self.settings != self.now.settings
    }

    fn pocket_changed(&self) -> bool {
        self.form != form(&self.bench.contact.face)
    }

    /// The seam of this joint, as one of its parts has it.
    pub fn now_seam(&self, parts: &[Part]) -> Option<Arc<Seam>> {
        parts.iter().filter(|p| self.parts.contains(&p.id)).flat_map(|p| &p.links).find(|l| l.contact.id == self.id).map(|l| l.seam.clone())
    }

    /// What is still being worked out for it no longer counts.
    pub fn renew(&mut self, epoch: u64) {
        self.epoch = epoch;
    }

    /// Both parts as one, among what else is known of the joint.
    pub fn solid(&self) -> Arc<Bench> {
        self.bench.clone()
    }

    pub fn sinks(&self) -> bool {
        self.form.is_some()
    }

    /// What was done to it so far.
    pub fn kept(&self) -> Kept {
        let face = &self.bench.contact.face;
        let form = self.form.clone().zip(face.sunk.as_ref()).map(|(f, s)| (f.clone(), f != s.first));
        let shape = self.t.iter().any(|t| t.abs() > 0.01).then(|| {
            let mut r = self.bench.start.clone();
            r.t.clone_from(&self.t);
            r
        });
        Kept { id: self.id, middle: self.look.mid, frame: face.frame, shape, form }
    }

    /// Another depth. Where a wall would get too thin for it, that wall moves in.
    pub fn deepen(&mut self, deep: f64) {
        let (Some(limits), Some(f)) = (self.limits.clone(), self.form.clone()) else { return };
        let to = f.as_deep(deep);
        if limits.allow(&to).is_err() {
            if let Some(f) = limits.eased(&to) {
                (self.form, self.stop) = (Some(f), None);
                self.eased = true;
                return;
            }
        }
        self.reform(|k| f.toward(&to, k));
    }

    /// Changes the pocket as far as that goes, all of it at 1.
    fn reform(&mut self, to: impl Fn(f64) -> Form) {
        let Some(limits) = self.limits.clone() else { return };
        self.eased = false;
        self.stop = limits.allow(&to(1.0)).err();
        if let Some(f) = furthest(|k| Some(to(k)).filter(|f| limits.allow(f).is_ok())) {
            self.form = Some(f);
        }
    }

    fn change(&self) -> Change {
        Change {
            bench: self.bench.clone(),
            bare: self.now.bare.clone(),
            look: self.look.clone(),
            t: self.t.clone(),
            joints: self.joints.clone(),
            settings: self.settings.clone(),
            form: self.form.clone(),
            others: self.others.clone(),
        }
    }

    /// Takes hold of a point.
    fn hold(&mut self, g: Grip, from: DVec2) {
        let joint = if let Grip::Key(i, ..) = g { self.joints.get(i).cloned() } else { None };
        self.held = Some(Held { from, joint, form: self.form.clone() });
        self.stop = None;
    }

    /// Moves the point that is held as far this way as there is room. At the foot of a key and at
    /// the rim of a pocket that takes the whole side along, unless only the edge is to move.
    fn pull(&mut self, g: Grip, to: DVec2, alone: bool) {
        let Some(h) = &self.held else { return };
        let by = to - h.from;
        match g {
            Grip::Key(i, edge, hold) => {
                let Some(j) = h.joint.clone() else { return };
                let Some(band) = j.band(&self.settings) else { return };
                let turn = DVec2::from_angle(-j.angle);
                // A tip that was never touched goes on following the foot.
                let plain = edge == Edge::Base && j.tip.is_none() && (!alone || self.settings.kind != Kind::Peg);
                let made = |k: f64| {
                    let b = band.pulled(edge, hold, turn.rotate(by * k), alone && !plain)?;
                    let new = if plain { j.with_line(&b.base, &self.settings) } else { j.with_band(&b, &self.settings) }?;
                    let mut all = self.joints.clone();
                    all[i] = new;
                    joints::check_all(&self.bench.whole, &self.bench.tree, std::slice::from_ref(&self.face), &mut all, &self.settings);
                    Some(all)
                };
                let good = |all: &Vec<Joint>| all[i].problem.is_none() || j.problem.is_some();
                let stop = match made(1.0) {
                    None => Some("the key would get too thin or too sharp"),
                    Some(all) if !good(&all) => Some(match all[i].problem {
                        Some("Overlaps another key") => "it would touch another key",
                        _ => "a wall would get too thin",
                    }),
                    _ => None,
                };
                if let Some(all) = furthest(|k| made(k).filter(good)) {
                    self.joints = all;
                    self.wished = self.joints.clone();
                    self.meshes = None;
                }
                self.stop = stop;
            }
            Grip::Wall(w, edge, hold) => {
                let Some(f) = h.form.clone() else { return };
                self.reform(|k| {
                    let mut f = f.clone();
                    // One that can't be made is nowhere allowed.
                    match f.walls[w].pulled(edge, hold, by * k, alone) {
                        Some(b) => f.walls[w] = b,
                        None => f.deep = 0.0,
                    }
                    f
                });
            }
        }
    }

    /// Every point to drag: where it is on the plane of the face and how high.
    fn points(&self) -> Vec<(Grip, DVec2, f64)> {
        let mut out = Vec::new();
        if let Some(i) = self.picked.filter(|i| self.mode == Mode::Keys && *i < self.joints.len()) {
            let j = &self.joints[i];
            let turn = DVec2::from_angle(j.angle);
            if let Some(b) = j.band(&self.settings) {
                let at = |p: DVec2| j.at + turn.rotate(p);
                out.extend(b.holds(Edge::Base).into_iter().map(|(h, p)| (Grip::Key(i, Edge::Base, h), at(p), self.face.height(at(p)))));
                if self.settings.kind == Kind::Peg {
                    let end = joints::end_of(&self.face, j, &self.settings);
                    out.extend(b.holds(Edge::Top).into_iter().map(|(h, p)| (Grip::Key(i, Edge::Top, h), at(p), end)));
                }
            }
        }
        if let (Mode::Pocket, Some(s), Some(f)) = (self.mode, &self.face.sunk, &self.form) {
            for (k, b) in f.walls.iter().enumerate() {
                out.extend(b.holds(Edge::Base).into_iter().map(|(h, p)| (Grip::Wall(k, Edge::Base, h), p, s.ledge(p))));
                out.extend(b.holds(Edge::Top).into_iter().map(|(h, p)| (Grip::Wall(k, Edge::Top, h), p, s.floor(p, f.deep))));
            }
        }
        out
    }

    /// Where a ray meets the parts as they are shown, keys and all: the side, the spot on the
    /// plane of the face, and how far away it is.
    fn struck(&self, o: DVec3, d: DVec3) -> Option<(usize, DVec2, f64)> {
        let back = self.look.turn.inverse();
        let one = |side: usize| {
            let (o, d) = if side == 0 { (o, d) } else { (back.transform_point3(o), back.transform_vector3(d)) };
            let s = &self.now.surfs[side];
            // Only what is near the joint is shown.
            let (mut from, size) = (0.0, self.look.size);
            for _ in 0..8 {
                let h = s.tree.ray(&s.m, o, d, from, f64::MAX)?;
                let q = self.look.frame.to_2d(h.p) - self.look.frame.to_2d(self.look.mid);
                if q.length() < self.look.half.length() && self.look.frame.height(h.p).abs() < size * 2.0 + 10.0 {
                    return Some((side, self.look.frame.to_2d(h.p), h.t));
                }
                from = h.t + 1e-4;
            }
            None
        };
        match (one(0), one(1)) {
            (Some(a), Some(b)) => Some(if a.2 < b.2 { a } else { b }),
            (a, b) => a.or(b),
        }
    }

    /// Whether a part hides a spot from the viewer.
    pub fn hidden(&self, eye: DVec3, p: DVec3) -> bool {
        let away = eye.distance(p);
        let slack = (self.look.size * 0.006).max(0.12);
        self.struck(eye, (p - eye) / away).is_some_and(|h| h.2 < away - slack)
    }

    /// Whether a spot is on the wall of the pocket or on the ledge round it.
    fn at_wall(&self, p: DVec2) -> bool {
        let Some(f) = &self.form else { return false };
        let rim: Vec<Vec<DVec2>> = f.walls.iter().map(|b| b.base.at.clone()).collect();
        cap::clearance(p, &rim) > -self.look.size * 0.02 && cap::clearance(p, &self.face.outline) <= 0.0
    }

    /// The spot under a ray on a plane along the face, this high over it.
    fn on_plane(&self, o: DVec3, d: DVec3, side: usize, high: f64) -> Option<DVec2> {
        let (o, d) = if side == 0 { (o, d) } else { (self.look.turn.inverse().transform_point3(o), self.look.turn.inverse().transform_vector3(d)) };
        let k = d.dot(self.look.frame.n);
        (k.abs() > 0.05).then(|| self.look.frame.to_2d(o + d * ((high - self.look.frame.height(o)) / k)))
    }

    fn reshape(&mut self) {
        self.face = self.bench.face(&self.t);
        self.room = Default::default();
        self.joints = joints::fitted(&self.bench.whole, &self.bench.tree, std::slice::from_ref(&self.face), &self.wished, &self.settings);
    }

    pub fn enter(&mut self, m: Mode) {
        self.mode = m;
        // With only one key its points are there right away.
        if m == Mode::Keys && self.joints.len() == 1 {
            self.picked = Some(0);
        }
    }

    fn move_key(&mut self, i: usize, at: DVec2) {
        let face = std::slice::from_ref(&self.face);
        if self.wished[i].rail > 0.0 {
            joints::drag(&self.bench.whole, &self.bench.tree, face, &mut self.wished, i, at, &self.settings, &mut self.room);
        } else {
            self.wished[i].at = at;
        }
        self.joints = joints::fitted(&self.bench.whole, &self.bench.tree, face, &self.wished, &self.settings);
        self.meshes = None;
    }

    fn go_to(&mut self, m: Arc<Made>) {
        self.t = m.t.clone();
        self.joints = m.joints.clone();
        self.settings = m.settings.clone();
        self.bench = m.bench.clone();
        self.form = form(&self.bench.contact.face);
        self.held = None;
        self.wished = self.joints.clone();
        self.face = self.bench.face(&self.t);
        self.room = Default::default();
        self.picked = self.picked.filter(|i| *i < self.joints.len());
        self.now = m;
        self.want = self.done;
        self.meshes = None;
    }

    /// The side and spot under a ray.
    fn hit(&self, o: DVec3, d: DVec3) -> Option<(usize, DVec2)> {
        let n = self.look.frame.n;
        let back = self.look.turn.inverse();
        let one = |side: usize| {
            let (o, d) = if side == 0 { (o, d) } else { (back.transform_point3(o), back.transform_vector3(d)) };
            // Only from in front.
            if (d.dot(n) < 0.0) != (side == 0) {
                return None;
            }
            self.bench.hit(&self.t, o, d).map(|q| (side, q))
        };
        one(0).or_else(|| one(1))
    }

    /// Where a spot of the face is seen, `up` over it on the side of the viewer.
    fn seen(&self, side: usize, q: DVec2, up: f64) -> DVec3 {
        let up = if side == 0 { up } else { -up };
        self.look.seen(side, self.look.frame.at(q, self.face.height(q) + up))
    }

    /// Height of the face, going on past its edge as it does there, so a ring round the pointer
    /// stays round.
    fn round(&self, q: DVec2) -> f64 {
        let g = &self.bench.start;
        g.read(&self.bench.cap, q) + g.read(&self.t, q)
    }

    /// The side a key stands on.
    fn owner(&self, i: usize) -> usize {
        self.joints[i].swapped(&self.settings) as usize
    }

    /// How far the dot of a key is over the face there: on a peg it sits on the tip.
    fn lift(&self, i: usize, side: usize) -> f64 {
        if self.settings.kind == Kind::Peg && self.owner(i) == side { self.joints[i].length } else { 0.0 }
    }

    /// The spot on the plane through a key's dot.
    fn at_dot(&self, o: DVec3, d: DVec3, i: usize, side: usize) -> Option<DVec2> {
        let c = self.seen(side, self.joints[i].at, self.lift(i, side));
        let k = d.dot(self.look.frame.n);
        // Turned round, the second part still looks the same way as the first.
        (k.abs() > 0.05).then(|| {
            let p = o + d * ((c - o).dot(self.look.frame.n) / k);
            let p = if side == 0 { p } else { self.look.turn.inverse().transform_point3(p) };
            self.look.frame.to_2d(p)
        })
    }

    /// Half of a key's size along its own directions.
    fn half(&self, i: usize) -> DVec2 {
        let j = &self.joints[i];
        let turn = DVec2::from_angle(-j.angle);
        joints::footprint(&self.face, j, &self.settings).iter().map(|p| turn.rotate(self.look.frame.to_2d(*p) - j.at).abs()).fold(DVec2::ZERO, DVec2::max)
    }
}

impl Dot {
    /// Between two points, where a new one can come.
    fn between(&self) -> bool {
        matches!(self.grip, Grip::Key(_, _, Hold::After(_)) | Grip::Wall(_, _, Hold::After(_)))
    }
}

impl App {
    /// Whether a change to a joint isn't in the parts yet.
    pub fn joint_pending(&self) -> bool {
        self.joinery.open.as_ref().is_some_and(|o| o.pending() || o.edge.pending())
    }

    pub fn finding_joints(&self) -> bool {
        self.tool == Tool::Joint && self.joinery.open.is_none() && (self.joinery.seeking || !self.joinery.known || self.joinery.stamp != self.stamp())
    }

    fn stamp(&self) -> Vec<usize> {
        self.parts.iter().map(|p| Arc::as_ptr(&p.surf) as usize).collect()
    }

    pub fn enter_joints(&mut self) {
        self.joinery.alone = true;
        self.joinery.known = false;
    }

    /// Looks for joints whenever the parts have changed.
    pub fn find_joints(&mut self) {
        if !self.finding_joints() || self.joinery.seeking || self.busy.is_some() {
            return;
        }
        let stamp = self.stamp();
        self.joinery.seeking = true;
        let parts = self.parts.clone();
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let l = model::guarded(|| find(&parts)).unwrap_or_default();
            let _ = tx.send(Done::Joints(stamp, l));
            ctx.request_repaint();
        });
    }

    pub fn joints_found(&mut self, stamp: Vec<usize>, list: Vec<Spot>) {
        let j = &mut self.joinery;
        j.seeking = false;
        j.known = true;
        j.stamp = stamp;
        j.list = list;
        let ways: Vec<usize> = (0..j.list.len()).filter(|&i| j.list[i].why.is_none()).collect();
        let last = j.back.filter(|_| self.tool == Tool::Joint);
        if let Some(i) = last.and_then(|b| ways.iter().copied().min_by(|x, y| self.joinery.list[*x].at.distance(b.0).total_cmp(&self.joinery.list[*y].at.distance(b.0)))) {
            return self.open_joint(i);
        }
        let j = &mut self.joinery;
        j.back = None;
        if std::mem::take(&mut j.alone) && ways.len() == 1 && self.tool == Tool::Joint && self.stamp() == self.joinery.stamp {
            self.open_joint(ways[0]);
        }
    }

    pub fn open_joint(&mut self, i: usize) {
        let Some(s) = self.joinery.list.get(i).filter(|_| self.busy.is_none() && self.joinery.open.is_none()) else { return };
        if let Some(w) = s.why {
            return self.say(w, true);
        }
        let part = |id: u64| self.parts.iter().find(|p| p.id == id).cloned();
        let (Some(a), Some(b)) = (part(s.parts[0]), part(s.parts[1])) else { return };
        let link = s.link.clone();
        // The first part's face is looked at head on.
        let n = link.contact.face.frame.n;
        let mut cam = Camera::default();
        cam.pitch = n.z.clamp(-1.0, 1.0).asin().clamp(-1.55, 1.55);
        cam.yaw = if n.x.hypot(n.y) > 0.03 { n.x.atan2(-n.y) } else { self.cam.yaw };
        let right = cam.right();
        self.joinery.epoch += 1;
        let epoch = self.joinery.epoch;
        self.work("Opening the joint", move || Done::Opened(open(a, b, link, right, epoch)));
    }

    pub fn joint_opened(&mut self, r: Result<Box<Open>, String>) {
        match r {
            Err(e) => {
                self.joinery.back = None;
                self.say(e, true);
            }
            Ok(mut o) => {
                let back = self.joinery.back.take();
                if self.tool != Tool::Joint || !o.parts.iter().zip(&o.now.surfs).all(|(id, s)| self.parts.iter().any(|p| p.id == *id && Arc::ptr_eq(&p.surf, s))) {
                    return;
                }
                if let Some((_, m)) = back {
                    o.enter(m);
                    self.pivot = None;
                    self.joinery.open = Some(o);
                    return;
                }
                self.joinery.before.get_or_insert(self.cam);
                let n = o.look.frame.n;
                self.cam.frame(o.look.bounds(), false);
                self.cam.look(if n.x.hypot(n.y) > 0.03 { n.x.atan2(-n.y) } else { self.cam.yaw }, n.z.clamp(-1.0, 1.0).asin().clamp(-1.55, 1.55));
                self.prefs.hand_size = self.prefs.hand_size.clamp(o.look.size * 0.02, o.look.size * 0.5).max(self.prefs.material().thinnest);
                self.pivot = None;
                self.section = None;
                self.joinery.open = Some(o);
            }
        }
    }

    /// Looks at both faces head on again.
    pub fn face_joint(&mut self) {
        if let Some(o) = &self.joinery.open {
            let n = o.look.frame.n;
            self.cam.frame(o.look.bounds(), false);
            self.cam.look(if n.x.hypot(n.y) > 0.03 { n.x.atan2(-n.y) } else { self.cam.yaw }, n.z.clamp(-1.0, 1.0).asin().clamp(-1.55, 1.55));
        }
    }

    fn close_joint(&mut self) {
        if self.joinery.open.take().is_some() {
            self.joinery.known = false;
            self.joinery.alone = false;
            if let Some(c) = self.joinery.before.take() {
                self.cam = c;
            }
            self.pivot = None;
            self.drag = Drag::None;
            self.trim_gpu();
        }
    }

    /// Goes on to something else, once both parts are ready.
    pub fn leave_joint(&mut self, next: Next) {
        let Some(o) = &mut self.joinery.open else { return };
        if o.pending() {
            o.next = Some(next);
            self.busy = Some("Working out both parts");
            return;
        }
        let ids = o.parts;
        let link = self.parts.iter().find(|p| p.id == ids[0]).and_then(|p| p.links.iter().find(|l| l.contact.id == o.id).cloned());
        self.close_joint();
        match next {
            Next::List => {}
            Next::Tool(t) => self.use_tool(t),
            Next::Recut => {
                let list: Vec<Part> = ids.iter().filter_map(|id| self.parts.iter().find(|p| p.id == *id).cloned()).collect();
                let Some(link) = link.filter(|_| list.len() == 2) else { return };
                let beside = Beside::new(&self.parts, &ids);
                self.work("Putting both parts together", move || model::reopen(list, &link, &beside));
            }
        }
    }

    /// A stroke, or a change to the keys, is done.
    fn joint_changed(&mut self) {
        if let Some(o) = &mut self.joinery.open {
            o.want += 1;
        }
        self.work_joint();
    }

    fn work_joint(&mut self) {
        let Some(o) = self.joinery.open.as_mut().filter(|o| !o.working && o.want != o.done) else { return };
        let part = |id: u64| self.parts.iter().find(|p| p.id == id).cloned();
        let (Some(a), Some(b)) = (part(o.parts[0]), part(o.parts[1])) else { return };
        let Some(link) = a.links.iter().find(|l| l.contact.id == o.id).cloned() else { return };
        o.working = true;
        let ticket = Ticket { epoch: o.epoch, want: o.want };
        let change = o.change();
        if o.pocket_changed() {
            // The grid that is shaped goes with the walls, so the brush waits for it.
            self.busy = Some(MOVING);
        }
        let (tx, ctx) = (self.sender().0, self.ctx.clone());
        std::thread::spawn(move || {
            let r = model::guarded(|| build(change, &link, [&a, &b])).unwrap_or_else(Err);
            let _ = tx.send(Done::Shaped(ticket, r));
            ctx.request_repaint();
        });
    }

    pub fn joint_shaped(&mut self, at: Ticket, r: Result<Box<Pair>, String>) {
        let Some(o) = self.joinery.open.as_mut().filter(|o| o.epoch == at.epoch) else { return };
        o.working = false;
        o.done = at.want;
        if self.busy == Some(MOVING) {
            self.busy = None;
        }
        match r {
            Err(e) => {
                let back = o.now.clone();
                o.go_to(back);
                self.say(e, true);
            }
            Ok(p) => {
                let id = o.id;
                let made = Arc::new(p.made);
                let latest = o.want == at.want;
                o.now = made.clone();
                o.made.push(made.clone());
                if !Arc::ptr_eq(&o.bench, &made.bench) {
                    o.go_to(made.clone());
                    o.want = at.want;
                } else if latest && self.drag == Drag::None {
                    o.t = made.t.clone();
                    o.joints = made.joints.clone();
                    o.face = o.bench.face(&o.t);
                }
                self.remember();
                let link = p.link;
                let [a, b] = p.parts;
                // Other pieces may come from the same cut, and close it again with the same seam.
                let was = self.parts.iter().flat_map(|p| &p.links).find(|l| l.contact.id == id).map(|l| l.seam.clone());
                for new in [a, b] {
                    if let Some(p) = self.parts.iter_mut().find(|p| p.id == new.id) {
                        *p = Part { name: p.name.clone(), color: p.color, visible: p.visible, ..new };
                    }
                }
                for s in self.parts.iter_mut().flat_map(|p| &mut p.seams) {
                    if was.as_ref().is_some_and(|w| Arc::ptr_eq(w, s)) {
                        *s = link.seam.clone();
                    }
                }
                let ids = self.joinery.open.as_ref().map_or([0; 2], |o| o.parts);
                self.renew_dowels(ids[0], id, p.pins);
                self.saved = false;
                // What was picked or painted before belongs to parts that are gone.
                (self.paint, self.ready) = (None, None);
                self.trim_joint();
            }
        }
        self.work_joint();
        if let Some(next) = self.joinery.open.as_ref().filter(|o| !o.pending()).and_then(|o| o.next) {
            self.busy = None;
            self.leave_joint(next);
        }
    }

    /// Both parts with their edge somewhere else.
    pub fn edge_moved(&mut self, epoch: u64, r: Result<Box<Moved>, String>) {
        if self.joinery.epoch != epoch {
            return;
        }
        let Some(o) = self.joinery.open.as_mut() else { return };
        let m = match r {
            Err(e) => {
                o.edge.let_go();
                return self.say(e, true);
            }
            Ok(m) => *m,
        };
        self.remember();
        m.settle(&mut self.parts);
        self.saved = false;
        (self.paint, self.ready) = (None, None);
        let mut open = m.open;
        open.edge.reach = self.joinery.open.as_ref().map_or(open.edge.reach, |o| o.edge.reach);
        open.edge.whole = Some(m.whole);
        open.enter(Mode::Edge);
        self.joinery.open = Some(open);
        self.prepare_edge();
        self.say(m.note.unwrap_or_else(|| "The edge moved, and both parts fit again.".into()), false);
    }

    /// Loose dowels follow the holes they are for.
    fn renew_dowels(&mut self, from: u64, id: u64, pins: Vec<TriMesh>) {
        let had = self.parts.iter().any(|p| p.pin && p.of == id);
        if pins.is_empty() && !had {
            return;
        }
        self.parts.retain(|p| !(p.pin && p.of == id));
        if let Some(p) = self.parts.iter().find(|p| p.id == from).cloned() {
            let mut row = model::dowels(&p, pins, &[], &Beside::new(&self.parts, &[]));
            row.iter_mut().for_each(|p| p.of = id);
            self.parts.extend(row);
        }
    }

    /// Follows undo and redo, or lets go when the joint isn't there any more.
    pub fn resync_joint(&mut self) {
        let Some(o) = &mut self.joinery.open else { return };
        let surf = |id: u64| self.parts.iter().find(|p| p.id == id).map(|p| p.surf.clone());
        let (a, b) = (surf(o.parts[0]), surf(o.parts[1]));
        if [&a, &b].iter().zip(&o.now.surfs).all(|(s, t)| s.as_ref().is_some_and(|s| Arc::ptr_eq(s, t))) {
            return;
        }
        self.joinery.epoch += 1;
        o.epoch = self.joinery.epoch;
        o.working = false;
        let same = |m: &&Arc<Made>| a.as_ref().is_some_and(|a| Arc::ptr_eq(a, &m.surfs[0])) && b.as_ref().is_some_and(|b| Arc::ptr_eq(b, &m.surfs[1]));
        match o.made.iter().find(same).cloned() {
            Some(m) => o.go_to(m),
            None => {
                // Its edge was somewhere else then, so it opens anew.
                let (back, cam, before) = ((o.look.mid, o.mode), self.cam, self.joinery.before);
                self.close_joint();
                self.cam = cam;
                (self.joinery.back, self.joinery.before) = (Some(back), before);
            }
        }
    }

    /// Undo while a change is still being worked out only drops that change.
    pub fn drop_change(&mut self) -> bool {
        let Some(o) = self.joinery.open.as_mut().filter(|o| o.pending()) else { return false };
        self.joinery.epoch += 1;
        o.epoch = self.joinery.epoch;
        o.working = false;
        let back = o.now.clone();
        o.go_to(back);
        true
    }

    /// Escape: first the chosen key, then the joint.
    pub fn let_go(&mut self) {
        match self.joinery.open.as_mut().and_then(|o| o.picked.take()) {
            Some(_) => {}
            None => self.leave_joint(Next::List),
        }
    }

    pub fn joint_mode(&mut self, name: &str) {
        if let Some(o) = &mut self.joinery.open {
            o.enter(match name {
                "keys" => Mode::Keys,
                "edge" => return self.enter_edge(),
                "pocket" if o.form.is_some() => Mode::Pocket,
                _ => Mode::Face,
            });
        }
    }

    /// One number of the pocket or of the chosen key, for scripts.
    pub fn joint_number(&mut self, what: &str, v: f64) {
        let Some(o) = &mut self.joinery.open else { return };
        match (what, o.form.clone(), o.picked) {
            ("depth", ..) => o.deepen(v),
            ("taper", Some(f), _) => o.reform(|k| f.leaning(v * k)),
            ("corners", Some(f), _) => o.reform(|k| Form { corner: v * k, ..f.clone() }),
            ("gap", Some(f), _) => o.reform(|k| Form { gap: f.gap + (v - f.gap) * k, ..f.clone() }),
            ("key-taper", _, Some(i)) => self.change_joint(|o| (o.joints[i].lean, o.joints[i].tip) = (Some(v), None)),
            ("key-corners", _, Some(i)) => self.change_joint(|o| o.joints[i].corner = v),
            _ => return,
        }
        self.joint_changed();
    }

    /// Where a spot of a cut face is on the screen, for scripts.
    pub fn joint_spot(&self, side: usize, x: f64, y: f64) -> Option<Pos2> {
        let o = self.joinery.open.as_ref()?;
        let p = o.look.mid + (o.look.right * x + o.look.up * y) * (o.look.size / 2.0);
        let q = o.look.frame.to_2d(p);
        self.cam.project(self.view, o.seen(side, q, 0.0))
    }

    /// Where a point of the chosen key or the pocket is on the screen, for scripts.
    pub fn joint_point(&self, side: usize, far: bool, n: usize) -> Option<Pos2> {
        let on = |g: Grip| matches!(g, Grip::Key(_, e, _) | Grip::Wall(_, e, _) if (e == Edge::Top) == far);
        self.joint_points(self.view).into_iter().filter(|d| d.side == side && on(d.grip)).nth(n).map(|d| d.at)
    }

    /// The joint in numbers, for scripts.
    pub fn joint_words(&self) -> String {
        let Some(o) = &self.joinery.open else { return format!("{} joints, none open", self.joinery.list.len()) };
        let [a, b] = [0, 1].map(|i| &o.now.surfs[i].m);
        let both = keymaster_core::solid::common(a, b).map_or(0.0, |m| m.volume());
        let fine = [a, b].iter().all(|m| m.health().closed());
        let bad = o.joints.iter().filter(|j| j.problem.is_some()).count();
        let high = o.t.iter().fold((0.0f64, 0.0f64), |r, t| (r.0.min(*t), r.1.max(*t)));
        let why = o.joints.iter().find_map(|j| j.problem).map_or(String::new(), |w| format!(" ({w})"));
        format!("{} keys, {bad} left out{why}, shaped {:.2} to {:.2} mm, closed {fine}, in each other {both:.4} mm3, volumes {:.1} and {:.1}", o.joints.len(), high.0, high.1, a.volume(), b.volume())
    }

    /// What is wrong with the open joint, for checking a build.
    pub fn joint_wrong(&self, shaped: bool) -> Option<&'static str> {
        let Some(o) = &self.joinery.open else { return Some("no joint is open") };
        let [a, b] = [0, 1].map(|i| &o.now.surfs[i].m);
        if keymaster_core::solid::common(a, b).is_ok_and(|m| m.volume() > 0.05) {
            return Some("the parts reach into each other");
        }
        (shaped && !o.now.t.iter().any(|t| t.abs() > 0.1)).then_some("nothing was shaped")
    }

    // ---- Changing it

    fn change_joint(&mut self, change: impl FnOnce(&mut Open)) {
        if let Some(o) = &mut self.joinery.open {
            change(o);
            joints::check_all(&o.bench.whole, &o.bench.tree, std::slice::from_ref(&o.face), &mut o.joints, &o.settings);
            o.wished = o.joints.clone();
            o.meshes = None;
        }
    }

    fn add_joint_key(&mut self, at: DVec2) {
        let Some(o) = &mut self.joinery.open else { return };
        if o.settings.kind == Kind::None {
            o.settings.kind = Kind::Peg;
        }
        let j = joints::at_spot(&o.bench.whole, &o.bench.tree, std::slice::from_ref(&o.face), 0, at, &o.joints, &o.settings);
        if let Some(w) = j.problem {
            return self.say(format!("No key fits there. {w}."), true);
        }
        // Like the others there: keys on both parts would be hard to follow.
        let flip = j.rail == 0.0 && o.joints.first().is_some_and(|k| k.rail == 0.0 && k.flip);
        let new = Joint { flip: j.flip || flip, ..j };
        // It must not push out the ones that are there, so it gets shorter or narrower for them.
        let good = |l: &[Joint]| l.iter().filter(|j| j.problem.is_none()).count();
        let had = good(&o.joints);
        let with = (0..14).find_map(|i| {
            let by = 0.88f64.powi(i);
            let new = if new.rail > 0.0 { Joint { rail: new.rail * by, ..new.clone() } } else { Joint { width: new.width * by, ..new.clone() } };
            let mut all = o.joints.clone();
            all.push(new);
            joints::check_all(&o.bench.whole, &o.bench.tree, std::slice::from_ref(&o.face), &mut all, &o.settings);
            (good(&all) > had && all.last().is_some_and(|j| j.problem.is_none())).then_some(all)
        });
        let Some(all) = with else { return self.say("No key fits there next to the others.", true) };
        o.joints = all;
        o.picked = Some(o.joints.len() - 1);
        self.change_joint(|_| {});
        self.joint_changed();
    }

    pub fn remove_joint_key(&mut self, i: usize) {
        if self.joinery.open.as_ref().is_some_and(|o| i < o.joints.len()) {
            self.change_joint(|o| {
                o.joints.remove(i);
                o.picked = None;
            });
            self.joint_changed();
        }
    }

    pub fn remove_chosen_key(&mut self) {
        if let Some(i) = self.joinery.open.as_ref().and_then(|o| o.picked).filter(|_| self.busy.is_none()) {
            self.remove_joint_key(i);
        }
    }

    /// Sets up a cut that was taken back, to be made another way.
    pub fn set_up(&mut self, again: Again) {
        match again {
            Again::Flat(o, n, only) => {
                self.tool = Tool::Plane;
                self.plane = Some((o, n));
                self.only = only;
                self.preview();
            }
            Again::Painted(s, coat, mask) => {
                self.tool = Tool::Paint;
                self.replace_surface(s, coat);
                self.select_all(mask);
            }
        }
    }

    /// The brush in hand. Shift turns Raise and Carve round.
    fn hand(&self) -> Hand {
        match (self.prefs.hand, self.ctx.input(|i| i.modifiers.shift)) {
            (Hand::Raise, true) => Hand::Carve,
            (Hand::Carve, true) => Hand::Raise,
            (h, _) => h,
        }
    }

    /// One touch of the brush, `much` times as strong as usual.
    fn touch_joint(&mut self, side: usize, at: DVec2, much: f64) {
        let (hand, r, strength) = (self.hand(), self.prefs.hand_size, self.prefs.hand_strength / 100.0);
        let Some(o) = &mut self.joinery.open else { return };
        let sign = if side == 0 { 1.0 } else { -1.0 };
        let push = r * 0.1 * strength * much;
        let rate = (0.35 * strength * much).min(1.0);
        let (b, by) = match hand {
            Hand::Raise => (Brush::Push, push * sign),
            Hand::Carve => (Brush::Push, -push * sign),
            Hand::Smooth => (Brush::Smooth, rate),
            Hand::Flatten => (Brush::Flatten, rate),
            Hand::Restore => (Brush::Restore, rate),
        };
        o.bench.dab(&mut o.t, b, at, r, by);
    }

    // ---- Mouse

    fn joint_dot(&self, rect: Rect, p: Pos2) -> Option<(usize, usize)> {
        let o = self.joinery.open.as_ref().filter(|o| o.mode == Mode::Keys)?;
        let all = (0..o.joints.len()).flat_map(|i| [(i, 0), (i, 1)]);
        all.filter_map(|(i, s)| Some((i, s, self.cam.project(rect, o.seen(s, o.joints[i].at, o.lift(i, s)))?.distance(p))))
            .filter(|d| d.2 < 12.0)
            .min_by(|a, b| a.2.total_cmp(&b.2))
            .map(|d| (d.0, d.1))
    }

    /// The key under the pointer, by its dot or anywhere inside its outline.
    fn key_at(&self, rect: Rect, p: Pos2) -> Option<(usize, usize)> {
        self.joint_dot(rect, p).or_else(|| {
            let o = self.joinery.open.as_ref().filter(|o| o.mode == Mode::Keys)?;
            self.key_there(o, rect, p)
        })
    }

    /// The key whose body or hole is under the pointer.
    fn key_there(&self, o: &Open, rect: Rect, p: Pos2) -> Option<(usize, usize)> {
        let (a, d) = self.cam.ray(rect, p);
        let (side, at) = o.struck(a, d).map(|h| (h.0, h.1)).or_else(|| o.hit(a, d))?;
        Some((self.key_under(at)?, side))
    }

    /// Handles of the chosen key: for turning it and for its width, on each side.
    fn joint_handles(&self, rect: Rect) -> Vec<(bool, usize, usize, Pos2, Pos2)> {
        let Some(o) = self.joinery.open.as_ref().filter(|o| o.mode == Mode::Keys) else { return vec![] };
        let Some(i) = o.picked.filter(|i| *i < o.joints.len()) else { return vec![] };
        let j = &o.joints[i];
        let half = o.half(i);
        let mut out = Vec::new();
        for side in 0..2 {
            let up = o.lift(i, side);
            let c = o.seen(side, j.at, up);
            let far = self.cam.pixel(rect, c) * 26.0;
            let mut add = |turn: bool, d: DVec2, long: f64| {
                // On the plane of the dot, whatever the face does there.
                let up = up + (o.face.height(j.at) - o.face.height(j.at + d * long)) * if side == 0 { 1.0 } else { -1.0 };
                if let (Some(a), Some(b)) = (self.cam.project(rect, c), self.cam.project(rect, o.seen(side, j.at + d * long, up))) {
                    out.push((turn, i, side, a, b));
                }
            };
            let along = DVec2::from_angle(j.angle);
            add(true, along, half.x + far);
            if o.settings.kind != Kind::Magnet && j.rail == 0.0 {
                add(false, along.perp(), half.y + far * 0.8);
            }
        }
        out
    }

    /// Points to drag on both edges of the chosen key, or of the wall of the pocket. Those behind
    /// something are left out: without their lines nobody could tell what they belong to.
    fn joint_points(&self, rect: Rect) -> Vec<Dot> {
        let Some(o) = self.joinery.open.as_ref() else { return vec![] };
        let all = o.points();
        let eye = self.cam.eye();
        let held = if let Drag::JointPoint(g, side) = self.drag { Some((g.now(), side)) } else { None };
        let mut out = Vec::new();
        for side in 0..2 {
            let on = |p: DVec2, h: f64| o.look.seen(side, o.look.frame.at(p, h + if side == 0 { 0.05 } else { -0.05 }));
            // While one is moved, the others would only be in the way.
            let shown = |g: Grip, p: DVec3| if let Some(h) = held { h == (g, side) } else { !o.hidden(eye, p) };
            let dot = |(grip, p, h): &(Grip, DVec2, f64)| {
                let p = on(*p, *h);
                Some(Dot { grip: *grip, side, at: self.cam.project(rect, p).filter(|_| shown(*grip, p))? })
            };
            let dots: Vec<Dot> = all.iter().filter_map(dot).collect();
            let main: Vec<Pos2> = dots.iter().filter(|d| !d.between()).map(|d| d.at).collect();
            // Where they would crowd the others, the ones in between stay away.
            out.extend(dots.into_iter().filter(|d| !d.between() || main.iter().all(|m| m.distance(d.at) > 17.0)));
        }
        out
    }

    fn point_at(&self, rect: Rect, p: Pos2) -> Option<Dot> {
        let near = |d: &Dot| d.at.distance(p) + if d.between() { 3.0 } else { 0.0 };
        self.joint_points(rect).into_iter().filter(|d| near(d) < 11.0).min_by(|a, b| near(a).total_cmp(&near(b)))
    }

    /// Takes a point out again: its outline goes straight past it.
    fn drop_point(&mut self, g: Grip) {
        let Some(o) = &mut self.joinery.open else { return };
        match g {
            Grip::Key(i, _, Hold::Point(k)) => {
                let j = &o.joints[i];
                let new = j.band(&o.settings).and_then(|b| b.without(k));
                let new = new.and_then(|b| if j.tip.is_some() { j.with_band(&b, &o.settings) } else { j.with_line(&b.base, &o.settings) });
                let Some(new) = new else { return self.say("This point has to stay, or the key gets too thin.", false) };
                self.change_joint(|o| o.joints[i] = new);
            }
            Grip::Wall(i, _, Hold::Point(k)) => {
                let Some(mut f) = o.form.clone() else { return };
                let new = f.walls[i].without(k).map(|b| f.walls[i] = b);
                if new.is_none() || !o.limits.as_ref().is_some_and(|l| l.allow(&f).is_ok()) {
                    return self.say("This point has to stay, or a wall gets too thin.", false);
                }
                o.form = Some(f);
            }
            _ => return,
        }
        self.joint_changed();
    }

    /// The mouse over a joint that is open. Orbiting and zooming stay with the view.
    pub fn joint_mouse(&mut self, ui: &Ui, resp: &Response, rect: Rect) {
        let mods = ui.input(|i| i.modifiers);
        if self.busy.is_some() {
            self.drag = Drag::None;
        }
        let Some(pos) = resp.interact_pointer_pos().or(self.hover) else { return };
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        let delta = ui.input(|i| i.pointer.delta());
        let ray = |p: Pos2| self.cam.ray(rect, p);
        let Some(o) = &self.joinery.open else { return };
        let (mode, under) = (o.mode, { let (a, d) = ray(pos); o.hit(a, d) });
        let idle = self.busy.is_none();
        if idle && self.drag == Drag::None && mode == Mode::Face && !mods.alt && resp.contains_pointer() && ui.input(|i| i.pointer.primary_pressed()) {
            if let Some((side, at)) = under {
                self.drag = Drag::Shape { side };
                self.touch_joint(side, at, 1.0);
            }
        }
        if resp.drag_started() && self.drag == Drag::None {
            let first = ui.input(|i| i.pointer.primary_down()) && !mods.alt && idle;
            let handle = self.joint_handles(rect).into_iter().find(|h| h.4.distance(origin) < 11.0);
            let point = self.point_at(rect, origin);
            let line = self.edge_under(rect, origin);
            self.drag = if let Some((side, p)) = line.filter(|_| first) {
                self.start_edge(rect, side, p);
                Drag::JointEdge(side)
            } else if let Some(d) = point.filter(|_| first) {
                Drag::JointPoint(d.grip, d.side)
            } else if let Some((turn, i, side, ..)) = handle.filter(|_| first) {
                if turn { Drag::JointTurn(i, side) } else { Drag::JointWide(i, side) }
            } else if let Some((i, side)) = self.key_at(rect, origin).filter(|_| first) {
                Drag::JointKey(i, side)
            } else {
                self.start_drag(ui, rect, origin, mods)
            };
            match self.drag {
                Drag::Orbit => {
                    let (a, d) = self.cam.ray(rect, origin);
                    let o = self.joinery.open.as_ref().unwrap();
                    let middle = (o.look.middle(0) + o.look.middle(1)) / 2.0;
                    let p = o.hit(a, d).map(|(s, q)| o.seen(s, q, 0.0)).or(self.pivot).unwrap_or(middle);
                    self.pivot = Some(p);
                    self.cam.attend(p);
                }
                Drag::JointKey(i, side) | Drag::JointTurn(i, side) | Drag::JointWide(i, side) => {
                    let (a, d) = self.cam.ray(rect, origin);
                    let o = self.joinery.open.as_mut().unwrap();
                    o.picked = Some(i);
                    o.grab = o.at_dot(a, d, i, side).map_or(DVec2::ZERO, |p| o.joints[i].at - p);
                }
                Drag::JointPoint(g, side) => {
                    let (a, d) = self.cam.ray(rect, origin);
                    let o = self.joinery.open.as_mut().unwrap();
                    let high = o.points().iter().find(|p| p.0 == g).map_or(0.0, |p| p.2);
                    o.grab = DVec2::new(high, 0.0);
                    if let Some(p) = o.on_plane(a, d, side, high) {
                        o.hold(g, p);
                    }
                }
                _ => {}
            }
        }
        match self.drag {
            Drag::Orbit => match self.pivot {
                Some(p) => self.cam.orbit_round(p, delta),
                None => self.cam.orbit(delta),
            },
            Drag::Pan => self.cam.pan(delta, rect),
            // Once it is let go there is no press to measure from.
            Drag::JointEdge(_) if ui.input(|i| i.pointer.any_down()) => self.drag_edge(pos - origin),
            Drag::Shape { side } => {
                // A quick stroke takes many touches, and one that rests goes on slowly.
                let c = self.joinery.open.as_ref().map_or(DVec3::ZERO, |o| o.look.middle(side));
                let step = ((self.prefs.hand_size / self.cam.pixel(rect, c)) as f32 * 0.25).max(2.0);
                let n = ((delta.length() / step).ceil() as usize).min(40);
                for i in 1..=n {
                    let (a, d) = self.cam.ray(rect, pos - delta * (1.0 - i as f32 / n as f32));
                    let at = self.joinery.open.as_ref().and_then(|o| o.hit(a, d)).filter(|h| h.0 == side);
                    if let Some((_, at)) = at {
                        self.touch_joint(side, at, (delta.length() / n as f32 / step).min(1.0) as f64);
                    }
                }
                if let Some((_, at)) = under.filter(|h| n == 0 && h.0 == side) {
                    let dt = ui.input(|i| i.stable_dt).min(0.05) as f64;
                    self.touch_joint(side, at, dt * 4.0);
                }
                ui.ctx().request_repaint();
            }
            Drag::JointKey(i, side) if delta != Vec2::ZERO => {
                let (a, d) = self.cam.ray(rect, pos);
                if let Some(o) = &mut self.joinery.open {
                    if let Some(at) = o.at_dot(a, d, i, side) {
                        o.move_key(i, at + o.grab);
                    }
                }
            }
            Drag::JointTurn(i, side) if delta != Vec2::ZERO => {
                let (a, d) = self.cam.ray(rect, pos);
                self.change_joint(|o| {
                    if let Some(q) = o.at_dot(a, d, i, side).map(|q| q - o.joints[i].at).filter(|q| q.length() > 1e-6) {
                        let whole = (q.to_angle().to_degrees() / 5.0).round() * 5.0;
                        let near = (q.to_angle().to_degrees() - whole).abs() < 1.2;
                        o.joints[i].angle = if near { whole.to_radians() } else { q.to_angle() };
                    }
                });
            }
            Drag::JointWide(i, side) if delta != Vec2::ZERO => {
                let (a, d) = self.cam.ray(rect, pos);
                self.change_joint(|o| {
                    let half = o.half(i).y;
                    if let Some(q) = o.at_dot(a, d, i, side) {
                        let j = &mut o.joints[i];
                        let out = |p: DVec2| DVec2::from_angle(-j.angle).rotate(p).y.abs();
                        // The handle stands a little outside, and keeps that far.
                        let step = out(q - j.at) - out(o.grab);
                        o.grab = j.at - q;
                        j.width = (j.width * (half + step).max(0.1) / half.max(1e-6)).clamp(o.settings.smallest, 60.0);
                    }
                });
            }
            Drag::JointPoint(g, side) if delta != Vec2::ZERO => {
                let (a, d) = self.cam.ray(rect, pos);
                if let Some(o) = &mut self.joinery.open {
                    if let Some(at) = o.on_plane(a, d, side, o.grab.x) {
                        o.pull(g, at, mods.shift);
                    }
                }
            }
            _ => {}
        }
        if self.drag != Drag::None && !ui.input(|i| i.pointer.any_down()) {
            match std::mem::replace(&mut self.drag, Drag::None) {
                Drag::Shape { .. } => {
                    if let Some(o) = &mut self.joinery.open {
                        o.reshape();
                    }
                    self.joint_changed();
                }
                Drag::JointKey(..) | Drag::JointTurn(..) | Drag::JointWide(..) => self.joint_changed(),
                Drag::JointEdge(_) => self.release_edge(),
                Drag::JointPoint(..) => {
                    if self.joinery.open.as_mut().is_some_and(|o| o.held.take().is_some() && (o.keys_moved() || o.pocket_changed())) {
                        self.joint_changed();
                    }
                }
                _ => {}
            }
        }
        let press = self.press.take();
        if (press.is_some() || resp.clicked()) && idle && mode == Mode::Pocket && self.point_at(rect, pos).is_none() {
            // A key that is clicked is the one to change.
            let o = self.joinery.open.as_ref().unwrap();
            if let Some((i, _)) = self.key_there(o, rect, pos) {
                let o = self.joinery.open.as_mut().unwrap();
                o.enter(Mode::Keys);
                o.picked = Some(i);
            }
        } else if (press.is_some() || resp.clicked()) && idle && mode == Mode::Keys {
            let on_handle = self.point_at(rect, pos).is_some() || self.joint_handles(rect).iter().any(|h| h.4.distance(pos) < 11.0);
            if let Some((i, _)) = self.joint_dot(rect, pos) {
                self.joinery.open.as_mut().unwrap().picked = Some(i);
            } else if let Some((i, _)) = self.key_at(rect, pos).filter(|_| !on_handle) {
                self.joinery.open.as_mut().unwrap().picked = Some(i);
            } else if self.wall_at(rect, pos) && !on_handle {
                self.joinery.open.as_mut().unwrap().enter(Mode::Pocket);
            } else if let Some((_, at)) = under.filter(|_| !on_handle) {
                match self.key_under(at) {
                    Some(i) => self.joinery.open.as_mut().unwrap().picked = Some(i),
                    None => self.add_joint_key(at),
                }
            }
        }
        if resp.secondary_clicked() && idle {
            if let Some(d) = self.point_at(rect, pos).filter(|d| !d.between()) {
                self.drop_point(d.grip);
            } else if let Some((i, _)) = self.key_at(rect, pos) {
                self.remove_joint_key(i);
            }
        }
        if resp.hovered() {
            let icon = match self.drag {
                Drag::Orbit | Drag::Pan | Drag::JointKey(..) | Drag::JointTurn(..) | Drag::JointWide(..) | Drag::JointPoint(..) | Drag::JointEdge(_) => Some(CursorIcon::Grabbing),
                Drag::None if self.edge_under(rect, pos).is_some() => Some(CursorIcon::Grab),
                Drag::None if self.point_at(rect, pos).is_some() => Some(CursorIcon::Move),
                Drag::None if self.key_at(rect, pos).is_some() => Some(CursorIcon::Grab),
                _ if under.is_some() && mode != Mode::Edge => Some(CursorIcon::Crosshair),
                _ => None,
            };
            if let Some(c) = icon {
                ui.ctx().set_cursor_icon(c);
            }
        }
    }

    /// Whether the wall of the pocket is under the pointer.
    fn wall_at(&self, rect: Rect, p: Pos2) -> bool {
        let Some(o) = self.joinery.open.as_ref().filter(|o| o.form.is_some()) else { return false };
        let (a, d) = self.cam.ray(rect, p);
        o.struck(a, d).is_some_and(|h| o.at_wall(h.1))
    }

    /// The key whose outline a spot of the face is in.
    fn key_under(&self, at: DVec2) -> Option<usize> {
        let o = self.joinery.open.as_ref()?;
        (0..o.joints.len()).find(|&i| {
            let rim: Vec<DVec2> = joints::footprint(&o.face, &o.joints[i], &o.settings).iter().map(|p| o.look.frame.to_2d(*p)).collect();
            // Its sides are right on that line.
            cap::clearance(at, &[rim]) > -0.1
        })
    }

    // ---- Picture

    /// Both parts laid open. `None` while no joint is.
    pub fn joint_scene(&mut self, ui: &Ui, rect: Rect) -> Option<TextureId> {
        let pal = theme::of(ui);
        let shaping = matches!(self.drag, Drag::Shape { .. });
        let colors = self.joint_colors();
        let o = self.joinery.open.as_mut()?;
        let bare = o.keys_moved();
        let fresh = o.meshes.as_ref().is_some_and(|m| m.bare == bare && Arc::ptr_eq(&m.of, &o.now));
        if !fresh || shaping {
            let from = if bare { &o.now.bare } else { &o.now.shown };
            let faces = [0, 1].map(|i| {
                if o.t == o.now.t && !bare {
                    return self.render.upload(&from[i].face, None);
                }
                let mut s = from[i].live();
                s.follow(&o.bench.start, &o.t, &o.look);
                self.render.upload(&s.face, None)
            });
            match o.meshes.as_mut().filter(|_| fresh) {
                Some(m) => m.face = faces,
                None => {
                    let mut keys = Vec::new();
                    for (i, j) in o.joints.iter().enumerate().filter(|_| bare) {
                        let m = joints::preview(&o.face, j, &o.settings);
                        for side in 0..2 {
                            if o.settings.kind == Kind::Peg && o.owner(i) != side {
                                continue;
                            }
                            let m = if side == 0 { m.clone() } else { m.transformed(&o.look.turn) };
                            keys.push((self.render.upload(&m, None), i, j.problem.is_some()));
                        }
                    }
                    let body = [0, 1].map(|i| self.render.upload(&from[i].body, None));
                    o.meshes = Some(Meshes { bare, of: o.now.clone(), body, face: faces, keys });
                }
            }
        }
        let o = self.joinery.open.as_ref()?;
        let m = o.meshes.as_ref()?;
        let mut items = Vec::new();
        for i in 0..2 {
            let c = PARTS[colors[i] % PARTS.len()];
            let mut add = |mesh, color: Color32| items.push(Item { mesh, offset: DVec3::ZERO, color: rgba(color), paint: rgba(pal.accent), glow: 0.0, kind: ItemKind::Part, until: None, act: Act::Still, tint: 0.0 });
            // The face is a little lighter, to tell it from the rest.
            add(&m.body[i], c.lerp_to_gamma(Color32::from_gray(if self.dark { 60 } else { 120 }), 0.35));
            add(&m.face[i], c);
        }
        for (g, _, bad) in &m.keys {
            items.push(Item { mesh: g, offset: DVec3::ZERO, color: rgba(if *bad { pal.bad } else { pal.key }), paint: rgba(pal.accent), glow: 0.0, kind: ItemKind::Key, until: None, act: Act::Still, tint: 0.0 });
        }
        let mut seams = Vec::new();
        // A line round an edge on both sides, a little over the face.
        let mut round = |l: &[DVec3], col: Color32, thick: f32| {
            for side in 0..2 {
                let up = o.look.frame.n * if side == 0 { 0.03 } else { -0.03 };
                let at = |k: usize| o.look.seen(side, l[k % l.len()] + up);
                seams.extend((0..l.len()).map(|k| Line::new(at(k), at(k + 1), col, thick)));
            }
        };
        for (i, j) in o.joints.iter().enumerate().filter(|_| o.mode == Mode::Keys || bare) {
            let on = o.picked == Some(i) && o.mode == Mode::Keys;
            let col = if j.problem.is_some() { pal.bad } else { pal.key };
            round(&joints::footprint(&o.face, j, &o.settings), col, if on { 3.4 } else { 2.0 });
            if on && joints::kind_of(j, &o.settings) == Kind::Peg {
                round(&joints::crown(&o.face, j, &o.settings), col, 2.4);
            }
        }
        if let (Some(s), Some(f)) = (o.face.sunk.as_ref().filter(|_| o.mode != Mode::Face), &o.form) {
            let on = o.mode == Mode::Pocket;
            let col = if on { pal.accent } else { pal.accent.gamma_multiply(0.55) };
            let [rim, floor] = f.loops();
            for l in &rim {
                round(&l.iter().map(|p| o.look.frame.at(*p, s.ledge(*p))).collect::<Vec<_>>(), col, if on { 3.2 } else { 1.6 });
            }
            for l in floor.iter().filter(|_| on) {
                round(&l.iter().map(|p| o.look.frame.at(*p, s.floor(*p, f.deep))).collect::<Vec<_>>(), col, 2.4);
            }
        }
        if o.mode == Mode::Edge {
            for (l, lively) in o.edge.shown() {
                round(l, if lively { pal.accent } else { pal.accent.gamma_multiply(0.45) }, if lively { 3.2 } else { 1.6 });
            }
        }
        let ppp = ui.ctx().pixels_per_point();
        let b = o.look.bounds();
        let view = View {
            clip: self.cam.matrix(rect.aspect_ratio() as f64, b.size().length() * 3.0 + 300.0),
            eye: self.cam.eye(),
            right: self.cam.right(),
            up: self.cam.up(),
            size: [(rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32],
            scale: ppp,
            sky: pal.sky.map(rgba),
            see_through: false,
            behind: false,
            wire: self.wire,
            cut: None,
            mid: (b.center(), b.size().length() * 2.0),
            aim: ([rgba(pal.accent), rgba(pal.erase)], false),
            lasso: vec![],
        };
        Some(self.render.draw(&view, &items, &[], &seams))
    }

    fn joint_colors(&self) -> [usize; 2] {
        let ids = self.joinery.open.as_ref().map_or([0; 2], |o| o.parts);
        ids.map(|id| self.parts.iter().find(|p| p.id == id).map_or(0, |p| p.color))
    }

    fn part_name(&self, id: u64) -> String {
        self.parts.iter().find(|p| p.id == id).map_or(String::new(), |p| p.name.clone())
    }

    /// Names, brush and handles over the open joint.
    pub fn joint_overlay(&mut self, paint: &Painter, rect: Rect) {
        let pal = theme::palette(self.dark);
        let Some(o) = &self.joinery.open else { return };
        let names = o.parts.map(|id| self.part_name(id));
        let colors = self.joint_colors();
        let label = |at: Pos2, text: &str, col: Color32| {
            let g = paint.layout_no_wrap(text.into(), FontId::new(14.0, FontFamily::Name("bold".into())), pal.text);
            let r = Rect::from_center_size(at, g.size() + vec2(34.0, 12.0));
            paint.rect(r, 8.0, pal.panel.gamma_multiply(0.94), Stroke::new(1.0, pal.line), StrokeKind::Inside);
            paint.rect_filled(Rect::from_center_size(pos2(r.left() + 14.0, r.center().y), vec2(10.0, 10.0)), 3.0, col);
            paint.galley(pos2(r.left() + 25.0, r.center().y - g.size().y / 2.0), g, pal.text);
        };
        // From straight above, a peg and its hole look the same.
        let pegs: Vec<usize> = (0..o.joints.len()).filter(|i| o.joints[*i].problem.is_none() && joints::kind_of(&o.joints[*i], &o.settings) == Kind::Peg).map(|i| o.owner(i)).collect();
        let has = |side: usize| match (pegs.contains(&side), pegs.contains(&(1 - side))) {
            (true, false) => ": peg",
            (false, true) => ": hole",
            _ => "",
        };
        for side in 0..2 {
            if let Some(q) = self.cam.project(rect, o.look.middle(side) + o.look.up * o.look.half.y) {
                label(q - vec2(0.0, 20.0), &format!("{}{}", names[side], has(side)), PARTS[colors[side] % PARTS.len()]);
            }
        }
        // Handles of the keys.
        for (turn, _, _, a, b) in self.joint_handles(rect) {
            let hot = self.hover.is_some_and(|h| h.distance(b) < 11.0);
            let col = if hot { pal.text } else { pal.key };
            if turn {
                paint.line_segment([a, b], Stroke::new(4.0, pal.bg));
                paint.line_segment([a, b], Stroke::new(2.0, col));
                paint.circle(b, if hot { 8.0 } else { 6.5 }, col, Stroke::new(2.0, pal.bg));
            } else {
                paint.rect(Rect::from_center_size(b, Vec2::splat(if hot { 14.0 } else { 11.0 })), 2.0, col, Stroke::new(2.0, pal.bg), StrokeKind::Outside);
            }
        }
        let held = |g: Grip| matches!(self.drag, Drag::JointPoint(h, _) if h.now() == g);
        let on = self.hover.filter(|_| self.drag == Drag::None).and_then(|h| self.point_at(rect, h)).map(|d| (d.grip, d.side));
        for d in self.joint_points(rect) {
            let hot = held(d.grip) || on == Some((d.grip, d.side));
            let r = if hot { 7.0 } else if d.between() { 3.2 } else { 5.0 };
            // Keys in their own color, and the far edge the other way round than the near one.
            let (col, edge) = match d.grip {
                Grip::Key(_, e, _) => (pal.key, e),
                Grip::Wall(_, e, _) => (pal.accent, e),
            };
            if d.between() && !hot {
                paint.circle(d.at, r, col.gamma_multiply(0.75), Stroke::new(1.0, pal.bg));
            } else if hot || edge == Edge::Top {
                paint.circle(d.at, r, col, Stroke::new(2.0, pal.text));
            } else {
                paint.circle(d.at, r, pal.text, Stroke::new(2.0, col));
            }
        }
        if o.mode == Mode::Keys {
            for i in 0..o.joints.len() {
                for side in 0..2 {
                    if let Some(p) = self.cam.project(rect, o.seen(side, o.joints[i].at, o.lift(i, side))) {
                        let hot = self.hover.is_some_and(|h| h.distance(p) < 12.0) || matches!(self.drag, Drag::JointKey(k, _) if k == i);
                        paint.circle(p, if hot { 7.5 } else { 5.5 }, if o.joints[i].problem.is_some() { pal.bad } else { pal.text }, Stroke::new(2.0, pal.bg));
                    }
                }
            }
        }
        if let Some(c) = self.pivot.filter(|_| self.drag == Drag::Orbit).and_then(|p| self.cam.project(rect, p)) {
            paint.circle_stroke(c, 8.0, Stroke::new(2.0, pal.accent));
        }
        let Some(h) = self.hover.filter(|h| rect.contains(*h) && self.busy.is_none() && !matches!(self.drag, Drag::Orbit | Drag::Pan)) else { return };
        let (a, d) = self.cam.ray(rect, h);
        let under = o.hit(a, d);
        if o.mode == Mode::Edge {
            return self.edge_marks(paint, rect, h, &pal);
        }
        if o.mode == Mode::Face {
            let Some((side, at)) = under else { return };
            let hand = self.hand();
            let col = match hand {
                Hand::Raise => pal.good,
                Hand::Carve => pal.erase,
                _ => pal.accent,
            };
            // The same spot on the other part, where the same happens the other way round.
            for s in [1 - side, side] {
                let ring: Vec<Pos2> = (0..=64)
                    .filter_map(|i| {
                        let q = at + DVec2::from_angle(i as f64 / 64.0 * std::f64::consts::TAU) * self.prefs.hand_size;
                        self.cam.project(rect, o.look.seen(s, o.look.frame.at(q, o.round(q) + if s == 0 { 0.05 } else { -0.05 })))
                    })
                    .collect();
                if s == side {
                    paint.add(Shape::line(ring.clone(), Stroke::new(4.0, pal.bg.gamma_multiply(0.7))));
                    paint.add(Shape::line(ring, Stroke::new(2.2, col)));
                } else {
                    paint.extend(Shape::dashed_line(&ring, Stroke::new(1.8, col), 6.0, 5.0));
                }
                if let Some(c) = self.cam.project(rect, o.seen(s, at, 0.05)) {
                    paint.circle_filled(c, 2.5, col);
                }
            }
            if !o.bench.start.around(at, self.prefs.hand_size).any(|(k, _)| o.bench.free[k]) {
                return tag(paint, h, "The rim stays as it was cut. Edge moves it", pal.muted, pal);
            }
            let other = &names[1 - side];
            let words = match hand {
                Hand::Raise => format!("Raise. {other} makes room"),
                Hand::Carve => format!("Carve. {other} fills it"),
                Hand::Smooth => "Smooth both".into(),
                Hand::Flatten => "Flatten both".into(),
                Hand::Restore => "Back to how it was cut".into(),
            };
            tag(paint, h, &words, col, pal);
        } else if self.drag == Drag::None {
            let handle = self.joint_handles(rect).into_iter().find(|k| k.4.distance(h) < 11.0);
            let keys = o.mode == Mode::Keys;
            let (words, col) = if let Some(p) = self.point_at(rect, h) {
                match (p.between(), p.grip) {
                    (true, Grip::Key(..)) => ("Drag to add a point here", pal.key),
                    (true, Grip::Wall(..)) => ("Drag to add a point here", pal.accent),
                    (false, Grip::Key(_, Edge::Base, _)) => ("Base of the key. Drag to move this side, Shift: only this edge. Right-click removes it", pal.key),
                    (false, Grip::Key(_, Edge::Top, _)) => ("Top of the key. Drag to change the slope. Right-click removes the point", pal.key),
                    (false, Grip::Wall(_, Edge::Base, _)) => ("Rim of the pocket. Drag to move this wall, Shift: only this edge. Right-click removes it", pal.accent),
                    (false, Grip::Wall(_, Edge::Top, _)) => ("Floor of the pocket. Drag to change the slope. Right-click removes the point", pal.accent),
                }
            } else if let Some(k) = handle {
                (if k.0 { "Drag to turn this key" } else { "Drag to make it larger or smaller" }, pal.key)
            } else if keys && self.key_at(rect, h).is_some() {
                ("Drag to move this key. Right-click to remove it", pal.key)
            } else if !keys && self.key_there(o, rect, h).is_some() {
                ("Click to change this key", pal.key)
            } else if keys && self.wall_at(rect, h) {
                ("Click to change the pocket", pal.accent)
            } else if keys && under.is_some() {
                ("Click to add a key", pal.key)
            } else {
                return;
            };
            tag(paint, h, words, col, pal);
        } else if let Drag::JointPoint(g, _) = self.drag {
            let alone = paint.ctx().input(|i| i.modifiers.shift);
            let (words, col) = match (o.stop, g) {
                // The pointer goes on where the point can't.
                (Some(w), _) => (format!("No further: {w}"), pal.bad),
                (_, Grip::Key(_, Edge::Top, _)) => ("Changing the slope of the key".into(), pal.key),
                (_, Grip::Key(..)) if alone => ("Moving only the base".into(), pal.key),
                (_, Grip::Key(..)) => ("Reshaping both parts".into(), pal.key),
                (_, Grip::Wall(_, Edge::Top, _)) => ("Changing the slope of the wall".into(), pal.accent),
                (_, Grip::Wall(..)) if alone => ("Moving only the rim".into(), pal.accent),
                (_, Grip::Wall(..)) => ("Moving the wall in both parts".into(), pal.accent),
            };
            tag(paint, h, &words, col, pal);
        } else if let Drag::JointKey(i, _) | Drag::JointTurn(i, _) | Drag::JointWide(i, _) = self.drag {
            if let Some(w) = o.joints.get(i).and_then(|j| j.problem) {
                tag(paint, h, w, pal.bad, pal);
            }
        }
    }

    /// The joint whose mark is under the pointer.
    fn mark_at(&self, rect: Rect, p: Pos2) -> Option<usize> {
        self.mark_dots(rect).into_iter().filter(|m| m.1.distance(p) < 15.0).min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))).map(|m| m.0)
    }

    fn mark_dots(&self, rect: Rect) -> Vec<(usize, Pos2)> {
        let dot = |(i, s): (usize, &Spot)| {
            // Halfway between the two, since they may stand apart.
            let off = s.parts.map(|id| self.parts.iter().find(|p| p.id == id && p.visible).map(|p| self.part_offset(p)));
            let by = (off[0]? + off[1]?) / 2.0;
            Some((i, self.cam.project(rect, s.at + by)?))
        };
        self.joinery.list.iter().enumerate().filter_map(dot).collect()
    }

    pub fn joint_marks(&self, paint: &Painter, rect: Rect) {
        let pal = theme::palette(self.dark);
        let on = self.hover.and_then(|h| self.mark_at(rect, h)).or(self.joinery.over);
        for (i, p) in self.mark_dots(rect) {
            let s = &self.joinery.list[i];
            let hot = on == Some(i);
            let col = if s.why.is_some() { pal.muted } else { pal.accent };
            paint.circle(p, if hot { 14.0 } else { 11.0 }, col, Stroke::new(if hot { 3.0 } else { 2.0 }, if hot { pal.text } else { pal.bg }));
            paint.text(p, Align2::CENTER_CENTER, (i + 1).to_string(), FontId::new(12.0, FontFamily::Name("bold".into())), pal.on_accent);
        }
        if let Some((h, s)) = self.hover.filter(|h| rect.contains(*h) && self.drag == Drag::None).and_then(|h| Some((h, &self.joinery.list[self.mark_at(rect, h)?]))) {
            let words = if s.why.is_some() { "This joint can't be opened".into() } else { format!("Click to open {} and {}", self.part_name(s.parts[0]), self.part_name(s.parts[1])) };
            tag(paint, h, &words, pal.accent, pal);
        }
    }

    /// A click on the model while no joint is open.
    pub fn joint_click(&mut self, rect: Rect, p: Pos2) {
        if let Some(i) = self.mark_at(rect, p) {
            return self.open_joint(i);
        }
        // Or a part with just one joint.
        if let Some((id, ..)) = self.part_at(rect, p) {
            let of: Vec<usize> = (0..self.joinery.list.len()).filter(|&i| self.joinery.list[i].why.is_none() && self.joinery.list[i].parts.contains(&id)).collect();
            match of[..] {
                [i] => self.open_joint(i),
                [] => self.say("This part has no joint to change.", false),
                _ => self.say("This part has several joints. Click the number of the one you want.", false),
            }
        }
    }

    // ---- Panel

    pub fn joint_settings(&mut self, ui: &mut Ui) {
        if self.joinery.open.is_none() {
            return self.joint_list(ui);
        }
        let o = self.joinery.open.as_ref().unwrap();
        let mut mode = o.mode;
        let all: &[(Mode, &str)] = if o.form.is_some() { &[(Mode::Face, "Cut"), (Mode::Edge, "Edge"), (Mode::Pocket, "Pocket"), (Mode::Keys, "Keys")] } else { &[(Mode::Face, "Cut"), (Mode::Edge, "Edge"), (Mode::Keys, "Keys")] };
        if segmented(ui, "joint-mode", &mut mode, all) {
            if mode == Mode::Edge {
                self.enter_edge();
            } else {
                self.joinery.open.as_mut().unwrap().enter(mode);
            }
        }
        match mode {
            Mode::Edge => self.edge_tools(ui),
            Mode::Face => self.face_tools(ui),
            Mode::Pocket => self.pocket_tools(ui),
            Mode::Keys => self.key_tools(ui),
        }
        ui.separator();
        let b = Button::new(format!("{}  Look straight at it", icon::FRAME_CORNERS)).min_size(vec2(ui.available_width(), 30.0));
        if ui.add(b).on_hover_text("Turns the view back to both faces  (F)").clicked() {
            self.face_joint();
        }
        let b = Button::new(format!("{}  Move the whole cut", icon::ARROWS_OUT_CARDINAL)).min_size(vec2(ui.available_width(), 30.0));
        if ui.add(b).on_hover_text("Puts the two parts back together and sets their cut up again, to slide, tilt or repaint it. What you shaped here starts over.").clicked() {
            self.leave_joint(Next::Recut);
        }
    }

    fn joint_list(&mut self, ui: &mut Ui) {
        self.joinery.over = None;
        if self.finding_joints() {
            return hint(ui, "Looking for joints…");
        }
        if self.joinery.list.is_empty() {
            return hint(ui, "No joints yet. Cut a part off first. Then you can shape the cut and move its keys here, and the other part follows.");
        }
        hint(ui, "Choose a joint here or by its number on the model. Then shape the cut or move the keys, and the other part follows.");
        let mut open = None;
        for i in 0..self.joinery.list.len() {
            let s = &self.joinery.list[i];
            let [a, b] = s.parts.map(|id| self.part_name(id));
            let why = s.why;
            let r = ui.add_enabled(why.is_none(), Button::new(format!("{}   {a}  +  {b}", i + 1)).truncate().min_size(vec2(ui.available_width(), 34.0)).corner_radius(8));
            if let Some(w) = why {
                hint(ui, w);
            }
            if r.hovered() {
                self.joinery.over = Some(i);
            }
            if r.clicked() {
                open = Some(i);
            }
        }
        if let Some(i) = open {
            self.open_joint(i);
        }
    }

    fn face_tools(&mut self, ui: &mut Ui) {
        hint(ui, "Brush on either part. The other one changes to match, with the gap kept. The right mouse button turns the view.");
        let mut hand = self.hand();
        let was = hand;
        segmented(ui, "hand", &mut hand, &[(Hand::Raise, "Raise"), (Hand::Carve, "Carve"), (Hand::Smooth, "Smooth"), (Hand::Flatten, "Flatten")]);
        if hand != was {
            self.prefs.hand = hand;
        }
        hint(ui, "Hold Shift to switch between Raise and Carve.");
        let size = self.joinery.open.as_ref().map_or(20.0, |o| o.look.size);
        let least = self.prefs.material().thinnest;
        ui.horizontal(|ui| {
            ui.label("Brush").on_hover_text("[ and ] change it too");
            slider(ui, &mut self.prefs.hand_size, least..=(size * 0.7).max(least * 2.0), " mm");
        });
        ui.horizontal(|ui| {
            ui.label("Strength");
            slider(ui, &mut self.prefs.hand_strength, 5.0..=100.0, " %");
        });
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 8.0) / 2.0;
            if ui.add(Button::new("Restore brush").selected(self.prefs.hand == Hand::Restore).min_size(vec2(w, 28.0))).on_hover_text("Brushes the cut back to how it was made").clicked() {
                self.prefs.hand = if self.prefs.hand == Hand::Restore { Hand::Raise } else { Hand::Restore };
            }
            let shaped = self.joinery.open.as_ref().is_some_and(|o| o.t.iter().any(|t| *t != 0.0));
            if ui.add_enabled(shaped, Button::new("Restore all").min_size(vec2(w, 28.0))).on_hover_text("The whole cut as it was made. The keys stay.").clicked() {
                if let Some(o) = &mut self.joinery.open {
                    o.t.fill(0.0);
                    o.reshape();
                    o.meshes = None;
                }
                self.joint_changed();
            }
        });
        hint(ui, "The brush stops where a wall would get too thin to print, and slopes stay gentle enough for the parts to slide together.");
    }

    fn pocket_tools(&mut self, ui: &mut Ui) {
        let Some(o) = &self.joinery.open else { return };
        let (Some(s), Some(f)) = (o.face.sunk.clone(), o.form.clone()) else { return };
        hint(ui, "White points move a wall of the pocket, filled ones its floor, which gives the wall a slope. The small dots add a point. What goes into the pocket follows.");
        let ((long, wide), mut to, mut deeper) = (f.size(), None, None);
        let half = long.min(wide) / 2.0;
        let (mut deep, mut lean, mut l, mut w, mut corner, mut gap) = (f.deep, f.lean(), long, wide, f.corner, f.gap);
        if row(ui, "Depth", "From the rim to the floor", |ui| number(ui, &mut deep, SHALLOW..=200.0, 0.05, "mm").changed()) {
            deeper = Some(deep);
        }
        if row(ui, "Taper", "How much the walls lean in. 0 is straight down. This also takes back what was changed at the floor.", |ui| number(ui, &mut lean, 0.0..=60.0, 0.5, "°").changed()) {
            to = Some(f.leaning(lean));
        }
        if row(ui, "Length", "Along its longest side", |ui| number(ui, &mut l, 0.5..=500.0, 0.1, "mm").changed()) {
            to = Some(f.sized(l, wide));
        }
        if row(ui, "Width", "", |ui| number(ui, &mut w, 0.5..=500.0, 0.1, "mm").changed()) {
            to = Some(f.sized(long, w));
        }
        if row(ui, "Round corners", "0 leaves them as they are", |ui| number(ui, &mut corner, 0.0..=half.max(f.corner), 0.1, "mm").changed()) {
            to = Some(Form { corner, ..f.clone() });
        }
        if row(ui, "Gap", "Space on every side of what goes in", |ui| number(ui, &mut gap, 0.0..=2.0, 0.01, "mm").changed()) {
            to = Some(Form { gap, ..f.clone() });
        }
        if let Some(w) = o.stop.filter(|_| self.drag == Drag::None) {
            let bad = theme::of(ui).bad;
            ui.add(Label::new(RichText::new(format!("That is as far as it goes: {w}.")).small().color(bad)).wrap());
        } else if o.eased {
            hint(ui, "It got a little narrower, so that every wall stays thick enough for this depth.");
        }
        let first = Button::new(format!("{}  As it was cut", icon::ARROW_COUNTER_CLOCKWISE)).min_size(vec2(ui.available_width(), 28.0));
        let back = ui.add_enabled(f != s.first, first).on_hover_text("The pocket the way the cut made it").clicked();
        if back || to.is_some() || deeper.is_some() {
            if let Some(o) = &mut self.joinery.open {
                if back {
                    (o.form, o.stop, o.eased) = (Some(s.first.clone()), None, false);
                } else if let Some(d) = deeper {
                    o.deepen(d);
                } else if let Some(to) = to {
                    o.reform(|k| f.toward(&to, k));
                }
                o.want += 1;
            }
        }
        if !ui.input(|i| i.pointer.any_down()) {
            self.work_joint();
        }
    }

    fn key_tools(&mut self, ui: &mut Ui) {
        let Some(o) = &self.joinery.open else { return };
        let points = match o.settings.kind {
            Kind::Magnet => "",
            Kind::Peg => ". White points move its sides, filled ones its top, which gives them a slope",
            _ => ", or a point on its outline to reshape it",
        };
        hint(ui, &format!("Drag a key to move it{points}. Click the cut to add a key, right-click one to remove it. The other part follows."));
        let (mut s, picked, mut j) = (o.settings.clone(), o.picked, o.picked.and_then(|i| o.joints.get(i).cloned()));
        let was = s.clone();
        segmented(ui, "joint-kind", &mut s.kind, &[(Kind::Peg, "Pegs"), (Kind::Dowel, "Dowels"), (Kind::Magnet, "Magnets")]);
        let mut again = s.kind != was.kind;
        // Another shape goes for all keys, also those that were reshaped by hand.
        let mut fresh = false;
        let mut undone = false;
        if s.kind == Kind::Magnet {
            again |= row(ui, "Width", "Diameter of the magnet", |ui| number(ui, &mut s.magnet_width, 1.0..=40.0, 0.1, "mm").changed());
            again |= row(ui, "Thickness", "", |ui| number(ui, &mut s.magnet_height, 0.5..=20.0, 0.1, "mm").changed());
        } else if s.kind != Kind::None {
            row(ui, "Shape", "Every shape but Round also stops parts turning", |ui| {
                ComboBox::from_id_salt("joint-shape").width(118.0).selected_text(crate::own::title(s.shape)).show_ui(ui, |ui| {
                    for (v, l) in SHAPES {
                        ui.selectable_value(&mut s.shape, v, l);
                    }
                    if let Some(own) = self.prefs.own_shape() {
                        ui.selectable_value(&mut s.shape, own, "Your own");
                    }
                });
            });
            // A key in the shape of the cut takes the place of all others, and the other way round.
            again |= s.shape != was.shape && [s.shape, was.shape].contains(&joints::Shape::Cut);
            fresh = s.shape != was.shape;
        }
        row(ui, "Gap", "Space on every side of the keys and of what you shape", |ui| number(ui, &mut s.gap, 0.0..=2.0, 0.01, "mm"));
        ui.separator();
        let mut remove = false;
        let mut key = false;
        match &mut j {
            None if o.joints.is_empty() => hint(ui, "This joint has no keys. Click the cut to add one."),
            None => hint(ui, "Click a key to change its size."),
            Some(j) => {
                ui.label(bold("This key").size(14.0));
                if s.kind != Kind::Magnet && j.rail == 0.0 {
                    // One reshaped by hand is as wide as its longer side, not as its narrowest spot.
                    let by = j.plug.as_ref().filter(|_| j.grips.is_some()).map_or(1.0, |l| {
                        let (lo, hi) = l.iter().fold((DVec2::MAX, DVec2::MIN), |b, p| (b.0.min(*p), b.1.max(*p)));
                        (hi - lo).max_element().max(1e-3)
                    });
                    let mut wide = j.width * by;
                    if row(ui, "Width", "", |ui| number(ui, &mut wide, 0.3..=80.0, 0.05, "mm").changed()) {
                        j.width = wide / by;
                        key = true;
                    }
                }
                if s.kind != Kind::Magnet {
                    let mut long = j.length;
                    if row(ui, "Length", "As far as there is room in the other part", |ui| number(ui, &mut long, 0.1..=200.0, 0.1, "mm").changed()) {
                        j.long = Some(long);
                        key = true;
                    }
                }
                if s.kind == Kind::Peg && j.rail == 0.0 {
                    let mut lean = j.leans(&s);
                    if row(ui, "Taper", "How much its sides lean in toward the top, as far as enough of that is left", |ui| number(ui, &mut lean, 0.0..=60.0, 0.5, "°").changed()) {
                        (j.lean, j.tip) = (Some(lean), None);
                        key = true;
                    }
                }
                if s.kind != Kind::Magnet && j.rail == 0.0 {
                    let most = (j.width / 2.0).max(j.corner);
                    key |= row(ui, "Round corners", "0 leaves them as they are", |ui| number(ui, &mut j.corner, 0.0..=most, 0.05, "mm").changed());
                }
                let mut turn = j.angle.to_degrees();
                if row(ui, "Turn", "", |ui| ui.add_sized(vec2(86.0, 28.0), DragValue::new(&mut turn).speed(1.0).max_decimals(1).suffix("°")).changed()) {
                    j.angle = turn.to_radians();
                    key = true;
                }
                if s.kind == Kind::Peg && j.rail == 0.0 {
                    let on = self.part_name(o.parts[j.swapped(&s) as usize]);
                    if ui.add(Button::new(format!("{}  Put the peg on the other part", icon::SWAP)).min_size(vec2(ui.available_width(), 28.0))).on_hover_text(format!("It is on {on} now")).clicked() {
                        j.flip ^= true;
                        key = true;
                    }
                }
                if j.own_shape() && s.kind != Kind::Magnet {
                    undone = ui.add(Button::new(format!("{}  Undo its reshaping", icon::ARROW_COUNTER_CLOCKWISE)).min_size(vec2(ui.available_width(), 28.0))).on_hover_text("The plain shape again").clicked();
                }
                remove = ui.add(Button::new(format!("{}  Remove this key", icon::TRASH)).min_size(vec2(ui.available_width(), 28.0))).on_hover_text("Delete").clicked();
            }
        }
        if let (true, Some(i)) = (remove, picked) {
            return self.remove_joint_key(i);
        }
        if s != was || key || undone {
            self.change_joint(|o| {
                o.settings = s;
                if let (Some(i), Some(j)) = (picked, j) {
                    o.joints[i] = j;
                }
                for (i, j) in o.joints.iter_mut().enumerate() {
                    if j.own_shape() && (fresh || undone && picked == Some(i)) {
                        j.plain();
                        again |= o.settings.shape == joints::Shape::Cut;
                    }
                }
                if again {
                    // A rail is no dowel, and a magnet has its own size: find what fits at each spot.
                    let had = std::mem::take(&mut o.joints);
                    o.joints = joints::again(&o.bench.whole, &o.bench.tree, std::slice::from_ref(&o.face), &had, &o.settings);
                }
            });
            self.joinery.open.as_mut().unwrap().want += 1;
        }
        // A number that is being dragged would start work again at every step.
        if !ui.input(|i| i.pointer.any_down()) {
            self.work_joint();
        }
    }

    /// The line over the button, and the button.
    pub fn joint_go(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        let (text, col) = match &self.joinery.open {
            _ if self.busy.is_some() => (format!("{}…", self.busy.unwrap_or_default()), pal.muted),
            None if self.finding_joints() => ("Looking for joints…".into(), pal.muted),
            None if self.joinery.list.is_empty() => ("Cut a part off first.".into(), pal.muted),
            None => ("Choose a joint to change.".into(), pal.muted),
            Some(o) => match o.joints.iter().filter(|j| j.problem.is_some()).count() {
                n if n > 0 => {
                    let why = o.joints.iter().find_map(|j| j.problem).unwrap_or(NOTHING_HERE);
                    (format!("{} left out: {}. Move it or make it smaller.", if n == 1 { "One key is".into() } else { format!("{n} keys are") }, why.to_lowercase()), pal.bad)
                }
                _ if o.pending() => ("Making both parts match…".into(), pal.muted),
                _ if o.now.surfs[0].m.t.is_empty() => (String::new(), pal.muted),
                _ => ("Both parts match. Every change is already in them.".into(), pal.good),
            },
        };
        let two = vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(two, Layout::bottom_up(Align::LEFT), |ui| {
            ui.set_min_size(two);
            ui.add(Label::new(RichText::new(text).color(col).size(13.0)).wrap());
        });
        let open = self.joinery.open.is_some();
        ui.horizontal(|ui| {
            let undo = Button::new(format!("{}  Undo", icon::ARROW_U_UP_LEFT)).min_size(vec2(84.0, 42.0)).corner_radius(9);
            if ui.add_enabled(open && self.busy.is_none() && self.can_undo(), undo).on_hover_text("Ctrl+Z").clicked() {
                self.undo();
            }
            if primary(ui, icon::CHECK, "Done", open && self.busy.is_none()).on_hover_text("Enter").clicked() {
                self.leave_joint(Next::List);
            }
        });
    }

    fn trim_joint(&mut self) {
        if let Some(o) = &mut self.joinery.open {
            // As many as there are steps to go back.
            let n = o.made.len();
            if n > 42 {
                o.made.drain(1..n - 41);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{combine, finish, plan, reopen, transform, Beside, Done, Spec};
    use keymaster_core::glam::DAffine3;
    use keymaster_core::mesh::box_mesh;

    /// The parts, without loose dowels.
    fn cut(p: &Part, o: DVec3, n: DVec3, s: &Settings) -> Vec<Part> {
        let all = finish(p, &plan(&p.surf, &Spec::Plane { o, n, only: vec![] }, s).unwrap(), &Beside::default()).0;
        all.into_iter().filter(|p| !p.pin).collect()
    }

    fn whole() -> Part {
        Part::new("Box".into(), 0, box_mesh(DVec3::new(-15.0, -15.0, -40.0), DVec3::new(15.0, 15.0, 40.0)))
    }

    fn sound(parts: &[Part]) {
        for p in parts {
            assert!(p.mesh().health().closed() && p.mesh().volume() > 0.0, "{}", p.name);
        }
        for (i, a) in parts.iter().enumerate() {
            for b in &parts[..i] {
                let over = keymaster_core::solid::common(a.mesh(), b.mesh()).map_or(0.0, |m| m.volume());
                assert!(over < 0.05, "{} and {} share {over}", a.name, b.name);
            }
        }
    }

    /// Both parts change, stay closed and apart, and are the same model again when combined.
    #[test]
    fn joints_can_be_changed_after_cutting() {
        for kind in [Kind::Peg, Kind::Dowel, Kind::Magnet] {
            let s = Settings { kind, ..Settings::default() };
            let mut parts = cut(&whole(), DVec3::Z * 20.0, DVec3::Z, &s);
            let low = parts.pop().unwrap();
            parts.extend(cut(&low, DVec3::Z * -15.0, DVec3::Z, &s));
            let list = find(&parts);
            assert_eq!(list.len(), 2);
            assert!(list.iter().all(|s| s.why.is_none()));
            let was: Vec<f64> = parts.iter().map(|p| p.mesh().volume()).collect();
            let (parts, said) = tried(parts, 3, false);
            assert!(!said.iter().any(|l| l.starts_with("NOT")), "{kind:?} {said:?}");
            sound(&parts);
            assert!(parts.iter().zip(&was).any(|(p, v)| (p.mesh().volume() - v).abs() > 1.0), "{kind:?} nothing changed");
            assert_eq!(find(&parts).len(), 2, "both can still be opened");
            let Done::Combined { part, .. } = combine(parts, &Beside::default()) else { panic!("not combined") };
            assert!((part.mesh().volume() - 72000.0).abs() < 5.0, "{kind:?} {}", part.mesh().volume());
            assert_eq!(part.surf.shells().count, 1, "{kind:?}");
        }
    }

    /// A joint turns and moves with its parts, and says why when it can't be opened.
    #[test]
    fn a_joint_goes_along_with_its_parts() {
        let s = Settings::default();
        let parts = cut(&whole(), DVec3::Z * 5.0, DVec3::new(0.2, 0.0, 1.0).normalize(), &s);
        let moved = |p: &Part, m: DAffine3| match transform(p, m) {
            Done::Replaced { parts, .. } => parts.into_iter().next().unwrap(),
            _ => panic!(),
        };
        let one = vec![moved(&parts[0], DAffine3::from_rotation_x(1.0)), parts[1].clone()];
        assert!(find(&one)[0].why.is_some_and(|w| w.contains("turned")));
        let turn = DAffine3::from_rotation_x(1.0) * DAffine3::from_translation(DVec3::Y * 9.0);
        let both: Vec<Part> = parts.iter().map(|p| moved(p, turn)).collect();
        assert!(find(&both)[0].why.is_none());
        let (both, said) = tried(both, 1, false);
        assert!(!said.iter().any(|l| l.starts_with("NOT")), "{said:?}");
        sound(&both);
        // Straight through the joint.
        let mut split = cut(&parts[1], DVec3::X, DVec3::X, &s);
        split.push(parts[0].clone());
        let id = parts[0].links[0].contact.id;
        let l = find(&split);
        assert!(l.iter().find(|s| s.link.contact.id == id).is_some_and(|s| s.why.is_some_and(|w| w.contains("later cut"))));
    }

    /// Moving the whole cut puts the parts together and hands back the same cut.
    #[test]
    fn a_cut_can_be_set_up_again() {
        let parts = cut(&whole(), DVec3::Z * 5.0, DVec3::Z, &Settings::default());
        let (parts, _) = tried(parts, 2, false);
        let link = find(&parts)[0].link.clone();
        let Done::Combined { part, again: Some(Again::Flat(o, n, only)), .. } = reopen(parts, &link, &Beside::default()) else { panic!() };
        assert!((part.mesh().volume() - 72000.0).abs() < 3.0);
        assert!((o.z - 5.0).abs() < 1e-6 && n.z.abs() > 0.999 && only.len() == 1);
    }
}
