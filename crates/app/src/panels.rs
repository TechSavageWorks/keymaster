//! Top bar, parts list, tool settings, messages and dialogs.

use crate::joint::Next;
use crate::app::{App, BrushKind, Dialog, Tool, KINDS, STYLES, SHAPES};
use crate::own::OWN;
use crate::model::{bounds, Fit, Format};
use crate::theme::{self, bold, heading, hint, icon_button, number, primary, row, segmented, slider, PARTS};
use crate::update;
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::fit::PRINTERS;
use keymaster_core::glam::{DMat3, DVec3};
use keymaster_core::hinge::{most, Style};
use keymaster_core::joints::Kind;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// How far showing a value with one decimal can move it.
const ROUNDING: f64 = 0.0501;
pub const SITE: &str = "https://github.com/TechSavageWorks/keymaster";

/// Share of a part a joint may take before the line above Cut says so.
const DEAR: f64 = 0.15;

impl App {
    pub fn keys_and_drops(&mut self) {
        let ctx = self.ctx.clone();
        let dropped: Vec<_> = ctx.input(|i| i.raw.dropped_files.iter().filter_map(|f| Some(f.path().to_path_buf()).filter(|p| p.is_absolute())).collect());
        if !dropped.is_empty() {
            self.open(dropped);
        }
        if self.dialog != Dialog::None {
            return;
        }
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_key(m, k));
        if hit(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) || hit(Modifiers::COMMAND, Key::Y) {
            self.redo();
        }
        if hit(Modifiers::COMMAND, Key::Z) {
            self.undo();
        }
        if hit(Modifiers::COMMAND, Key::O) {
            self.open_dialog();
        }
        if hit(Modifiers::COMMAND, Key::S) || hit(Modifiers::COMMAND, Key::E) {
            self.export(self.parts.clone());
        }
        if hit(Modifiers::COMMAND, Key::J) {
            self.combine();
        }
        if hit(Modifiers::NONE, Key::F1) {
            self.dialog = Dialog::Help;
        }
        // Plain letters only work while nothing is being typed.
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        if hit(Modifiers::NONE, Key::Enter) {
            if self.tool == Tool::Joint {
                self.leave_joint(Next::List);
            } else if self.tool == Tool::Flatten {
                self.flatten();
            } else {
                self.cut();
            }
        }
        if hit(Modifiers::NONE, Key::F) {
            if self.joinery.open.is_some() {
                self.face_joint();
            } else {
                self.cam.frame(self.shown_box(), false);
            }
        }
        if hit(Modifiers::NONE, Key::X) {
            self.see_through ^= true;
        }
        if hit(Modifiers::NONE, Key::W) {
            self.wire ^= true;
        }
        if hit(Modifiers::NONE, Key::C) && !self.parts.is_empty() {
            self.toggle_section();
        }
        if hit(Modifiers::NONE, Key::T) && !self.parts.is_empty() {
            self.thin.on ^= true;
        }
        if hit(Modifiers::NONE, Key::Escape) {
            self.clear();
        }
        if hit(Modifiers::NONE, Key::Backspace) && self.tool == Tool::Outline {
            self.outline_back();
        }
        if self.joinery.open.is_some() {
            // Never the parts themselves while their joint is open.
            if hit(Modifiers::NONE, Key::Delete) {
                self.remove_chosen_key();
            }
        } else if hit(Modifiers::NONE, Key::Delete) && self.busy.is_none() {
            let ids: Vec<u64> = self.parts.iter().map(|p| p.id).filter(|id| self.is_chosen(*id)).collect();
            if !ids.is_empty() {
                self.remove(&ids);
            }
        }
        for (k, t) in [(Key::Num1, Tool::Part), (Key::Num2, Tool::Plane), (Key::Num3, Tool::Slice), (Key::Num4, Tool::Paint), (Key::Num5, Tool::Outline), (Key::Num6, Tool::Printer), (Key::Num7, Tool::Joint), (Key::Num8, Tool::Flatten), (Key::Num9, Tool::Color), (Key::Num0, Tool::Shape)] {
            if hit(Modifiers::NONE, k) {
                self.use_tool(t);
            }
        }
        for (k, out) in [(Key::Plus, true), (Key::Equals, true), (Key::Minus, false)] {
            if hit(Modifiers::NONE, k) && self.tool.painting() {
                self.grow_paint(out);
            }
        }
        for (k, by) in [(Key::OpenBracket, 1.0 / 1.15), (Key::CloseBracket, 1.15)] {
            // Asking takes the key, so only once.
            if !hit(Modifiers::NONE, k) {
                continue;
            }
            match self.tool {
                Tool::Part => self.resize_part(by > 1.0),
                Tool::Paint | Tool::Color if self.prefs.brush == BrushKind::Fill => self.resize_area(by > 1.0),
                Tool::Flatten => self.set_flat(self.flat.by + 0.1f64.copysign(by - 1.0)),
                Tool::Joint => self.prefs.hand_size = (self.prefs.hand_size * by).clamp(0.2, 200.0),
                _ => self.prefs.brush_size = (self.prefs.brush_size * by).clamp(0.2, 60.0),
            }
        }
        if self.brushing() && hit(Modifiers::NONE, Key::E) {
            self.erase ^= true;
        }
    }

    pub fn panels(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        Panel::top("top").exact_size(52.0).resizable(false).frame(Frame::new().fill(pal.panel).inner_margin(Margin::symmetric(12, 0))).show(ui, |ui| self.top_bar(ui));
        Panel::left("parts").default_size(236.0).size_range(200.0..=360.0).frame(Frame::new().fill(pal.panel).inner_margin(12)).show(ui, |ui| self.parts_panel(ui));
        Panel::right("tools").exact_size(316.0).resizable(false).frame(Frame::new().fill(pal.panel).inner_margin(12)).show(ui, |ui| self.tool_panel(ui));
        CentralPanel::default().frame(Frame::new().fill(pal.bg)).show(ui, |ui| {
            let rect = ui.max_rect();
            self.viewport(ui);
            if self.parts.is_empty() {
                self.welcome(ui, rect);
            } else if self.joinery.open.is_none() {
                self.view_bar(ui, rect);
            }
            self.messages(ui, rect);
        });
        self.dialogs();
        self.update_notice();
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        ui.horizontal_centered(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
            logo(ui.painter(), r);
            ui.label(bold("Keymaster").size(17.0));
            ui.add_space(8.0);
            let idle = self.busy.is_none();
            ui.add_enabled_ui(idle, |ui| {
                if ui.button(format!("{}  Open model", icon::FOLDER_OPEN)).on_hover_text("STL, OBJ, 3MF or GLB  (Ctrl+O)").clicked() {
                    self.open_dialog();
                }
            });
            ui.add_enabled_ui(idle && self.can_undo(), |ui| {
                if icon_button(ui, icon::ARROW_U_UP_LEFT, "Undo  (Ctrl+Z)").clicked() {
                    self.undo();
                }
            });
            ui.add_enabled_ui(idle && self.can_redo(), |ui| {
                if icon_button(ui, icon::ARROW_U_UP_RIGHT, "Redo  (Ctrl+Y)").clicked() {
                    self.redo();
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_enabled_ui(idle && !self.parts.is_empty() && !self.joint_pending(), |ui| {
                    let b = Button::new(bold(format!("{}  Export parts", icon::EXPORT)).color(pal.on_accent)).fill(pal.accent);
                    if ui.add(b).on_hover_text("Save every part  (Ctrl+S)").clicked() {
                        self.export(self.parts.clone());
                    }
                    ComboBox::from_id_salt("format")
                        .width(132.0)
                        .selected_text(format_name(self.prefs.format))
                        .show_ui(ui, |ui| {
                            for f in [Format::ThreeMf, Format::Together, Format::Stl, Format::Zip] {
                                ui.selectable_value(&mut self.prefs.format, f, format_name(f));
                            }
                        });
                });
                ui.add_space(6.0);
                if icon_button(ui, icon::QUESTION, "Help and shortcuts  (F1)").clicked() {
                    self.dialog = Dialog::Help;
                }
                let (i, tip) = if self.dark { (icon::SUN, "Light theme") } else { (icon::MOON, "Dark theme") };
                if icon_button(ui, i, tip).clicked() {
                    self.prefs.theme = if self.dark { 1 } else { 2 };
                    self.apply_theme();
                }
                if icon_button(ui, icon::GEAR, "Updates and about").clicked() {
                    self.dialog = Dialog::About;
                }
            });
        });
    }

    fn parts_panel(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        ui.horizontal(|ui| {
            ui.label(bold("Parts").size(15.0));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let n = self.parts.len();
                if n > 0 {
                    ui.label(RichText::new(format!("{n}")).color(pal.muted));
                }
            });
        });
        let several = self.parts.iter().filter(|p| !p.pin).count() > 1;
        let below = if self.current().is_some() { 268.0 + if several { 24.0 } else { 0.0 } } else { 0.0 };
        let mut choose = None;
        let mut delete = None;
        let mut only = None;
        let mut rename = None;
        let mut combine = false;
        let mods = ui.input(|i| i.modifiers);
        ScrollArea::vertical().id_salt("list").max_height((ui.available_height() - below).max(80.0)).auto_shrink([false, false]).show(ui, |ui| {
            if self.parts.is_empty() {
                hint(ui, "Open a model to begin. Its parts are listed here.");
            }
            for i in 0..self.parts.len() {
                let p = &self.parts[i];
                let (id, on) = (p.id, self.is_chosen(p.id));
                let fits = self.fits_bed(&p.bounds);
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 46.0), Sense::click());
                resp.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, on, &p.name));
                if on || resp.hovered() {
                    ui.painter().rect_filled(r, 8.0, if on { pal.soft } else { pal.hover });
                }
                if on {
                    ui.painter().rect_filled(Rect::from_min_size(r.min + vec2(0.0, 8.0), vec2(3.0, r.height() - 16.0)), 2.0, pal.accent);
                }
                ui.painter().rect_filled(Rect::from_center_size(r.left_center() + vec2(18.0, 0.0), vec2(12.0, 12.0)), 3.0, PARTS[p.color % PARTS.len()]);
                let text = Rect::from_min_max(r.min + vec2(32.0, 5.0), r.max - vec2(34.0, 4.0));
                let s = p.bounds.size();
                if let Some((rid, name)) = self.renaming.as_mut().filter(|x| x.0 == id) {
                    let e = ui.put(text.shrink2(vec2(0.0, 5.0)), TextEdit::singleline(name));
                    if e.lost_focus() {
                        rename = Some((*rid, name.clone()));
                    } else {
                        e.request_focus();
                    }
                } else {
                    let clip = ui.painter().with_clip_rect(text);
                    clip.text(text.left_top(), Align2::LEFT_TOP, &p.name, FontId::new(13.5, FontFamily::Name("bold".into())), if p.visible { pal.text } else { pal.muted });
                    let size = format!("{:.1} × {:.1} × {:.1} mm", s.x, s.y, s.z);
                    clip.text(text.left_bottom(), Align2::LEFT_BOTTOM, size, FontId::proportional(11.5), if fits { pal.muted } else { pal.bad });
                }
                let eye = ui.put(
                    Rect::from_center_size(r.right_center() - vec2(18.0, 0.0), vec2(28.0, 28.0)),
                    Button::new(RichText::new(if p.visible { icon::EYE } else { icon::EYE_SLASH }).size(16.0)).frame(false),
                );
                let eye = eye.on_hover_text(if p.visible { "Hide" } else { "Show" });
                if eye.clicked() {
                    self.parts[i].visible ^= true;
                }
                if resp.clicked() {
                    choose = Some(id);
                }
                if resp.double_clicked() {
                    self.renaming = Some((id, self.parts[i].name.clone()));
                }
                let resp = if fits { resp } else { resp.on_hover_text("Larger than the printer chosen under Printer") };
                resp.context_menu(|ui| {
                    if ui.button("Rename").clicked() {
                        self.renaming = Some((id, self.parts[i].name.clone()));
                        ui.close();
                    }
                    // What a right-click on this part would combine: the chosen ones and this one.
                    let mut n = self.to_combine().len();
                    n += (!self.is_chosen(id) && !self.parts[i].pin) as usize;
                    if n > 1 && ui.button(if self.also.is_empty() { "Combine with the selected part".to_string() } else { format!("Combine {n} parts") }).clicked() {
                        if !self.is_chosen(id) {
                            self.also.push(id);
                        }
                        combine = true;
                        ui.close();
                    }
                    if ui.button("Show only this part").clicked() {
                        only = Some(id);
                        ui.close();
                    }
                    if ui.button("Show all parts").clicked() {
                        only = Some(0);
                        ui.close();
                    }
                    if ui.button("Export this part").clicked() {
                        choose = Some(id);
                        let one = self.parts[i].clone();
                        self.export(vec![one]);
                        ui.close();
                    }
                    ui.separator();
                    if ui.button("Remove").clicked() {
                        delete = Some(id);
                        ui.close();
                    }
                });
            }
        });
        if let Some((id, n)) = rename {
            self.renaming = None;
            let n = n.trim().to_string();
            if !n.is_empty() && self.parts.iter().any(|p| p.id == id && p.name != n) {
                self.remember();
                self.parts.iter_mut().filter(|p| p.id == id).for_each(|p| p.name = n.clone());
            }
        }
        if let Some(id) = only {
            self.parts.iter_mut().for_each(|p| p.visible = id == 0 || p.id == id);
        }
        if combine {
            self.combine();
        } else if let Some(id) = choose.filter(|_| self.busy.is_none()) {
            let place = |x: Option<u64>| self.parts.iter().position(|p| Some(p.id) == x);
            if mods.command {
                self.choose_also(id);
            } else if let (true, Some(a), Some(b)) = (mods.shift, place(self.selected), place(Some(id))) {
                self.also = self.parts[a.min(b)..=a.max(b)].iter().map(|p| p.id).filter(|p| Some(*p) != self.selected).collect();
                self.preview();
            } else if self.selected != Some(id) || !self.also.is_empty() {
                self.select(Some(id));
            }
        }
        if let Some(id) = delete.filter(|_| self.busy.is_none()) {
            self.remove(&[id]);
        }
        if self.current().is_some() {
            self.part_card(ui);
        }
    }

    /// Shown in place of the part card while several parts are chosen.
    fn combine_card(&mut self, ui: &mut Ui) {
        let (n, able) = (self.also.len() + 1, self.to_combine().len());
        let idle = self.busy.is_none();
        ui.separator();
        ui.label(bold(format!("{n} parts chosen")).size(14.0));
        if able < n {
            hint(ui, "Loose dowels stay as they are.");
        }
        hint(ui, "Combining makes them one solid part. Cuts between them close again, with their keys.");
        if primary(ui, icon::UNITE, "Combine into one", idle && able > 1).on_hover_text("Ctrl+J").clicked() {
            self.combine();
        }
        if ui.add_sized(vec2(ui.available_width(), 28.0), Button::new("Choose just one")).clicked() {
            self.select(self.selected);
        }
    }

    fn part_card(&mut self, ui: &mut Ui) {
        if !self.also.is_empty() {
            return self.combine_card(ui);
        }
        let several = self.several();
        let Some(p) = self.current() else { return };
        let (tris, linked) = (p.mesh().t.len(), !p.links.is_empty());
        let all = several && !self.scale_one;
        let size = if all { bounds(self.parts.iter().filter(|p| !p.pin)).size() } else { p.bounds.size() };
        let idle = self.busy.is_none();
        ui.separator();
        ui.add_enabled_ui(idle, |ui| {
            ui.label(bold("Selected part").size(14.0));
            hint(ui, &format!("{} triangles", thousands(tris)));
            row(ui, "Scale", if several { "Resize the parts" } else { "Resize the part" }, |ui| {
                let go = ui.button("Apply").clicked();
                ui.add_sized(vec2(76.0, 28.0), DragValue::new(&mut self.scale).range(0.1..=100_000.0).speed(1.0).max_decimals(2).suffix(" %"));
                if go {
                    self.rescale();
                }
            });
            if several {
                segmented(ui, "scale", &mut self.scale_one, &[(false, "All parts"), (true, "Just this one")]);
            }
            let fits = if all { " The gaps stay the same." } else if several && linked { " It won't fit the others then." } else { "" };
            hint(ui, &format!("Longest side after scaling: {:.1} mm.{fits}", size.max_element() * self.scale / 100.0));
            row(ui, "Turn 90°", "Turn the part and stand it on the floor", |ui| {
                let q = std::f64::consts::FRAC_PI_2;
                for (l, m) in [("Z", DMat3::from_rotation_z(q)), ("Y", DMat3::from_rotation_y(q)), ("X", DMat3::from_rotation_x(q))] {
                    if ui.add_sized(vec2(34.0, 28.0), Button::new(l)).clicked() {
                        self.turn(m);
                    }
                }
            });
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 8.0) / 2.0;
                if ui.add_sized(vec2(w, 28.0), Button::new("Split loose")).on_hover_text("Make every loose piece its own part").clicked() {
                    self.separate();
                }
                if ui.add_sized(vec2(w, 28.0), Button::new("Merge shells")).on_hover_text("Join overlapping shells into one solid. Slow on very detailed models.").clicked() {
                    self.unite();
                }
            });
            if several {
                hint(ui, "Ctrl+click more parts to combine them.");
            }
        });
    }

    // ---- Tools

    fn tool_panel(&mut self, ui: &mut Ui) {
        let active = !self.parts.is_empty() && self.busy.is_none() && self.also.is_empty();
        Panel::bottom("go").resizable(false).show_separator_line(false).frame(Frame::new().inner_margin(Margin { top: 10, ..Margin::ZERO })).show(ui, |ui| self.go(ui));
        ScrollArea::vertical().id_salt("tool").auto_shrink([false, false]).show(ui, |ui| {
            if self.pair().is_some() {
                ui.add_enabled_ui(self.busy.is_none(), |ui| {
                    self.pair_settings(ui);
                    ui.separator();
                    self.key_settings(ui);
                });
                return;
            }
            ui.add_enabled_ui(active, |ui| {
                ui.label(bold("Choose how to cut").size(15.0));
                let w = (ui.available_width() - 16.0) / 3.0;
                let rows = [
                    [(Tool::Part, icon::HAND_POINTING, "Part", "Click an arm, head or tail to cut off all of it  (1)"), (Tool::Plane, icon::SQUARE_SPLIT_VERTICAL, "Plane", "Place a flat cut with handles  (2)"), (Tool::Slice, icon::KNIFE, "Slice", "Draw a line across the view  (3)")],
                    [(Tool::Paint, icon::PAINT_BRUSH, "Paint", "Paint the area to cut off  (4)"), (Tool::Outline, icon::POLYGON, "Outline", "Click points around the area to cut off  (5)"), (Tool::Printer, icon::CUBE_FOCUS, "Printer", "Cut a big model to fit your printer  (6)")],
                ];
                for r in rows {
                    ui.horizontal(|ui| {
                        for (t, i, l, tip) in r {
                            if theme::tool(ui, i, l, self.tool == t, w).on_hover_text(tip).clicked() {
                                self.use_tool(t);
                            }
                        }
                    });
                }
                let pal = theme::of(ui);
                let rows = [
                    vec![
                        (Tool::Shape, icon::SHAPES, "Cut a shape", "Press a round, square or six-sided shape into the model, as a part or a hole  (0)"),
                        (Tool::Joint, icon::PUZZLE_PIECE, "Edit a joint", "Shape a cut or move its keys after cutting. The other part follows.  (7)"),
                    ],
                    vec![(Tool::Flatten, icon::ALIGN_BOTTOM, "Flatten bottom", "Trim the part so it lies flat on the print bed  (8)")],
                ];
                for r in rows {
                    ui.horizontal(|ui| {
                        let w = (ui.available_width() - 8.0) / 2.0;
                        let alone = r.len() == 1;
                        for (t, i, l, tip) in r {
                            let on = self.tool == t;
                            let b = Button::new(bold(format!("{i}  {l}")).color(if on { pal.on_accent } else { pal.text })).min_size(vec2(w, 36.0)).corner_radius(9);
                            let b = if on { b.fill(pal.accent) } else { b };
                            if ui.add(b).on_hover_text(tip).clicked() {
                                self.use_tool(t);
                            }
                        }
                        if alone {
                            self.color_button(ui);
                        }
                    });
                }
                ui.add_space(2.0);
                match self.tool {
                    Tool::Part => {
                        self.part_settings(ui);
                        self.plane_settings(ui);
                    }
                    Tool::Plane => {
                        hint(ui, "Drag the arrow to slide the cut and the rings to tilt it. Double-click the model to bring the cut there.");
                        self.plane_settings(ui);
                    }
                    Tool::Slice => {
                        hint(ui, "Drag a line across the model, like a knife seen edge on. Hold the right mouse button to turn the view.");
                        self.plane_settings(ui);
                    }
                    Tool::Paint => self.paint_settings(ui),
                    Tool::Outline => {
                        hint(ui, "Click points around the area to cut off, turning the view as you go. Click the first point again to close the outline. Right-click takes back a point.");
                        if ui.checkbox(&mut self.prefs.snap, "Follow creases and folds").changed() {
                            self.refresh_line();
                        }
                        self.seam_settings(ui);
                    }
                    Tool::Printer => self.printer_settings(ui),
                    Tool::Joint => return self.joint_settings(ui),
                    Tool::Color => return self.color_settings(ui),
                    Tool::Flatten => return self.flat_settings(ui),
                    Tool::Shape => self.shape_settings(ui),
                }
                ui.separator();
                self.key_settings(ui);
                ui.add_space(8.0);
            });
        });
    }

    fn part_settings(&mut self, ui: &mut Ui) {
        if segmented(ui, "whole", &mut self.prefs.whole, &[(true, "The whole part"), (false, "Right where I click")]) {
            self.natural.choice = None;
            self.plane = None;
            self.only.clear();
            self.preview();
        }
        if !self.prefs.whole {
            return hint(ui, "Click a narrow spot such as a wrist. Keymaster cuts the straightest way across it.");
        }
        hint(ui, "Point at an arm, a helmet or a tail, then click. Ctrl+click or Shift+click adds more parts or takes one out. Switch to Paint to touch up the edge.");
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 8.0) / 2.0;
            for (bigger, i, l, tip) in [(false, icon::MINUS, "Smaller part", "Just the hand, not the whole arm  ( [ )"), (true, icon::PLUS, "Bigger part", "The whole arm, not just the hand  ( ] )")] {
                let b = Button::new(format!("{i}  {l}")).min_size(vec2(w, 28.0));
                if ui.add_enabled(self.can_resize_part(bigger), b).on_hover_text(tip).clicked() {
                    self.resize_part(bigger);
                }
            }
        });
        if self.paint_shown() {
            self.face_settings(ui);
        }
    }

    fn plane_settings(&mut self, ui: &mut Ui) {
        let Some((o, n)) = self.plane else { return };
        let Some(b) = self.current().map(|p| p.bounds) else { return };
        let mut next = None;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 32.0) / 5.0;
            for (l, d, tip) in [("X", DVec3::X, "Cut across the width"), ("Y", DVec3::Y, "Cut across the depth"), ("Z", DVec3::Z, "Cut level"), ("View", self.cam.back(), "Face the way you are looking"), ("Flip", -n, "Swap the two sides")] {
                if ui.add_sized(vec2(w, 28.0), Button::new(l)).on_hover_text(tip).clicked() {
                    next = Some((o, d));
                }
            }
        });
        // Position along the normal, measured from where the part begins.
        let ends = (0..8).map(|i| {
            let p = DVec3::new(if i & 1 == 0 { b.min.x } else { b.max.x }, if i & 2 == 0 { b.min.y } else { b.max.y }, if i & 4 == 0 { b.min.z } else { b.max.z });
            p.dot(n)
        });
        let (lo, hi) = ends.fold((f64::INFINITY, f64::NEG_INFINITY), |a, x| (a.0.min(x), a.1.max(x)));
        let mut at = o.dot(n) - lo;
        ui.horizontal(|ui| {
            ui.label("Position");
            // Showing a value rounds it, which isn't a change of the cut.
            let was = at;
            slider(ui, &mut at, 0.0..=(hi - lo), " mm");
            if (at - was).abs() > ROUNDING {
                next = Some((o + n * (at - (o.dot(n) - lo)), n));
            }
        });
        let mut tilt = n.z.clamp(-1.0, 1.0).acos().to_degrees();
        let mut turn = if n.x.hypot(n.y) > 1e-6 { n.y.atan2(n.x).to_degrees() } else { 0.0 };
        ui.horizontal(|ui| {
            let was = (tilt, turn);
            ui.label("Tilt").on_hover_text("0° is a level cut, 90° an upright one");
            ui.add_sized(vec2(72.0, 28.0), DragValue::new(&mut tilt).range(0.0..=180.0).speed(0.5).max_decimals(1).suffix("°"));
            ui.add_space(8.0);
            ui.label("Turn").on_hover_text("Which way a tilted cut faces");
            ui.add_sized(vec2(72.0, 28.0), DragValue::new(&mut turn).range(-180.0..=180.0).speed(0.5).max_decimals(1).suffix("°"));
            if (tilt - was.0).abs().max((turn - was.1).abs()) > ROUNDING {
                let (a, t) = (tilt.max(0.01).to_radians(), turn.to_radians());
                next = Some((o, DVec3::new(a.sin() * t.cos(), a.sin() * t.sin(), a.cos())));
            }
        });
        if let Some((o2, n2)) = next {
            for a in &mut self.only {
                *a += o2 - o;
            }
            self.plane = Some((o2, n2));
            self.preview();
        }
        let mut one = !self.only.is_empty();
        if segmented(ui, "rings", &mut one, &[(false, "Everything it crosses"), (true, "One spot only")]) {
            self.only = if one {
                // The ring nearest the plane's own center.
                match &self.ready {
                    Some(Ok(r)) => r.plan.rings.iter().filter_map(|r| r.first().copied()).min_by(|a, b| a.distance(o).total_cmp(&b.distance(o))),
                    _ => Some(o),
                }
                .into_iter()
                .collect()
            } else {
                vec![]
            };
            self.preview();
        }
    }

    fn paint_settings(&mut self, ui: &mut Ui) {
        hint(ui, "Paint the whole area to cut off, back and front. The right mouse button turns the view.");
        // Follows the Shift key, so holding it is seen here too.
        let (now, col) = (self.erasing(), theme::of(ui));
        let mut erase = now;
        let names = [(false, format!("{}  Paint", icon::PAINT_BRUSH)), (true, format!("{}  Erase", icon::ERASER))];
        if theme::segmented_in(ui, "erase", &mut erase, &[(false, &names[0].1), (true, &names[1].1)], if now { col.erase } else { col.accent }) {
            self.erase ^= true;
        }
        hint(ui, "Hold Shift to switch to the other one for a moment, or press E.");
        self.brush_settings(ui);
        self.gap_settings(ui);
        self.seam_settings(ui);
    }

    /// Which brush, and its size. The tools that paint share it.
    pub fn brush_settings(&mut self, ui: &mut Ui) {
        segmented(ui, "brush", &mut self.prefs.brush, &[(BrushKind::Surface, "Surface"), (BrushKind::Ball, "Through"), (BrushKind::Fill, "Fill"), (BrushKind::Box, "Box"), (BrushKind::Lasso, "Lasso")]);
        match self.prefs.brush {
            BrushKind::Fill => {
                hint(ui, "Stripes on the model show what a click changes. Drag to change more.");
                let mut used = false;
                ui.horizontal(|ui| {
                    ui.label("Area size");
                    let r = slider(ui, &mut self.prefs.area_size, 0.0..=100.0, " %");
                    used |= r.hovered() || r.dragged() || r.has_focus();
                });
                hint(ui, "How much one click takes: low for a single panel or finger, high for a whole arm or leg. The [ and ] keys change it while you point.");
                ui.horizontal(|ui| {
                    ui.label("Brush").on_hover_text("Takes every area this close to the pointer. Small takes only the one you point at.");
                    let r = slider(ui, &mut self.prefs.fill_size, 0.2..=60.0, " mm");
                    used |= r.hovered() || r.dragged() || r.has_focus();
                });
                self.folds.tuning |= used;
            }
            BrushKind::Box | BrushKind::Lasso => {
                hint(ui, "Drag around what to paint. The right mouse button turns the view.");
                segmented(ui, "behind", &mut self.prefs.behind, &[(false, "Only what I see"), (true, "Behind it too")]);
            }
            k => {
                hint(ui, if k == BrushKind::Ball { "Paints everything inside the brush, also layers behind." } else { "Paints only the surface under the pointer." });
                ui.horizontal(|ui| {
                    ui.label("Brush");
                    slider(ui, &mut self.prefs.brush_size, 0.2..=60.0, " mm");
                });
            }
        }
    }

    fn gap_settings(&mut self, ui: &mut Ui) {
        let Some(n) = self.paint.as_ref().filter(|p| p.any()).map(|p| p.missed.1) else { return };
        ui.horizontal(|ui| {
            let l = if n > 0 { format!("Fill gaps ({n})") } else { "Fill gaps".into() };
            let b = ui.add_enabled(n > 0 && self.busy.is_none(), Button::new(l)).on_hover_text("Paints what is marked in red on the model: missed spots and whole faces with paint along most of their edges");
            self.ask_missed(b.enabled() && b.hovered());
            if b.clicked() {
                self.fill_gaps();
            }
            ui.label("up to");
            let mut wide = self.prefs.gap_width;
            let r = number(ui, &mut wide, 0.1..=50.0, 0.1, "mm").on_hover_text("Widest gap to fill. Small holes with paint all round them are always filled.");
            if r.changed() {
                self.prefs.gap_width = wide;
                self.look_over(false);
            }
        });
    }

    fn seam_settings(&mut self, ui: &mut Ui) {
        let painted = self.paint.as_ref().is_some_and(|p| p.any());
        ui.add_enabled_ui(painted, |ui| {
            ui.horizontal(|ui| {
                if ui.button(format!("{}  Grow", icon::PLUS)).on_hover_text("Take the areas next to it too, one step at a time  ( + )").clicked() {
                    self.grow_paint(true);
                }
                if ui.button(format!("{}  Shrink", icon::MINUS)).on_hover_text("One step back  ( - )").clicked() {
                    self.grow_paint(false);
                }
                if ui.button("Swap sides").on_hover_text("Paint what isn't painted, and the other way round").clicked() {
                    self.change_mask(|m| !m);
                }
            });
        });
        self.face_settings(ui);
    }

    /// The face of a painted cut, and where its seam runs.
    fn face_settings(&mut self, ui: &mut Ui) {
        let painted = self.paint.as_ref().is_some_and(|p| p.any());
        heading(ui, "Cut face");
        let mut again = false;
        let moves = self.prefs.moving().is_some();
        if moves {
            hint(ui, "Flat, as a joint that moves needs it.");
        } else {
            again = segmented(ui, "face", &mut self.prefs.flat, &[(false, "Follow the seam"), (true, "Flat")]);
        }
        let flat = self.prefs.flat || moves;
        if !flat {
            ui.horizontal(|ui| {
                ui.label("Smooth");
                let r = slider(ui, &mut self.prefs.smooth, 1.0..=60.0, "");
                again |= r.drag_stopped() || (r.changed() && !r.dragged());
            });
        }
        let far = self.current().map_or(1.0, |p| (p.bounds.size().max_element() * 0.06).max(1.0));
        if flat {
            self.tugging = false;
        } else {
            again |= self.tug_settings(ui, painted);
        }
        if let Some(p) = self.paint.as_mut().filter(|_| painted) {
            ui.horizontal(|ui| {
                ui.label("Move seam").on_hover_text("To the right to cut off more, to the left to cut off less");
                let r = slider(ui, &mut p.shift, -far..=far, " mm");
                again |= r.drag_stopped() || (r.changed() && !r.dragged());
            });
        }
        if !flat {
            ui.horizontal(|ui| {
                again |= ui
                    .checkbox(&mut self.prefs.slide, "Slides on and off")
                    .on_hover_text("Shapes the cut so the part can be pulled straight off and pushed back on, with its keys pointing the same way. A part that would get stuck in one piece comes off in two")
                    .changed();
            });
            if painted && self.prefs.slide {
                self.way_settings(ui);
            }
        }
        if again && painted {
            self.preview();
        }
    }

    /// Dragging the line on the model. Says whether the seam was put back.
    fn tug_settings(&mut self, ui: &mut Ui, painted: bool) -> bool {
        let mut back = false;
        ui.add_enabled_ui(painted, |ui| {
            let b = Button::new(format!("{}  Drag the seam", icon::HAND_GRABBING)).min_size(vec2(ui.available_width(), 28.0)).selected(self.tugging);
            if ui.add(b).on_hover_text("Take the yellow line on the model with the mouse and put it where you want it. With the Part tool that works without this button too.").clicked() {
                self.tugging ^= true;
                self.placing_key = false;
                self.peek = false;
            }
        });
        let moved = self.paint.as_ref().is_some_and(|p| !p.pulls.is_empty());
        if self.tugging || moved {
            let most = self.current().map_or(20.0, |p| (p.bounds.size().max_element() * 0.3).max(3.0));
            ui.horizontal(|ui| {
                ui.label("Follows").on_hover_text("How much of the line comes along on each side of the spot you drag. The next drag uses it.");
                let mut v = self.prefs.follow;
                if slider(ui, &mut v, 0.5..=most, " mm").changed() {
                    self.prefs.follow = v;
                }
            });
        }
        if moved && ui.button(format!("{}  Undo all dragging", icon::ARROW_U_UP_LEFT)).on_hover_text("The seam goes back to the edge of the paint. Ctrl+Z takes back one drag.").clicked() {
            self.begin_paint();
            if let Some(p) = &mut self.paint {
                p.pulls.clear();
            }
            back = true;
        }
        back
    }

    fn refresh_line(&mut self) {
        // The line is worked out again from the next click on.
        if let Some(p) = &mut self.paint {
            if p.stops.len() < 2 {
                p.line.clear();
            }
        }
    }

    fn printer_settings(&mut self, ui: &mut Ui) {
        hint(ui, "Cuts a large model into blocks that fit your printer, with keys on every face.");
        let custom = self.prefs.printer >= PRINTERS.len();
        let name = PRINTERS.get(self.prefs.printer).map_or("Other printer", |p| p.name);
        let mut changed = false;
        ComboBox::from_id_salt("printer").width(ui.available_width() - 8.0).selected_text(name).show_ui(ui, |ui| {
            for (i, p) in PRINTERS.iter().enumerate() {
                if ui.selectable_value(&mut self.prefs.printer, i, p.name).clicked() {
                    self.prefs.bed = p.bed;
                    self.prefs.suit(p.resin);
                    changed = true;
                }
            }
            changed |= ui.selectable_value(&mut self.prefs.printer, usize::MAX, "Other printer").clicked();
        });
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 16.0) / 3.0;
            for (k, l) in ["W ", "D ", "H "].into_iter().enumerate() {
                let r = ui.add_enabled(custom, DragValue::new(&mut self.prefs.bed[k]).range(20.0..=2000.0).max_decimals(1).prefix(l).min_size(vec2(w, 28.0)));
                changed |= r.changed();
            }
        });
        changed |= row(ui, "Edge margin", "Kept clear around each piece", |ui| number(ui, &mut self.prefs.margin, 0.0..=50.0, 0.5, "mm").changed());
        if changed {
            self.count_grid();
        }
        heading(ui, "Cuts");
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 16.0) / 3.0;
            for (k, l) in ["X ", "Y ", "Z "].into_iter().enumerate() {
                ui.add(DragValue::new(&mut self.grid[k]).range(0..=12).speed(0.05).prefix(l).min_size(vec2(w, 28.0)));
            }
        });
        if ui.button("Fewest cuts that fit").clicked() {
            self.count_grid();
        }
    }

    /// Whether parts go into each other, and how deep. Says whether that was changed.
    fn pocket_settings(&mut self, ui: &mut Ui) -> bool {
        let mut c = false;
        if self.tool == Tool::Shape || self.pair().is_some() && self.cut_pair {
            // Those are a pocket already, or follow the shape of the cutter.
            return c;
        }
        ui.horizontal(|ui| {
            c |= ui
                .checkbox(&mut self.prefs.sturdy, "Sink into a pocket")
                .on_hover_text("The part goes a little way into the other one, into a pocket in its own shape. That lines it up, hides the seam and leaves no thin edges. Where there isn't enough around the cut, it stays plain.")
                .changed();
            if self.prefs.sturdy {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let mut deep = self.prefs.pocket_depth();
                    if number(ui, &mut deep, 0.4..=5.0, 0.1, "mm").on_hover_text("How deep the pocket is. Small parts get a shallower one.").changed() {
                        self.prefs.pocket = deep;
                        c = true;
                    }
                });
            }
        });
        c
    }

    fn key_settings(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.label(bold("Keys").size(15.0));
            ui.label(RichText::new("hold the parts in line").small().color(theme::of(ui).muted));
        });
        let mut resin = self.prefs.resin;
        let mut c = segmented(ui, "material", &mut resin, &[(true, "For resin"), (false, "For filament")]);
        if c {
            self.prefs.suit(resin);
        }
        if !resin && row(ui, "Nozzle", "Width of your printer's nozzle. Walls and keys follow it.", |ui| number(ui, &mut self.prefs.nozzle, 0.2..=1.2, 0.05, "mm").changed()) {
            self.prefs.wall = self.prefs.material().wall;
            c = true;
        }
        if self.prefs.moving().is_none() {
            c |= self.pocket_settings(ui);
        }
        let mut names: Vec<(u8, &str)> = KINDS.iter().enumerate().map(|(i, k)| (i as u8, k.1)).collect();
        // None stands last.
        names.swap(3, 4);
        c |= segmented(ui, "kind", &mut self.prefs.kind, &names);
        let kind = KINDS[self.prefs.kind as usize % KINDS.len()].0;
        match kind {
            Kind::None => {
                hint(ui, "The parts meet in a plain face with nothing to line them up.");
                if c {
                    self.refresh_keys();
                }
                return;
            }
            Kind::Dowel => hint(ui, "A hole in both parts, plus loose dowels to print."),
            Kind::Magnet => hint(ui, "A round pocket in both parts for a magnet."),
            Kind::Moving if self.tool == Tool::Printer => {
                hint(ui, "Blocks cut to fit a printer are glued together, so these get pegs.");
                if c {
                    self.refresh_keys();
                }
                return;
            }
            Kind::Moving => return self.moving_settings(ui, c),
            Kind::Peg => {}
        }
        let two = |ui: &mut Ui, v: &mut f64, r, s, u: &str| number(ui, v, r, s, u).changed();
        if kind == Kind::Magnet {
            c |= row(ui, "Width", "Diameter of the magnet", |ui| two(ui, &mut self.prefs.magnet_width, 1.0..=40.0, 0.1, "mm"));
            c |= row(ui, "Thickness", "", |ui| two(ui, &mut self.prefs.magnet_height, 0.5..=20.0, 0.1, "mm"));
        } else {
            let mut ask = false;
            c |= row(ui, "Shape", "Every shape but Round also stops parts turning", |ui| {
                let mut ch = false;
                ComboBox::from_id_salt("shape").width(118.0).selected_text(if self.prefs.shape == OWN { "Your own" } else { SHAPES[self.prefs.shape as usize % SHAPES.len()].1 }).show_ui(ui, |ui| {
                    for (i, s) in SHAPES.iter().enumerate() {
                        ch |= ui.selectable_value(&mut self.prefs.shape, i as u8, s.1).changed();
                    }
                    if ui.selectable_value(&mut self.prefs.shape, OWN, "Your own…").changed() {
                        ask = self.prefs.own.is_empty();
                        ch = !ask;
                    }
                });
                ch
            });
            if self.prefs.shape == OWN {
                self.own_shape_settings(ui);
            }
            if ask {
                self.ask_own_shape();
            }
        }
        let cut = kind != Kind::Magnet && self.prefs.key_shape() == keymaster_core::joints::Shape::Cut;
        if cut {
            hint(ui, "One large key with the outline of the cut. It goes in only one way round. Where the cut is a ring or very narrow, ordinary keys go in.");
            c |= row(ui, "Height", "How far it reaches into the other part. Less where that is thin.", |ui| two(ui, &mut self.prefs.plug_height, 0.8..=40.0, 0.1, "mm"));
            if kind == Kind::Peg {
                c |= row(ui, "Taper angle", "How much the sides lean in, so it slides in easily", |ui| two(ui, &mut self.prefs.plug_lean, 0.0..=45.0, 0.5, "°"));
            }
            c |= row(ui, "Size", "100% is as large as the walls around it allow", |ui| two(ui, &mut self.prefs.plug_share, 20.0..=100.0, 1.0, "%"));
        } else if kind != Kind::Magnet {
            c |= segmented(ui, "sizing", &mut self.prefs.auto_size, &[(true, "Size to fit"), (false, "One size")]);
            c |= if self.prefs.auto_size {
                row(ui, "Largest", "Keys shrink from this until they fit", |ui| two(ui, &mut self.prefs.largest, 1.0..=40.0, 0.1, "mm"))
            } else {
                row(ui, "Width", "", |ui| two(ui, &mut self.prefs.size, 1.0..=40.0, 0.1, "mm"))
            };
        }
        c |= row(ui, "Gap", "Space on every side. More if parts are tight, less if they wobble.", |ui| two(ui, &mut self.prefs.gap, 0.0..=2.0, 0.01, "mm"));
        self.trial_button(ui);
        c |= !cut && row(ui, "How many", "Per cut face", |ui| {
            let mut ch = false;
            ComboBox::from_id_salt("count").width(86.0).selected_text(if self.prefs.count == 0 { "Auto".into() } else { self.prefs.count.to_string() }).show_ui(ui, |ui| {
                for n in 0..=6usize {
                    ch |= ui.selectable_value(&mut self.prefs.count, n, if n == 0 { "Auto".into() } else { n.to_string() }).changed();
                }
            });
            ch
        });
        CollapsingHeader::new("More key settings").id_salt("more").show(ui, |ui| {
            if kind != Kind::Magnet && !cut {
                c |= row(ui, "Length", "Up to this many times the width. Shorter where the part is thin.", |ui| two(ui, &mut self.prefs.length, 0.3..=5.0, 0.05, "×"));
            }
            if kind == Kind::Peg && !cut {
                c |= row(ui, "Taper", "How much narrower the tip is", |ui| two(ui, &mut self.prefs.taper, 0.0..=80.0, 1.0, "%"));
            }
            if kind == Kind::Peg {
                c |= ui.checkbox(&mut self.swap, "Put pegs on the other part").changed();
            }
            c |= row(ui, "Thinnest wall", "Left around every hole", |ui| two(ui, &mut self.prefs.wall, 0.4..=10.0, 0.05, "mm"));
        });
        if c {
            self.refresh_keys();
        }
        if matches!(self.ready, Some(Ok(_))) && self.tool != Tool::Printer {
            let l = if self.placing_key { "Click the cut face…" } else { "Add a key by hand" };
            if ui.add_sized(vec2(ui.available_width(), 30.0), Button::new(format!("{}  {l}", icon::PLUS)).selected(self.placing_key)).on_hover_text("Drag a key's dot to move it. Right-click the dot to remove it.").clicked() {
                self.placing_key ^= true;
                self.peek = self.placing_key;
                if self.placing_key {
                    self.spread = self.spread.max(0.45);
                }
            }
        }
    }

    /// Joints that move after printing.
    fn moving_settings(&mut self, ui: &mut Ui, mut c: bool) {
        let styles: Vec<(u8, &str)> = STYLES.iter().enumerate().map(|(i, s)| (i as u8, s.1)).collect();
        c |= segmented(ui, "style", &mut self.prefs.move_style, &styles);
        let style = STYLES[self.prefs.move_style as usize % STYLES.len()].0;
        hint(ui, match style {
            Style::Ball => "For shoulders, hips and necks. Glue the foot of the loose ball into one part, then snap the ball into the other.",
            Style::Hinge => "For elbows and knees. Push the loose pin through both parts and glue only its ends.",
            Style::Turn => "For heads, wrists and waists. Glue the foot of the loose ball into one part, then snap the ball into the other.",
        });
        if style != Style::Turn {
            c |= ui
                .horizontal(|ui| {
                    ui.label("Bends").on_hover_text("How far from straight. The further it bends, the more is cut away around the joint to make room.");
                    let v = if style == Style::Hinge { &mut self.prefs.hinge_bend } else { &mut self.prefs.ball_bend };
                    let r = slider(ui, v, 5.0..=most(style), "°");
                    r.drag_stopped() || (r.changed() && !r.dragged())
                })
                .inner;
        }
        if style == Style::Hinge {
            c |= segmented(ui, "ways", &mut self.prefs.both_ways, &[(false, "One way"), (true, "Both ways")]);
            let there = matches!(&self.ready, Some(Ok(r)) if !r.plan.joints.is_empty());
            ui.add_enabled_ui(there, |ui| {
                ui.horizontal(|ui| {
                    if ui.button(format!("{}  Quarter turn", icon::ARROW_CLOCKWISE)).on_hover_text("Turns the hinge on the cut face").clicked() {
                        self.wish(std::f64::consts::FRAC_PI_2);
                    }
                    if !self.prefs.both_ways && ui.button(format!("{}  Other way", icon::ARROWS_LEFT_RIGHT)).on_hover_text("Bends to the opposite side").clicked() {
                        self.wish(std::f64::consts::PI);
                    }
                });
            });
        }
        let what = if style == Style::Hinge { "Put the fork on the other part" } else { "Put the socket in the other part" };
        c |= ui.checkbox(&mut self.swap, what).changed();
        CollapsingHeader::new("More joint settings").id_salt("more-moving").show(ui, |ui| {
            let (v, first, tip) = if style == Style::Hinge { (&mut self.prefs.pin, 2.0, "Width of the pin. A piece of wire or filament of that width works too.") } else { (&mut self.prefs.ball, 8.0, "Width of the ball") };
            let mut fit = *v <= 0.0;
            if segmented(ui, "moving-size", &mut fit, &[(true, "Size to fit"), (false, "One size")]) {
                *v = if fit { 0.0 } else { first };
                c = true;
            }
            if !fit {
                c |= row(ui, if style == Style::Hinge { "Pin" } else { "Ball" }, tip, |ui| number(ui, v, 1.0..=40.0, 0.1, "mm").changed());
            }
            c |= row(ui, "Play", if style == Style::Hinge { "Space around the ends of the pin" } else { "Space around the ball. Less if poses don't hold, more if it is too stiff." }, |ui| number(ui, &mut self.prefs.play, 0.0..=1.0, 0.01, "mm").changed());
            c |= row(ui, "Gap", "Space around what slides or is glued", |ui| number(ui, &mut self.prefs.gap, 0.0..=2.0, 0.01, "mm").changed());
            c |= row(ui, "Thinnest wall", "Left around every hole", |ui| number(ui, &mut self.prefs.wall, 0.4..=10.0, 0.05, "mm").changed());
        });
        if c {
            self.refresh_keys();
        }
    }

    /// What a planned joint will do, or what is wrong with it.
    fn moving_words(&self, p: &crate::model::Plan) -> (String, bool) {
        let n = p.pieces.parts.len();
        let good: Vec<usize> = (0..p.joints.len()).filter(|&i| p.joints[i].problem.is_none()).collect();
        let why = p.joints.iter().find_map(|j| j.problem).map(str::to_lowercase);
        if let Some(w) = why.as_ref().filter(|_| good.is_empty()) {
            return (format!("No joint fits: {w}."), false);
        }
        if good.is_empty() {
            return (format!("Press Cut to make {n} parts, without a joint."), false);
        }
        let hinge = p.settings.moving.style == Style::Hinge;
        let loose = match (good.len(), hinge) {
            (1, true) => "a loose pin".into(),
            (1, false) => "a loose ball".into(),
            (k, true) => format!("{k} loose pins"),
            (k, false) => format!("{k} loose balls"),
        };
        if let Some(w) = why {
            let bad = p.joints.len() - good.len();
            let some = if bad == 1 { "One spot gets".into() } else { format!("{bad} spots get") };
            return (format!("{some} no joint: {w}. Press Cut to make {n} parts and {loose}."), false);
        }
        let all = p.settings.moving.bend;
        let spent = p.reach.iter().map(|r| r.spent).fold(0.0, f64::max);
        if spent > DEAR {
            return (format!("Room to bend takes {:.0}% of a part. Bend it less, or cut where it is narrower.", spent * 100.0), false);
        }
        let reach: Vec<f64> = p.reach.iter().flat_map(|r| r.ways.iter().copied()).collect();
        let least = reach.iter().copied().fold(all, f64::min);
        let most = reach.iter().copied().fold(0.0, f64::max);
        let how = if p.settings.moving.style == Style::Turn {
            "It turns on the spot.".into()
        } else if reach.is_empty() || least >= all - 0.5 {
            match (hinge, p.settings.moving.both) {
                (true, false) => format!("It bends {all:.0}° one way."),
                (true, true) => format!("It bends {all:.0}° both ways."),
                _ => format!("It bends {all:.0}° every way."),
            }
        } else if most < 0.5 {
            "It can't bend: the parts run into each other.".into()
        } else if least < 0.5 {
            format!("It bends up to {most:.0}°, but not every way: the parts meet.")
        } else {
            format!("It bends {least:.0} to {most:.0}°, then the parts meet.")
        };
        (format!("{how} Press Cut to make {n} parts and {loose}."), most >= 0.5 || p.settings.moving.style == Style::Turn || reach.is_empty())
    }

    fn go(&mut self, ui: &mut Ui) {
        if self.tool == Tool::Joint && !self.parts.is_empty() && self.also.is_empty() {
            return self.joint_go(ui);
        }
        if self.tool == Tool::Color && !self.parts.is_empty() && self.also.is_empty() {
            return self.color_go(ui);
        }
        if self.tool == Tool::Flatten && !self.parts.is_empty() && self.also.is_empty() {
            return self.flat_go(ui);
        }
        let pal = theme::of(ui);
        // A whole part has no gaps: what looks like one is where it ends.
        let missed = self.paint.as_ref().filter(|_| self.tool != Tool::Part).map_or(0, |p| p.missed.1);
        // The cut worked before its seam was moved.
        let moved = self.blocked() && self.paint.as_ref().is_some_and(|p| p.moved());
        let (text, col) = if let Some(b) = self.busy {
            (format!("{b}…"), pal.muted)
        } else if self.parts.is_empty() {
            ("Open a model to begin.".into(), pal.muted)
        } else if let Some(two) = self.pair() {
            (self.cutter_words().filter(|_| self.cut_pair).unwrap_or_else(|| format!("Puts keys between {}.", crate::meet::names(two))), pal.good)
        } else if !self.also.is_empty() {
            ("Several parts are chosen. Combine them on the left, or click one to cut it.".into(), pal.muted)
        } else if self.tool == Tool::Printer {
            let n: usize = self.grid.iter().map(|g| g + 1).product();
            if n == 1 { ("It already fits. No cuts needed.".into(), pal.good) } else { (format!("Up to {n} blocks."), pal.muted) }
        } else if self.checking() {
            ("Checking the cut…".into(), pal.muted)
        } else {
            match &self.ready {
                _ if moved => ("No clean cut runs there. Move the seam back a little.".into(), pal.bad),
                _ if missed > 0 && self.blocked() => (format!("{} still unpainted, marked in red. Fill {}, then look again.", if missed == 1 { "One spot is".into() } else { format!("{missed} spots are") }, if missed == 1 { "it" } else { "them" }), pal.bad),
                Some(Err(e)) => (e.clone(), pal.bad),
                Some(Ok(r)) => {
                    let p = &r.plan;
                    let bad = p.joints.iter().filter(|j| j.problem.is_some()).count();
                    let good = p.joints.len() - bad;
                    let faces = p.pieces.faces.len();
                    let (bare, wrapped) = p.unkeyed();
                    let small = if p.joints.iter().any(|j| j.rail > 0.0) { "small " } else { "" };
                    let keys = format!("{good} {small}{}", if good == 1 { "key" } else { "keys" });
                    let n = p.pieces.parts.len();
                    if p.peel.is_some() {
                        ("Too thin to print, with no room to go deeper here. Paint the sides too, or take the whole part.".into(), pal.bad)
                    } else if let Some(t) = p.layer {
                        let t = if t < 0.1 { "less than 0.1".into() } else { format!("{t:.1}") };
                        (format!("This leaves a layer {t} mm thick, too thin to print. Move the cut a little."), pal.bad)
                    } else if p.fit == Fit::Stuck {
                        (if p.settings.way.is_some() { "That way it gets stuck where it is red. Turn the green arrow, or choose Best way.".into() } else { "In one piece this gets stuck at the red marks. Leave those spots unpainted, or cut it in two.".into() }, pal.bad)
                    } else if p.settings.kind == Kind::Moving && faces > 0 && p.sunk.is_none() {
                        let (t, good) = self.moving_words(p);
                        (t, if good { pal.good } else { pal.bad })
                    } else if let Some(t) = self.shape_words(p, good) {
                        (t, pal.good)
                    } else if let Some(w) = p.joints.iter().find_map(|j| j.problem) {
                        (format!("{bad} {} won't be made: {}.", if bad == 1 { "key" } else { "keys" }, w.to_lowercase()), pal.bad)
                    } else if let Some(d) = p.sunk {
                        let gaps = match p.filled {
                            0 => "",
                            1 => "The spot you missed comes along. ",
                            _ => "Spots you missed come along. ",
                        };
                        (format!("{gaps}Goes {d:.1} mm into the model, so it is solid. {n} parts{}.", if good > 0 { format!(", with {keys}") } else { String::new() }), pal.good)
                    } else if p.filled > 0 {
                        (format!("{} along. Press Cut to make {n} parts, with {keys}.", if p.filled == 1 { "One missed spot comes".into() } else { format!("{} missed spots come", p.filled) }), pal.good)
                    } else if p.fit == Fit::InTwo {
                        (format!("Two pieces, each off along its arrow, with {keys}. {n} parts in all."), pal.good)
                    } else if p.fit == Fit::BitStays {
                        (format!("One piece, off along the arrow, with {keys}. A small bit stays on the model so it won't get stuck."), pal.good)
                    } else if faces == 0 {
                        (format!("Not cut yet. The {n} parts are separate blocks that only touch, so they get no key."), pal.muted)
                    } else if p.settings.kind == Kind::None || self.keys_by_hand && good == 0 {
                        (format!("Not cut yet. Press Cut to make {n} parts, without keys."), pal.muted)
                    } else if good == 0 && wrapped > 0 {
                        (format!("Not cut yet. The {n} parts fit into each other, which lines them up without a key."), pal.good)
                    } else if good == 0 {
                        (format!("Not cut yet. Where the parts meet is too small even for a small key, so the {n} parts get none. Glue them there."), pal.muted)
                    } else if bare > 0 {
                        (format!("{n} parts, {keys}. {bare} {} too small for one.", if bare == 1 { "place where they meet is" } else { "places where they meet are" }), pal.muted)
                    } else {
                        (format!("{} Press Cut to make {n} parts, held in line by {keys}.", if !p.left.is_empty() { "What is red is too flat for a part and stays on." } else if p.stray { "Loose patches of paint are left out." } else { "Not cut yet." }), pal.good)
                    }
                }
                None => (
                    match self.tool {
                        Tool::Part if self.finding_parts() => "Finding the parts of this model…",
                        Tool::Part if self.prefs.whole => "Point at a part and click it.",
                        Tool::Part => "Click a narrow spot to cut across it.",
                        Tool::Paint => "Paint the area to cut off.",
                        Tool::Outline => "Click around the area to cut off.",
                        Tool::Slice => "Draw a line across the model.",
                        Tool::Shape => "Click where the shape should go in.",
                        _ => "Choose a part to cut.",
                    }
                    .into(),
                    pal.muted,
                ),
            }
        };
        // Always room for two lines, so the button stays put while the text changes.
        let two = vec2(ui.available_width(), 36.0);
        ui.allocate_ui_with_layout(two, Layout::bottom_up(Align::LEFT), |ui| {
            ui.set_min_size(two);
            ui.add(Label::new(RichText::new(text).color(col).size(13.0)).wrap());
        });
        if self.blocked() {
            // The way on where there is nothing worth cutting.
            if moved {
                if primary(ui, icon::ARROW_U_UP_LEFT, "Put the seam back", true).clicked() {
                    if let Some(p) = &mut self.paint {
                        p.unshift();
                    }
                    self.preview();
                }
            } else if missed > 0 {
                if primary(ui, icon::PAINT_BUCKET, &if missed == 1 { "Fill the gap".into() } else { format!("Fill {missed} gaps") }, true).clicked() {
                    self.fill_gaps();
                }
            } else if self.can_resize_part(true) {
                if primary(ui, icon::PLUS, "Bigger part", true).clicked() {
                    self.resize_part(true);
                }
            } else {
                self.whole_part_button(ui, true);
            }
        } else if self.paint_shown() && matches!(&self.ready, Some(Ok(r)) if r.plan.sunk.is_some()) {
            // It can be cut like this, but may not be what was meant.
            self.whole_part_button(ui, false);
        } else if let Some(two) = self.paint.as_ref().map(|p| p.two).filter(|_| self.paint_shown()) {
            let fit = self.ready.iter().flatten().map(|r| r.plan.fit).next();
            let offered = !two && matches!(fit, Some(Fit::Stuck | Fit::BitStays)) || two && fit.is_some();
            let (sign, what) = if two { (icon::ARROW_U_UP_LEFT, "Keep it in one piece") } else { (icon::SQUARE_SPLIT_HORIZONTAL, "Cut it in two pieces instead") };
            let b = Button::new(format!("{sign}  {what}")).corner_radius(9);
            if offered && ui.add_sized(vec2(ui.available_width(), 34.0), b).clicked() {
                if let Some(p) = &mut self.paint {
                    p.two = !two;
                    p.way = None;
                }
                self.preview();
            }
        }
        ui.horizontal(|ui| {
            let clear = Button::new(format!("{}  Clear", icon::X)).min_size(vec2(84.0, 42.0)).corner_radius(9);
            if ui.add_enabled(self.can_clear(), clear).on_hover_text("Start this cut over  (Esc)").clicked() {
                self.clear();
            }
            if self.pair().is_some() {
                if self.cut_pair {
                    if primary(ui, icon::SCISSORS, "Cut", self.busy.is_none()).clicked() {
                        self.cut_pair();
                    }
                } else if primary(ui, icon::PUZZLE_PIECE, "Key them together", self.busy.is_none()).clicked() {
                    self.key_pair();
                }
                return;
            }
            if primary(ui, icon::SCISSORS, "Cut", self.can_cut()).on_hover_text("Enter").clicked() {
                self.cut();
            }
        });
    }

    /// Takes the part the paint is on. Pointing at it shows that part first.
    fn whole_part_button(&mut self, ui: &mut Ui, only: bool) {
        if self.tool == Tool::Part {
            return;
        }
        let what = "Take the whole part instead";
        let b = if only { primary(ui, icon::HAND_POINTING, what, true) } else { ui.add_sized(vec2(ui.available_width(), 34.0), Button::new(format!("{}  {what}", icon::HAND_POINTING)).corner_radius(9)) };
        let b = b.on_hover_text(if self.finding_parts() { "Finding the parts of this model…" } else { "The model shows what this takes while you point here." });
        self.natural.asked = b.hovered();
        if b.clicked() {
            self.natural.asked = false;
            self.whole_part_instead();
        }
    }

    // ---- Over the 3D view

    fn view_bar(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = theme::of(ui);
        // The Color tool always shows them.
        let colored = self.any_color() && self.tool != Tool::Color;
        let more = if colored { 98.0 } else { 0.0 };
        let width = (830.0f32 + more).min(rect.width() - 20.0);
        let place = |ui: &mut Ui, up: f32| {
            let r = Rect::from_center_size(pos2(rect.center().x, rect.bottom() - 34.0 - up), vec2(width, 44.0));
            ui.painter().rect(r, 10.0, pal.panel.gamma_multiply(0.94), Stroke::new(1.0, pal.line), StrokeKind::Inside);
            UiBuilder::new().max_rect(r.shrink2(vec2(12.0, 6.0))).layout(Layout::left_to_right(Align::Center))
        };
        let wide = width > 760.0 + more;
        let b = place(ui, 0.0);
        ui.scope_builder(b, |ui| {
            // One more button leaves no room for these words in a narrow window.
            let words = wide || !colored;
            if words {
                ui.label("Together");
            }
            ui.spacing_mut().slider_width = (ui.available_width() - if wide { 604.0 + more } else if words { 312.0 } else { 325.0 }).max(40.0);
            let s = ui.add(Slider::new(&mut self.spread, 0.0..=1.0).show_value(false));
            self.peek |= s.changed();
            s.on_hover_text("Moves the pieces apart. The parts themselves don't change.");
            if words {
                ui.label("Apart");
            }
            ui.separator();
            let name = |i: &str, l: &str| if wide { format!("{i}  {l}") } else { i.to_string() };
            if theme::toggle(ui, &name(icon::CUBE_TRANSPARENT, "See through"), "See through", self.see_through, "Shows the keys inside the parts  (X)").clicked() {
                self.see_through ^= true;
            }
            if theme::toggle(ui, &name(icon::GRID_NINE, "Wireframe"), "Wireframe", self.wire, "Shows the triangles the model is made of  (W)").clicked() {
                self.wire ^= true;
            }
            if theme::toggle(ui, &name(icon::SQUARE_HALF, "Section"), "Section", self.section.is_some(), "Opens the model to look at a cross section  (C)").clicked() {
                self.toggle_section();
            }
            let tip = format!("Marks walls with less than {:.1} mm between their two sides, too thin to print {}  (T)", self.prefs.material().thinnest, if self.prefs.resin { "in resin" } else { "with your nozzle" });
            if theme::toggle(ui, &name(icon::ARROWS_IN_LINE_HORIZONTAL, "Thin spots"), "Thin spots", self.thin.on, &tip).clicked() {
                self.thin.on ^= true;
            }
            if colored && theme::toggle(ui, &name(icon::PALETTE, "Colors"), "Colors", self.colors, "Shows the model in its own colors").clicked() {
                self.colors ^= true;
            }
            ui.separator();
            if icon_button(ui, icon::CORNERS_OUT, "Show everything  (F)").clicked() {
                self.cam.frame(self.shown_box(), false);
            }
            if theme::toggle(ui, icon::PRINTER, "Build volume", self.prefs.show_bed, "Show the printer's build volume").clicked() {
                self.prefs.show_bed ^= true;
            }
        });
        if self.thin.on {
            let (text, bad) = self.thin_words();
            let b = place(ui, if self.section.is_some() { 104.0 } else { 52.0 });
            let (at, all) = self.thin_place();
            ui.scope_builder(b, |ui| {
                if all > 0 {
                    let words = match (at, all) {
                        (0, _) => "Show me".to_string(),
                        (_, 1) => "Show again".into(),
                        _ => format!("Next  ({at} of {all})"),
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(Button::new(words).min_size(vec2(96.0, 30.0))).on_hover_text("Takes the view to a thin wall, the largest first").clicked() {
                            self.show_thin();
                        }
                        ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(pal.bad)).on_hover_text(self.thin_help()));
                    });
                } else {
                    ui.centered_and_justified(|ui| ui.label(RichText::new(text).color(if bad { pal.bad } else { pal.text })));
                }
            });
        }
        let Some(mut s) = self.section else { return };
        let b = place(ui, 52.0);
        ui.scope_builder(b, |ui| {
            ui.label("Section");
            let mut axis = s.axis;
            ui.allocate_ui(vec2(132.0, 32.0), |ui| segmented(ui, "section", &mut axis, &[(0, "X"), (1, "Y"), (2, "Z")]));
            if axis != s.axis {
                // Open the side the person is looking at.
                s = self.section_on(axis, self.cam.back()[axis] < 0.0);
            }
            let all = self.shown_box();
            ui.spacing_mut().slider_width = (ui.available_width() - 146.0).max(40.0);
            let (lo, hi) = (all.min[s.axis], all.max[s.axis].max(all.min[s.axis] + 0.1));
            // Counted from the edge of the model. Showing a value rounds it, which isn't a move.
            let was = (s.at - lo).clamp(0.0, hi - lo);
            let mut at = was;
            ui.add(Slider::new(&mut at, 0.0..=hi - lo).max_decimals(1).suffix(" mm"));
            if (at - was).abs() > ROUNDING {
                s.at = lo + at;
            }
            if ui.button("Flip").on_hover_text("Look at the other half").clicked() {
                s.flip ^= true;
            }
        });
        self.section = Some(s);
    }

    fn welcome(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = theme::of(ui);
        let hovering = self.ctx.input(|i| !i.raw.hovered_files.is_empty());
        let r = Rect::from_center_size(rect.center(), vec2(400.0, 250.0));
        ui.painter().rect(r, 16.0, pal.panel, Stroke::new(if hovering { 2.5 } else { 1.0 }, if hovering { pal.accent } else { pal.line }), StrokeKind::Inside);
        ui.scope_builder(UiBuilder::new().max_rect(r.shrink(28.0)).layout(Layout::top_down(Align::Center)), |ui| {
            let (l, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
            logo(ui.painter(), l);
            ui.add_space(6.0);
            ui.label(bold(if hovering { "Drop it here" } else { "Cut a model into parts that fit together" }).size(17.0));
            ui.label(RichText::new("Drop an STL, OBJ, 3MF or GLB file here, or open one.").color(pal.muted));
            ui.add_space(8.0);
            ui.scope(|ui| {
                ui.set_max_width(200.0);
                if primary(ui, icon::FOLDER_OPEN, "Open model", self.busy.is_none()).clicked() {
                    self.open_dialog();
                }
            });
        });
    }

    fn messages(&mut self, ui: &mut Ui, rect: Rect) {
        let pal = theme::of(ui);
        let mut y = rect.top() + 14.0;
        let mut gone = None;
        let mut card = |ui: &mut Ui, text: &str, edge: Color32, spin: bool| {
            let font = FontId::proportional(13.0);
            let w = (rect.width() - 220.0).clamp(180.0, 460.0);
            let g = ui.painter().layout(text.into(), font, pal.text, w - 44.0);
            let size = vec2(g.size().x + 44.0, g.size().y + 18.0);
            let r = Rect::from_min_size(pos2(rect.left() + 14.0, y), size);
            ui.painter().rect(r, 9.0, pal.panel, Stroke::new(1.0, pal.line), StrokeKind::Inside);
            if spin {
                ui.put(Rect::from_center_size(r.left_center() + vec2(18.0, 0.0), vec2(16.0, 16.0)), Spinner::new().size(16.0).color(edge));
            } else {
                ui.painter().circle_filled(r.left_center() + vec2(18.0, 0.0), 4.0, edge);
            }
            ui.painter().galley(r.min + vec2(34.0, 9.0), g, pal.text);
            y = r.bottom() + 8.0;
            r
        };
        if let Some(b) = self.busy {
            card(ui, &format!("{b}…"), pal.accent, true);
        }
        for (i, n) in self.notes.iter().enumerate() {
            let r = card(ui, &n.text, if n.bad { pal.bad } else { pal.good }, false);
            let resp = ui.interact(r, ui.scope_id().with(("note", &n.text)), Sense::click());
            if resp.on_hover_text("Click to dismiss").clicked() {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            self.notes.remove(i);
        }
    }

    // ---- Dialogs

    fn dialogs(&mut self) {
        let ctx = self.ctx.clone();
        let mut close = false;
        let frame = |ctx: &Context| Frame::window(&ctx.global_style()).inner_margin(22);
        match self.dialog {
            Dialog::None => return,
            Dialog::Help => {
                let r = Modal::new(Id::unique("help")).frame(frame(&ctx)).show(&ctx, |ui| {
                    ui.set_width(800.0);
                    ui.label(bold("How it works").size(18.0));
                    for (n, t) in [
                        ("1", "Open a model. Holes and inside-out surfaces are repaired for you."),
                        ("2", "Choose how to cut. Part is the quickest: point at an arm or a head and click it."),
                        ("3", "Look at the keys. They are sized to fit, and red ones won't be made."),
                        ("4", "Press Cut, repeat for other parts, then Export parts."),
                        ("5", "Not quite right? Edit a joint shapes the cut and moves its keys. Both parts follow."),
                        ("6", "Cut too much? Ctrl+click the parts that belong together, then Combine into one."),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(bold(n).color(theme::of(ui).accent));
                            ui.label(t);
                        });
                    }
                    ui.add_space(6.0);
                    ui.label(bold("Mouse and keyboard").size(15.0));
                    let keys = [
                        ("Drag, or right-drag", "Turn the view round the spot under the pointer"),
                        ("Middle-drag, or Shift + right-drag", "Move the view"),
                        ("Wheel", "Zoom to the pointer"),
                        ("F", "Show everything"),
                        ("X", "See through the parts to the keys"),
                        ("W", "Show the triangles as a wireframe"),
                        ("C", "Show a cross section"),
                        ("T", "Mark walls too thin to print, and how thin they are"),
                        ("Ctrl+Z, Ctrl+Y", "Undo, redo"),
                        ("Ctrl+O, Ctrl+S", "Open, export"),
                        ("1 to 6, 7 and 8", "Choose a cutting tool, edit a joint, flatten the bottom"),
                        ("9", "Color the model for filament"),
                        ("0", "Cut a shape"),
                        ("Enter", "Cut or flatten"),
                        ("Esc", "Clear what is set up"),
                        ("[ and ]", "Smaller or bigger part, area or brush"),
                        ("Ctrl or Shift+click with Part", "Add a part, or take it out"),
                        ("E, or Shift while painting", "Erase instead of paint"),
                        ("+ and -", "Grow or shrink what is painted"),
                        ("Ctrl+click, Ctrl+J", "Choose more parts, combine them"),
                        ("Delete", "Remove the chosen parts, or the chosen key of a joint"),
                    ];
                    // Two columns, so the window fits on a small screen.
                    let (left, right) = keys.split_at(keys.len().div_ceil(2));
                    Grid::new("keys").num_columns(4).spacing(vec2(18.0, 5.0)).show(ui, |ui| {
                        for (n, l) in left.iter().enumerate() {
                            for (k, t) in [Some(l), right.get(n)].into_iter().flatten() {
                                ui.label(bold(*k).size(13.0));
                                ui.label(*t);
                            }
                            ui.end_row();
                        }
                    });
                    ui.add_space(8.0);
                    close = ui.with_layout(Layout::right_to_left(Align::Center), |ui| main_button(ui, "Got it")).inner;
                });
                close |= r.should_close();
            }
            Dialog::About => {
                let r = Modal::new(Id::unique("about")).frame(frame(&ctx)).show(&ctx, |ui| {
                    ui.set_width(430.0);
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
                        logo(ui.painter(), r);
                        ui.vertical(|ui| {
                            ui.label(bold("Keymaster").size(18.0));
                            hint(ui, &format!("Version {VERSION}. Your models never leave this computer."));
                        });
                    });
                    ui.separator();
                    ui.label(bold("App updates").size(15.0));
                    self.update_card(ui, true);
                    ui.checkbox(&mut self.prefs.check_updates, "Look for updates while Keymaster is open");
                    hint(ui, "Nothing is downloaded or installed until you say so.");
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.hyperlink_to("Release history", format!("{SITE}/releases"));
                        ui.hyperlink_to("Licenses of included software", format!("{SITE}/blob/main/docs/THIRD_PARTY.md"));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| close |= main_button(ui, "Close"));
                    });
                });
                close |= r.should_close();
            }
            Dialog::Trial => close = self.trial_dialog(&ctx, frame(&ctx)),
            Dialog::Install => {
                let update::State::Ready(u, _) = self.update.clone() else {
                    self.dialog = Dialog::None;
                    return;
                };
                let r = Modal::new(Id::unique("install")).frame(frame(&ctx)).show(&ctx, |ui| {
                    let pal = theme::of(ui);
                    ui.set_width(460.0);
                    ui.label(bold(format!("Install Keymaster {}?", u.version)).size(18.0));
                    hint(ui, "Review the update before restarting.");
                    ScrollArea::vertical().max_height(220.0).show(ui, |ui| {
                        Frame::new().fill(pal.card).corner_radius(8).inner_margin(12).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(bold("What's new"));
                            ui.label(&u.notes);
                        });
                    });
                    for t in ["Keymaster closes, installs the checked update and opens again.", "Your settings are kept.", "The previous version is kept until the new one has started."] {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(icon::CHECK).color(pal.good));
                            ui.label(t);
                        });
                    }
                    if !self.saved {
                        ui.label(RichText::new("You have parts that aren't exported. Export them first, or they will be lost.").color(pal.bad));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if main_button(ui, "Install and restart") {
                            match update::install(&self.update) {
                                Ok(()) => {
                                    self.leaving = true;
                                    self.ctx.send_viewport_cmd(ViewportCommand::Close);
                                }
                                Err(e) => self.say(e, true),
                            }
                            close = true;
                        }
                        close |= ui.button("Cancel").clicked();
                    });
                });
                close |= r.should_close();
            }
            Dialog::Quit => {
                let r = Modal::new(Id::unique("quit")).frame(frame(&ctx)).show(&ctx, |ui| {
                    ui.set_width(400.0);
                    ui.label(bold("Export your parts first?").size(18.0));
                    ui.label("The cut parts aren't saved to a file yet. Closing now loses them.");
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if main_button(ui, "Export parts") {
                            self.leaving = true;
                            close = true;
                            self.export(self.parts.clone());
                        }
                        if ui.button("Close without exporting").clicked() {
                            self.leaving = true;
                            self.ctx.send_viewport_cmd(ViewportCommand::Close);
                        }
                        close |= ui.button("Cancel").clicked();
                    });
                });
                close |= r.should_close();
            }
        }
        if close {
            self.dialog = Dialog::None;
        }
    }

    fn update_notice(&mut self) {
        let show = match &self.update {
            update::State::Available(u) => u.version != self.prefs.skip_version,
            update::State::Downloading(..) | update::State::Ready(..) => true,
            _ => false,
        };
        if !show || self.dialog != Dialog::None || self.busy.is_some() {
            return;
        }
        let ctx = self.ctx.clone();
        let pal = theme::palette(self.dark);
        Area::new(Id::unique("update")).anchor(Align2::RIGHT_BOTTOM, vec2(-332.0, -72.0)).show(&ctx, |ui| {
            Frame::window(&ctx.global_style()).inner_margin(16).show(ui, |ui| {
                ui.set_width(340.0);
                let top = ui.max_rect().left_top() - vec2(4.0, 10.0);
                ui.painter().rect_filled(Rect::from_min_size(top, vec2(348.0, 3.0)), 2.0, pal.accent);
                self.update_card(ui, false);
            });
        });
    }

    fn update_card(&mut self, ui: &mut Ui, settings: bool) {
        use update::State::*;
        let pal = theme::of(ui);
        let (title, col) = match &self.update {
            Idle => ("Not checked yet", pal.muted),
            Checking => ("Checking for updates", pal.muted),
            Current => ("You are up to date", pal.good),
            Available(_) => ("Update available", pal.accent),
            Downloading(..) => ("Downloading update", pal.accent),
            Ready(..) => ("Ready to install", pal.good),
            Failed(_) => ("Update needs attention", pal.bad),
        };
        ui.horizontal(|ui| {
            ui.label(RichText::new(icon::ARROW_CIRCLE_UP).size(24.0).color(col));
            ui.label(bold(title).size(15.0));
        });
        let tag = |ui: &mut Ui, t: &str, new: bool| {
            Frame::new().stroke(Stroke::new(1.0, pal.line)).fill(if new { pal.soft } else { pal.card }).corner_radius(5).inner_margin(Margin::symmetric(7, 2)).show(ui, |ui| ui.label(RichText::new(t).small()));
        };
        match self.update.clone() {
            Available(u) => {
                ui.horizontal(|ui| {
                    tag(ui, VERSION, false);
                    ui.label(icon::ARROW_RIGHT);
                    tag(ui, &u.version, true);
                    ui.label(RichText::new(format!("{:.1} MB", u.size as f64 / 1e6)).small().color(pal.muted));
                });
                if settings {
                    ScrollArea::vertical().max_height(140.0).show(ui, |ui| ui.label(&u.notes));
                }
                ui.horizontal(|ui| {
                    if main_button(ui, "Download update") {
                        let (tx, ctx) = self.sender();
                        self.update = Downloading(u.clone(), 0);
                        update::download(u.clone(), tx, ctx);
                    }
                    if !settings && ui.button("Later").clicked() {
                        self.prefs.skip_version = u.version.clone();
                    }
                });
            }
            Downloading(u, n) => {
                let f = n as f32 / u.size.max(1) as f32;
                ui.label(format!("{:.1} MB of {:.1} MB", n as f64 / 1e6, u.size as f64 / 1e6));
                ui.add(ProgressBar::new(f).show_percentage().fill(pal.accent));
            }
            Ready(..) => {
                hint(ui, "Checked against the release's SHA-256 digest and signature.");
                if main_button(ui, "Review and restart") {
                    self.dialog = Dialog::Install;
                }
            }
            Failed(e) => {
                ui.label(e);
                if ui.button("Try again").clicked() {
                    self.update = Idle;
                    self.check_updates();
                }
            }
            s => {
                hint(ui, &format!("Installed: {VERSION}"));
                if !matches!(s, Checking) && ui.button("Check for updates").clicked() {
                    self.check_updates();
                }
            }
        }
    }
}

