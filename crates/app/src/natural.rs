//! The Part tool: what the pointer is over, what a click takes, and going smaller or bigger.

use crate::app::{App, Taken, Tool};
use crate::model::{guarded, Done, Part};
use crate::render::GpuMesh;
use eframe::egui::{Pos2, Rect};
use keymaster_core::glam::DVec3;
use keymaster_core::mesh::TriMesh;
use keymaster_core::origin::{Origin, Root};
use keymaster_core::parts::{Natural, Neck};
use keymaster_core::picks::Picks;
use keymaster_core::select::Surface;
use std::collections::HashMap;
use std::sync::Arc;

/// The parts of one surface, and the triangles each joint takes off.
pub struct Found {
    pub picks: Arc<Picks>,
    triangles: Arc<Vec<Vec<u32>>>,
}

impl Found {
    fn new(s: &Surface, natural: Arc<Natural>, from: Option<&Origin>) -> Found {
        let mut triangles = natural.triangles(s);
        let picks = match from {
            Some(from) => Picks::of_piece(s, natural, &mut triangles, from),
            None => Picks::new(s, natural, &triangles),
        };
        Found { picks: Arc::new(picks), triangles: Arc::new(triangles) }
    }

    /// What a click can take on a part. A piece asks the model it was cut from, and that model
    /// itself, back after an undo, is what it was.
    pub fn on(p: &Part, kept: Option<Arc<Picks>>) -> Found {
        let (s, from) = (&*p.surf, p.origin.as_ref());
        match (from, kept) {
            (Some(o), _) if Arc::ptr_eq(&o.root.s, &p.surf) => Found { picks: o.root.picks.clone(), triangles: o.root.joints.clone() },
            (None, Some(k)) if k.fits(s) => Found { triangles: Arc::new(k.natural.triangles(s)), picks: k },
            (_, Some(k)) => Found::new(s, k.natural.clone(), from),
            (_, None) => Found::new(s, Arc::new(Natural::of_piece(s, &p.places)), from),
        }
    }

    /// Hands it to the part, for the pieces cut from it.
    pub fn known_to(&self, p: &mut Part) {
        p.places = self.picks.natural.places();
        let root = || Origin::new(Arc::new(Root { s: p.surf.clone(), picks: self.picks.clone(), joints: self.triangles.clone() }));
        p.origin = Some(p.origin.take().unwrap_or_else(root));
    }

    /// The triangles each joint takes off.
    pub fn joints(&self) -> &[Vec<u32>] {
        &self.triangles
    }

    /// The joint a part comes off at, unless it is an area to cut round.
    fn joint(&self, i: usize) -> Option<&Neck> {
        self.picks.all()[i].neck.map(|k| &self.picks.natural.all()[k])
    }

    pub fn mask(&self, s: &Surface, i: usize) -> Vec<bool> {
        let Some(k) = self.picks.all()[i].neck else { return self.picks.triangles(s, i) };
        let mut on = vec![false; s.m.t.len()];
        self.triangles[k].iter().for_each(|&t| on[t as usize] = true);
        on
    }
}

#[derive(Default)]
pub struct Parts {
    /// By surface. `None` where nothing could be worked out.
    found: HashMap<usize, Option<Arc<Found>>>,
    /// Parts already known for a surface that only has finer triangles now.
    kept: HashMap<usize, Arc<Picks>>,
    /// Surface being looked at in the background.
    seeking: Option<usize>,
    /// A click that came before the parts were known: a ray in the part's own space.
    waiting: Option<(DVec3, DVec3)>,
    /// Parts under the last click, smallest first, and which of them is taken.
    pub choice: Option<(Vec<usize>, usize)>,
    /// Part under the pointer.
    pub hover: Option<usize>,
    /// The pointer is on the button that takes the whole part instead of the paint.
    pub asked: bool,
    /// Surface and part tinted on the graphics card, and whether what is picked already shows on
    /// that surface, which then keeps its color.
    tint: Option<(usize, usize, bool)>,
    /// The same part by itself, to show it on top of a planned cut and of what is picked.
    pub over: Option<GpuMesh>,
}

impl App {
    fn found(&self) -> Option<&Arc<Found>> {
        self.natural.found.get(&(Arc::as_ptr(&self.current()?.surf) as usize))?.as_ref()
    }

    /// What the picked part takes off, as long as its cut wasn't moved by hand.
    pub fn joint_mask(&self, o: DVec3, n: DVec3) -> Option<Vec<bool>> {
        let ((list, i), f) = self.natural.choice.as_ref().filter(|_| self.tool == Tool::Part).zip(self.found())?;
        f.joint(list[*i]).filter(|k| k.at() == o && k.n == n)?;
        Some(f.mask(&self.current()?.surf, list[*i]))
    }

