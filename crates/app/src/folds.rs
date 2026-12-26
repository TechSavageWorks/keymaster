//! The Fill brush: what one touch paints, shown before it is pressed.

use crate::app::{App, BrushKind, Tool};
use crate::model::{guarded, Done};
use keymaster_core::glam::DVec3;
use keymaster_core::select::Surface;
use std::sync::Arc;

#[derive(Default)]
pub struct Folds {
    /// The surface being read right now, by address.
    reading: Option<usize>,
    /// How the last surface divides at the last area size.
    division: Option<(usize, f64, Arc<Vec<u32>>)>,
    /// Areas under the pointer, and their triangles.
    pub over: Vec<u32>,
    pub tris: Vec<usize>,
    /// Areas this stroke painted already.
    pub done: Vec<u32>,
}

impl App {
    pub fn reading_folds(&self) -> bool {
        self.folds.reading.is_some()
    }

    /// Reads how the chosen model folds, once, so Fill knows what belongs together.
    pub fn read_folds(&mut self) {
        if self.tool != Tool::Paint || self.folds.reading.is_some() {
            return;
        }
        let Some(s) = self.current().filter(|p| !p.pin && !p.surf.areas_known()).map(|p| p.surf.clone()) else { return };
        self.folds.reading = Some(Arc::as_ptr(&s) as usize);
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let _ = guarded(|| s.areas().patch.len());
            let _ = tx.send(Done::Folds);
            ctx.request_repaint();
        });
    }

    pub fn folds_read(&mut self) {
        self.folds.reading = None;
    }

    /// The areas a surface divides into at the chosen size. `None` until its folds are read.
    pub fn division(&mut self, s: &Arc<Surface>) -> Option<Arc<Vec<u32>>> {
        if !s.areas_known() {
            return None;
        }
        let (key, level) = (Arc::as_ptr(s) as usize, self.prefs.area_size / 100.0);
        if self.folds.division.as_ref().is_none_or(|d| d.0 != key || d.1 != level) {
            self.folds.division = Some((key, level, Arc::new(s.areas().divide(level))));
        }
        self.folds.division.as_ref().map(|d| d.2.clone())
    }

    /// The areas one touch of Fill takes.
    pub fn fill_at(&mut self, s: &Arc<Surface>, eye: DVec3, dir: DVec3) -> Vec<u32> {
        let Some(hit) = s.pick(eye, dir) else { return vec![] };
        let Some(d) = self.division(s) else { return vec![] };
        let r = self.prefs.fill_size;
        s.areas_under(&d, hit.tri, &s.brush(&hit, r, true), r)
    }

    /// Lights up what a press would paint.
    pub fn show_fill(&mut self, ray: Option<(DVec3, DVec3)>) {
        let on = self.tool == Tool::Paint && self.prefs.brush == BrushKind::Fill && self.busy.is_none();
        let s = self.current().filter(|p| on && !p.pin).map(|p| p.surf.clone());
        let over = match (&s, ray) {
            (Some(s), Some((o, d))) => self.fill_at(s, o, d),
            _ => vec![],
        };
        if over == self.folds.over {
            return;
        }
        self.folds.tris = match &s {
            Some(s) if !over.is_empty() => self.division(s).map_or(vec![], |d| s.in_areas(&d, &over)),
            _ => vec![],
        };
        self.folds.over = over;
        self.paint_on();
        self.repaint_mask();
    }
}
