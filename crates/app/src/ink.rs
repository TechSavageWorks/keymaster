//! Coloring the model: the Color tool, which looks and works apart from selecting what to cut.
//!
//! It uses the brushes of the Paint tool with a paint of its own. What was selected for cutting is
//! put aside meanwhile. At the end of a stroke what was painted takes the color.

use crate::app::{App, Paint, Tool};
use crate::model::{self, Done, Part};
use crate::theme::{self, bold, heading, hint, primary, segmented_in};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::color::{self, by_place, rgb, Coat, Ink, BARE};
use keymaster_core::glam::DVec3;
use keymaster_core::select::{Pull, Surface};
use std::sync::Arc;

/// To start from: strong colors most people have a filament of.
pub const PRESETS: [[u8; 3]; 10] = [[214, 48, 49], [238, 126, 40], [246, 200, 48], [62, 160, 84], [44, 104, 204], [128, 74, 180], [240, 240, 238], [146, 150, 156], [38, 38, 42], [124, 82, 52]];

pub fn shown(i: Ink) -> Color32 {
    let [r, g, b] = rgb(i);
    Color32::from_rgb(r, g, b)
}

#[derive(Default)]
pub struct Inks {
    /// What is selected for cutting, while the Color tool is in use.
    kept: Option<Paint>,
    /// The selection is on its way to the paint and is kept once it is there.
    keep: bool,
    /// Where its seam was dragged, while it is worked out for a surface divided meanwhile.
    pub back: Vec<Pull>,
    /// The color of the stroke being drawn.
    stroke: Option<Ink>,
    /// Every color in use, with its area, and how many came from files.
    list: Vec<(Ink, f64)>,
    pub from_file: usize,
    /// What that was counted from.
    counted: Vec<Arc<Coat>>,
    /// Where the slider for how many stands.
    few: f64,
    /// The pointer is on the button that colors the selection.
    pub asked: bool,
    /// The color being changed everywhere, and into what.
    pub changing: Option<(Ink, [u8; 3])>,
}

impl App {
    /// Whether the brush paints, to select or to color.
    pub fn brushing(&self) -> bool {
        matches!(self.tool, Tool::Paint | Tool::Color)
    }

    pub fn ink(&self) -> Ink {
        color::ink(self.prefs.ink)
    }

    /// The Color tool takes color off right now.
    pub fn taking_off(&self) -> bool {
        self.tool == Tool::Color && self.inks.stroke.map_or(self.erase ^ self.ctx.input(|i| i.modifiers.shift), |i| i == BARE)
    }

    /// What the brush leaves behind right now.
    pub fn ink_now(&self) -> Ink {
        self.inks.stroke.unwrap_or(if self.taking_off() { BARE } else { self.ink() })
    }

    /// The color of the current part at a triangle.
    pub fn ink_at(&self, t: usize) -> Ink {
        self.current().and_then(|p| p.coat.as_ref()?.now.get(t).copied()).unwrap_or(BARE)
    }

    pub fn any_color(&self) -> bool {
        self.parts.iter().any(|p| p.coat.is_some())
    }

    /// Whether the brush would change nothing at a triangle.
    pub fn colored_already(&self, t: usize) -> bool {
        self.ink_at(t) == self.ink_now()
    }

    // ---- In and out of the tool

    /// Puts aside what is selected. `coming` says it is still being worked out.
    pub fn enter_color(&mut self, coming: bool) {
        self.colors = true;
        self.inks.keep = coming;
        self.inks.changing = None;
        self.ready = None;
        if !coming {
            self.inks.kept = self.paint.take().filter(|p| p.any());
            self.blank();
        }
    }

