//! The Fill brush: what one touch paints, shown before it is pressed.

use crate::app::{App, BrushKind, Tool};
use crate::model::{guarded, Done};
use keymaster_core::glam::DVec3;
use keymaster_core::mesh::NONE;
use keymaster_core::select::Surface;
use std::sync::Arc;

/// What a press of Fill would do where the pointer is.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Aim {
    #[default]
    Nowhere,
    Paint,
    Erase,
    /// All of it is painted already.
    Painted,
    /// Nothing there is painted.
    Bare,
}

/// Areas, surface, area size, changes so far, whether it is erasing, and the color.
type Aimed = (Vec<u32>, usize, f64, u64, bool, u32);

#[derive(Default)]
pub struct Folds {
    /// The surface being read right now, by address.
    reading: Option<usize>,
    /// How the last surface divides at the last area size.
    division: Option<(usize, f64, Arc<Vec<u32>>)>,
    /// What a press would do, the triangles it would change and the line round them.
    pub aim: Aim,
    pub tris: Vec<usize>,
    pub rim: Vec<[DVec3; 2]>,
    /// What that was worked out from.
    aimed: Option<Aimed>,
    /// The last spot pointed at. Sliders show there what they change.
    spot: Option<(usize, DVec3, DVec3)>,
    /// A slider of the brush is in use.
    pub tuning: bool,
    /// Areas this stroke painted already.
    pub done: Vec<u32>,
}

impl App {
    pub fn reading_folds(&self) -> bool {
        self.folds.reading.is_some()
    }

    /// Reads how the chosen model folds, once, so Fill knows what belongs together.
    pub fn read_folds(&mut self) {
        if !self.brushing() || self.folds.reading.is_some() {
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
        /// How far the surface may turn away from the spot pointed at and still count.
        const FACING: f64 = 0.35;
        let Some(hit) = s.pick(eye, dir) else { return vec![] };
        let Some(d) = self.division(s) else { return vec![] };
        let r = self.prefs.fill_size;
        let mut under = s.brush(&hit, r, true);
        // What lies round a corner or under an edge isn't what is pointed at.
        let n = s.m.normal(hit.tri);
        under.retain(|&t| s.m.normal(t).dot(n) > FACING);
        s.areas_under(&d, hit.tri, &under, r)
    }

    /// Lights up what a press would change. While a slider of the brush moves, that is shown at
    /// the last spot pointed at.
    pub fn show_fill(&mut self, ray: Option<(DVec3, DVec3)>, erase: bool) {
        let on = self.brushing() && self.prefs.brush == BrushKind::Fill && self.busy.is_none();
        let tuning = std::mem::take(&mut self.folds.tuning);
        let s = self.current().filter(|p| on && !p.pin).map(|p| p.surf.clone());
        let key = s.as_ref().map_or(0, |s| Arc::as_ptr(s) as usize);
        let ray = match (ray, self.folds.spot) {
            (Some((o, d)), _) => {
                self.folds.spot = Some((key, o, d));
                ray
            }
            (None, Some((k, o, d))) if tuning && k == key => Some((o, d)),
            (None, _) if tuning => self.middle_ray(),
            _ => None,
        };
        let over = match (&s, ray) {
            (Some(s), Some((o, d))) => self.fill_at(s, o, d),
            _ => vec![],
        };
        if over.is_empty() && self.folds.aimed.is_none() {
            return;
        }
        let changes = self.paint_on().map_or(0, |p| p.changes);
        // Another color to paint with is another thing to show.
        let ink = if self.tool == Tool::Color { self.ink_now() } else { 0 };
        let new = (over, key, self.prefs.area_size, changes, erase, ink);
        if self.folds.aimed.as_ref() == Some(&new) {
            return;
        }
        let all = match &s {
            Some(s) if !new.0.is_empty() => self.division(s).map_or(vec![], |d| s.in_areas(&d, &new.0)),
            _ => vec![],
        };
        let hit = !all.is_empty();
        let tris: Vec<usize> = match &self.paint {
            Some(p) => all.into_iter().filter(|&t| p.mask[t] == erase && !(self.tool == Tool::Color && self.colored_already(t))).collect(),
            None => vec![],
        };
        self.folds.aim = match (hit, tris.is_empty(), erase) {
            (false, ..) => Aim::Nowhere,
            (_, true, false) => Aim::Painted,
            (_, true, true) => Aim::Bare,
            (_, _, false) => Aim::Paint,
            _ => Aim::Erase,
        };
        self.folds.rim = s.filter(|_| hit).map_or(vec![], |s| rim(&s, &tris));
        self.folds.tris = tris;
        self.folds.aimed = Some(new).filter(|a| !a.0.is_empty());
        self.repaint_mask();
    }

    /// Goes to the next smaller or larger area at the pointer that is a different one.
    pub fn resize_area(&mut self, bigger: bool) {
        let Some(s) = self.current().filter(|p| !p.pin).map(|p| p.surf.clone()) else { return };
        let key = Arc::as_ptr(&s) as usize;
        let at = self.folds.spot.filter(|p| p.0 == key).map(|p| (p.1, p.2)).or_else(|| self.middle_ray());
        let (Some((o, d)), true) = (at, s.areas_known()) else { return };
        let Some(hit) = s.pick(o, d) else { return };
        let size = |a: &mut App| a.division(&s).map(|d| s.in_areas(&d, &[d[s.areas().patch[hit.tri] as usize]]).len());
        let (was, from) = (size(self), self.prefs.area_size);
        loop {
            let next = (self.prefs.area_size + if bigger { 2.0 } else { -2.0 }).clamp(0.0, 100.0);
            if next == self.prefs.area_size {
                // Nothing larger or smaller there.
                self.prefs.area_size = from;
                return;
            }
            self.prefs.area_size = next;
            let now = size(self);
            if if bigger { now > was } else { now < was } {
                break;
            }
        }
        self.folds.tuning = true;
    }

    fn middle_ray(&self) -> Option<(DVec3, DVec3)> {
        self.seen_ray(self.view, self.view.center())
    }
}

/// The edges round some triangles.
fn rim(s: &Surface, tris: &[usize]) -> Vec<[DVec3; 2]> {
    let mut on = vec![false; s.m.t.len()];
    tris.iter().for_each(|&t| on[t] = true);
    tris.iter()
        .flat_map(|&t| (0..3).map(move |k| (t, k)))
        .filter(|&(t, k)| s.nb[t][k] == NONE || !on[s.nb[t][k] as usize])
        .map(|(t, k)| [s.m.t[t][k], s.m.t[t][(k + 1) % 3]].map(|v| s.m.v[v as usize]))
        .collect()
}