    pub fn finding_parts(&self) -> bool {
        self.natural.seeking.is_some()
    }

    /// Looks for the parts of the chosen model, unless that is done or under way.
    pub fn find_parts(&mut self) {
        if !self.natural.asked && (self.tool != Tool::Part || !self.prefs.whole) || self.natural.seeking.is_some() {
            return;
        }
        let Some(p) = self.current().filter(|p| !p.pin) else { return };
        let (p, s, key) = (p.clone(), p.surf.clone(), Arc::as_ptr(&p.surf) as usize);
        if self.natural.found.contains_key(&key) {
            return;
        }
        self.natural.seeking = Some(key);
        let kept = self.natural.kept.remove(&key);
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let found = guarded(|| {
                std::thread::scope(|also| {
                    // The areas take a while too, and don't wait on the joints.
                    also.spawn(|| s.areas());
                    Arc::new(Found::on(&p, kept))
                })
            })
            .ok();
            // The surface goes along so its address can't be reused by another meanwhile.
            let _ = tx.send(Done::Parts(s, found));
            ctx.request_repaint();
        });
    }

    pub fn parts_found(&mut self, s: Arc<Surface>, found: Option<Arc<Found>>) {
        let key = Arc::as_ptr(&s) as usize;
        self.natural.seeking = None;
        let mut on = self.parts.iter_mut().filter(|p| Arc::ptr_eq(&p.surf, &s)).peekable();
        if on.peek().is_some() {
            // Its pieces will need them.
            on.for_each(|p| match &found {
                Some(f) => f.known_to(p),
                None => p.places = vec![],
            });
            self.natural.found.insert(key, found);
        }
        if self.current().is_some_and(|p| Arc::ptr_eq(&p.surf, &s)) {
            if let Some((o, d)) = self.natural.waiting.take() {
                self.take_part(o, d);
            }
        }
    }

    /// The same shape got finer triangles: its parts are where they were.
    pub fn keep_parts(&mut self, was: &Arc<Surface>, now: &Arc<Surface>) {
        let was = Arc::as_ptr(was) as usize;
        let known = self.natural.found.get(&was).and_then(|f| f.as_ref()).map(|f| f.picks.clone()).or_else(|| self.natural.kept.remove(&was));
        if let Some(k) = known {
            self.natural.kept.insert(Arc::as_ptr(now) as usize, k);
        }
    }

    /// Adds the part under the pointer to what is selected, or takes it out again.
    pub fn take_part_too(&mut self, eye: DVec3, dir: DVec3) {
        // Until the last click is worked in, another would start over.
        if self.busy.is_some() {
            return;
        }
        if !self.prefs.whole || !(self.plane.is_some() || self.paint_shown()) {
            return self.take_part(eye, dir);
        }
        let Some(p) = self.current().filter(|p| !p.pin) else { return };
        let Some(h) = p.surf.pick(eye, dir) else { return };
        let n = p.surf.m.normal(h.tri);
        let Some(f) = self.found() else { return self.find_parts() };
        let Some((list, first)) = f.picks.at(&p.surf, h.p, n, h.tri) else {
            return self.say("That is the body everything else sits on. Use Paint to add a piece of it.", true);
        };
        let new = match f.joint(list[first]) {
            Some(k) => Taken::Cut(k.at(), k.n, k.spots.clone()),
            None => Taken::Area(f.picks.clone(), list[first]),
        };
        let mut cuts = vec![new];
        if let Some((o, n)) = self.plane.take() {
            cuts.insert(0, Taken::Cut(o, n, std::mem::take(&mut self.only)));
        }
        self.natural.choice = None;
        self.add_to_paint(cuts, Some(h.p));
    }

    /// Forgets surfaces that are gone, and what was being pointed at.
    pub fn trim_parts(&mut self, live: &[usize]) {
        self.natural.found.retain(|k, _| live.contains(k));
        self.natural.kept.retain(|k, _| live.contains(k));
        self.natural.waiting = None;
        self.natural.choice = None;
        self.natural.hover = None;
        self.show_tint(None);
    }

    /// A click with the Part tool. The ray is in the part's own space.
    pub fn take_part(&mut self, eye: DVec3, dir: DVec3) {
        if !self.prefs.whole {
            return self.across_limb(eye, dir);
        }
        let Some(p) = self.current().filter(|p| !p.pin) else { return };
        let Some(h) = p.surf.pick(eye, dir) else { return };
        let (at, n) = (h.p, p.surf.m.normal(h.tri));
        if !self.natural.found.contains_key(&(Arc::as_ptr(&p.surf) as usize)) {
            self.natural.waiting = Some((eye, dir));
            return self.find_parts();
        }
        let Some(choice) = self.found().and_then(|f| f.picks.at(&p.surf, at, n, h.tri)) else {
            return self.say("That is the body everything else sits on. Click something that sticks out of it, or choose “Right where I click”.", true);
        };
        self.natural.choice = Some(choice);
        self.set_part();
    }

    /// Goes to the next larger or smaller part round the clicked spot.
    pub fn resize_part(&mut self, bigger: bool) {
        if self.busy.is_some() || !self.can_resize_part(bigger) {
            return;
        }
        if let Some((_, i)) = &mut self.natural.choice {
            *i = if bigger { *i + 1 } else { *i - 1 };
            self.set_part();
        }
    }

    pub fn can_resize_part(&self, bigger: bool) -> bool {
        self.tool == Tool::Part && self.natural.choice.as_ref().is_some_and(|(l, i)| if bigger { i + 1 < l.len() } else { *i > 0 })
    }

    fn set_part(&mut self) {
        let Some((list, i)) = &self.natural.choice else { return };
        let (Some(f), Some(p)) = (self.found(), self.current()) else { return };
        let Some(k) = f.joint(list[*i]) else {
            let mask = f.mask(&p.surf, list[*i]);
            self.plane = None;
            self.only.clear();
            return self.select_all(mask);
        };
        let (at, n, spots) = (k.at(), k.n, k.spots.clone());
        self.drop_paint();
        self.plane = Some((at, n));
        self.only = spots;
        self.preview();
    }

    /// Finds the part under the pointer and colors it.
    pub fn point_at_part(&mut self, rect: Rect, idle: bool) {
        self.find_parts();
        let on = || {
            if self.natural.asked {
                let (s, (at, n, t)) = (&self.current()?.surf, self.painted_spot()?);
                let (l, first) = self.found()?.picks.at(s, at, n, t)?;
                return Some(l[first]);
            }
            let p = self.hover.filter(|_| idle && self.tool == Tool::Part && self.prefs.whole && self.also.is_empty())?;
            // On the line the mouse is about to move that.
            if self.line_under(rect, p).is_some() {
                return None;
            }
            let (o, d) = match self.split_ray(rect, p) {
                Some(r) => r,
                None => self.part_at(rect, p).filter(|h| Some(h.0) == self.selected).map(|(_, o, d)| (o, d))?,
            };
            let s = &self.current()?.surf;
            let h = s.pick(o, d)?;
            let (l, first) = self.found()?.picks.at(s, h.p, s.m.normal(h.tri), h.tri)?;
            Some(l[first])
        };
        self.natural.hover = on();
        self.show_tint(self.natural.hover);
        // The button says so again while the pointer stays on it.
        self.natural.asked = false;
    }

    /// Whether the part under the pointer is the one being cut off already.
    pub fn pointed_is_taken(&self) -> bool {
        self.natural.hover.is_some() && self.natural.hover == self.natural.choice.as_ref().map(|(l, i)| l[*i])
    }

    /// Rings round the part under the pointer, unless that one is already being cut.
    pub fn pointed_rings(&self) -> &[Vec<DVec3>] {
        match (self.found(), self.natural.hover.filter(|_| !self.pointed_is_taken())) {
            (Some(f), Some(h)) => f.joint(h).map_or(&[], |k| &k.rings),
            _ => &[],
        }
    }

    /// The plane the tint ends at. Large triangles reach across it.
    pub fn tint_plane(&self) -> Option<(DVec3, DVec3)> {
        let k = self.found()?.joint(self.natural.tint?.1)?;
        Some((k.at(), k.n))
    }

    fn show_tint(&mut self, part: Option<usize>) {
        let key = self.current().map(|p| Arc::as_ptr(&p.surf) as usize).filter(|k| self.gpu.contains_key(k));
        let want = key.zip(part).map(|(k, i)| (k, i, self.paint_shown()));
        if self.natural.tint == want {
            return;
        }
        self.natural.over = None;
        if let Some((k, ..)) = self.natural.tint.take() {
            if Some(k) != want.map(|w| w.0) {
                let n = self.parts.iter().find(|p| Arc::as_ptr(&p.surf) as usize == k).map(|p| p.mesh().t.len());
                if let (Some(g), Some(n)) = (self.gpu.get(&k), n) {
                    self.render.paint_all(g, &vec![false; n], &[], &[], &[]);
                }
                if self.paint.as_ref().is_some_and(|p| Arc::as_ptr(&p.surf) as usize == k) {
                    self.repaint_mask();
                }
            }
        }
        if let (Some((k, i, picked)), Some(f), Some(p)) = (want, self.found(), self.current()) {
            let on = f.mask(&p.surf, i);
            let m = &p.surf.m;
            // Triangles at the joint are colored up to it, all others whole: an arm hangs lower than
            // the waist and still comes off with the chest.
            let crossed = f.joint(i).map_or(vec![], |j| crossed(m, &on, j));
            if let Some(g) = self.gpu.get(&k).filter(|_| !picked) {
                self.render.paint_part(g, &on, &crossed);
            }
            let own: Vec<usize> = (0..on.len()).filter(|&t| on[t]).collect();
            let part = TriMesh::from_shared(&m.v, own.iter().map(|&t| m.t[t]).collect());
            let g = self.render.upload(&part, None);
            let there: Vec<usize> = crossed.iter().filter_map(|t| own.binary_search(t).ok()).collect();
            self.render.paint_part(&g, &vec![true; part.t.len()], &there);
            self.natural.over = Some(g);
            self.natural.tint = want;
        }
    }

    /// The pointer's ray in the part's own space while a planned cut shows it pulled apart.
    pub fn split_ray(&self, rect: Rect, p: Pos2) -> Option<(DVec3, DVec3)> {
        let Some(Ok(r)) = &self.ready else { return None };
        let part = self.current()?;
        if r.pieces.is_empty() || !self.pulled() {
            return None;
        }
        let (o, d) = self.cam.ray(rect, p);
        let o = self.into_view(o, d)?;
        let (at, n) = self.plane?;
        let neck = self.natural.choice.as_ref().zip(self.found()).and_then(|((l, i), f)| Some((&f.picks.natural, f.joint(l[*i])?)));
        // Once the cut was moved by hand, the part it came from no longer says what is where.
        let neck = neck.filter(|(_, k)| k.at() == at && k.n == n);
        (0..r.pieces.len())
            .filter_map(|i| {
                let by = self.piece_offset(r, i);
                let o = o - self.part_offset(part) - by;
                let h = part.surf.pick(o, d)?;
                let off = match neck {
                    Some((f, k)) => f.takes(k, h.p, part.surf.m.normal(h.tri)),
                    None => (h.p - at).dot(n) > 0.0,
                };
                (off == (by.dot(n) > 0.0)).then_some((h.t, o))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, o)| (o, d))
    }

    /// Swaps a painted patch for the whole part it is on.
    pub fn whole_part_instead(&mut self) {
        let Some((at, n, _)) = self.painted_spot() else { return };
        self.prefs.whole = true;
        self.use_tool(Tool::Part);
        self.take_part(at + n * 1e-3, -n);
    }

    /// The painted triangle nearest to the middle of the paint, with its middle and direction.
    fn painted_spot(&self) -> Option<(DVec3, DVec3, usize)> {
        let p = self.paint.as_ref()?;
        let m = &p.surf.m;
        let on: Vec<usize> = (0..m.t.len()).filter(|&t| p.mask[t]).collect();
        let area = |t: usize| m.cross(t).length();
        let mid = |t: usize| m.tri(t).iter().sum::<DVec3>() / 3.0;
        let all: f64 = on.iter().map(|&t| area(t)).sum();
        let c = on.iter().map(|&t| mid(t) * area(t)).sum::<DVec3>() / all.max(1e-12);
        let t = on.into_iter().min_by(|&a, &b| mid(a).distance(c).total_cmp(&mid(b).distance(c)))?;
        Some((mid(t), m.normal(t), t))
    }
}