    /// Brings back what was selected for cutting.
    pub fn leave_color(&mut self) {
        self.paint = None;
        (self.inks.keep, self.inks.asked) = (false, false);
        let Some(kept) = self.inks.kept.take() else { return self.blank() };
        if self.current().is_some_and(|p| Arc::ptr_eq(&p.surf, &kept.surf)) {
            self.paint = Some(kept);
            self.repaint_mask();
            return;
        }
        // The surface was divided along the colors meanwhile.
        let (shift, two) = (kept.shift, kept.two);
        self.inks.back = kept.pulls.clone();
        self.change_paint("Bringing the selection back", move |s, _| (None, placed(&kept, s)));
        if let Some(p) = &mut self.paint {
            (p.shift, p.two) = (shift, two);
        }
    }

    /// The selection of a part goes with it.
    pub fn drop_kept(&mut self) {
        self.inks.kept = None;
        self.inks.keep = false;
        self.inks.back.clear();
    }

    /// Clears what the graphics card shows as painted.
    fn blank(&mut self) {
        if self.paint_on().is_some() {
            self.repaint_mask();
        }
    }

    pub fn has_kept(&self) -> bool {
        self.inks.kept.is_some()
    }

    // ---- Coloring

    pub fn begin_ink(&mut self) {
        self.inks.stroke = Some(if self.taking_off() { BARE } else { self.ink() });
        self.begin_paint();
    }

    /// Gives what is painted the color of the stroke, as one step to undo.
    pub fn color_painted(&mut self) {
        if std::mem::take(&mut self.inks.keep) {
            self.inks.kept = self.paint.take().filter(|p| p.any());
            return self.blank();
        }
        let ink = self.ink_now();
        self.inks.stroke = None;
        let Some(p) = &mut self.paint else { return };
        let on: Vec<usize> = (0..p.mask.len()).filter(|&t| p.mask[t]).collect();
        p.mask.fill(false);
        p.undo.clear();
        p.changes += 1;
        let surf = p.surf.clone();
        if let Some(i) = self.parts.iter().position(|q| Arc::ptr_eq(&q.surf, &surf)) {
            let mut c = self.parts[i].coat.as_deref().cloned().unwrap_or_else(|| Coat::all(surf.m.t.len(), (BARE, BARE)));
            if on.iter().any(|&t| c.now[t] != ink) {
                self.remember_color();
                c.paint(on, ink);
                self.parts[i].coat = Some(Arc::new(c)).filter(|c| c.any());
                self.saved = false;
            }
        }
        self.repaint_mask();
    }

    /// Paints every triangle the closure says, then colors them.
    fn color_all(&mut self, what: &'static str, f: impl FnOnce(&Surface) -> Vec<bool> + Send + 'static) {
        if self.busy.is_none() {
            self.inks.stroke = Some(self.ink_now());
            self.change_paint(what, move |s, _| (None, f(s)));
        }
    }

    pub fn color_whole(&mut self) {
        self.color_all("Coloring", |s| vec![true; s.m.t.len()]);
    }

    pub fn color_selection(&mut self) {
        let Some(k) = &self.inks.kept else { return };
        let (surf, mask) = (k.surf.clone(), k.mask.clone());
        self.color_all("Coloring", move |s| placed_on(&surf, &mask, s));
    }

    /// The triangles of the selection, to light them up on the model.
    pub fn asked_tris(&self) -> Vec<usize> {
        let on = |k: &&Paint| self.inks.asked && self.paint.as_ref().is_some_and(|p| Arc::ptr_eq(&p.surf, &k.surf));
        self.inks.kept.as_ref().filter(on).map_or(vec![], |k| (0..k.mask.len()).filter(|&t| k.mask[t]).collect())
    }

    /// Takes the color at a spot into the brush.
    pub fn pick_ink(&mut self, id: u64, eye: DVec3, dir: DVec3) {
        let Some(p) = self.parts.iter().find(|p| p.id == id) else { return };
        let Some(h) = p.surf.pick(eye, dir) else { return };
        match p.coat.as_ref().map_or(BARE, |c| c.now[h.tri]) {
            BARE => self.say("There is no color there yet.", false),
            i => {
                self.prefs.ink = rgb(i);
                self.erase = false;
            }
        }
    }

