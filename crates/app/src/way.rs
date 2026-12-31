//! Picking the way a painted part comes off: an arrow to turn on the model, and red for what can't
//! get out that way.

use crate::app::App;
use crate::theme::{self, hint, segmented};
use crate::tug::Worker;
use crate::viewport::tag;
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::glam::DVec3;
use keymaster_core::slide::Draft;
use keymaster_core::mesh::Aabb;
use std::sync::Arc;

/// Length of the arrow, in points.
const LONG: f32 = 96.0;

/// The way the person picked.
pub struct Way {
    /// Where the part goes.
    pub d: DVec3,
    /// The middle of what is painted, where the arrow starts.
    at: DVec3,
    /// What paint this is for.
    paint: (usize, u64),
    worker: Worker<DVec3, Vec<usize>>,
    /// Triangles that can't get out.
    pub caught: Vec<usize>,
}

impl App {
    /// Takes a way, or leaves it to the program again.
    pub fn set_way(&mut self, d: Option<DVec3>) {
        let d = d.and_then(|d| d.try_normalize());
        if let Some(p) = &mut self.paint {
            p.way = None;
            p.two &= d.is_none();
        }
        if let Some(d) = d {
            self.look_that_way(d);
        }
        self.repaint_mask();
        self.preview();
    }

    fn look_that_way(&mut self, d: DVec3) {
        let Some(p) = self.paint.as_mut().filter(|p| p.any()) else { return };
        let (surf, mask) = (p.surf.clone(), p.mask.clone());
        let mut b = Aabb::EMPTY;
        (0..mask.len()).filter(|&t| mask[t]).flat_map(|t| surf.m.tri(t)).for_each(|q| b.add(q));
        let paint = (Arc::as_ptr(&surf) as usize, p.changes);
        let worker = Worker::new(self.ctx.clone(), move || {
            let draft = Draft::new(&surf.m, &mask);
            move |d: DVec3| Some(draft.caught(d))
        });
        worker.ask(d);
        p.way = Some(Way { d, at: b.center(), paint, worker, caught: vec![] });
    }

    /// More or less was painted since, so what catches has to be looked for again.
    pub fn renew_way(&mut self) {
        let old = self.paint.as_ref().and_then(|p| p.way.as_ref().filter(|w| w.paint != (Arc::as_ptr(&p.surf) as usize, p.changes)).map(|w| w.d));
        if let Some(d) = old {
            self.look_that_way(d);
        }
    }

    /// Takes in what the background found.
    pub fn follow_way(&mut self) {
        let Some(w) = self.paint.as_mut().and_then(|p| p.way.as_mut()) else { return };
        let Some(got) = w.worker.results.try_iter().last() else { return };
        w.caught = got.1.unwrap_or_default();
        self.repaint_mask();
    }

    /// The way that counts for the next cut.
    pub fn way(&self) -> Option<DVec3> {
        self.paint.as_ref()?.way.as_ref().filter(|_| self.paint_shown() && self.prefs.slide && !self.prefs.flat).map(|w| w.d)
    }

    /// Both ends of the arrow, in space and on the screen.
    fn way_arrow(&self, rect: Rect) -> Option<(DVec3, Pos2, Pos2)> {
        self.way()?;
        let w = self.paint.as_ref()?.way.as_ref().filter(|_| self.also.is_empty() && !self.pulled())?;
        let from = w.at + self.part_offset(self.current()?);
        let to = from + w.d * self.cam.pixel(rect, from) * LONG as f64;
        Some((from, self.cam.project(rect, from)?, self.cam.project(rect, to)?))
    }

    pub fn way_spot(&self) -> Option<Pos2> {
        self.way_arrow(self.view).map(|a| a.2)
    }

    /// Whether the pointer is on the head of the arrow.
    pub fn on_way(&self, rect: Rect, at: Pos2) -> bool {
        self.busy.is_none() && self.way_arrow(rect).is_some_and(|(_, _, z)| z.distance(at) < 16.0)
    }

