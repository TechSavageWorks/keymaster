//! Dragging the seam: the yellow line is taken with the mouse and follows the pointer over the
//! model, with as much of it on both sides as the person wants.

use crate::app::{App, Taken, Tool};
use crate::model::{guarded, Dragged};
use crate::theme;
use crate::viewport::{tag, Drag};
use eframe::egui::{Color32, Context, Painter, Pos2, Rect, Shape, Stroke};
use keymaster_core::glam::DVec3;
use keymaster_core::select::{Pull, Shift};
use keymaster_core::TriMesh;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

/// How close to the line the pointer has to be, in points.
const NEAR: f32 = 9.0;
/// Between two dots on the line, in points.
const APART: f32 = 46.0;

/// Where the seam should go, and how far the line follows.
pub type Wish = (DVec3, f64);
/// The answer to one of those.
pub type Moved = (Wish, Option<(Pull, Vec<Vec<DVec3>>)>);

struct Slot<W> {
    wish: Option<W>,
    closed: bool,
}

/// Works out where the line goes, always for the latest wish only.
pub struct Worker<W = Wish, T = (Pull, Vec<Vec<DVec3>>)> {
    slot: Arc<(Mutex<Slot<W>>, Condvar)>,
    pub results: Receiver<(W, Option<T>)>,
}

impl<W: Copy + Send + 'static, T: Send + 'static> Worker<W, T> {
    /// `make` gets ready in the background first, and gives what answers.
    pub fn new<F: Fn(W) -> Option<T>>(ctx: Context, make: impl FnOnce() -> F + Send + 'static) -> Worker<W, T> {
        let slot = Arc::new((Mutex::new(Slot { wish: None, closed: false }), Condvar::new()));
        let (tx, results): (Sender<(W, Option<T>)>, _) = std::sync::mpsc::channel();
        let own = slot.clone();
        std::thread::spawn(move || {
            let answer = guarded(make).ok();
            loop {
                let wish = {
                    let Ok(mut s) = own.0.lock() else { return };
                    loop {
                        if s.closed {
                            return;
                        }
                        if let Some(w) = s.wish.take() {
                            break w;
                        }
                        let Ok(next) = own.1.wait(s) else { return };
                        s = next;
                    }
                };
                let to = answer.as_ref().and_then(|f| guarded(|| f(wish)).ok().flatten());
                if tx.send((wish, to)).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        });
        Worker { slot, results }
    }

    pub fn ask(&self, w: W) {
        if let Ok(mut s) = self.slot.0.lock() {
            s.wish = Some(w);
        }
        self.slot.1.notify_one();
    }
}

impl<W, T> Drop for Worker<W, T> {
    fn drop(&mut self) {
        if let Ok(mut s) = self.slot.0.lock() {
            s.closed = true;
        }
        self.slot.1.notify_one();
    }
}

/// A seam in hand.
pub struct Tug {
    /// Where it was taken, in the part's own space.
    from: DVec3,
    /// Where the pointer is on the model.
    to: Option<DVec3>,
    asked: Option<DVec3>,
    worker: Option<Worker>,
    got: Option<Moved>,
    /// A flat cut is being turned into paint first.
    turning: bool,
    released: bool,
    /// The cut is worked out again, and the line stays until that is done.
    done: bool,
}

impl App {
    /// Whether the line can be dragged now. Where the mouse also paints or draws it takes a press of
    /// the button first.
    pub fn can_tug(&self) -> bool {
        // A joint that moves has a flat cut, which can't follow.
        if self.prefs.moving().is_some() {
            return false;
        }
        let line = if self.paint_shown() { !self.prefs.flat } else { self.tool == Tool::Part && self.plane.is_some() };
        line && (self.tugging || self.tool == Tool::Part)
            && self.busy.is_none()
            && self.also.is_empty()
            && !self.pulled()
            && !self.placing_key
            && self.tug.is_none()
            && self.current().is_some_and(|p| !p.pin)
            && matches!(&self.ready, Some(Ok(r)) if !r.plan.rings.is_empty())
    }