    /// Changes a color into another one on every part.
    pub fn swap_ink(&mut self, from: Ink, to: Ink) {
        if from == to || !self.parts.iter().any(|p| p.coat.as_ref().is_some_and(|c| c.now.contains(&from))) {
            return;
        }
        self.remember_color();
        for p in &mut self.parts {
            if let Some(c) = p.coat.as_ref().filter(|c| c.now.contains(&from)) {
                let mut c = (**c).clone();
                c.swap(from, to);
                p.coat = Some(Arc::new(c)).filter(|c| c.any());
            }
        }
        self.saved = false;
    }

    /// Selects everything of a color on the chosen part, to be cut off.
    pub fn cut_off_ink(&mut self, i: Ink) {
        let Some(c) = self.current().and_then(|p| p.coat.clone()) else { return };
        self.drop_kept();
        self.use_tool(Tool::Paint);
        self.select_all(c.now.iter().map(|c| *c == i).collect());
    }

    pub fn fewer_inks(&mut self, n: usize) {
        if self.busy.is_none() {
            let parts = self.parts.clone();
            self.work("Choosing the colors", move || Done::Colored(model::fewer(&parts, Some(n))));
        }
    }

    pub fn colored(&mut self, list: Vec<(u64, Arc<Surface>, Arc<Coat>)>) {
        self.remember_color();
        for (id, s, c) in list {
            self.parts.iter_mut().filter(|p| p.id == id && Arc::ptr_eq(&p.surf, &s)).for_each(|p| p.coat = Some(c.clone()));
        }
        self.saved = false;
    }

