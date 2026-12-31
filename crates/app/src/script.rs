//! Runs steps from a text file, for screenshots and for checking a build on a machine nobody
//! is sitting at: `Keymaster.exe model.stl --script steps.txt`. One step per line.

use crate::app::{App, Dialog, Tool};
use crate::model::Format;
use eframe::egui::{ColorImage, ScreenshotCallback, ViewportCommand};
use keymaster_core::glam::DVec3;
use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};

pub struct Script {
    steps: VecDeque<String>,
    log: Option<std::fs::File>,
    frames: u32,
    /// Frames to wait between steps.
    settle: u32,
    since: std::time::Instant,
    shot: Option<String>,
    taken: Arc<Mutex<Option<Arc<ColorImage>>>>,
    mouse: eframe::egui::Pos2,
}

impl Script {
    pub fn read(p: &Path) -> Script {
        let text = std::fs::read_to_string(p).unwrap_or_default();
        Script {
            steps: text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(String::from).collect(),
            log: std::fs::File::create(p.with_extension("log")).ok(),
            frames: 0,
            settle: 8,
            since: std::time::Instant::now(),
            shot: None,
            taken: Arc::default(),
            mouse: Default::default(),
        }
    }
    fn note(&mut self, t: &str) {
        println!("{t}");
        if let Some(f) = &mut self.log {
            let _ = writeln!(f, "{t}");
            let _ = f.sync_all();
        }
    }
}

pub fn step(a: &mut App) {
    let Some(mut s) = a.script.take() else { return };
    // Without a graphics card a click takes as long as its frames do.
    a.ctx.options_mut(|o| o.input_options.max_click_duration = 60.0);
    a.ctx.request_repaint();
    let shot = s.taken.lock().ok().and_then(|mut t| t.take());
    if let (Some(to), Some(img)) = (s.shot.clone(), shot) {
        s.shot = None;
        let raw: Vec<u8> = img.pixels().iter().flat_map(|p| [p.r(), p.g(), p.b()]).collect();
        let r = image::save_buffer(&to, &raw, img.resolution()[0] as u32, img.resolution()[1] as u32, image::ColorType::Rgb8);
        s.note(&format!("shot {to} {r:?}"));
    }
    s.frames += 1;
    // Let work finish and the picture settle between steps.
    let settled = a.busy.is_none() && !a.finding_parts() && !a.finding_thin() && !a.reading_folds() && !a.checking() && !a.joint_pending() && !a.finding_joints() && !a.flat_pending() && !a.paint.as_ref().is_some_and(|p| p.looking) && s.shot.is_none() && s.frames > s.settle;
    if settled {
        s.frames = 0;
        if let Some(l) = s.steps.pop_front() {
            for n in std::mem::take(&mut a.notes) {
                s.note(&format!("  message: {}", n.text));
            }
            let at = s.since.elapsed().as_secs();
            s.note(&format!("> {l}   [checks so far: {}, {at} s]", a.checks()));
            run(a, &mut s, &l);
        }
    }
    a.script = Some(s);
}

