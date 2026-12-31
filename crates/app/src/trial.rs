//! The fit test: a small strip to print once, to find the gap that suits a printer.

use crate::app::{App, Dialog};
use crate::model;
use crate::panels::main_button;
use crate::theme::{self, bold, hint};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::joints::Kind;
use keymaster_core::trial::{gaps, TRIES};
use std::path::PathBuf;

impl App {
    pub fn trial_button(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            if ui.button(format!("{}  Find my gap", icon::RULER)).on_hover_text("Print a small strip once to see which gap suits your printer").clicked() {
                self.dialog = Dialog::Trial;
            }
            if self.prefs.tried() > 0.0 && (self.prefs.tried() - self.prefs.gap).abs() < 1e-9 {
                ui.label(RichText::new(format!("{}  tested", icon::CHECK)).small().color(theme::of(ui).good)).on_hover_text("This gap fit best in your test print");
            }
        });
    }

    /// What fit best is the gap from now on, and again whenever this material is chosen.
    pub fn trial_fits(&mut self, i: usize) {
        let g = gaps(self.prefs.resin)[i.min(TRIES - 1)];
        self.prefs.gap = g;
        self.prefs.tried[!self.prefs.resin as usize] = g;
        self.refresh_keys();
    }

    pub fn save_trial_to(&mut self, to: PathBuf) {
        let (s, resin) = (self.prefs.settings(false), self.prefs.resin);
        self.work("Making the fit test", move || model::save_trial(s, resin, to));
    }

    /// True when a place for the file was chosen.
    fn save_trial(&mut self) -> bool {
        let what = if self.prefs.resin { "resin" } else { "filament" };
        let mut d = rfd::FileDialog::new().set_title("Save fit test").add_filter("STL", &["stl"]).set_file_name(format!("Fit test {what}.stl"));
        if let Some(f) = &self.prefs.folder {
            d = d.set_directory(f);
        }
        let to = d.save_file();
        let chosen = to.is_some();
        if let Some(to) = to {
            self.save_trial_to(to);
        }
        chosen
    }

    /// True when it is to be closed.
    pub fn trial_dialog(&mut self, ctx: &Context, frame: Frame) -> bool {
        let mut close = false;
        let magnet = self.prefs.settings(false).kind == Kind::Magnet;
        let what = if self.prefs.resin { "resin" } else { "filament" };
        let r = Modal::new(Id::unique("trial")).frame(frame).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(bold(format!("Find the gap for your {what} printer")).size(18.0));
            ui.add_space(4.0);
            let steps = if magnet {
                ["Print the strip once, with the settings you use for your parts.", "Try your magnet in each of the six holes. Dots on the front number them.", "Click the one that fits best below."]
            } else {
                ["Print the strip and its key once, with the settings you use for your parts.", "Try the key in each of the six holes. Dots on the front number them.", "Click the one that fits best below: it goes in by hand and doesn't wobble."]
            };
            for (n, t) in steps.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(bold((n + 1).to_string()).color(theme::of(ui).accent));
                    ui.label(*t);
                });
            }
            ui.add_space(8.0);
            if let Some(i) = self.strip(ui) {
                self.trial_fits(i);
            }
            ui.add_space(4.0);
            let t = if self.prefs.tried() > 0.0 {
                format!("Keymaster now leaves {:.2} mm on every side for {what}. You can change it any time under Gap.", self.prefs.gap)
            } else {
                "None fits? Set Gap by hand, a little beyond the end that came closest.".into()
            };
            hint(ui, &t);
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add_enabled_ui(self.busy.is_none(), |ui| main_button(ui, "Save fit test")).inner {
                    close |= self.save_trial();
                }
                close |= ui.button("Close").clicked();
            });
        });
        close || r.should_close()
    }

    /// The strip seen from the front and above, one button per socket.
    fn strip(&self, ui: &mut Ui) -> Option<usize> {
        let p = theme::of(ui);
        let (all, _) = ui.allocate_exact_size(vec2(ui.available_width(), 104.0), Sense::hover());
        ui.painter().rect_filled(all, 10.0, p.card);
        let w = all.width() / TRIES as f32;
        let mut hit = None;
        for (i, g) in gaps(self.prefs.resin).into_iter().enumerate() {
            let r = Rect::from_min_size(all.min + vec2(w * i as f32, 0.0), vec2(w, all.height())).shrink(4.0);
            let resp = ui.interact(r, ui.scope_id().with(("socket", i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            let on = self.prefs.tried() > 0.0 && (self.prefs.gap - g).abs() < 1e-9;
            let words = format!("{} {}, {g:.2} mm", i + 1, if i == 0 { "dot" } else { "dots" });
            resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, &words));
            let paint = ui.painter();
            if on || resp.hovered() || resp.has_focus() {
                paint.rect(r, 8.0, if on { p.soft } else { p.hover }, Stroke::new(1.5, if on { p.accent } else { p.line }), StrokeKind::Inside);
            }
            let c = pos2(r.center().x, r.top() + 27.0);
            // The key in its hole, with the gap drawn larger than it is, or nobody would see it.
            let half = 12.0;
            paint.rect_filled(Rect::from_center_size(c, Vec2::splat((half + 2.0 + 24.0 * g as f32) * 2.0)), 4.0, p.line);
            paint.rect_filled(Rect::from_center_size(c, Vec2::splat(half * 2.0)), 3.0, p.key);
            for k in 0..=i {
                let (row, rows) = (k / 3, i / 3 + 1);
                let n = if row + 1 < rows { 3 } else { i % 3 + 1 };
                let at = vec2(((k % 3) as f32 - (n - 1) as f32 / 2.0) * 9.0, (row as f32 - (rows - 1) as f32 / 2.0) * 9.0);
                paint.circle_filled(pos2(c.x, r.top() + 62.0) + at, 2.8, p.text);
            }
            paint.text(pos2(c.x, r.bottom() - 11.0), Align2::CENTER_CENTER, format!("{g:.2} mm"), FontId::proportional(12.5), if on { p.text } else { p.muted });
            if resp.clicked() {
                hit = Some(i);
            }
        }
        hit
    }
}
