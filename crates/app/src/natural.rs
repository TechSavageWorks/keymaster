//! The Part tool: what the pointer is over, what a click takes, and going smaller or bigger.

use crate::app::{App, Tool};
use crate::model::{guarded, Done};
use eframe::egui::{Pos2, Rect};
use keymaster_core::glam::DVec3;
use keymaster_core::parts::Natural;
use keymaster_core::select::Surface;
use std::collections::HashMap;
use std::sync::Arc;

/// The parts of one surface and the triangles each is made of.
pub struct Found {
    pub parts: Arc<Natural>,
    pub triangles: Vec<Vec<u32>>,
}

#[derive(Default)]
pub struct Parts {
    /// By surface. `None` where nothing could be worked out.
    found: HashMap<usize, Option<Arc<Found>>>,
    /// Parts already known for a surface that only has finer triangles now.
    kept: HashMap<usize, Arc<Natural>>,
    /// Surface being looked at in the background.
    seeking: Option<usize>,
    /// A click that came before the parts were known: a ray in the part's own space.
    waiting: Option<(DVec3, DVec3)>,
    /// Parts under the last click, smallest first, and which of them is taken.
    pub choice: Option<(Vec<usize>, usize)>,
    /// Part under the pointer.
    pub hover: Option<usize>,
    /// Surface and part tinted on the graphics card.
    tint: Option<(usize, usize)>,
}

impl App {
    fn found(&self) -> Option<&Arc<Found>> {
        self.natural.found.get(&(Arc::as_ptr(&self.current()?.surf) as usize))?.as_ref()
    }

    pub fn finding_parts(&self) -> bool {
        self.natural.seeking.is_some()
    }

    /// Looks for the parts of the chosen model, unless that is done or under way.
    pub fn find_parts(&mut self) {
        if self.tool != Tool::Part || !self.prefs.whole || self.natural.seeking.is_some() {
            return;
        }
        let Some(p) = self.current().filter(|p| !p.pin) else { return };
        let (s, key, known) = (p.surf.clone(), Arc::as_ptr(&p.surf) as usize, p.places.clone());
        if self.natural.found.contains_key(&key) {
            return;
        }
        self.natural.seeking = Some(key);
        let kept = self.natural.kept.remove(&key);
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let look = |s: &Surface| {
                let parts = kept.unwrap_or_else(|| Arc::new(Natural::of_piece(s, &known)));
                let triangles = parts.triangles(s);
                Arc::new(Found { parts, triangles })
            };
            let found = guarded(|| look(&s)).ok();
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
            on.for_each(|p| p.places = found.as_ref().map_or(vec![], |f| f.parts.places()));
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
        let known = self.natural.found.get(&was).and_then(|f| f.as_ref()).map(|f| f.parts.clone()).or_else(|| self.natural.kept.remove(&was));
        if let Some(k) = known {
            self.natural.kept.insert(Arc::as_ptr(now) as usize, k);
        }
    }

    /// Adds the part under the pointer to what is selected, or takes it out again.
    pub fn take_part_too(&mut self, eye: DVec3, dir: DVec3) {
        if !self.prefs.whole || self.busy.is_some() || !(self.plane.is_some() || self.paint_shown()) {
            return self.take_part(eye, dir);
        }
        let Some(p) = self.current().filter(|p| !p.pin) else { return };
        let Some(h) = p.surf.pick(eye, dir) else { return };
        let n = p.surf.m.normal(h.tri);
        let Some(f) = self.found() else { return self.find_parts() };
        let list = f.parts.at(h.p, n);
        if list.is_empty() {
            return self.say("That is the body everything else sits on. Use Paint to add a piece of it.", true);
        }
        let k = &f.parts.all()[list[f.parts.first(&list)]];
        let new = (k.at(), k.n, k.spots.clone());
        let mut cuts = vec![new];
        if let Some((o, n)) = self.plane.take() {
            cuts.insert(0, (o, n, std::mem::take(&mut self.only)));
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
        let list = self.found().map_or(vec![], |f| f.parts.at(at, n));
        if list.is_empty() {
            return self.say("That is the body everything else sits on. Click something that sticks out of it, or choose “Right where I click”.", true);
        }
        let first = self.found().map_or(0, |f| f.parts.first(&list));
        self.natural.choice = Some((list, first));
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
        let Some(k) = self.found().and_then(|f| f.parts.all().get(list[*i])) else { return };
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
            let p = self.hover.filter(|_| idle && self.tool == Tool::Part && self.prefs.whole && self.also.is_empty())?;
            let (o, d) = match self.split_ray(rect, p) {
                Some(r) => r,
                None => self.part_at(rect, p).filter(|h| Some(h.0) == self.selected).map(|(_, o, d)| (o, d))?,
            };
            let s = &self.current()?.surf;
            let h = s.pick(o, d)?;
            let f = &self.found()?.parts;
            let l = f.at(h.p, s.m.normal(h.tri));
            l.get(f.first(&l)).copied()
        };
        self.natural.hover = on();
        self.show_tint(self.natural.hover);
    }

