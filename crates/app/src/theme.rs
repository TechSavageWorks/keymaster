//! Colors, fonts and the few custom widgets every panel is built from.

use eframe::egui::*;
use std::sync::Arc;

pub struct Palette {
    pub bg: Color32,
    pub panel: Color32,
    pub card: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub soft: Color32,
    pub good: Color32,
    pub bad: Color32,
    /// Keys that a cut will get.
    pub key: Color32,
    /// Taking paint away.
    pub erase: Color32,
    pub sky: [Color32; 2],
    pub grid: Color32,
}

const DARK: Palette = Palette {
    bg: Color32::from_rgb(20, 22, 27),
    panel: Color32::from_rgb(27, 30, 36),
    card: Color32::from_rgb(37, 41, 49),
    hover: Color32::from_rgb(48, 53, 63),
    line: Color32::from_rgb(54, 59, 70),
    text: Color32::from_rgb(236, 238, 242),
    muted: Color32::from_rgb(158, 166, 180),
    accent: Color32::from_rgb(245, 183, 40),
    on_accent: Color32::from_rgb(32, 24, 4),
    soft: Color32::from_rgb(66, 55, 28),
    good: Color32::from_rgb(94, 205, 140),
    bad: Color32::from_rgb(255, 130, 116),
    key: Color32::from_rgb(190, 120, 255),
    erase: Color32::from_rgb(255, 92, 122),
    sky: [Color32::from_rgb(52, 58, 69), Color32::from_rgb(24, 26, 32)],
    grid: Color32::from_rgb(92, 100, 116),
};

const LIGHT: Palette = Palette {
    bg: Color32::from_rgb(238, 240, 243),
    panel: Color32::from_rgb(250, 250, 252),
    card: Color32::from_rgb(238, 240, 244),
    hover: Color32::from_rgb(226, 229, 235),
    line: Color32::from_rgb(214, 218, 226),
    text: Color32::from_rgb(28, 31, 38),
    muted: Color32::from_rgb(92, 100, 114),
    accent: Color32::from_rgb(242, 176, 26),
    on_accent: Color32::from_rgb(32, 24, 4),
    soft: Color32::from_rgb(253, 236, 194),
    good: Color32::from_rgb(20, 122, 66),
    bad: Color32::from_rgb(190, 48, 34),
    key: Color32::from_rgb(142, 62, 230),
    erase: Color32::from_rgb(222, 40, 84),
    sky: [Color32::from_rgb(226, 231, 239), Color32::from_rgb(190, 197, 209)],
    grid: Color32::from_rgb(140, 148, 164),
};

/// Colors for parts, told apart easily next to each other.
pub const PARTS: [Color32; 8] = [
    Color32::from_rgb(205, 198, 184),
    Color32::from_rgb(108, 163, 214),
    Color32::from_rgb(224, 138, 105),
    Color32::from_rgb(126, 190, 142),
    Color32::from_rgb(180, 146, 212),
    Color32::from_rgb(226, 190, 104),
    Color32::from_rgb(98, 186, 188),
    Color32::from_rgb(216, 132, 164),
];

pub fn palette(dark: bool) -> &'static Palette {
    if dark { &DARK } else { &LIGHT }
}

pub fn of(ui: &Ui) -> &'static Palette {
    palette(ui.visuals().dark_mode)
}