    /// A step of history. Many strokes take the place of older strokes, never of a cut.
    fn remember_color(&mut self) {
        /// Most strokes that can be taken back in a row.
        const STROKES: usize = 25;
        self.remember();
        let same = |a: &[Part], b: &[Part]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.id == b.id && Arc::ptr_eq(&a.body, &b.body));
        let run = self.undo.windows(2).rev().take_while(|w| same(&w[0], &w[1])).count();
        if run > STROKES {
            let first = self.undo.len() - run;
            self.undo.remove(first);
        }
    }

    /// Every color in use, the one with the most surface first.
    pub fn count_inks(&mut self) {
        let now: Vec<Arc<Coat>> = self.parts.iter().filter_map(|p| p.coat.clone()).collect();
        if now.len() == self.inks.counted.len() && now.iter().zip(&self.inks.counted).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return;
        }
        self.inks.list = color::used(self.parts.iter().filter_map(|p| Some((p.mesh(), p.coat.as_deref()?))));
        self.inks.from_file = now.iter().fold(std::collections::HashSet::new(), |mut a, c| {
            a.extend(c.from_file());
            a
        }).len();
        self.inks.few = self.inks.list.len() as f64;
        self.inks.counted = now;
    }

    pub fn inks_used(&self) -> &[(Ink, f64)] {
        &self.inks.list
    }

    // ---- The panel

    pub fn color_settings(&mut self, ui: &mut Ui) {
        self.count_inks();
        let pal = theme::of(ui);
        let now = self.taking_off();
        let mut off = now;
        let names = [(false, format!("{}  Color", icon::PALETTE)), (true, format!("{}  Take off", icon::ERASER))];
        if segmented_in(ui, "ink-off", &mut off, &[(false, &names[0].1), (true, &names[1].1)], if now { pal.erase } else { shown(self.ink()) }) {
            self.erase ^= true;
        }
        hint(ui, "Hold Shift to switch for a moment, or press E. Ctrl+click picks up a color from the model.");
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size = vec2(ui.available_width() * 0.42, 36.0);
            let r = ui.color_edit_button_srgb(&mut self.prefs.ink).on_hover_text("Choose any color");
            r.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Color of the brush"));
            ui.label(RichText::new(color::hex(self.ink())).color(pal.muted));
        });
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            for c in PRESETS {
                if swatch(ui, Color32::from_rgb(c[0], c[1], c[2]), self.prefs.ink == c, 23.0, &color::hex(color::ink(c))).clicked() {
                    self.prefs.ink = c;
                    self.erase = false;
                }
            }
        });
        self.brush_settings(ui);
        ui.horizontal(|ui| {
            let w = if self.has_kept() { (ui.available_width() - 8.0) / 2.0 } else { ui.available_width() };
            let (whole, sel) = if now { ("Take off everywhere", "Take off selection") } else { ("Color whole part", "Color selection") };
            if ui.add(Button::new(whole).min_size(vec2(w, 30.0))).clicked() {
                self.color_whole();
            }
            let mut asked = false;
            if self.has_kept() {
                let b = ui.add(Button::new(sel).min_size(vec2(w, 30.0))).on_hover_text("What you picked or painted with the cutting tools");
                asked = b.hovered();
                if b.clicked() {
                    self.color_selection();
                }
            }
            if asked != self.inks.asked {
                self.inks.asked = asked;
                self.repaint_mask();
            }
        });
        if self.inks.list.is_empty() {
            return;
        }
        ui.separator();
        heading(ui, "Colors on the model");
        let all: f64 = self.inks.list.iter().map(|l| l.1).sum();
        let list: Vec<(Ink, f64)> = self.inks.list.clone();
        let here = self.current().and_then(|p| p.coat.clone());
        for (i, area) in list.iter().take(color::MOST) {
            ui.horizontal(|ui| {
                if swatch(ui, shown(*i), self.ink() == *i && !now, 24.0, "Use this color").clicked() {
                    self.prefs.ink = rgb(*i);
                    self.erase = false;
                }
                let share = area / all * 100.0;
                ui.label(RichText::new(if share < 1.0 { "under 1 %".into() } else { format!("{share:.0} %") }).color(pal.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let on = here.as_ref().is_some_and(|c| c.now.contains(i));
                    if ui.add_enabled(on, Button::new(format!("{}  Cut off", icon::SCISSORS))).on_hover_text("Selects everything of this color on the part, ready to be cut off").clicked() {
                        self.cut_off_ink(*i);
                    }
                    let change = ui.button("Change").on_hover_text("Another color wherever this one is, on every part");
                    Popup::from_toggle_button_response(&change).close_behavior(PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
                        let mut to = self.inks.changing.filter(|c| c.0 == *i).map_or(shown(*i), |c| Color32::from_rgb(c.1[0], c.1[1], c.1[2]));
                        ui.spacing_mut().slider_width = 210.0;
                        if color_picker::color_picker_color32(ui, &mut to, color_picker::Alpha::Opaque) {
                            self.inks.changing = Some((*i, [to.r(), to.g(), to.b()]));
                        }
                    });
                });
            });
        }
        // Once the button is let go, so that dragging in the picker is one change.
        if let Some((from, to)) = self.inks.changing.filter(|_| !ui.input(|i| i.pointer.any_down())) {
            self.inks.changing = None;
            self.swap_ink(from, color::ink(to));
        }
        if self.inks.from_file > 1 {
            let most = self.inks.from_file.min(color::MOST);
            ui.horizontal(|ui| {
                ui.label("At most").on_hover_text("Colors that look alike become one. Going back up brings them back.");
                let r = ui.add(Slider::new(&mut self.inks.few, 1.0..=most as f64).step_by(1.0).max_decimals(0).suffix(" colors"));
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    let n = self.inks.few as usize;
                    self.fewer_inks(n);
                }
            });
            hint(ui, "As many as your printer holds filaments. Colors you painted yourself stay.");
        }
    }

    /// Under the panel, in place of the Cut button.
    pub fn color_go(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        let text = match self.busy {
            Some(b) => format!("{b}…"),
            None if !self.any_color() => "Coloring doesn't cut. Choose a color and paint the model.".into(),
            None => "Coloring doesn't cut. Export as 3MF to keep the colors; STL files can't hold them.".into(),
        };
        let two = vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(two, Layout::bottom_up(Align::LEFT), |ui| {
            ui.set_min_size(two);
            ui.add(Label::new(RichText::new(text).color(pal.muted).size(13.0)).wrap());
        });
        if primary(ui, icon::CHECK, "Done coloring", self.busy.is_none()).on_hover_text("Back to cutting").clicked() {
            let back = if self.has_kept() { Tool::Paint } else { Tool::Part };
            self.use_tool(back);
        }
    }

    /// The button that opens the tool, apart from those that cut.
    pub fn color_button(&mut self, ui: &mut Ui) {
        let (pal, on) = (theme::of(ui), self.tool == Tool::Color);
        let b = bold(format!("{}  Color the model", icon::PALETTE)).color(if on { pal.on_accent } else { pal.text });
        let b = Button::new(b).min_size(vec2(ui.available_width(), 36.0)).corner_radius(9);
        let b = if on { b.fill(pal.accent) } else { b };
        ui.spacing_mut().button_padding.x = 2.0;
        let r = ui.add(b).on_hover_text("Give areas a color for filament printing. Doesn't cut.  (9)");
        // A strip of colors along the bottom, so it isn't taken for the brush that selects.
        let strip = r.rect.shrink2(vec2(10.0, 0.0));
        let w = strip.width() / 5.0;
        for (i, c) in [0, 2, 3, 4, 5].into_iter().enumerate() {
            let [cr, g, b] = PRESETS[c];
            let at = Rect::from_min_size(pos2(strip.left() + w * i as f32, strip.bottom() - 4.0), vec2(w, 3.0));
            ui.painter().rect_filled(at, 0.0, Color32::from_rgb(cr, g, b));
        }
        if r.clicked() {
            self.use_tool(Tool::Color);
        }
    }

    /// What a press does with the brush in hand.
    pub fn color_words(&self) -> Option<&'static str> {
        use crate::app::BrushKind as B;
        use crate::folds::Aim;
        use crate::viewport::Drag;
        let off = self.taking_off();
        let k = self.prefs.brush;
        Some(match self.drag {
            Drag::Paint { .. } => if off { "Taking color off" } else { "Coloring" },
            Drag::Frame { .. } => if off { "Take color off what is striped" } else { "Color what is striped" },
            Drag::None if k == B::Box => if off { "Drag a box to take color off" } else { "Drag a box to color" },
            Drag::None if k == B::Lasso => if off { "Draw round it to take color off" } else { "Draw round it to color" },
            Drag::None if k == B::Fill => match self.folds.aim {
                _ if self.reading_folds() => "Reading the model…",
                Aim::Nowhere => return None,
                Aim::Paint if off => "Click to take the color off",
                Aim::Paint => "Click to color this area",
                _ if off => "No color to take off here",
                _ => "Has this color already",
            },
            Drag::None => {
                self.seen_ray(self.view, self.hover?).and_then(|(o, d)| self.current()?.surf.pick(o, d))?;
                if off { "Take color off" } else { "Color" }
            }
            _ => return None,
        })
    }
}

fn placed(k: &Paint, s: &Surface) -> Vec<bool> {
    placed_on(&k.surf, &k.mask, s)
}

/// A selection on another mesh of the same surface.
fn placed_on(from: &Arc<Surface>, mask: &[bool], s: &Surface) -> Vec<bool> {
    if from.m.t.len() == s.m.t.len() && from.m.t == s.m.t { mask.to_vec() } else { by_place(from, mask, &s.m, false) }
}

fn swatch(ui: &mut Ui, c: Color32, on: bool, size: f32, tip: &str) -> Response {
    let pal = theme::of(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, tip));
    ui.painter().rect(r.shrink(2.0), 5.0, c, Stroke::new(1.0, pal.line), StrokeKind::Inside);
    if on || resp.hovered() || resp.has_focus() {
        ui.painter().rect_stroke(r, 7.0, Stroke::new(2.0, if on { pal.accent } else { pal.muted }), StrokeKind::Inside);
    }
    resp.on_hover_text(tip).on_hover_cursor(CursorIcon::PointingHand)
}
