//! Flatten the bottom: trims a part so it lies flat on the print bed, and shows what touches it.

use crate::app::{App, Tool};
use crate::model::{self, guarded, Done, Part};
use crate::render::{GpuMesh, Line};
use crate::theme::{self, hint, primary, segmented, Palette};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::flatten::{flatten, Flat};
use keymaster_core::glam::DVec3;
use keymaster_core::select::Surface;
use std::sync::Arc;

/// How far showing a depth with two decimals can move it.
const ROUNDING: f64 = 0.00501;
/// Where the slider starts on a part that doesn't lie flat yet, against its height.
const START: f64 = 0.003;

/// What was worked out: for which surface, how deep, and the thinnest wall that prints.
type Asked = (usize, f64, f64);

/// What a new floor does to the joints of a part.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Hits {
    Nothing,
    Joint,
    Key,
}

struct Shown {
    asked: Asked,
    flat: Arc<Flat>,
    hits: Hits,
    mesh: Option<GpuMesh>,
    patch: Option<GpuMesh>,
}

#[derive(Default)]
pub struct Flattening {
    /// How much comes off, mm.
    pub by: f64,
    /// The surface that is for.
    on: Option<usize>,
    /// A part that touches in next to nothing gets a first depth to look at.
    suggest: bool,
    /// It was flattened just now, so that is what was wanted.
    made: bool,
    seeking: bool,
    found: Option<Shown>,
    wrong: Option<(Asked, String)>,
    /// How much touches the bed as the part is now: spots and mm².
    now: Option<(usize, f64)>,
    /// How far up the view looked before this tool turned it to look from below.
    pitch: f64,
    /// The surface whose colors are set for this tool.
    painted: Option<usize>,
}

impl Flattening {
    /// The trimmed part and what touches the bed. Those of the last depth stay until the next are ready.
    pub fn meshes(&self, on: Option<usize>) -> (Option<&GpuMesh>, Option<&GpuMesh>) {
        match self.found.as_ref().filter(|f| Some(f.asked.0) == on) {
            Some(f) if (f.asked.1 > 0.0) == (self.by > 0.0) => (f.mesh.as_ref(), f.patch.as_ref()),
            _ => (None, None),
        }
    }
}

fn key(s: &Arc<Surface>) -> usize {
    Arc::as_ptr(s) as usize
}

fn hits(p: &Part, floor: f64) -> Hits {
    let low = |m: &keymaster_core::TriMesh| m.v.iter().any(|v| v.z < floor);
    if p.keys.iter().any(|k| low(k)) {
        Hits::Key
    } else if p.links.iter().any(|l| low(&l.contact.face.skin)) {
        Hits::Joint
    } else {
        Hits::Nothing
    }
}

/// Spots and their area in words.
fn touch(spots: usize, area: f64) -> String {
    let much = if area < 10.0 { format!("{area:.1}") } else { format!("{area:.0}") };
    if spots == 1 { format!("{much} mm² in one spot") } else { format!("{much} mm² in {spots} spots") }
}

impl App {
    /// The part this tool works on.
    fn flat_part(&self) -> Option<&Part> {
        self.current().filter(|p| self.tool == Tool::Flatten && !p.pin && self.also.is_empty())
    }

    fn flat_asked(&self) -> Option<Asked> {
        Some((key(&self.flat_part()?.surf), self.flat.by, self.prefs.material().thinnest))
    }

    /// The answer for what is set right now.
    fn flat_now(&self) -> Option<&Shown> {
        let a = self.flat_asked()?;
        self.flat.found.as_ref().filter(|f| f.asked == a)
    }

    pub fn flat_pending(&self) -> bool {
        self.flat_asked().is_some_and(|a| self.flat.found.as_ref().is_none_or(|f| f.asked != a) && self.flat.wrong.as_ref().is_none_or(|w| w.0 != a))
    }