    /// Turns the arrow so that its head is under the pointer, on the side of the model it was on.
    pub fn turn_way(&mut self, rect: Rect, at: Pos2, front: bool) {
        let Some((from, a, _)) = self.way_arrow(rect) else { return };
        let mut by = (at - a) / LONG;
        if by.length() > 1.0 {
            by = by.normalized();
        }
        let deep = (1.0 - by.length_sq() as f64).max(0.0).sqrt() * if front { 1.0 } else { -1.0 };
        let back = (self.cam.eye() - from).normalize_or(self.cam.back());
        let right = self.cam.up().cross(back).normalize_or(self.cam.right());
        let d = right * by.x as f64 - back.cross(right) * by.y as f64 + back * deep;
        if let Some(w) = self.paint.as_mut().and_then(|p| p.way.as_mut()) {
            w.d = d.normalize_or(w.d);
            w.worker.ask(w.d);
        }
    }

    /// Whether the arrow points at the viewer rather than away.
    pub fn way_in_front(&self) -> bool {
        self.way().is_none_or(|d| d.dot(self.cam.back()) >= 0.0)
    }

    pub fn way_marks(&self, paint: &Painter, rect: Rect, pointer: Option<Pos2>, turning: bool, pal: &theme::Palette) {
        let Some((_, a, z)) = self.way_arrow(rect) else { return };
        let over = turning || pointer.is_some_and(|p| self.on_way(rect, p));
        // The edge of what the head can reach shows that it turns like a ball.
        if over {
            paint.circle_stroke(a, LONG, Stroke::new(1.2, pal.good.gamma_multiply(0.5)));
        }
        paint.line_segment([a, z], Stroke::new(8.0, pal.bg));
        paint.line_segment([a, z], Stroke::new(4.5, pal.good));
        paint.circle(a, 5.0, pal.good, Stroke::new(2.0, pal.bg));
        let r = if over { 11.0 } else { 9.0 };
        paint.circle(z, r, if self.way_in_front() { pal.good } else { pal.bg }, Stroke::new(3.0, if self.way_in_front() { pal.bg } else { pal.good }));
        let way = (z - a).normalized();
        if (z - a).length() > 30.0 {
            let (w, z) = (vec2(-way.y, way.x), z + way * (r + 3.0));
            paint.add(Shape::convex_polygon(vec![z + way * 11.0, z + w * 9.0, z - w * 9.0], pal.good, Stroke::new(1.5, pal.bg)));
        }
        if let Some(p) = pointer.filter(|_| over) {
            tag(paint, p, if turning { "Comes off this way" } else { "Drag to turn the way off" }, pal.good, pal);
        }
    }

    /// The settings under "Slides on and off".
    pub fn way_settings(&mut self, ui: &mut Ui) {
        let mut mine = self.way().is_some();
        ui.label("Comes off").on_hover_text("Which way the part is pulled off. Its keys point the same way");
        if segmented(ui, "way-off", &mut mine, &[(false, "Best way"), (true, "My way")]) {
            // It starts where the program would have gone.
            let now = self.ready.iter().flatten().next().and_then(|r| {
                let p = &r.plan.pieces;
                (0..p.parts.len()).find(|&i| p.positive[i]).map(|i| crate::model::way_out(p, i))
            });
            let d = now.filter(|d| *d != DVec3::ZERO).unwrap_or(self.cam.back());
            self.set_way(mine.then_some(d));
        }
        if !mine {
            return;
        }
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 2.0 * ui.spacing().item_spacing.x) / 3.0;
            let b = |ui: &mut Ui, text: String, tip: &str| ui.add_sized(vec2(w, 28.0), Button::new(text)).on_hover_text(tip).clicked();
            if b(ui, format!("{}  To me", icon::EYE), "Straight toward you, as you look at the model now") {
                self.set_way(Some(self.cam.back()));
            }
            if b(ui, format!("{}  Level", icon::ARROWS_HORIZONTAL), "The same way without going up or down") {
                self.set_way(self.way().map(|d| DVec3::new(d.x, d.y, 0.0)).filter(|d| d.length() > 0.01).or(self.way()));
            }
            if b(ui, format!("{}  Up", icon::ARROW_UP), "Straight up") {
                self.set_way(Some(DVec3::Z));
            }
        });
        hint(ui, "Drag the head of the green arrow. What turns red is caught that way: a little of it stays on the model, more gets the part stuck.");
    }
}