    /// Rings round the part under the pointer, unless that one is already being cut.
    pub fn pointed_rings(&self) -> &[Vec<DVec3>] {
        let taken = self.natural.choice.as_ref().map(|(l, i)| l[*i]);
        match (self.found(), self.natural.hover.filter(|h| Some(*h) != taken)) {
            (Some(f), Some(h)) => &f.parts.all()[h].rings,
            _ => &[],
        }
    }

    /// The plane the tint ends at. Large triangles reach across it.
    pub fn tint_plane(&self) -> Option<(DVec3, DVec3)> {
        let k = self.found()?.parts.all().get(self.natural.tint?.1)?;
        Some((k.at(), k.n))
    }

    fn show_tint(&mut self, part: Option<usize>) {
        let key = self.current().map(|p| Arc::as_ptr(&p.surf) as usize).filter(|k| self.gpu.contains_key(k));
        let want = key.zip(part);
        if self.natural.tint == want {
            return;
        }
        if let Some((k, _)) = self.natural.tint.take() {
            if Some(k) != want.map(|w| w.0) {
                let n = self.parts.iter().find(|p| Arc::as_ptr(&p.surf) as usize == k).map(|p| p.mesh().t.len());
                if let (Some(g), Some(n)) = (self.gpu.get(&k), n) {
                    self.render.paint_all(g, &vec![false; n], &[], &[]);
                }
                if self.paint.as_ref().is_some_and(|p| Arc::as_ptr(&p.surf) as usize == k) {
                    self.repaint_mask();
                }
            }
        }
        if let (Some((k, i)), Some(f), Some(p)) = (want, self.found(), self.current()) {
            let mut on = vec![false; p.mesh().t.len()];
            f.triangles[i].iter().for_each(|&t| on[t as usize] = true);
            if let Some(g) = self.gpu.get(&k) {
                self.render.paint_all(g, &on, &[], &[]);
            }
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
        let neck = self.natural.choice.as_ref().zip(self.found()).map(|((l, i), f)| (f, &f.parts.all()[l[*i]]));
        // Once the cut was moved by hand, the part it came from no longer says what is where.
        let neck = neck.filter(|(_, k)| k.at() == at && k.n == n);
        (0..r.pieces.len())
            .filter_map(|i| {
                let by = self.piece_offset(r, i);
                let o = o - self.part_offset(part) - by;
                let h = part.surf.pick(o, d)?;
                let off = match neck {
                    Some((f, k)) => f.parts.takes(k, h.p, part.surf.m.normal(h.tri)),
                    None => (h.p - at).dot(n) > 0.0,
                };
                (off == (by.dot(n) > 0.0)).then_some((h.t, o))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, o)| (o, d))
    }

    /// Swaps a painted patch for the whole part it is on.
    pub fn whole_part_instead(&mut self) {
        let Some(p) = self.paint.as_ref() else { return };
        let m = &p.surf.m;
        let on: Vec<usize> = (0..m.t.len()).filter(|&t| p.mask[t]).collect();
        let area = |t: usize| m.cross(t).length();
        let mid = |t: usize| m.tri(t).iter().sum::<DVec3>() / 3.0;
        let all: f64 = on.iter().map(|&t| area(t)).sum();
        let c = on.iter().map(|&t| mid(t) * area(t)).sum::<DVec3>() / all.max(1e-12);
        let Some(t) = on.into_iter().min_by(|&a, &b| mid(a).distance(c).total_cmp(&mid(b).distance(c))) else { return };
        let (at, n) = (mid(t), m.normal(t));
        self.prefs.whole = true;
        self.use_tool(Tool::Part);
        self.take_part(at + n * 1e-3, -n);
    }
}