    /// The spot of the line under the pointer, where it can be seen.
    pub fn line_under(&self, rect: Rect, at: Pos2) -> Option<DVec3> {
        if !self.can_tug() {
            return None;
        }
        let Some(Ok(r)) = &self.ready else { return None };
        // The dots of the keys come first.
        if self.key_dots(rect).iter().any(|k| k.distance(at) < 12.0) {
            return None;
        }
        let off = self.part_offset(self.current()?);
        let mut best: Option<(f32, DVec3)> = None;
        for ring in &r.plan.rings {
            let seen: Vec<Option<Pos2>> = ring.iter().map(|p| self.cam.project(rect, *p + off)).collect();
            for i in 0..ring.len() {
                let k = (i + 1) % ring.len();
                let (Some(a), Some(b)) = (seen[i], seen[k]) else { continue };
                let d = b - a;
                let t = if d.length_sq() > 0.0 { ((at - a).dot(d) / d.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
                let far = at.distance(a + d * t);
                if far < best.map_or(NEAR, |b| b.0) {
                    let p = ring[i].lerp(ring[k], t as f64);
                    if self.unhidden(rect, p) {
                        best = Some((far, p));
                    }
                }
            }
        }
        best.map(|b| b.1)
    }

    /// Where a script finds the line: this share of what can be seen of it.
    pub fn seam_spot(&self, share: f64) -> Option<Pos2> {
        let Some(Ok(r)) = self.ready.as_ref().filter(|_| self.can_tug()) else { return None };
        let off = self.part_offset(self.current()?);
        let seen: Vec<Pos2> = r.plan.rings.iter().flatten().filter(|p| self.unhidden(self.view, **p)).filter_map(|p| self.cam.project(self.view, *p + off)).filter(|q| self.line_under(self.view, *q).is_some()).collect();
        seen.get(((seen.len() as f64 * share) as usize).min(seen.len().saturating_sub(1))).copied()
    }

    /// Whether nothing of the part is in front of a spot on it.
    fn unhidden(&self, rect: Rect, p: DVec3) -> bool {
        let Some(part) = self.current() else { return false };
        let off = self.part_offset(part);
        if !self.in_view(p + off) {
            return false;
        }
        let ray = self.cam.project(rect, p + off).and_then(|q| self.seen_ray(rect, q));
        ray.is_some_and(|(o, d)| part.surf.pick(o, d).is_none_or(|h| h.t > (p - o).dot(d) - part.bounds.size().length() * 0.004))
    }

    pub fn start_tug(&mut self, from: DVec3) {
        self.tug = Some(Tug { from, to: None, asked: None, worker: None, got: None, turning: false, released: false, done: false });
    }

    /// The pointer moved with the seam in hand.
    pub fn move_tug(&mut self, rect: Rect, at: Pos2) {
        let to = self.seen_ray(rect, at).and_then(|(o, d)| self.current()?.surf.pick(o, d)).map(|h| h.p);
        if let (Some(t), Some(to)) = (&mut self.tug, to) {
            t.to = Some(to);
        }
    }

    pub fn release_tug(&mut self) {
        if let Some(t) = &mut self.tug {
            t.released = true;
        }
    }

    /// Keeps the line with the pointer. Everything that takes time happens in the background.
    pub fn follow_tug(&mut self) {
        let Some(t) = &mut self.tug else { return };
        if t.done {
            if !self.checking() {
                self.tug = None;
            }
            return;
        }
        let Some(to) = t.to else {
            if t.released {
                self.tug = None;
            }
            return;
        };
        if t.worker.is_none() {
            if self.busy.is_some() {
                return;
            }
            if let (false, Some((o, n))) = (t.turning, self.plane) {
                // From here on the flat cut is paint like any other.
                t.turning = true;
                let only = std::mem::take(&mut self.only);
                self.natural.choice = None;
                self.plane = None;
                self.prefs.flat = false;
                return self.add_to_paint(vec![Taken::Cut(o, n, only)], None);
            }
            if !self.paint_shown() {
                self.tug = None;
                return;
            }
            self.start_worker();
        }
        let reach = self.prefs.follow;
        let Some(t) = &mut self.tug else { return };
        let Some(w) = &t.worker else { return };
        if t.asked != Some(to) {
            t.asked = Some(to);
            w.ask((to, reach));
        }
        while let Ok(m) = w.results.try_recv() {
            // Off the end of what can be reached the line stays where it was.
            if m.1.is_some() {
                t.got = Some(m);
            } else if let Some(got) = &mut t.got {
                got.0 = m.0;
            } else {
                t.got = Some(m);
            }
        }
        if !t.released || t.got.as_ref().map(|g| g.0 .0) != Some(to) {
            return;
        }
        let pull = t.got.as_ref().and_then(|g| g.1.as_ref()).map(|g| g.0);
        t.worker = None;
        t.done = true;
        let Some(pull) = pull else {
            self.tug = None;
            return;
        };
        self.begin_paint();
        if let Some(p) = &mut self.paint {
            p.pulls.push(pull);
        }
        self.preview();
    }

    fn start_worker(&mut self) {
        let Some((from, size)) = self.tug.as_ref().map(|t| t.from).zip(self.current().map(|p| p.bounds.size().length())) else { return };
        // The line can only bend at triangles, so there have to be some.
        let (far, fine) = (self.prefs.follow * 2.5, (self.prefs.follow / 6.0).max(size / 400.0));
        let long = move |m: &TriMesh, t: usize| {
            let [a, b, c] = m.tri(t);
            a.distance(b).max(b.distance(c)).max(c.distance(a))
        };
        let coarse = self.paint.as_ref().is_some_and(|p| p.surf.tree.in_sphere(&p.surf.m, from, far).into_iter().any(|t| long(&p.surf.m, t) > fine));
        if coarse
            && self.refine(move |m, t| if keymaster_core::bvh::closest_on_tri(from, m.tri(t)).distance(from) < far { fine } else { f64::INFINITY })
        {
            self.look_over(false);
        }
        let Some(p) = &self.paint else { return };
        let (surf, mask, shift) = (p.surf.clone(), p.mask.clone(), Shift { by: p.shift, pulls: p.pulls.clone() });
        let (smooth, thinnest, wide) = (self.prefs.smooth as usize, self.prefs.material().thinnest, size * 0.3);
        let worker = Worker::new(self.ctx.clone(), move || {
            let seam = Dragged::new(&surf, &mask, smooth, &shift, thinnest, wide);
            // It can't go further than the distances were measured.
            move |w: Wish| seam.to(w.0, w.1).filter(|(p, _)| p.by.abs() < wide * 0.95)
        });
        if let Some(t) = &mut self.tug {
            t.worker = Some(worker);
        }
    }

    /// The line as it is dragged, instead of that of the planned cut.
    pub fn tug_line(&self) -> Option<&Vec<Vec<DVec3>>> {
        self.tug.as_ref()?.got.as_ref()?.1.as_ref().map(|g| &g.1)
    }

    /// Dots on the line where it can be taken, and what is in hand.
    pub fn tug_marks(&self, paint: &Painter, rect: Rect, pointer: Option<Pos2>, pal: &theme::Palette) {
        let Some(off) = self.current().map(|p| self.part_offset(p)) else { return };
        let dot = |q: Pos2, r: f32, fill: Color32| paint.circle(q, r, fill, Stroke::new(2.0, pal.bg));
        if self.tugging && self.can_tug() {
            if let Some(Ok(r)) = &self.ready {
                for ring in &r.plan.rings {
                    let mut since = APART;
                    let seen: Vec<Option<Pos2>> = ring.iter().map(|p| self.cam.project(rect, *p + off)).collect();
                    for i in 0..ring.len() {
                        if let (Some(a), Some(b)) = (seen[(i + ring.len() - 1) % ring.len()], seen[i]) {
                            since += a.distance(b);
                            if since >= APART && rect.contains(b) && self.unhidden(rect, ring[i]) {
                                dot(b, 4.5, pal.accent);
                                since = 0.0;
                            }
                        }
                    }
                }
            }
        }
        if self.drag == Drag::Seam {
            let Some((to, h)) = self.tug.as_ref().and_then(|t| t.to).zip(pointer) else { return };
            if let Some(q) = self.cam.project(rect, to + off) {
                // As far as the line follows.
                let n = self.current().and_then(|p| p.surf.tree.nearest(&p.surf.m, to).map(|h| p.surf.m.normal(h.tri))).unwrap_or(DVec3::Z);
                let round: Vec<Pos2> = crate::viewport::ring(n, to + off, self.prefs.follow).iter().filter_map(|p| self.cam.project(rect, *p)).collect();
                paint.extend(Shape::dashed_line(&round, Stroke::new(1.4, pal.accent), 5.0, 4.0));
                dot(q, 7.0, pal.text);
            }
            tag(paint, h, "Moving the seam", pal.accent, pal);
        } else if let Some((h, p)) = pointer.filter(|_| self.drag == Drag::None).and_then(|h| Some((h, self.line_under(rect, h)?))) {
            if let Some(q) = self.cam.project(rect, p + off) {
                dot(q, 7.0, pal.text);
            }
            tag(paint, h, "Drag to move the seam here", pal.accent, pal);
        }
    }
}