pub fn install(ctx: &Context) {
    let mut f = FontDefinitions::default();
    f.font_data.insert("inter".into(), Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-Regular.otf"))));
    f.font_data.insert("inter-bold".into(), Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Inter-SemiBold.otf"))));
    f.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "inter".into());
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    let mut bold = f.families[&FontFamily::Proportional].clone();
    bold.insert(0, "inter-bold".into());
    f.families.insert(FontFamily::Name("bold".into()), bold);
    ctx.set_fonts(f);

    for (theme, p) in [(Theme::Dark, &DARK), (Theme::Light, &LIGHT)] {
        ctx.style_mut_of(theme, |s| {
            use FontFamily::Proportional;
            s.text_styles = [
                (TextStyle::Heading, FontId::new(17.0, FontFamily::Name("bold".into()))),
                (TextStyle::Body, FontId::new(13.5, Proportional)),
                (TextStyle::Button, FontId::new(13.5, Proportional)),
                (TextStyle::Small, FontId::new(12.0, Proportional)),
                (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
            ]
            .into();
            s.spacing.item_spacing = vec2(8.0, 8.0);
            s.spacing.button_padding = vec2(10.0, 6.0);
            s.spacing.interact_size = vec2(36.0, 28.0);
            s.spacing.slider_width = 150.0;
            s.spacing.combo_width = 60.0;
            let v = &mut s.visuals;
            v.panel_fill = p.panel;
            v.window_fill = p.panel;
            v.window_stroke = Stroke::new(1.0, p.line);
            v.window_corner_radius = 12.into();
            v.menu_corner_radius = 8.into();
            v.extreme_bg_color = p.bg;
            v.faint_bg_color = p.card;
            v.override_text_color = Some(p.text);
            v.weak_text_color = Some(p.muted);
            v.hyperlink_color = if theme == Theme::Dark { p.accent } else { Color32::from_rgb(134, 88, 0) };
            v.selection.bg_fill = p.accent.gamma_multiply(0.45);
            v.selection.stroke = Stroke::new(1.0, p.text);
            v.slider_trailing_fill = true;
            let w = &mut v.widgets;
            for (w, fill, edge) in [
                (&mut w.noninteractive, p.panel, p.line),
                (&mut w.inactive, p.card, Color32::TRANSPARENT),
                (&mut w.hovered, p.hover, p.line),
                (&mut w.active, p.hover, p.accent),
                (&mut w.open, p.hover, p.line),
            ] {
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = Stroke::new(1.0, edge);
                w.fg_stroke = Stroke::new(1.2, p.text);
                w.corner_radius = 7.into();
                w.expansion = 0.0;
            }
            w.inactive.bg_fill = p.hover;
        });
    }
}

pub fn bold(t: impl Into<String>) -> RichText {
    RichText::new(t).family(FontFamily::Name("bold".into()))
}

/// Small explanatory text under a control.
pub fn hint(ui: &mut Ui, t: &str) {
    let c = of(ui).muted;
    ui.add(Label::new(RichText::new(t).small().color(c)).wrap());
}

pub fn heading(ui: &mut Ui, t: &str) {
    ui.add_space(4.0);
    ui.label(bold(t).size(14.0));
}

/// One-of-a-few choice as joined buttons filling the row.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, id: &str, value: &mut T, options: &[(T, &str)]) -> bool {
    segmented_in(ui, id, value, options, of(ui).accent)
}

/// The same, with another color round the choice that is on.
pub fn segmented_in<T: PartialEq + Copy>(ui: &mut Ui, id: &str, value: &mut T, options: &[(T, &str)], col: Color32) -> bool {
    let p = of(ui);
    let mut changed = false;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::hover());
    ui.painter().rect_filled(rect, 8.0, p.bg);
    let w = rect.width() / options.len() as f32;
    // All the same width, unless a name would touch the edge: then each gets the same room beside it.
    let bold = FontId::new(13.0, FontFamily::Name("bold".into()));
    let names: Vec<f32> = options.iter().map(|o| ui.painter().layout_no_wrap(o.1.into(), bold.clone(), p.text).size().x).collect();
    let beside = (rect.width() - names.iter().sum::<f32>()) / options.len() as f32;
    let tight = options.len() > 4 && names.iter().any(|n| *n + 18.0 > w);
    let mut left = rect.min.x;
    for (i, (v, label)) in options.iter().enumerate() {
        let w = if tight { names[i] + beside } else { w };
        let r = Rect::from_min_size(pos2(left, rect.min.y), vec2(w, rect.height())).shrink(3.0);
        left += w;
        let resp = ui.interact(r, ui.scope_id().with((id, i)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
        let on = *value == *v;
        resp.widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, *label));
        if on {
            ui.painter().rect_filled(r, 6.0, p.panel.lerp_to_gamma(col, 0.22));
            ui.painter().rect_stroke(r, 6.0, Stroke::new(1.0, col), StrokeKind::Inside);
        } else if resp.hovered() {
            ui.painter().rect_filled(r, 6.0, p.hover);
        }
        focus_ring(ui, &resp, r);
        let font = if on { FontId::new(13.0, FontFamily::Name("bold".into())) } else { FontId::proportional(13.0) };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, label, font, if on { p.text } else { p.muted });
        if resp.clicked() && !on {
            *value = *v;
            changed = true;
        }
    }
    changed
}