fn run(a: &mut App, s: &mut Script, line: &str) {
    let w: Vec<&str> = line.split_whitespace().collect();
    let n = |i: usize| w.get(i).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0);
    let v = |i: usize| DVec3::new(n(i), n(i + 1), n(i + 2));
    let rest = line.split_once(' ').map_or("", |x| x.1).to_string();
    match w[0] {
        "tool" => a.use_tool(match w[1] {
            "part" => Tool::Part,
            "slice" => Tool::Slice,
            "paint" => Tool::Paint,
            "outline" => Tool::Outline,
            "printer" => Tool::Printer,
            "joint" => Tool::Joint,
            "color" => Tool::Color,
            "flatten" => Tool::Flatten,
            "shape" => Tool::Shape,
            _ => Tool::Plane,
        }),
        // Rays: from a point, along a direction, in model space.
        "limb" => a.across_limb(v(1), v(4)),
        "part" => a.take_part(v(1), v(4)),
        "part-too" => a.take_part_too(v(1), v(4)),
        "bigger" => a.resize_part(true),
        "smaller" => a.resize_part(false),
        // Where the pointer would be, in points.
        "point" if w.len() == 3 => a.pointer = Some(eframe::egui::pos2(n(1) as f32, n(2) as f32)),
        "whole" => a.whole_part_instead(),
        "area-size" => {
            a.prefs.brush = crate::app::BrushKind::Fill;
            a.prefs.area_size = n(1);
        }
        "anywhere" => a.prefs.whole = n(1) == 0.0,
        "resin" => {
            a.prefs.suit(n(1) > 0.0);
            a.refresh_keys();
        }
        "dab" => {
            a.folds.done.clear();
            a.dab(v(1), v(4), false)
        },
        // The next touch of a stroke.
        "drag" => a.dab(v(1), v(4), false),
        "stroke" => a.begin_paint(),
        // One touch of a stroke with the pointer at this place, in points.
        "touch" => {
            let (o, d) = a.cam.ray(a.view, eframe::egui::pos2(n(1) as f32, n(2) as f32));
            a.dab(o, d, false);
        }
        "fill-size" => a.prefs.fill_size = n(1),
        // The end of a stroke.
        "lift" => {
            a.look_over(true);
            a.preview();
        }
        "fill-gaps" => a.fill_gaps(),
        "grow" => a.grow_paint(n(1) >= 0.0),
        "clear" => a.clear(),
        "painted" => {
            let t = a.paint.as_ref().map_or("nothing painted".into(), |p| format!("{} painted, {} spots missed", p.mask.iter().filter(|m| **m).count(), p.missed.1));
            s.note(&format!("  {t}"));
            if let Some(w) = a.paint.as_ref().and_then(|p| p.way.as_ref()) {
                s.note(&format!("  {} caught going {:.2}", w.caught.len(), w.d));
            }
            if let Some(Ok(r)) = &a.ready {
                s.note(&format!("  {:?}, {} parts, layer {:?}, {} left, {:.1} mm3 stays, {} off the paint", r.plan.fit, r.plan.pieces.parts.len(), r.plan.layer, r.plan.left.len(), r.plan.stays.as_ref().map_or(0.0, |m| m.volume()), r.plan.edge.len()));
            }
        }
        "some-paint" => {
            let any = a.paint.as_ref().is_some_and(|p| p.any());
            s.note(if any { "  something is painted" } else { "  Err(nothing is painted)" });
        }
        // The kind of brush, by its place in the row.
        "brush-kind" => {
            use crate::app::BrushKind::*;
            a.prefs.brush = [Surface, Ball, Fill, Box, Lasso][(n(1) as usize).min(4)];
        }
        // Corners of a box in points, then 1 to take what is behind as well.
        "box" => {
            use eframe::egui::{pos2, Rect};
            let r = Rect::from_two_pos(pos2(n(1) as f32, n(2) as f32), pos2(n(3) as f32, n(4) as f32));
            a.prefs.behind = n(5) > 0.0;
            a.paint_frame(a.view, vec![r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom()], false);
        }
        "smooth" => {
            a.prefs.smooth = n(1);
            a.preview();
        }
        // Moves the seam of what is painted, mm.
        "shift" => {
            if let Some(p) = &mut a.paint {
                p.shift = n(1);
            }
            a.preview();
        }
        // The button that lets the line be dragged with any tool, and how much of it follows.
        "drag-seam" => a.tugging = n(1) > 0.0,
        "follow" => a.prefs.follow = n(1),
        // Moves the pointer to a spot on the line that can be seen, as a share of the way round.
        "on-seam" => {
            if let Some(p) = a.seam_spot(n(1)) {
                a.feed.0.push(eframe::egui::Event::PointerMoved(p));
                s.mouse = p;
            } else {
                s.note("  Err(no line to drag)");
            }
        }
        // Moves the pointer by so many points.
        "mouse-by" => {
            s.mouse += eframe::egui::vec2(n(1) as f32, n(2) as f32);
            a.feed.0.push(eframe::egui::Event::PointerMoved(s.mouse));
        }
        "pulls" => {
            let t = a.paint.as_ref().map_or("none".into(), |p| p.pulls.iter().map(|p| format!("{:.2} mm, {:.1} follow", p.by, p.reach)).collect::<Vec<_>>().join("; "));
            s.note(&format!("  pulls: {t}"));
        }
        "plug" => {
            (a.prefs.plug_height, a.prefs.plug_lean, a.prefs.plug_share) = (n(1), n(2), n(3));
            a.refresh_keys();
        }
        "sturdy" => {
            a.prefs.sturdy = n(1) > 0.0;
            // Any more than 1 is the depth in hundredths of a millimeter.
            a.prefs.pocket = if n(1) > 1.0 { n(1) / 100.0 } else { 0.0 };
            a.preview();
        }
        "two" => {
            if let Some(p) = &mut a.paint {
                p.two = n(1) > 0.0;
            }
            a.preview();
        }
        "way" => a.set_way((w.len() > 3).then(|| v(1))),
        "slide" => {
            a.prefs.slide = n(1) > 0.0;
            a.preview();
        }
        "preview" => a.preview(),
        "point" => a.outline_click(v(1), v(4), false),
        "close" => a.outline_click(DVec3::ZERO, DVec3::X, true),
        "plane" => {
            a.plane = Some((v(1), v(4).normalize()));
            a.only.clear();
            a.preview();
        }
        "brush" => a.prefs.brush_size = n(1),
        "kind" => {
            a.prefs.kind = n(1) as u8;
            a.refresh_keys();
        }
        // ball, hinge or turn, then how far it bends.
        "moving" => {
            a.prefs.kind = 4;
            a.prefs.move_style = match w[1] {
                "hinge" => 1,
                "turn" => 2,
                _ => 0,
            };
            if w.len() > 2 {
                *(if w[1] == "hinge" { &mut a.prefs.hinge_bend } else { &mut a.prefs.ball_bend }) = n(2);
            }
            a.refresh_keys();
        }
        "shape" => {
            a.prefs.shape = n(1) as u8;
            a.refresh_keys();
        }
        "own" => a.load_own_shape(rest.into()),
        "largest" => {
            a.prefs.largest = n(1);
            a.refresh_keys();
        }
        "bed" => {
            a.prefs.printer = usize::MAX;
            a.prefs.bed = v(1).to_array();
            a.count_grid();
        }
        "cut" => {
            if a.can_cut() {
                a.cut()
            } else {
                let why = match &a.ready {
                    Some(Err(e)) => e.clone(),
                    Some(Ok(r)) => match r.plan.peel {
                        Some(thick) => format!("only a skin {thick:.2} mm thick comes off"),
                        None => "still being checked".into(),
                    },
                    None => "nothing set up".into(),
                };
                s.note(&format!("  cannot cut: {why}"));
            }
        }
        "undo" => a.undo(),
        "redo" => a.redo(),
        "select" => {
            let id = a.parts.get(n(1) as usize).map(|p| p.id);
            a.select(id);
        }
        "hide" => a.parts.iter_mut().enumerate().filter(|p| p.0 == n(1) as usize).for_each(|p| p.1.visible = false),
        "name" => {
            let i = a.parts.iter().position(|p| Some(p.id) == a.selected);
            i.into_iter().for_each(|i| a.parts[i].name = rest.clone());
        }
        "spread" => {
            a.spread = n(1);
            a.peek = true;
        }
        // A planned cut must not look made yet.
        "still-whole" => {
            let whole = matches!(a.ready, Some(Ok(_))) && !a.pulled();
            s.note(if whole { "  still whole" } else { "  Err(no planned cut, or shown apart)" });
        }
        // Like pressing the mouse there, in points.
        "click" | "shift-click" => {
            a.pointer = Some(eframe::egui::pos2(n(1) as f32, n(2) as f32));
            a.press = Some(w[0] == "shift-click");
        }
        // A real mouse: `mouse x y` moves it, `press` and `release` are its left button. `hold`
        // names the keys held down: shift, ctrl, alt or nothing.
        "mouse" => {
            let p = eframe::egui::pos2(n(1) as f32, n(2) as f32);
            a.feed.0.push(eframe::egui::Event::PointerMoved(p));
            s.mouse = p;
        }
        // The same as a share of the 3D view, since the window can't be as large on every screen.
        "mouse-in" => {
            let p = a.view.lerp_inside(eframe::egui::vec2(n(1) as f32, n(2) as f32));
            a.feed.0.push(eframe::egui::Event::PointerMoved(p));
            s.mouse = p;
        }
        // Moves the pointer to a planned key, and so many points beside it.
        "on-key" => {
            if let Some(p) = a.key_dots(a.view).get(n(1) as usize) {
                s.mouse = *p + eframe::egui::vec2(n(2) as f32, n(3) as f32);
                a.feed.0.push(eframe::egui::Event::PointerMoved(s.mouse));
            }
        }
        "window" => a.ctx.send_viewport_cmd(ViewportCommand::InnerSize(eframe::egui::vec2(n(1) as f32, n(2) as f32))),
        "press" | "release" => a.feed.0.push(eframe::egui::Event::PointerButton {
            pos: s.mouse,
            button: eframe::egui::PointerButton::Primary,
            pressed: w[0] == "press",
            modifiers: a.feed.1,
        }),
        "right-click" => {
            for pressed in [true, false] {
                a.feed.0.push(eframe::egui::Event::PointerButton { pos: s.mouse, button: eframe::egui::PointerButton::Secondary, pressed, modifiers: a.feed.1 });
            }
        }
        "hold" => {
            let m = eframe::egui::Modifiers { shift: rest.contains("shift"), ctrl: rest.contains("ctrl"), command: rest.contains("ctrl"), alt: rest.contains("alt"), ..Default::default() };
            a.feed.0.push(eframe::egui::Event::ModifiersChanged(m));
            a.feed.1 = m;
        }
        // Turns the wheel where the pointer is, in points.
        "wheel" => {
            use eframe::egui::*;
            a.feed.0.push(Event::MouseWheel { unit: MouseWheelUnit::Point, delta: vec2(0.0, n(1) as f32), phase: TouchPhase::Move, modifiers: a.feed.1, source: MouseWheelSource::Unknown });
        }
        // Moves the pointer to the head of the arrow for the way off.
        "on-way" => {
            if let Some(p) = a.way_spot() {
                a.feed.0.push(eframe::egui::Event::PointerMoved(p));
                s.mouse = p;
            } else {
                s.note("  Err(no arrow)");
            }
        }
        "key" => {
            if let Some(key) = eframe::egui::Key::from_name(&rest) {
                for pressed in [true, false] {
                    a.feed.0.push(eframe::egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: a.feed.1 });
                }
            }
        }
        // One of the joints in the list, then what to do there, the brush and its size.
        "joint" => a.open_joint(n(1) as usize),
        "joint-mode" => a.joint_mode(w.get(1).unwrap_or(&"")),
        // A number of the pocket or of the chosen key: depth, taper, corners, gap, key-taper or
        // key-corners.
        "joint-set" => a.joint_number(w.get(1).unwrap_or(&""), n(2)),
        "hand" => {
            use crate::joint::Hand::*;
            a.prefs.hand = [Raise, Carve, Smooth, Flatten, Restore][(n(1) as usize).min(4)];
            if n(2) > 0.0 {
                a.prefs.hand_size = n(2);
            }
            if n(3) > 0.0 {
                a.prefs.hand_strength = n(3);
            }
        }
        // Moves the pointer to a spot on a cut face: the side, then from -1 to 1 across and up.
        "on-joint" => {
            if let Some(p) = a.joint_spot(n(1) as usize, n(2), n(3)) {
                a.feed.0.push(eframe::egui::Event::PointerMoved(p));
                s.mouse = p;
            }
        }
        // A point of the chosen key or of the pocket, on a side, `near` at its foot or rim or `far` at
        // its tip or floor, and how many pixels beside it.
        // A dot on the outer edge of the cut: side, which one, and how far beside it.
        "on-edge" => {
            if let Some(p) = a.edge_spot(n(1) as usize, n(2)) {
                let p = p + eframe::egui::vec2(n(3) as f32, n(4) as f32);
                a.feed.0.push(eframe::egui::Event::PointerMoved(p));
                s.mouse = p;
            } else {
                s.note("  no such spot");
            }
        }
        "on-point" => {
            if let Some(p) = a.joint_point(n(1) as usize, w.get(2) == Some(&"far"), n(3) as usize) {
                let p = p + eframe::egui::vec2(n(4) as f32, n(5) as f32);
                a.feed.0.push(eframe::egui::Event::PointerMoved(p));
                s.mouse = p;
            } else {
                s.note("  no such point");
            }
        }
        // Whether both parts fit: what the parts have in common, and what is missing between them.
        // `shaped` also asks for a change to the cut face.
        "joint-words" => {
            let t = a.joint_words();
            s.note(&format!("  {t}"));
            if let Some(e) = a.joint_wrong(rest == "shaped") {
                s.note(&format!("  Err({e})"));
            }
        }
        // Comes closer to where the pointer is.
        "closer" => a.cam.zoom(n(1), Some(s.mouse), a.view),
        "move-cut" => a.leave_joint(crate::joint::Next::Recut),
        "joint-done" => a.leave_joint(crate::joint::Next::List),
        "erase" => a.erase = n(1) > 0.0,
        // The color to paint with, as RRGGBB, then what to give it to.
        "ink" => {
            if let Some(i) = w.get(1).and_then(|c| keymaster_core::color::from_hex(c)) {
                a.prefs.ink = keymaster_core::color::rgb(i);
            }
        }
        "color-whole" => a.color_whole(),
        "color-selection" => a.color_selection(),
        "color-cut" => a.cut_off_ink(a.ink()),
        "color-to" => {
            let to = w.get(1).and_then(|c| keymaster_core::color::from_hex(c)).unwrap_or(0);
            a.swap_ink(a.ink(), to);
        }
        "fewer-colors" => a.fewer_inks(n(1) as usize),
        "show-colors" => a.colors = n(1) > 0.0,
        "colors" => {
            a.count_inks();
            let l: Vec<String> = a.inks_used().iter().map(|(i, area)| format!("{} {area:.0} mm2", keymaster_core::color::hex(*i))).collect();
            s.note(&format!("  {} colors: {}", l.len(), l.join(", ")));
        }
        "some-color" => {
            let bare = a.parts.iter().filter(|p| !p.pin && p.coat.is_none()).count();
            s.note(&if bare == 0 { "  every part has color".into() } else { format!("  Err({bare} parts without color)") });
        }
        // The nozzle, for filament.
        "nozzle" => {
            a.prefs.suit(false);
            a.prefs.nozzle = n(1);
            a.prefs.wall = a.prefs.material().wall;
            a.refresh_keys();
        }
        // How much to take off the bottom, mm.
        "flatten-by" => a.set_flat(n(1)),
        "flatten-words" => {
            let (t, ..) = a.flat_words(crate::theme::palette(a.dark));
            s.note(&format!("  {:.2} mm: {t}", a.flat.by));
        }
        "flatten" => {
            if a.can_flatten() {
                a.flatten()
            } else {
                s.note("  Err(cannot flatten)");
            }
        }
        "thin" => a.thin.on = n(1) > 0.0,
        "thin-next" => a.show_thin(),
        "thin-words" => {
            let t = a.thin_words().0;
            s.note(&format!("  {t}"));
        }
        "inside" => a.see_through = n(1) > 0.0,
        "wireframe" => a.wire = n(1) > 0.0,
        // Axis, then where along it (left out: through a key), then 1 to hide the lower side.
        "section" => {
            a.section = "xyz".find(w.get(1).copied().unwrap_or("-")).map(|axis| {
                let s = a.section_on(axis, n(3) > 0.0);
                if w.len() > 2 { crate::app::Section { at: n(2), ..s } } else { s }
            })
        }
        "look" => {
            a.cam.yaw = n(1);
            a.cam.pitch = n(2);
        }
        "frame" => {
            let b = a.shown_box();
            a.cam.frame(b, true);
            if n(1) > 0.0 {
                a.cam.dist /= n(1);
            }
        }
        // A point to look at, and from how far.
        "focus" => {
            a.cam.target = v(1);
            a.cam.dist = n(4);
        }
        "theme" => {
            a.prefs.theme = if w[1] == "light" { 1 } else { 2 };
            a.apply_theme();
        }
        "help" => a.dialog = Dialog::Help,
        "about" => a.dialog = Dialog::About,
        // Keys between the two chosen parts, so many mm into each other.
        "key-pair" => {
            if n(1) > 0.0 {
                a.prefs.meet = n(1);
            }
            a.key_pair();
        }
        // The shape: round, square or six, its width, height and depth, and `hole` for no part.
        "stamp" => {
            use keymaster_core::stamp::Figure;
            let z = &mut a.shaping;
            z.figure = match w[1] {
                "round" => Figure::Round,
                "square" => Figure::Square,
                _ => Figure::Six,
            };
            (z.wide, z.high, z.deep) = (n(2), n(3), n(4));
            z.keep = w.get(5) != Some(&"hole");
            a.preview();
        }
        // Cuts the first chosen part with the other. `hole` keeps nothing of what is inside.
        "cut-pair" => {
            a.shaping.keep = w.get(1) != Some(&"hole");
            a.cut_pair();
        }
        "cutting-pair" => a.cut_pair = n(1) > 0.0,
        // Resizes all parts, or with `one` just the chosen one, to so many percent.
        "scale" => {
            (a.scale, a.scale_one) = (n(1), w.get(2) == Some(&"one"));
            a.rescale();
        }
        // The window of the fit test, its file, and the socket that fit best, 1 to 6.
        "trial" => a.dialog = Dialog::Trial,
        "trial-save" => a.save_trial_to(rest.into()),
        "trial-fits" => {
            a.trial_fits(n(1) as usize - 1);
            s.note(&format!("  gap {:.2}", a.prefs.gap));
        }
        "done" => a.dialog = Dialog::None,
        "also" => {
            if let Some(id) = a.parts.get(n(1) as usize).map(|p| p.id) {
                a.choose_also(id);
            }
        }
        "combine" => a.combine(),
        "unite" => a.unite(),
        "separate" => a.separate(),
        "save" => {
            let f = match rest.rsplit('.').next() {
                Some("zip") => Format::Zip,
                Some("3mf") => Format::ThreeMf,
                _ => Format::Stl,
            };
            a.export_to(a.parts.clone(), f, rest.into());
        }
        "list" => {
            for p in &a.parts {
                let h = p.mesh().health();
                let l = format!("  part {}: {} triangles, {:.1} mm3, closed {}", p.name, p.mesh().t.len(), p.mesh().volume(), h.closed());
                s.note(&l);
            }
        }
        "shot" => {
            s.shot = Some(rest);
            let to = s.taken.clone();
            a.ctx.send_viewport_cmd(ViewportCommand::Screenshot(ScreenshotCallback::new(move |img| {
                if let Ok(mut t) = to.lock() {
                    *t = Some(img);
                }
            })));
        }
        "wait" => s.frames = 0,
        // Fewer frames between steps save minutes where there is no graphics card.
        "settle" => s.settle = n(1).max(3.0) as u32,
        "quit" => {
            a.saved = true;
            a.ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        x => s.note(&format!("  unknown step {x}")),
    }
}