pub fn main_button(ui: &mut Ui, t: &str) -> bool {
    let p = theme::of(ui);
    ui.add(Button::new(bold(t).color(p.on_accent)).fill(p.accent)).clicked()
}

fn format_name(f: Format) -> &'static str {
    match f {
        Format::ThreeMf => "3MF, ready to slice",
        Format::Together => "3MF, put together",
        Format::Stl => "STL files",
        Format::Zip => "STLs in a ZIP",
    }
}

fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    o
}

/// The app's mark: a block lifted off the one its peg fits into.
pub fn logo(p: &Painter, r: Rect) {
    let u = r.width() / 32.0;
    let at = |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(r.min + vec2(x, y) * u, vec2(w, h) * u);
    p.rect_filled(r, 7.0 * u, Color32::from_rgb(20, 24, 33));
    let amber = Color32::from_rgb(245, 183, 40);
    let pale = Color32::from_rgb(230, 235, 245);
    p.rect_filled(at(7.0, 6.0, 18.0, 7.0), 1.6 * u, amber);
    p.rect_filled(at(13.0, 11.5, 6.0, 6.0), 1.0 * u, amber);
    p.rect_filled(at(7.0, 16.0, 4.6, 10.0), 1.4 * u, pale);
    p.rect_filled(at(20.4, 16.0, 4.6, 10.0), 1.4 * u, pale);
    p.rect_filled(at(7.0, 20.0, 18.0, 6.0), 1.6 * u, pale);
}