fn focus_ring(ui: &Ui, r: &Response, rect: Rect) {
    if r.has_focus() {
        ui.painter().rect_stroke(rect.expand(1.5), 8.0, Stroke::new(1.5, of(ui).accent), StrokeKind::Outside);
    }
}

/// Square tool button: icon over a short name.
pub fn tool(ui: &mut Ui, icon: &str, label: &str, on: bool, w: f32) -> Response {
    let p = of(ui);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 56.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, label));
    let (fill, text) = if on {
        (p.accent, p.on_accent)
    } else if resp.hovered() {
        (p.hover, p.text)
    } else {
        (p.card, p.text)
    };
    ui.painter().rect_filled(r, 9.0, fill);
    focus_ring(ui, &resp, r);
    ui.painter().text(r.center() - vec2(0.0, 9.0), Align2::CENTER_CENTER, icon, FontId::proportional(20.0), text);
    ui.painter().text(r.center() + vec2(0.0, 15.0), Align2::CENTER_CENTER, label, FontId::proportional(12.0), text);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// The one main action.
pub fn primary(ui: &mut Ui, icon: &str, label: &str, enabled: bool) -> Response {
    let p = of(ui);
    ui.add_enabled_ui(enabled, |ui| {
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 42.0), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
        let fill = if !enabled {
            p.card
        } else if resp.hovered() {
            p.accent.lerp_to_gamma(Color32::WHITE, 0.18)
        } else {
            p.accent
        };
        ui.painter().rect_filled(r, 9.0, fill);
        focus_ring(ui, &resp, r);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            format!("{icon}  {label}"),
            FontId::new(15.0, FontFamily::Name("bold".into())),
            if enabled { p.on_accent } else { p.muted },
        );
        resp.on_hover_cursor(CursorIcon::PointingHand)
    })
    .inner
}

pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str) -> Response {
    let r = ui.add(Button::new(RichText::new(icon).size(17.0)).frame_when_inactive(false).min_size(vec2(32.0, 30.0)));
    r.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), tip));
    r.on_hover_text(tip)
}

/// A button that stays pressed. `name` is what a screen reader says.
pub fn toggle(ui: &mut Ui, text: &str, name: &str, on: bool, tip: &str) -> Response {
    let p = of(ui);
    let mut b = Button::new(text).min_size(vec2(32.0, 30.0));
    if on {
        b = b.fill(p.soft).stroke(Stroke::new(1.0, p.accent));
    } else {
        b = b.frame_when_inactive(false);
    }
    let r = ui.add(b);
    r.widget_info(|| WidgetInfo::selected(Role::Button, ui.is_enabled(), on, name));
    r.on_hover_text(tip)
}

/// Label on the left, control on the right.
pub fn row<R>(ui: &mut Ui, label: &str, tip: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        ui.set_min_height(28.0);
        let l = ui.add(Label::new(label).selectable(false));
        if !tip.is_empty() {
            l.on_hover_text(tip);
        }
        ui.with_layout(Layout::right_to_left(Align::Center), add).inner
    })
    .inner
}

pub fn number(ui: &mut Ui, v: &mut f64, range: std::ops::RangeInclusive<f64>, step: f64, unit: &str) -> Response {
    let d = if step < 0.1 { 2 } else { 1 };
    ui.add_sized(
        vec2(86.0, 28.0),
        DragValue::new(v).range(range).speed(step).max_decimals(d).suffix(format!(" {unit}")),
    )
}

pub fn slider(ui: &mut Ui, v: &mut f64, range: std::ops::RangeInclusive<f64>, unit: &str) -> Response {
    ui.spacing_mut().slider_width = (ui.available_width() - 94.0).max(60.0);
    ui.add(Slider::new(v, range).max_decimals(1).suffix(unit.to_string()))
}