    /// Keeps up with the slider and the chosen part. One depth at a time, always the newest next.
    pub fn follow_flat(&mut self) {
        let Some(p) = self.flat_part() else { return };
        let (s, k) = (p.surf.clone(), key(&p.surf));
        if self.flat.on != Some(k) {
            let made = std::mem::take(&mut self.flat.made);
            self.flat = Flattening { on: Some(k), suggest: !made, seeking: self.flat.seeking, painted: self.flat.painted, pitch: self.flat.pitch, ..Default::default() };
        }
        if self.flat.seeking || self.busy.is_some() || !self.flat_pending() {
            return;
        }
        let Some(asked) = self.flat_asked() else { return };
        self.flat.seeking = true;
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let r = guarded(|| flatten(&s, asked.1, asked.2).map_err(|e| e.to_string())).unwrap_or_else(Err);
            let _ = tx.send(Done::Flat(s, asked, r.map(Box::new)));
            ctx.request_repaint();
        });
    }

    pub fn flat_found(&mut self, s: &Arc<Surface>, asked: Asked, r: Result<Box<Flat>, String>) {
        self.flat.seeking = false;
        // The part may be gone, or another one chosen.
        let Some(p) = self.flat_part().filter(|p| Arc::ptr_eq(&p.surf, s)) else { return };
        let f = match r {
            Ok(f) => Arc::new(*f),
            Err(e) => return self.flat.wrong = Some((asked, e)),
        };
        let high = p.bounds.size().z;
        let hits = hits(p, f.floor);
        let up = |m: &keymaster_core::TriMesh| (!m.t.is_empty()).then(|| self.render.upload(m, None));
        let (mesh, patch) = (if asked.1 > 0.0 { up(&f.mesh) } else { None }, up(&f.foot.patch));
        if asked.1 == 0.0 {
            self.flat.now = Some((f.foot.spots, f.foot.area));
            if std::mem::take(&mut self.flat.suggest) && self.flat.by == 0.0 && !f.foot.stands {
                self.flat.by = (high * START * 10.0).ceil() / 10.0;
            }
        }
        self.flat.found = Some(Shown { asked, flat: f, hits, mesh, patch });
    }

    pub fn enter_flatten(&mut self) {
        self.flat = Flattening { pitch: self.cam.pitch, ..Default::default() };
        self.look_at_bottom(true);
    }

    /// Takes back the colors of this tool.
    pub fn leave_flatten(&mut self) {
        self.flat.found = None;
        self.color_flat(None);
        // The view goes back to where it was, unless it was turned by hand since.
        if self.from_below() || self.cam.goal.is_some() {
            self.cam.look(self.cam.yaw, self.flat.pitch);
        }
    }

    /// Everything below the new floor is colored, wherever that is. The plane is set when drawing.
    fn color_flat(&mut self, on: Option<usize>) {
        if self.flat.painted == on {
            return;
        }
        let len = |a: &App, k: usize| a.parts.iter().find(|p| key(&p.surf) == k).map(|p| p.mesh().t.len());
        if let Some((k, n)) = self.flat.painted.take().and_then(|k| Some((k, len(self, k)?))) {
            if let Some(g) = self.gpu.get(&k) {
                self.render.paint_part(g, &vec![false; n], &[]);
            }
            if self.paint.as_ref().is_some_and(|p| key(&p.surf) == k) {
                self.repaint_mask();
            }
        }
        if let Some((k, n)) = on.and_then(|k| Some((k, len(self, k)?))) {
            if let Some(g) = self.gpu.get(&k) {
                self.render.paint_part(g, &vec![false; n], &(0..n).collect::<Vec<_>>());
                self.flat.painted = Some(k);
            }
        }
    }

    pub fn show_flat_colors(&mut self) {
        let on = self.flat_part().map(|p| key(&p.surf));
        if self.tool == Tool::Flatten {
            self.color_flat(on);
        }
    }

    /// Whether the part is drawn as it will be: its surface, if so.
    pub fn flat_drawn(&self) -> Option<usize> {
        self.flat_part().filter(|_| self.from_below()).map(|p| key(&p.surf))
    }

    fn from_below(&self) -> bool {
        self.cam.back().z < 0.0
    }

    fn look_at_bottom(&mut self, below: bool) {
        let side = if self.flat.pitch > 0.0 { self.flat.pitch } else { 0.3 };
        self.cam.look(self.cam.yaw, if below { -0.7 } else { side });
    }

    /// Height of the new floor, where the part is shown.
    pub fn flat_floor(&self) -> Option<f64> {
        let p = self.flat_part()?;
        Some(p.bounds.min.z + self.flat.by + self.part_offset(p).z)
    }

    /// The plane up to which the part is colored as coming off.
    pub fn flat_until(&self, id: u64) -> Option<(DVec3, f64)> {
        let p = self.flat_part().filter(|p| p.id == id && self.flat.painted == Some(key(&p.surf)))?;
        // Nothing comes off yet, and rounding must not color the bottom.
        let z = if self.flat.by > 0.0 { self.flat_floor()? } else { p.bounds.min.z - 1e6 };
        Some((-DVec3::Z, -z))
    }

    /// Lines round everything that touches the bed.
    pub fn flat_rim(&self, col: Color32) -> Vec<Line> {
        let (Some(p), Some(f)) = (self.flat_part(), self.flat_now()) else { return vec![] };
        let off = self.part_offset(p);
        f.flat.foot.rim.iter().map(|[a, b]| Line::new(*a + off, *b + off, col, 2.2)).collect()
    }

    /// What the colors mean.
    pub fn flat_legend(&self, paint: &Painter, rect: Rect, pal: &Palette) {
        if self.flat_part().is_none() {
            return;
        }
        let mut rows = vec![(pal.good, "Touches the print bed")];
        if self.flat.by > 0.0 && !self.from_below() {
            rows.insert(0, (pal.bad, "Comes off"));
        }
        let b = Rect::from_min_size(rect.min + vec2(14.0, 14.0), vec2(178.0, 12.0 + rows.len() as f32 * 21.0));
        paint.rect(b, 8.0, pal.panel.gamma_multiply(0.92), Stroke::new(1.0, pal.line), StrokeKind::Inside);
        for (i, (col, text)) in rows.into_iter().enumerate() {
            let at = b.min + vec2(18.0, 17.0 + i as f32 * 21.0);
            paint.rect_filled(Rect::from_center_size(at, vec2(12.0, 12.0)), 3.0, col);
            paint.text(at + vec2(14.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(12.5), pal.text);
        }
    }

    // ---- Panel

    pub fn flat_most(&self) -> f64 {
        self.flat_part().map_or(1.0, |p| (p.bounds.size().z / 2.0).max(0.1))
    }

    pub fn set_flat(&mut self, by: f64) {
        if self.flat_part().is_none() {
            return;
        }
        self.flat.by = by.clamp(0.0, self.flat_most());
        self.flat.suggest = false;
    }

    pub fn flat_settings(&mut self, ui: &mut Ui) {
        hint(ui, "Trims the bottom of the part so it lies flat on the print bed. Nothing above that changes.");
        if self.current().is_some_and(|p| p.pin) {
            hint(ui, "Loose dowels can't be flattened. Choose another part.");
        }
        if self.flat_part().is_none() {
            return;
        }
        let was = self.flat.by;
        let mut by = was;
        ui.horizontal(|ui| {
            ui.label("Take off");
            ui.spacing_mut().slider_width = (ui.available_width() - 94.0).max(60.0);
            // Fine steps at the start, where most of the choice is.
            let s = Slider::new(&mut by, 0.0..=self.flat_most()).logarithmic(true).smallest_positive(0.05).max_decimals(2).suffix(" mm");
            ui.add(s).on_hover_text("The [ and ] keys change it in small steps");
        });
        if (by - was).abs() > ROUNDING {
            self.set_flat(by);
        }
        let mut below = self.from_below();
        if segmented(ui, "flat-view", &mut below, &[(true, "From below"), (false, "From the side")]) {
            self.look_at_bottom(below);
        }
        if let Some((spots, area)) = self.flat.now {
            theme::heading(ui, "On the print bed");
            let mut line = |l: &str, t: String| {
                theme::row(ui, l, "", |ui| ui.label(t));
            };
            line("Now", touch(spots, area));
            if self.flat.by > 0.0 {
                line("Flattened", self.flat_now().map_or("…".into(), |f| touch(f.flat.foot.spots, f.flat.foot.area)));
            }
        }
        hint(ui, "Another side should be at the bottom? Turn the part first, under Selected part on the left.");
    }

    pub fn can_flatten(&self) -> bool {
        self.busy.is_none() && self.flat.by > 0.0 && self.flat_now().is_some()
    }

    pub fn flatten(&mut self) {
        if !self.can_flatten() {
            return;
        }
        let Some((part, f)) = self.flat_part().cloned().zip(self.flat_now().map(|f| f.flat.clone())) else { return };
        self.flat.made = true;
        self.work("Flattening the bottom", move || model::flattened(&part, &f));
    }

    /// What pressing the button does, or why it can't, and how much more would help.
    pub fn flat_words(&self, pal: &Palette) -> (String, Color32, Option<f64>) {
        let say = |t: &str, c| (t.to_string(), c, None);
        if let Some(b) = self.busy {
            return (format!("{b}…"), pal.muted, None);
        }
        if self.flat_part().is_none() {
            return say("Choose a part to flatten.", pal.muted);
        }
        if let Some((a, e)) = &self.flat.wrong {
            if Some(*a) == self.flat_asked() {
                return say(e, pal.bad);
            }
        }
        let Some(s) = self.flat_now() else { return say("Checking what touches the bed…", pal.muted) };
        let f = &s.flat;
        if self.flat.by <= 0.0 {
            return if f.foot.stands { say("This part stands on the bed already. The slider makes more of it touch.", pal.good) } else { say("Move the slider to make more of it touch the bed.", pal.muted) };
        }
        if f.pieces > 1 {
            return (format!("The part would fall into {} pieces. Take off less.", f.pieces), pal.bad, None);
        }
        match s.hits {
            Hits::Key => return say("This cuts into a key at the bottom, so the parts won't line up there.", pal.bad),
            Hits::Joint => return say("This also trims a cut where another part goes on.", pal.bad),
            Hits::Nothing => {}
        }
        if let Some(t) = f.layer {
            let t = if t < 0.1 { "less than 0.1".into() } else { format!("{t:.1}") };
            // Up to the next hundredth, past the layer.
            let more = (f.layer.unwrap_or(0.0) * 100.0).ceil() / 100.0;
            return (format!("This leaves a layer {t} mm thick on the bed, too thin to print."), pal.bad, Some(more));
        }
        let on = touch(f.foot.spots, f.foot.area);
        let (more, col) = match (f.opened, f.foot.stands) {
            (true, _) => (" The hollow inside is open at the bottom then.", pal.muted),
            (_, true) => (" It stands by itself.", pal.good),
            _ => (" It would tip over by itself.", pal.muted),
        };
        (format!("{on} touches the bed.{more}"), col, None)
    }

    pub fn flat_go(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        let (text, col, more) = self.flat_words(pal);
        // As much room as for a cut, so the button stays where it is.
        let two = vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(two, Layout::bottom_up(Align::LEFT), |ui| {
            ui.set_min_size(two);
            ui.add(Label::new(RichText::new(text).color(col).size(13.0)).wrap());
        });
        if let Some(d) = more.filter(|d| self.flat.by + d <= self.flat_most()) {
            let b = Button::new(format!("{}  Take off {d:.2} mm more", icon::PLUS)).corner_radius(9);
            if ui.add_sized(vec2(ui.available_width(), 34.0), b).clicked() {
                self.set_flat(self.flat.by + d);
            }
        }
        ui.horizontal(|ui| {
            let clear = Button::new(format!("{}  Clear", icon::X)).min_size(vec2(84.0, 42.0)).corner_radius(9);
            if ui.add_enabled(self.can_clear(), clear).on_hover_text("Leave the bottom as it is  (Esc)").clicked() {
                self.clear();
            }
            if primary(ui, icon::ALIGN_BOTTOM, "Flatten", self.can_flatten()).on_hover_text("Enter").clicked() {
                self.flatten();
            }
        });
    }
}