/// The triangles of a part that the cut at its joint goes through, in order.
fn crossed(m: &TriMesh, on: &[bool], j: &Neck) -> Vec<usize> {
    let ends: Vec<[DVec3; 2]> = j.rings.iter().flat_map(|r| (0..r.len()).map(|i| [r[i], r[(i + 1) % r.len()]])).collect();
    let near = m.bounds().size().max_element() * 1e-4;
    let above = |p: DVec3| (p - j.at()).dot(j.n);
    (0..on.len())
        .filter(|&t| {
            let c = m.tri(t);
            let h = c.map(above);
            if !on[t] || h.iter().all(|h| *h >= 0.0) || h.iter().all(|h| *h < 0.0) {
                return false;
            }
            // Where the plane goes through the triangle, a ring of this joint does too.
            let cut: Vec<DVec3> = (0..3).filter(|&k| (h[k] < 0.0) != (h[(k + 1) % 3] < 0.0)).map(|k| c[k].lerp(c[(k + 1) % 3], h[k] / (h[k] - h[(k + 1) % 3]))).collect();
            let mid = cut.iter().sum::<DVec3>() / cut.len().max(1) as f64;
            ends.iter().any(|[a, b]| {
                let by = ((mid - *a).dot(*b - *a) / a.distance_squared(*b).max(1e-300)).clamp(0.0, 1.0);
                mid.distance(a.lerp(*b, by)) < near
            })
        })
        .collect()
}
