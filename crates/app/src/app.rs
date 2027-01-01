//! Application state and everything that changes it. Drawing lives in `panels` and `viewport`.

use crate::camera::Camera;
use crate::model::{self, *};
use crate::render::{GpuMesh, Renderer};
use crate::update;
use eframe::egui::{self, Context, Pos2, ViewportCommand};
use keymaster_core::bvh::closest_on_tri;
use keymaster_core::color::{self, Coat};
use keymaster_core::glam::{DAffine3, DVec2, DVec3};
use keymaster_core::hinge::{Moving, Style};
use keymaster_core::joints::{self, Kind, Settings, Shape};
use keymaster_core::layout::USUAL;
use keymaster_core::mesh::{Aabb, TriMesh};
use keymaster_core::picks::Picks;
use keymaster_core::select::{Pull, Shift, Surface};
use keymaster_core::{fit, joints::Joint};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

/// Something to add to the paint.
pub enum Taken {
    /// What a flat cut takes off at these spots.
    Cut(DVec3, DVec3, Vec<DVec3>),
    /// One of the picks, by its place in the list.
    Area(Arc<Picks>, usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Tool {
    Part,
    Plane,
    Slice,
    Paint,
    Outline,
    Printer,
    /// Changes the cut between two parts after it was made.
    Joint,
    /// Gives areas a color. Doesn't cut.
    Color,
    /// Trims the bottom flat for the print bed.
    Flatten,
    /// Presses a shape into the surface.
    Shape,
}

impl Tool {
    /// Tools that end in a flat cut placed with the plane handles.
    pub fn planar(self) -> bool {
        matches!(self, Tool::Plane | Tool::Part | Tool::Slice)
    }
    /// Tools whose cut carries over to the painting tools and back.
    pub fn picking(self) -> bool {
        matches!(self, Tool::Part | Tool::Slice)
    }
    pub fn painting(self) -> bool {
        matches!(self, Tool::Paint | Tool::Outline)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum BrushKind {
    Surface,
    Ball,
    Fill,
    /// Frames drawn on the screen: two corners, or a free line.
    Box,
    Lasso,
}

impl BrushKind {
    pub fn frame(self) -> bool {
        matches!(self, BrushKind::Box | BrushKind::Lasso)
    }
}

/// Everything remembered between runs. Unknown or missing fields fall back to defaults.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: u8,
    /// The Part tool takes whole parts rather than cutting right at the click.
    pub whole: bool,
    /// Printing with resin rather than filament.
    pub resin: bool,
    /// Width of the filament printer's nozzle, mm.
    pub nozzle: f64,
    pub kind: u8,
    pub shape: u8,
    /// The outline of a key shape the person brought, and what it is called.
    pub own: Vec<[f64; 2]>,
    pub own_name: String,
    pub count: usize,
    pub auto_size: bool,
    pub largest: f64,
    pub size: f64,
    pub length: f64,
    pub gap: f64,
    /// The gap that fit in a test print, for resin and for filament. 0 before one was tried.
    pub tried: [f64; 2],
    pub taper: f64,
    /// A key in the shape of the cut: how high, how much its sides lean, and how large, percent.
    pub plug_height: f64,
    pub plug_lean: f64,
    pub plug_share: f64,
    pub wall: f64,
    pub magnet_width: f64,
    pub magnet_height: f64,
    /// Joints that move: 0 a ball, 1 a hinge, 2 only turning. How far each of the first two bends.
    pub move_style: u8,
    pub ball_bend: f64,
    pub hinge_bend: f64,
    pub both_ways: bool,
    pub play: f64,
    /// Width of the ball and the pin, 0 for what fits.
    pub ball: f64,
    pub pin: f64,
    pub brush: BrushKind,
    pub brush_size: f64,
    /// Fill starts from everything this close to the pointer.
    pub fill_size: f64,
    /// How much Fill takes at once: 0 for small details, 100 for whole parts.
    pub area_size: f64,
    /// Widest gap the Fill gaps button closes.
    pub gap_width: f64,
    /// Box and Lasso also take what is hidden behind.
    pub behind: bool,
    pub smooth: f64,
    /// How much of the line follows where the seam is dragged, mm to each side.
    pub follow: f64,
    pub flat: bool,
    /// Lets a part into the other one, in a pocket of its own shape.
    pub sturdy: bool,
    /// How far two parts made apart go into each other, mm.
    pub meet: f64,
    /// How deep, mm. What suits the way of printing when 0.
    #[serde(default)]
    pub pocket: f64,
    /// Every part has to come straight off.
    pub slide: bool,
    pub snap: bool,
    pub printer: usize,
    pub bed: [f64; 3],
    pub margin: f64,
    pub show_bed: bool,
    pub format: Format,
    pub folder: Option<PathBuf>,
    pub check_updates: bool,
    pub skip_version: String,
    /// The color of the Color tool's brush.
    pub ink: [u8; 3],
    /// The brush that shapes a cut: which one, its radius in mm, and how strong, percent.
    pub hand: crate::joint::Hand,
    pub hand_size: f64,
    pub hand_strength: f64,
    /// Which defaults these started from: 0 before 2.3.
    #[serde(default)]
    pub since: u8,
}

impl Default for Prefs {
    fn default() -> Self {
        let k = Settings::default();
        Prefs {
            theme: 0,
            whole: true,
            resin: true,
            nozzle: 0.4,
            kind: 0,
            shape: 0,
            own: vec![],
            own_name: String::new(),
            count: 0,
            auto_size: true,
            largest: k.largest,
            size: 5.0,
            length: k.length_ratio,
            gap: joints::RESIN.gap,
            tried: [0.0; 2],
            taper: k.taper,
            plug_height: k.plug_height,
            plug_lean: k.plug_lean,
            plug_share: k.plug_share * 100.0,
            wall: joints::RESIN.wall,
            magnet_width: k.magnet_width,
            magnet_height: k.magnet_height,
            move_style: 0,
            ball_bend: 25.0,
            hinge_bend: 60.0,
            both_ways: false,
            play: k.moving.play,
            ball: 0.0,
            pin: 0.0,
            brush: BrushKind::Surface,
            brush_size: 6.0,
            fill_size: 1.0,
            area_size: 55.0,
            gap_width: 4.0,
            behind: false,
            smooth: 14.0,
            follow: 6.0,
            flat: false,
            sturdy: true,
            meet: 0.5,
            pocket: 0.0,
            slide: true,
            snap: true,
            printer: 1,
            bed: fit::PRINTERS[1].bed,
            margin: 5.0,
            show_bed: false,
            format: Format::ThreeMf,
            folder: None,
            check_updates: true,
            skip_version: String::new(),
            ink: crate::ink::PRESETS[0],
            hand: crate::joint::Hand::Raise,
            hand_size: 4.0,
            hand_strength: 50.0,
            since: 1,
        }
    }
}

/// Settings remember a kind by its place here, so new ones go last.
pub const KINDS: [(Kind, &str); 5] =
    [(Kind::Peg, "Pegs"), (Kind::Dowel, "Dowels"), (Kind::Magnet, "Magnets"), (Kind::None, "None"), (Kind::Moving, "Moving")];
pub const STYLES: [(Style, &str); 3] = [(Style::Ball, "Ball"), (Style::Hinge, "Hinge"), (Style::Turn, "Turns only")];
pub const SHAPES: [(Shape, &str); 7] = [
    (Shape::Square, "Square"),
    (Shape::Round, "Round"),
    (Shape::Hex, "Hexagon"),
    (Shape::DShape, "D shape"),
    (Shape::Slot, "Slot"),
    (Shape::Cross, "Cross"),
    (Shape::Cut, "Like the cut"),
];

impl Prefs {
    pub fn material(&self) -> joints::Material {
        if self.resin { joints::RESIN } else { joints::Material::filament(self.nozzle) }
    }
    pub fn pocket_depth(&self) -> f64 {
        if self.pocket > 0.0 { self.pocket } else { self.material().recess }
    }
    /// Moves what was never changed by hand to newer defaults.
    pub fn renew(mut self) -> Prefs {
        if self.since == 0 && self.length == 1.2 {
            self.length = Settings::default().length_ratio;
        }
        self.since = 1;
        self
    }
    /// Gaps and walls that suit the way of printing.
    pub fn suit(&mut self, resin: bool) {
        self.resin = resin;
        (self.gap, self.wall) = (self.material().gap, self.material().wall);
        if self.tried() > 0.0 {
            self.gap = self.tried();
        }
    }
    /// The gap that fit in a test print with this material, or 0.
    pub fn tried(&self) -> f64 {
        self.tried[!self.resin as usize]
    }
    /// How the parts are to move, if that is what the person wants.
    pub fn moving(&self) -> Option<Moving> {
        let style = STYLES[self.move_style as usize % STYLES.len()].0;
        let (bend, size) = match style {
            Style::Ball => (self.ball_bend, self.ball),
            Style::Hinge => (self.hinge_bend, self.pin),
            Style::Turn => (0.0, self.ball),
        };
        let moving = Moving { style, bend, both: self.both_ways, play: self.play, size: (size > 0.0).then_some(size), lying: !self.resin };
        (KINDS[self.kind as usize % KINDS.len()].0 == Kind::Moving).then_some(moving)
    }
    pub fn settings(&self, swap: bool) -> Settings {
        let moving = self.moving();
        Settings {
            kind: KINDS[self.kind as usize % KINDS.len()].0,
            shape: self.key_shape(),
            count: (self.count > 0).then_some(self.count),
            size: (!self.auto_size).then_some(self.size),
            largest: self.largest,
            smallest: self.material().smallest,
            length_ratio: self.length,
            gap: self.gap,
            taper: self.taper,
            plug_height: self.plug_height,
            plug_lean: self.plug_lean,
            plug_share: self.plug_share / 100.0,
            wall: self.wall,
            thinnest: self.material().thinnest,
            // What is let into the other part can't move.
            recess: if self.sturdy && moving.is_none() { self.pocket_depth() } else { 0.0 },
            slide: self.slide,
            two: false,
            way: None,
            magnet_width: self.magnet_width,
            magnet_height: self.magnet_height,
            swap,
            moving: moving.unwrap_or_default(),
        }
    }
}

/// The surface before a change of the paint, its colors, and what was painted.
type Before = (Arc<Surface>, Option<Arc<Coat>>, Vec<bool>, Vec<Pull>);

pub struct Paint {
    /// Surface the mask belongs to.
    pub surf: Arc<Surface>,
    pub mask: Vec<bool>,
    pub undo: Vec<Before>,
    /// How far the seam is moved outward from the edge of the paint, mm.
    pub shift: f64,
    /// Places where it was dragged by hand.
    pub pulls: Vec<Pull>,
    /// The part may come off in two, where it would get stuck in one.
    pub two: bool,
    /// The way it comes off, where the person picked one.
    pub way: Option<crate::way::Way>,
    /// Corners clicked with the outline tool.
    pub stops: Vec<u32>,
    pub line: Vec<u32>,
    /// Counts changes, so an answer about older paint is known to be stale.
    pub changes: u64,
    /// Presses of Grow that Shrink takes back exactly.
    pub grown: usize,
    growing: bool,
    /// A frame was drawn and is being worked on: whether it erases.
    framed: Option<bool>,
    /// Being looked over for missed spots.
    pub looking: bool,
    /// Triangles that look missed, and how many spots they make up.
    pub missed: (Vec<usize>, usize),
    /// They are marked on the model.
    marked: bool,
    /// The pointer is on the button that would fill them.
    asked: bool,
}

impl Paint {
    fn new(s: &Arc<Surface>) -> Paint {
        Paint { surf: s.clone(), mask: vec![false; s.m.t.len()], undo: vec![], shift: 0.0, pulls: vec![], two: false, way: None, stops: vec![], line: vec![], changes: 0, grown: 0, growing: false, framed: None, looking: false, missed: Default::default(), marked: false, asked: false }
    }
    /// Puts the seam back on the edge of the paint.
    pub fn unshift(&mut self) {
        self.shift = 0.0;
        self.pulls.clear();
    }
    pub fn moved(&self) -> bool {
        self.shift != 0.0 || !self.pulls.is_empty()
    }
    /// Where the paint was changed, the seam follows that again.
    fn let_go(&mut self, changed: impl Iterator<Item = usize>) {
        if !self.pulls.is_empty() {
            let m = &self.surf.m;
            changed.for_each(|t| self.pulls.retain(|p| m.centroid(t).distance(p.at) > p.reach));
        }
    }
    pub fn any(&self) -> bool {
        self.mask.iter().any(|m| *m)
    }
}

pub struct Note {
    pub text: String,
    pub bad: bool,
    pub until: f64,
}

/// Something shown in front of everything else.
#[derive(PartialEq)]
pub enum Dialog {
    None,
    Help,
    About,
    Install,
    /// Print a strip to find the gap that suits the printer.
    Trial,
    /// Leave without saving?
    Quit,
}

/// A cut through the picture only, along one axis. The models don't change.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Section {
    pub axis: usize,
    /// Place along the axis.
    pub at: f64,
    /// Hide the lower side instead of the upper one.
    pub flip: bool,
}

impl Section {
    /// Normal toward the hidden side, and distance.
    pub fn plane(&self) -> (DVec3, f64) {
        let s = if self.flip { -1.0 } else { 1.0 };
        (DVec3::AXES[self.axis] * s, self.at * s)
    }
}

pub struct Ready {
    pub plan: Plan,
    /// Graphics for the pieces and the keys, made when first drawn.
    pub pieces: Vec<GpuMesh>,
    pub keys: Vec<GpuMesh>,
    /// What is painted but can't come off.
    pub left: Option<GpuMesh>,
    /// What of the paint stays on the model, in the color of that.
    pub stays: Option<GpuMesh>,
}

pub struct App {
    pub ctx: Context,
    pub render: Renderer,
    pub cam: Camera,
    pub gpu: HashMap<usize, GpuMesh>,
    pub dark: bool,
    pub prefs: Prefs,

    pub parts: Vec<Part>,
    pub undo: Vec<Vec<Part>>,
    redo: Vec<Vec<Part>>,
    pub selected: Option<u64>,
    /// More parts chosen along with the selected one, to combine or remove together.
    pub also: Vec<u64>,
    pub renaming: Option<(u64, String)>,
    pub saved: bool,

    pub tool: Tool,
    pub swap: bool,
    /// The cut plane, once placed.
    pub plane: Option<(DVec3, DVec3)>,
    /// Cut only at these spots on it. Empty cuts everything the plane crosses.
    pub only: Vec<DVec3>,
    pub natural: crate::natural::Parts,
    pub folds: crate::folds::Folds,
    pub inks: crate::ink::Inks,
    /// The colors of the model show in the view.
    pub colors: bool,
    pub paint: Option<Paint>,
    /// The brush erases. Holding Shift turns that round.
    pub erase: bool,
    /// Cuts for the printer tool, along each axis.
    pub grid: [usize; 3],
    /// How far cut parts stand from each other, 0 to 1.
    pub spread: f64,
    /// The planned cut is shown pulled apart too. Only the slider or placing a key does that, so
    /// a part that was just clicked never looks cut already.
    pub peek: bool,
    pub see_through: bool,
    /// The edges of the triangles are drawn over the parts.
    pub wire: bool,
    /// What the view turns round: where the mouse last took hold of a model.
    pub pivot: Option<DVec3>,
    pub section: Option<Section>,
    pub thin: crate::thinview::ThinView,
    pub joinery: crate::joint::Joinery,
    pub flat: crate::flatten::Flattening,

    previewer: Previewer,
    ticket: u64,
    answered: u64,
    pub ready: Option<Result<Ready, String>>,
    pub placing_key: bool,
    /// The line can be dragged, whatever the tool.
    pub tugging: bool,
    pub tug: Option<crate::tug::Tug>,
    /// Keys were moved by hand, so they stay put while settings change.
    pub keys_by_hand: bool,
    /// Joints that move, as the person put them, for the next preview, and how far to turn them.
    pub wished: Option<(Vec<Joint>, f64)>,

    jobs: (Sender<Done>, Receiver<Done>),
    pub busy: Option<&'static str>,
    pub notes: Vec<Note>,
    pub dialog: Dialog,
    pub leaving: bool,
    pub update: update::State,
    last_check: f64,
    pub drag: crate::viewport::Drag,
    /// The frame being drawn with Box or Lasso.
    pub frame: Vec<Pos2>,
    /// Where the 3D view is on the screen.
    pub view: egui::Rect,
    pub hover: Option<Pos2>,
    pub scale: f64,
    /// Resize only the chosen part, not all of them.
    pub scale_one: bool,
    /// Set one of two parts down on the other before they get keys.
    pub on_top: bool,
    /// One of two chosen parts cuts the other, and whether that is the one chosen first.
    pub cut_pair: bool,
    pub swap_pair: bool,
    pub cutter_stays: bool,
    pub shaping: crate::shape::Shaping,
    /// Stands in for the mouse in scripts.
    pub pointer: Option<Pos2>,
    /// A click there, and whether Shift is held.
    pub press: Option<bool>,
    /// Input that goes through the window like that of a real mouse and keyboard, and the keys
    /// held down meanwhile.
    pub feed: (Vec<egui::Event>, egui::Modifiers),
    /// Automated screenshots: steps from the command line.
    pub script: Option<crate::script::Script>,
}

/// Longest edge at the rim of the brush, against its radius.
const RIM: f64 = 0.12;
/// Gaps up to this share of the model's size are closed after each stroke.
const SLIVER: f64 = 0.005;
/// How far one press of Grow or Shrink moves the edge, against the model's size.
const GROW: f64 = 0.01;

/// Whether a line on the screen runs through a triangle or lies inside it.
fn crosses(line: &[DVec2], t: [DVec2; 3]) -> bool {
    let (lo, hi) = (t[0].min(t[1]).min(t[2]), t[0].max(t[1]).max(t[2]));
    let side = |a: DVec2, b: DVec2, p: DVec2| (b - a).perp_dot(p - a) > 0.0;
    (0..line.len()).any(|i| {
        let (a, b) = (line[i], line[(i + 1) % line.len()]);
        if a.max(b).cmplt(lo).any() || a.min(b).cmpgt(hi).any() {
            return false;
        }
        let meets = |k: usize| {
            let (c, d) = (t[k], t[(k + 1) % 3]);
            side(a, b, c) != side(a, b, d) && side(c, d, a) != side(c, d, b)
        };
        (0..3).any(meets) || keymaster_core::cap::inside(a, &t)
    })
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Result<App, String> {
        crate::theme::install(&cc.egui_ctx);
        let rs = cc.wgpu_render_state.as_ref().ok_or("No graphics adapter was found.")?;
        let prefs: Prefs = cc.storage.and_then(|s| eframe::get_value(s, "prefs")).map(Prefs::renew).unwrap_or_default();
        let ctx = cc.egui_ctx.clone();
        let wake = ctx.clone();
        let mut app = App {
            render: Renderer::new(rs),
            cam: Camera::default(),
            gpu: HashMap::new(),
            dark: true,
            prefs,
            parts: vec![],
            undo: vec![],
            redo: vec![],
            selected: None,
            also: vec![],
            renaming: None,
            saved: true,
            tool: Tool::Part,
            swap: false,
            plane: None,
            only: vec![],
            natural: Default::default(),
            folds: Default::default(),
            inks: Default::default(),
            colors: true,
            paint: None,
            erase: false,
            grid: [0; 3],
            spread: 0.0,
            peek: false,
            see_through: false,
            wire: false,
            pivot: None,
            section: None,
            thin: Default::default(),
            joinery: Default::default(),
            flat: Default::default(),
            previewer: Previewer::new(move || wake.request_repaint()),
            ticket: 0,
            answered: 0,
            ready: None,
            placing_key: false,
            tugging: false,
            tug: None,
            keys_by_hand: false,
            wished: None,
            jobs: std::sync::mpsc::channel(),
            busy: None,
            notes: vec![],
            dialog: Dialog::None,
            leaving: false,
            update: update::State::Idle,
            last_check: f64::NEG_INFINITY,
            drag: crate::viewport::Drag::None,
            frame: vec![],
            view: egui::Rect::NOTHING,
            hover: None,
            scale: 100.0,
            scale_one: false,
            on_top: false,
            cut_pair: false,
            swap_pair: false,
            cutter_stays: false,
            shaping: Default::default(),
            pointer: None,
            press: None,
            feed: Default::default(),
            script: None,
            ctx,
        };
        app.apply_theme();
        update::clean_up();
        let mut files = Vec::new();
        let mut args = std::env::args_os().skip(1);
        while let Some(a) = args.next() {
            if a == "--script" {
                app.script = args.next().map(|p| crate::script::Script::read(p.as_ref()));
            } else if !a.to_string_lossy().starts_with("--") {
                files.push(PathBuf::from(a));
            }
        }
        if !files.is_empty() {
            app.open(files);
        }
        Ok(app)
    }

    pub fn apply_theme(&mut self) {
        use egui::ThemePreference::*;
        self.ctx.set_theme(match self.prefs.theme {
            1 => Light,
            2 => Dark,
            _ => System,
        });
    }

    // ---- Messages and background work

    pub fn say(&mut self, text: impl Into<String>, bad: bool) {
        let text = text.into();
        if text.is_empty() {
            return;
        }
        let now = self.ctx.input(|i| i.time);
        self.notes.retain(|n| n.text != text);
        self.notes.push(Note { until: now + if bad { 12.0 } else { 5.0 }, text, bad });
        if self.notes.len() > 4 {
            self.notes.remove(0);
        }
        self.ctx.request_repaint();
    }

    pub fn sender(&self) -> (Sender<Done>, Context) {
        (self.jobs.0.clone(), self.ctx.clone())
    }

    pub fn work(&mut self, what: &'static str, f: impl FnOnce() -> Done + Send + 'static) {
        self.busy = Some(what);
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let _ = tx.send(guarded(f).unwrap_or_else(Done::Failed));
            ctx.request_repaint();
        });
    }

    pub fn poll(&mut self) {
        while let Ok(d) = self.jobs.1.try_recv() {
            if !matches!(d, Done::Update(_) | Done::Parts(..) | Done::Thin(..) | Done::Folds | Done::Missed { .. } | Done::Joints(..) | Done::Shaped(..) | Done::Flat(..) | Done::Edge(..)) {
                self.busy = None;
            }
            match d {
                Done::Loaded { parts, notes, errors } => {
                    notes.into_iter().for_each(|n| self.say(n, false));
                    errors.into_iter().for_each(|e| self.say(e, true));
                    if !parts.is_empty() {
                        self.remember();
                        let first = parts[0].id;
                        self.parts.extend(parts);
                        self.fit_keys_to_model();
                        self.select(Some(first));
                        self.cam.frame(bounds(&self.parts), true);
                        self.pivot = None;
                        self.saved = true;
                    }
                }
                Done::Replaced { id, parts, warnings, what, was_cut } => {
                    self.remember();
                    let mut parts = parts;
                    let mut main_part = None;
                    let biggest = parts
                        .iter()
                        .filter(|p| !p.pin)
                        .max_by(|a, b| a.mesh().volume().total_cmp(&b.mesh().volume()))
                        .map(|p| p.id);
                    if let Some(at) = self.parts.iter().position(|p| p.id == id) {
                        // What was picked comes off even when it is the larger piece. The rest didn't move.
                        let stood = self.parts[at].spread;
                        let biggest = parts.iter().find(|p| was_cut && !p.pin && p.spread == stood).map(|p| p.id).or(biggest);
                        main_part = biggest;
                        let own: Vec<u64> = parts.iter().filter(|p| !p.pin).map(|p| p.id).collect();
                        let main = own.iter().position(|id| Some(*id) == biggest).unwrap_or(0);
                        let colors = self.piece_colors(&self.parts[at], own.len(), main);
                        parts.iter_mut().filter(|p| !p.pin).zip(colors).for_each(|(p, c)| p.color = c);
                        let n = parts.iter().filter(|p| !p.pin).count();
                        let loose = parts.len() - n;
                        self.parts.splice(at..=at, parts);
                        if was_cut {
                            self.spread = self.spread.max(USUAL);
                            self.say(if what.is_empty() { match loose {
                                0 => format!("Cut into {n} parts."),
                                1 => format!("Cut into {n} parts and a loose piece."),
                                k => format!("Cut into {n} parts and {k} loose pieces."),
                            } } else { what.into() }, false);
                        } else {
                            self.say(what, false);
                        }
                    }
                    self.select(main_part.or(biggest));
                    warnings.into_iter().for_each(|w| self.say(w, true));
                    self.saved = false;
                }
                Done::Joints(stamp, list) => self.joints_found(stamp, list),
                Done::Opened(r) => self.joint_opened(r),
                Done::Shaped(t, r) => self.joint_shaped(t, r),
                Done::Edge(epoch, r) => self.edge_ready(epoch, r),
                Done::Edged(epoch, r) => self.edge_moved(epoch, r),
                Done::Flat(s, a, r) => self.flat_found(&s, a, r),
                Done::Combined { ids, mut part, note, again } => {
                    self.remember();
                    let id = part.id;
                    let at = self.parts.iter().position(|p| ids.contains(&p.id)).unwrap_or(0);
                    self.parts.retain(|p| !ids.contains(&p.id));
                    if self.parts.iter().all(|p| p.pin) {
                        part.spread = DVec3::ZERO;
                    }
                    self.parts.insert(at.min(self.parts.len()), *part);
                    self.say(note, false);
                    self.select(Some(id));
                    if let Some(a) = again {
                        self.set_up(a);
                    }
                    self.saved = false;
                }
                Done::Met { ids, parts, said, warn } => {
                    self.remember();
                    let first = parts[0].id;
                    self.parts.retain(|p| !ids.contains(&p.id) || parts.iter().any(|q| q.id == p.id));
                    let mut pins = Vec::new();
                    for p in parts {
                        match self.parts.iter().position(|q| ids.contains(&p.id) && q.id == p.id) {
                            Some(i) => self.parts[i] = p,
                            None => pins.push(p),
                        }
                    }
                    self.parts.extend(pins);
                    self.spread = self.spread.max(USUAL);
                    self.select(Some(first));
                    self.say(said, false);
                    warn.into_iter().for_each(|w| self.say(w, true));
                    self.saved = false;
                }
                Done::Resized { parts, said, warn } => {
                    self.remember();
                    let chosen = self.selected;
                    self.parts = parts;
                    self.fit_keys_to_model();
                    self.select(chosen.filter(|id| self.parts.iter().any(|p| p.id == *id)));
                    self.cam.frame(bounds(&self.parts), true);
                    self.pivot = None;
                    self.say(said, false);
                    warn.into_iter().for_each(|w| self.say(w, true));
                    self.saved = false;
                }
                Done::Saved(Ok(p)) => {
                    self.saved = true;
                    self.say(format!("Saved to {}", p.display()), false);
                    if self.leaving {
                        self.ctx.send_viewport_cmd(ViewportCommand::Close);
                    }
                }
                Done::Saved(Err(e)) => {
                    self.leaving = false;
                    self.say(e, true)
                }
                Done::Tried(Ok(p)) => self.say(format!("Fit test saved to {}", p.display()), false),
                Done::Tried(Err(e)) => self.say(e, true),
                Done::OwnShape(r) => self.own_shape_read(r),
                Done::Failed(e) => self.say(e, true),
                Done::Update(s) => self.update = *s,
                Done::Parts(s, f) => self.parts_found(s, f),
                Done::Folds => self.folds_read(),
                Done::Painted { on, finer, mask } => self.painted(on, finer, mask),
                Done::Colored(l) => self.colored(l),
                Done::Missed { on, changes, close, missed, spots } => self.missed(on, changes, close, (missed, spots)),
                Done::Thin(s, l, f) => self.thin_found(Arc::as_ptr(&s) as usize, l, f),
            }
        }
        while let Ok((t, r)) = self.previewer.results.try_recv() {
            self.answered = self.answered.max(t);
            if t != self.ticket {
                // Still useful while dragging: shows roughly where the seam runs.
                if !matches!(self.drag, crate::viewport::Drag::None) && r.is_ok() {
                    self.show(r);
                }
                continue;
            }
            self.show(r);
        }
        let now = self.ctx.input(|i| i.time);
        self.notes.retain(|n| n.until > now);
        if let Some(n) = self.notes.iter().map(|n| n.until).reduce(f64::min) {
            self.ctx.request_repaint_after(std::time::Duration::from_secs_f64((n - now).max(0.05)));
        }
        self.look_for_updates(now);
    }

    fn look_for_updates(&mut self, now: f64) {
        if !self.prefs.check_updates || self.script.is_some() || self.update.working() {
            return;
        }
        let focused = self.ctx.input(|i| i.focused);
        let age = now - self.last_check;
        // Every five minutes while the window is in use.
        if focused && age > 300.0 {
            self.check_updates();
        }
        self.ctx.request_repaint_after(std::time::Duration::from_secs(60));
    }

    pub fn check_updates(&mut self) {
        self.last_check = self.ctx.input(|i| i.time);
        let (tx, ctx) = self.sender();
        let before = self.update.clone();
        if !matches!(before, update::State::Available(_) | update::State::Ready(..)) {
            self.update = update::State::Checking;
            update::check(tx, ctx);
        }
    }

    fn show(&mut self, r: Result<Plan, String>) {
        self.keys_by_hand = matches!(&r, Ok(p) if p.by_hand);
        self.ready = Some(r.map(|plan| {
            // Big models keep showing as they are until the drag ends.
            let still = matches!(self.drag, crate::viewport::Drag::None);
            let pieces = if plan.peel.is_none() && (still || plan.surf.m.t.len() < 150_000) {
                plan.pieces.parts.iter().enumerate().map(|(i, p)| {
                    let g = self.render.upload(p, None);
                    plan.inks.get(i).filter(|l| !l.is_empty()).into_iter().for_each(|l| self.render.tint(&g, l));
                    g
                }).collect()
            } else {
                vec![]
            };
            let keys = self.key_meshes(&plan);
            let m = &plan.surf.m;
            let left = (!plan.left.is_empty()).then(|| self.render.upload(&TriMesh::from_shared(&m.v, plan.left.iter().map(|&t| m.t[t]).collect()), None));
            let stays = plan.stays.as_ref().map(|m| self.render.upload(m, None));
            Ready { plan, pieces, keys, left, stays }
        }));
        self.mark_missed();
        self.repaint_mask();
    }

    fn key_meshes(&self, plan: &Plan) -> Vec<GpuMesh> {
        plan.joints
            .iter()
            .map(|j| self.render.upload(&joints::preview(&plan.pieces.faces[j.face], j, &plan.settings), None))
            .collect()
    }

    /// How many times a cut has been worked out, for scripts to watch.
    pub fn checks(&self) -> u64 {
        self.ticket
    }

    pub fn checking(&self) -> bool {
        self.answered < self.ticket
    }

    // ---- Parts and history

    pub fn current(&self) -> Option<&Part> {
        self.selected.and_then(|id| self.parts.iter().find(|p| p.id == id))
    }

    pub fn remember(&mut self) {
        self.undo.push(self.parts.clone());
        if self.undo.len() > 40 {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        self.paint.as_ref().is_some_and(|p| (self.tool.painting() || self.tool.picking()) && !p.undo.is_empty()) || !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) {
        if self.busy.is_some() || self.drop_change() {
            return;
        }
        if self.tool.painting() || self.tool.picking() {
            if let Some((s, coat, mask, pulls)) = self.paint.as_mut().and_then(|p| p.undo.pop()) {
                if self.tool.picking() {
                    self.natural.choice = None;
                    self.plane = None;
                    self.only.clear();
                }
                let p = self.paint.as_mut().unwrap();
                p.grown = p.grown.saturating_sub(1);
                p.stops.clear();
                p.line.clear();
                p.surf = s.clone();
                p.mask = mask;
                p.pulls = pulls;
                self.replace_surface(s, coat);
                self.repaint_mask();
                self.look_over(false);
                self.preview();
                return;
            }
        }
        if let Some(p) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.parts, p));
            self.after_history();
        }
    }

    pub fn redo(&mut self) {
        if self.busy.is_some() || self.joint_pending() {
            return;
        }
        if let Some(p) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.parts, p));
            self.after_history();
        }
    }

    fn after_history(&mut self) {
        self.saved = self.parts.is_empty();
        // The slider follows what is left to move apart.
        let apart = self.parts.iter().any(|p| p.spread != DVec3::ZERO);
        self.spread = match apart {
            true if self.spread == 0.0 => USUAL,
            true => self.spread,
            false => 0.0,
        };
        let keep = self.selected.filter(|id| self.parts.iter().any(|p| p.id == *id));
        self.select(keep.or(self.parts.first().map(|p| p.id)));
    }

    /// Chooses the part tools work on and clears what was being set up.
    pub fn select(&mut self, id: Option<u64>) {
        if self.selected != id || id.is_none_or(|id| !self.parts.iter().any(|p| p.id == id)) {
            self.drop_kept();
        }
        self.selected = id;
        self.also.clear();
        self.paint = None;
        self.only.clear();
        self.ready = None;
        self.placing_key = false;
        self.tugging = false;
        self.tug = None;
        self.scale = 100.0;
        self.plane = None;
        self.shaping.at = None;
        self.trim_gpu();
        if self.tool == Tool::Plane {
            self.center_plane(None);
        }
        self.count_grid();
        self.preview();
    }

    /// Adds a part to the chosen ones, or takes it out again.
    pub fn choose_also(&mut self, id: u64) {
        if self.selected.is_none() {
            return self.select(Some(id));
        }
        if self.selected == Some(id) {
            // The next one takes over as the part tools work on.
            if !self.also.is_empty() {
                let next = self.also.remove(0);
                let rest = std::mem::take(&mut self.also);
                self.select(Some(next));
                self.also = rest;
            }
        } else if let Some(i) = self.also.iter().position(|a| *a == id) {
            self.also.remove(i);
        } else {
            self.also.push(id);
        }
        self.preview();
    }

    pub fn is_chosen(&self, id: u64) -> bool {
        self.selected == Some(id) || self.also.contains(&id)
    }

    /// Chosen parts that can become one. Loose dowels can't.
    pub fn to_combine(&self) -> Vec<&Part> {
        self.parts.iter().filter(|p| !p.pin && self.is_chosen(p.id)).collect()
    }

    pub fn combine(&mut self) {
        let list: Vec<Part> = self.to_combine().into_iter().cloned().collect();
        if list.len() > 1 && self.busy.is_none() {
            let beside = Beside::new(&self.parts, &list.iter().map(|p| p.id).collect::<Vec<_>>());
            self.work("Combining parts", move || model::combine(list, &beside));
        }
    }

    pub fn trim_gpu(&mut self) {
        let live: Vec<usize> = self
            .parts
            .iter()
            .flat_map(|p| p.keys.iter().map(|k| Arc::as_ptr(k) as usize).chain([Arc::as_ptr(&p.surf) as usize]))
            .collect();
        self.trim_parts(&live);
        self.trim_thin(&live);
        self.gpu.retain(|k, _| live.contains(k));
    }

    pub fn use_tool(&mut self, t: Tool) {
        if self.tool == t {
            return;
        }
        if self.joinery.open.is_some() {
            return self.leave_joint(crate::joint::Next::Tool(t));
        }
        if t == Tool::Joint {
            self.enter_joints();
        }
        let was = self.tool;
        if was == Tool::Flatten {
            self.leave_flatten();
        }
        self.tool = t;
        if was == Tool::Color {
            self.leave_color();
        }
        if t == Tool::Flatten {
            self.enter_flatten();
        }
        self.erase = false;
        self.placing_key = false;
        self.tugging = false;
        self.tug = None;
        if !(t.painting() && was.painting()) {
            self.ready = None;
        }
        self.natural.choice = None;
        // What was picked goes along, to be painted on.
        let picked = (t.painting() || t == Tool::Color) && was.picking();
        if t == Tool::Color {
            self.enter_color(picked && self.plane.is_some());
        }
        if let (true, Some((o, n))) = (picked, self.plane) {
            let only = std::mem::take(&mut self.only);
            self.plane = None;
            self.add_to_paint(vec![Taken::Cut(o, n, only)], None);
        }
        if t == Tool::Plane && self.plane.is_none() {
            self.only.clear();
            self.center_plane(None);
        }
        self.preview();
    }

    /// Puts the plane through the middle of the part, level or along the given normal.
    pub fn center_plane(&mut self, n: Option<DVec3>) {
        if let Some(p) = self.current() {
            let b = p.bounds;
            // A hair off center, away from the symmetry line many models have an edge on.
            self.plane = Some((b.center() + b.size() * 0.0007, n.unwrap_or(DVec3::Z)));
            self.only.clear();
        }
    }

    /// The settings for the next cut.
    fn settings(&self) -> Settings {
        Settings { two: self.paint.as_ref().is_some_and(|p| p.two), way: self.way(), ..self.prefs.settings(self.swap) }
    }

    /// Asks for a fresh preview of whatever is set up.
    pub fn preview(&mut self) {
        self.renew_way();
        self.ticket += 1;
        self.peek = false;
        let wished = self.wished.take();
        let settings = self.settings();
        let spec = match self.tool {
            t if t.planar() && !self.paint_shown() => self.plane.map(|(o, n)| {
                let only = self.only.clone();
                match self.joint_mask(o, n) {
                    Some(mask) => Spec::Joint { o, n, only, mask: Arc::new(mask), smooth: self.prefs.smooth as usize },
                    None => Spec::Plane { o, n, only },
                }
            }),
            Tool::Shape => self.shape_spec(),
            _ if self.paint_shown() => self.paint.as_ref().filter(|p| p.any()).map(|p| Spec::Painted {
                mask: Arc::new(p.mask.clone()),
                smooth: self.prefs.smooth as usize,
                flat: self.prefs.flat,
                shift: Shift { by: p.shift, pulls: p.pulls.clone() },
            }),
            _ => None,
        };
        let picked = match &spec {
            Some(Spec::Painted { .. } | Spec::Joint { .. }) => true,
            // A joint that was moved or turned by hand since.
            Some(Spec::Plane { .. }) => self.tool == Tool::Part && self.natural.choice.is_some(),
            _ => false,
        };
        // With several parts chosen there is nothing to cut until one is picked.
        let pinned = self.current().is_none_or(|p| p.pin) || !self.also.is_empty();
        match (self.current(), spec) {
            (Some(p), Some(spec)) if !pinned => {
                self.previewer.ask(Request { ticket: self.ticket, surf: p.surf.clone(), coat: p.coat.clone(), spec, picked, settings, wished, from: p.spread, beside: Beside::new(&self.parts, &[p.id]) });
            }
            _ => {
                self.ready = None;
                self.answered = self.ticket;
            }
        }
    }

    /// Key settings changed: the cut stays, only the keys are placed again.
    pub fn refresh_keys(&mut self) {
        let k = self.settings();
        // The gap round a part that is let into the other belongs to the cut, and the wall says where
        // there is room for that.
        // Joints that move need a flat cut, and how far they get is worked out in the background.
        let moves = |k: &Settings| k.kind == Kind::Moving;
        if moves(&k) {
            return self.wish(0.0);
        }
        let same = |r: &Ready| !moves(&r.plan.settings) && r.plan.settings.recess == k.recess && (k.recess == 0.0 || r.plan.settings.wall == k.wall) && r.plan.peel.is_none() && (r.plan.pieces.faces.iter().all(|f| f.fill.is_none()) || (r.plan.settings.gap, r.plan.settings.wall) == (k.gap, k.wall));
        let Some(Ok(mut r)) = self.ready.take_if(|r| matches!(r, Ok(r) if same(r))) else { return self.preview() };
        let p = &mut r.plan;
        if self.keys_by_hand && k.kind != Kind::None && p.settings.kind == k.kind {
            p.joints = joints::again(&p.surf.m, &p.surf.tree, &p.pieces.faces, &p.joints, &k);
        } else {
            self.keys_by_hand = false;
            p.joints = joints::place(&p.surf.m, &p.surf.tree, &p.pieces.faces, &k);
        }
        if p.settings.thinnest != k.thinnest {
            p.layer = keymaster_core::thin::layer(&p.surf.m, &p.surf.tree, &p.pieces.faces, k.thinnest);
        }
        p.settings = k;
        r.keys = self.key_meshes(&r.plan);
        self.ready = Some(Ok(r));
    }

    /// Works out joints that move again, where the person put them, turned by an angle in radians.
    pub fn wish(&mut self, by: f64) {
        let known = self.ready.iter().flatten().map(|r| &r.plan).find(|p| p.settings.kind == Kind::Moving);
        self.wished = known.filter(|_| self.keys_by_hand || by != 0.0).map(|p| (p.joints.clone(), by));
        self.preview();
    }

    /// Keys were added or removed by hand.
    pub fn recheck_keys(&mut self) {
        self.change_keys(|p| joints::check_all(&p.surf.m, &p.surf.tree, &p.pieces.faces, &mut p.joints, &p.settings));
    }

    pub fn drag_key(&mut self, i: usize, face: usize, at: keymaster_core::glam::DVec2) {
        self.change_keys(|p| {
            p.joints[i].face = face;
            joints::drag(&p.surf.m, &p.surf.tree, &p.pieces.faces, &mut p.joints, i, at, &p.settings, &mut p.room);
        });
    }

    fn change_keys(&mut self, change: impl FnOnce(&mut Plan)) {
        self.keys_by_hand = true;
        let Some(Ok(mut r)) = self.ready.take() else { return };
        change(&mut r.plan);
        r.plan.reach.clear();
        r.keys = self.key_meshes(&r.plan);
        self.ready = Some(Ok(r));
    }

    pub fn add_key(&mut self, face: usize, at: keymaster_core::glam::DVec2) {
        let Some(Ok(r)) = &mut self.ready else { return };
        let p = &mut r.plan;
        let j: Joint = joints::at_spot(&p.surf.m, &p.surf.tree, &p.pieces.faces, face, at, &p.joints, &p.settings);
        let why = j.problem;
        if let Some(w) = why {
            self.say(format!("No key fits there. {w}."), true);
        } else {
            p.joints.push(j);
            self.recheck_keys();
        }
    }

    pub fn can_cut(&self) -> bool {
        self.busy.is_none()
            && self.also.is_empty()
            && match self.tool {
                Tool::Printer => self.current().is_some_and(|p| !p.pin) && self.grid.iter().sum::<usize>() > 0,
                _ => !self.checking() && matches!(&self.ready, Some(Ok(r)) if r.plan.peel.is_none()),
            }
    }

    pub fn cut(&mut self) {
        if !self.can_cut() {
            return;
        }
        let Some(part) = self.current().cloned() else { return };
        let id = part.id;
        let beside = Beside::new(&self.parts, &[id]);
        if self.tool == Tool::Printer {
            let planes = self.grid_planes();
            let mut k = self.prefs.settings(false);
            if k.kind == Kind::Moving {
                // Blocks cut to fit a printer are glued.
                k.kind = Kind::Peg;
            }
            // Pieces are evenly long, so whatever the bed has beyond that is spare on both sides.
            let bed = DVec3::from(self.prefs.bed) - DVec3::new(2.0, 2.0, 1.0) * self.prefs.margin;
            let long = part.bounds.size() / DVec3::from(self.grid.map(|g| (g + 1) as f64));
            let spare = ((bed - long) / 2.0).max(DVec3::ZERO);
            self.work("Cutting to fit the printer", move || {
                let (parts, warnings) = model::many(&part, &planes, spare, &k, &beside);
                Done::Replaced { id, parts, warnings, what: "", was_cut: true }
            });
            return;
        }
        let Some(Ok(r)) = self.ready.take() else { return };
        // Nobody should have to look for a key that isn't there.
        let bare = r.plan.settings.kind != Kind::None && r.plan.joints.iter().all(|j| j.problem.is_some());
        let what = match r.plan.pieces.faces.len() {
            _ if !bare || self.tool == Tool::Shape => "",
            _ if r.plan.settings.kind == Kind::Moving => "Cut without a joint, as none fits there.",
            0 => "Cut. The parts are separate blocks that only touch, so there is no key between them.",
            _ if r.plan.unkeyed().1 > 0 => "Cut. The parts fit into each other, which lines them up without a key.",
            _ => "Cut without a key: where the parts meet is too small for one. Glue them there.",
        };
        self.work("Cutting and adding keys", move || {
            let (parts, warnings) = model::finish(&part, &r.plan, &beside);
            Done::Replaced { id, parts, warnings, what, was_cut: true }
        });
    }

    /// Colors for the pieces of a part: the one that stays where it is keeps the part's own, the
    /// others get ones nothing else has, as long as there are any.
    pub fn piece_colors(&self, from: &Part, pieces: usize, main: usize) -> Vec<usize> {
        let n = crate::theme::PARTS.len();
        let mut used: Vec<usize> = self.parts.iter().map(|p| p.color % n).collect();
        (0..pieces)
            .map(|i| {
                if i == main {
                    return from.color;
                }
                let next = (1..n).map(|k| (from.color + k) % n).min_by_key(|c| used.iter().filter(|u| *u == c).count()).unwrap_or(0);
                used.push(next);
                next
            })
            .collect()
    }

    /// What painted areas are shown in: the color of the part they become.
    pub fn paint_color(&self) -> [f32; 4] {
        if self.tool == Tool::Color && !self.taking_off() {
            return crate::render::rgba(crate::ink::shown(self.ink_now()));
        }
        if self.tool == Tool::Color {
            return crate::render::rgba(crate::theme::PARTS[self.current().map_or(0, |p| p.color) % crate::theme::PARTS.len()]);
        }
        let i = self.current().map_or(1, |p| self.piece_colors(p, 2, 0)[1]);
        crate::render::rgba(crate::theme::PARTS[i % crate::theme::PARTS.len()])
    }

    // ---- Files

    pub fn open_dialog(&mut self) {
        let mut d = rfd::FileDialog::new()
            .set_title("Open models")
            .add_filter("3D models", keymaster_core::io::EXTENSIONS);
        if let Some(f) = &self.prefs.folder {
            d = d.set_directory(f);
        }
        if let Some(f) = d.pick_files() {
            self.open(f);
        }
    }

    pub fn open(&mut self, files: Vec<PathBuf>) {
        if self.busy.is_some() || files.is_empty() {
            return;
        }
        self.prefs.folder = files[0].parent().map(|p| p.to_path_buf()).filter(|p| p.is_dir());
        let color = self.parts.len();
        self.work("Opening and checking the model", move || model::load(files, color));
    }

    pub fn export(&mut self, parts: Vec<Part>) {
        if parts.is_empty() || self.busy.is_some() {
            return;
        }
        let format = self.prefs.format;
        let name = if parts.len() == 1 {
            parts[0].name.clone()
        } else {
            let n = &parts[0].name;
            n.trim_end_matches(|c: char| c.is_ascii_digit() || c == ' ').to_string() + " parts"
        };
        let name = keymaster_core::io::safe_name(&name);
        let mut d = rfd::FileDialog::new().set_title("Export parts");
        if let Some(f) = &self.prefs.folder {
            d = d.set_directory(f);
        }
        let to = match format {
            Format::Stl if parts.len() > 1 => d.set_title("Choose a folder for the STL files").pick_folder(),
            _ => {
                let (label, ext) = match format {
                    Format::Stl => ("STL", "stl"),
                    Format::ThreeMf | Format::Together => ("3MF", "3mf"),
                    Format::Zip => ("ZIP of STL files", "zip"),
                };
                d.add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).save_file()
            }
        };
        match to {
            Some(to) => self.export_to(parts, format, to),
            None => self.leaving = false,
        }
    }

    pub fn export_to(&mut self, parts: Vec<Part>, format: Format, to: PathBuf) {
        // A folder of STL files must not quietly replace what is there.
        if to.is_dir() {
            let list: Vec<_> = parts.iter().map(|p| (p.name.clone(), p.mesh())).collect();
            let clash = keymaster_core::io::unique_names(&list).into_iter().find(|(n, _)| to.join(format!("{n}.stl")).exists());
            if let Some((n, _)) = clash {
                self.leaving = false;
                return self.say(format!("{n}.stl is already in that folder. Choose an empty folder, or rename the part."), true);
            }
        }
        if matches!(format, Format::Stl | Format::Zip) && parts.iter().any(|p| p.coat.is_some()) {
            self.say("STL files can't hold colors. Export as 3MF to keep them.", false);
        }
        self.work("Saving", move || model::save(parts, format, to));
    }

    // ---- Whole-part changes

    pub fn transform(&mut self, m: DAffine3) {
        if let Some(p) = self.current().cloned() {
            self.work("Changing the model", move || model::transform(&p, m));
        }
    }

    /// Resizes the chosen part, or all of them with their gaps kept.
    pub fn rescale(&mut self) {
        let by = self.scale / 100.0;
        if (by - 1.0).abs() < 1e-9 {
            return;
        }
        if self.scale_one || !self.several() {
            self.turn(keymaster_core::glam::DMat3::from_diagonal(DVec3::splat(by)));
        } else {
            let parts = self.parts.clone();
            self.work("Resizing the parts and making their keys again", move || crate::resize::resized(parts, by));
        }
    }

    /// Whether there is more than one part, besides loose dowels.
    pub fn several(&self) -> bool {
        self.parts.iter().filter(|p| !p.pin).count() > 1
    }

    /// Transforms about the part's middle, then stands it on the floor.
    pub fn turn(&mut self, m: keymaster_core::glam::DMat3) {
        let Some(p) = self.current() else { return };
        let c = p.bounds.center();
        let mut b = Aabb::EMPTY;
        p.mesh().v.iter().for_each(|v| b.add(m * (*v - c)));
        let to = DVec3::new(c.x, c.y, p.bounds.min.z - b.min.z);
        self.transform(DAffine3 { matrix3: m, translation: to - m * c });
    }

    pub fn separate(&mut self) {
        if let Some(p) = self.current().cloned() {
            let beside = Beside::new(&self.parts, &[p.id]);
            self.work("Looking for loose pieces", move || model::separate(&p, &beside));
        }
    }

    pub fn unite(&mut self) {
        if let Some(p) = self.current().cloned() {
            self.work("Merging shells", move || model::unite(&p));
        }
    }

    pub fn remove(&mut self, ids: &[u64]) {
        self.remember();
        self.parts.retain(|p| !ids.contains(&p.id));
        self.saved = false;
        self.after_history();
        self.saved = self.parts.is_empty();
    }

    fn fit_keys_to_model(&mut self) {
        // Large figures want sturdier keys: about a twentieth of the longest side.
        let s = bounds(&self.parts).size().max_element();
        self.prefs.largest = (s * 0.05).clamp(4.0, 16.0).round();
        self.prefs.follow = (s * 0.06).clamp(1.0, 40.0);
        self.prefs.brush_size = (s * 0.03).clamp(0.5, 20.0);
    }

    // ---- Printer grid

    pub fn count_grid(&mut self) {
        if let Some(p) = self.current() {
            let planes = fit::planes(p.bounds.min, p.bounds.max, self.prefs.bed.into(), self.prefs.margin);
            self.grid = [DVec3::X, DVec3::Y, DVec3::Z].map(|a| planes.iter().filter(|p| p.1 == a).count());
        }
    }

    pub fn grid_planes(&self) -> Vec<(DVec3, DVec3)> {
        let Some(p) = self.current() else { return vec![] };
        [DVec3::X, DVec3::Y, DVec3::Z]
            .into_iter()
            .enumerate()
            .flat_map(|(k, n)| fit::even(p.bounds.min, p.bounds.max, k, self.grid[k]).into_iter().map(move |o| (o, n)))
            .collect()
    }

    pub fn fits_bed(&self, b: &Aabb) -> bool {
        let s = b.size();
        let m = self.prefs.margin;
        let bed = self.prefs.bed;
        let ok = |x: f64, y: f64| x <= bed[0] - 2.0 * m && y <= bed[1] - 2.0 * m;
        s.z <= bed[2] - m + 1e-6 && (ok(s.x - 1e-6, s.y - 1e-6) || ok(s.y - 1e-6, s.x - 1e-6))
    }

    // ---- Painting

    /// Whether the brush erases right now.
    pub fn erasing(&self) -> bool {
        // Color is taken off by painting with none, see `ink`.
        self.tool != Tool::Color && self.erase ^ self.ctx.input(|i| i.modifiers.shift)
    }

    /// Paint for the current part, started if need be.
    pub fn paint_on(&mut self) -> Option<&mut Paint> {
        let s = self.current().filter(|p| !p.pin)?.surf.clone();
        if self.paint.as_ref().is_none_or(|p| !Arc::ptr_eq(&p.surf, &s)) {
            self.paint = Some(Paint::new(&s));
        }
        self.paint.as_mut()
    }

    pub fn begin_paint(&mut self) {
        self.folds.done.clear();
        let coat = self.current().and_then(|p| p.coat.clone());
        if let Some(p) = self.paint_on() {
            let s = (p.surf.clone(), coat, p.mask.clone(), p.pulls.clone());
            p.undo.push(s);
            p.grown = 0;
            if p.undo.len() > 30 {
                p.undo.remove(0);
            }
        }
    }

    /// Same shape, finer triangles: swapped in without a history step.
    pub fn replace_surface(&mut self, s: Arc<Surface>, coat: Option<Arc<Coat>>) {
        let id = self.selected;
        if let Some(p) = self.parts.iter_mut().find(|p| Some(p.id) == id) {
            let was = std::mem::replace(&mut p.surf, s.clone());
            p.coat = coat;
            self.keep_parts(&was, &s);
        }
        self.trim_gpu();
    }

    pub fn refine(&mut self, longest: impl Fn(&TriMesh, usize) -> f64) -> bool {
        let coat = self.current().and_then(|p| p.coat.clone());
        let Some(p) = self.paint_on() else { return false };
        let (s, coat) = match coat {
            None => (p.surf.clone().refined(longest, &mut p.mask), None),
            Some(c) => {
                let mut both: Vec<(bool, u32)> = p.mask.iter().copied().zip(0..).collect();
                let s = p.surf.clone().refined(longest, &mut both);
                let from: Vec<u32> = both.iter().map(|b| b.1).collect();
                if s.is_some() {
                    p.mask = both.into_iter().map(|b| b.0).collect();
                }
                (s, Some(Arc::new(c.picked(&from))))
            }
        };
        let Some(s) = s.map(Arc::new) else { return false };
        p.surf = s.clone();
        self.replace_surface(s, coat);
        self.repaint_mask();
        true
    }

    /// Sends the whole mask to the graphics card.
    pub fn repaint_mask(&mut self) {
        let (asked, mine) = (self.asked_tris(), self.way().is_some());
        let Some(p) = &self.paint else { return };
        let key = Arc::as_ptr(&p.surf) as usize;
        let g = self.gpu.entry(key).or_insert_with(|| self.render.upload(&p.surf.m, Some(&p.surf.nb)));
        // What is lit up belongs to the surface in hand, which may just have been divided.
        let over: &[usize] = if !asked.is_empty() { &asked } else if self.folds.tris.last().is_some_and(|t| *t < p.mask.len()) { &self.folds.tris } else { &[] };
        // Colored as far as the cut really goes, once that is known.
        let (edge, left): (&[_], &[usize]) = match &self.ready {
            Some(Ok(r)) if self.answered == self.ticket && Arc::ptr_eq(&r.plan.surf, &p.surf) && matches!(self.drag, crate::viewport::Drag::None | crate::viewport::Drag::Way { .. }) => (&r.plan.edge, &r.plan.left),
            _ => (&[], &[]),
        };
        let red: Vec<usize>;
        // Red is for what needs a look: missed spots, or else paint that isn't cut off or gets caught.
        self.render.paint_all(g, &p.mask, edge, if p.marked { &p.missed.0 } else if let Some(w) = p.way.as_ref().filter(|_| mine) {
            red = w.caught.iter().chain(left).copied().collect();
            &red
        } else { left }, over);
    }

    /// One touch of the brush. `eye` and `dir` are a ray in the part's own space.
    pub fn dab(&mut self, eye: DVec3, dir: DVec3, erase: bool) {
        let kind = self.prefs.brush;
        if kind == BrushKind::Fill {
            return self.dab_areas(eye, dir, erase);
        }
        let r = self.prefs.brush_size;
        let Some(p) = self.paint_on() else { return };
        let Some(mut hit) = p.surf.pick(eye, dir) else { return };
        {
            let at = hit.p;
            // Only coarse triangles need splitting; dense sculpts skip the search.
            let under = p.surf.tree.in_sphere(&p.surf.m, at, r);
            let long = move |m: &TriMesh, t: usize| {
                let [a, b, c] = m.tri(t);
                a.distance(b).max(b.distance(c)).max(c.distance(a))
            };
            // Finer where the brush ends, so its edge comes out round.
            let limit = move |m: &TriMesh, t: usize| {
                let near = closest_on_tri(at, m.tri(t)).distance(at);
                if near >= r * 1.15 {
                    f64::INFINITY
                } else if near < r && m.tri(t).iter().any(|p| p.distance(at) > r) {
                    r * RIM
                } else {
                    r * 0.4
                }
            };
            if under.iter().any(|&t| long(&p.surf.m, t) > limit(&p.surf.m, t)) && self.refine(limit) {
                let Some(h) = self.paint.as_ref().and_then(|p| p.surf.pick(eye, dir)) else { return };
                hit = h;
            }
        }
        let Some(p) = &mut self.paint else { return };
        let mut tris = match kind {
            BrushKind::Surface => p.surf.brush(&hit, r, true),
            BrushKind::Ball => p.surf.brush(&hit, r, false),
            BrushKind::Fill | BrushKind::Box | BrushKind::Lasso => return,
        };
        tris.retain(|&t| p.mask[t] == erase);
        self.dab_on(tris, erase);
    }

    /// One touch of Fill.
    fn dab_areas(&mut self, eye: DVec3, dir: DVec3, erase: bool) {
        let Some(s) = self.paint_on().map(|p| p.surf.clone()) else { return };
        if !s.areas_known() {
            return self.read_folds();
        }
        let mut under = self.fill_at(&s, eye, dir);
        under.retain(|a| !self.folds.done.contains(a));
        let Some(d) = self.division(&s).filter(|_| !under.is_empty()) else { return };
        let mut tris = s.in_areas(&d, &under);
        self.folds.done.extend(under);
        let Some(p) = &self.paint else { return };
        tris.retain(|&t| p.mask[t] == erase);
        self.dab_on(tris, erase);
    }

    fn dab_on(&mut self, tris: Vec<usize>, erase: bool) {
        let Some(p) = self.paint.as_mut().filter(|_| !tris.is_empty()) else { return };
        tris.iter().for_each(|&t| p.mask[t] = !erase);
        p.let_go(tris.iter().copied());
        p.changes += 1;
        if tris.len() > 20_000 {
            self.repaint_mask();
        } else if let Some(g) = self.gpu.get(&(Arc::as_ptr(&p.surf) as usize)) {
            self.render.paint_some(g, &tris, !erase);
        }
    }

    pub fn change_mask(&mut self, f: impl Fn(bool) -> bool) {
        self.begin_paint();
        if let Some(p) = &mut self.paint {
            p.mask.iter_mut().for_each(|m| *m = f(*m));
            // On swapped sides the same place is the other way.
            if !p.any() {
                p.unshift();
            } else if f(false) {
                p.shift = -p.shift;
                p.pulls.iter_mut().for_each(|p| p.by = -p.by);
            }
            p.stops.clear();
            p.line.clear();
        }
        self.look_over(false);
        self.repaint_mask();
        self.preview();
    }

    /// Looks for missed spots in the background once the paint has changed. With `close`, slivers
    /// too thin to hit with the pointer are painted right away.
    pub fn look_over(&mut self, close: bool) {
        let wide = self.prefs.gap_width;
        let Some(size) = self.current().map(|p| p.bounds.size().length()) else { return };
        let (tx, ctx) = self.sender();
        let Some(p) = &mut self.paint else { return };
        p.changes += 1;
        p.missed = Default::default();
        p.marked = false;
        p.looking = p.any();
        if !p.looking {
            return;
        }
        let (on, changes, mut mask) = (p.surf.clone(), p.changes, p.mask.clone());
        std::thread::spawn(move || {
            let found = guarded(|| {
                let slivers = if close { on.gaps(&mask, size * SLIVER, false) } else { vec![] };
                slivers.iter().for_each(|&t| mask[t] = true);
                let missed = on.gaps(&mask, wide, true);
                let spots = on.spots(&missed);
                (slivers, missed, spots)
            });
            let (close, missed, spots) = found.unwrap_or_default();
            let _ = tx.send(Done::Missed { on, changes, close, missed, spots });
            ctx.request_repaint();
        });
    }

    fn missed(&mut self, on: Arc<Surface>, changes: u64, close: Vec<usize>, missed: (Vec<usize>, usize)) {
        let Some(p) = self.paint.as_mut().filter(|p| Arc::ptr_eq(&p.surf, &on) && p.changes == changes) else { return };
        p.looking = false;
        p.missed = missed;
        if !close.is_empty() {
            close.iter().for_each(|&t| p.mask[t] = true);
            self.repaint_mask();
            self.preview();
        }
        self.mark_missed();
    }

    /// Whether the painted area is what would be cut off. The Part and Slice tools show it too,
    /// until something is picked with them.
    pub fn paint_shown(&self) -> bool {
        self.tool.painting() || (self.tool.picking() && self.plane.is_none() && self.paint.as_ref().is_some_and(|p| p.any()))
    }

    /// A new pick takes the place of the paint. Undo brings that back.
    pub fn drop_paint(&mut self) {
        if self.paint.as_ref().is_some_and(|p| p.any()) {
            self.begin_paint();
            if let Some(p) = &mut self.paint {
                p.mask.fill(false);
                p.unshift();
            }
            self.look_over(false);
            self.repaint_mask();
        }
    }

    /// Paints exactly these triangles.
    pub fn select_all(&mut self, mask: Vec<bool>) {
        self.begin_paint();
        let Some(p) = self.paint.as_mut().filter(|p| p.mask.len() == mask.len()) else { return };
        p.mask = mask;
        p.unshift();
        self.look_over(false);
        self.repaint_mask();
        self.preview();
    }

    /// Turns flat cuts and areas into painted area. Alone they replace what is painted. With a spot, the
    /// last one is added, or taken out where that spot is painted already.
    pub fn add_to_paint(&mut self, cuts: Vec<Taken>, toggle: Option<DVec3>) {
        let fresh = toggle.is_none() || cuts.len() > 1;
        self.change_paint("Selecting", move |s, mut mask| {
            if fresh {
                mask.fill(false);
            }
            let last = cuts.len() - 1;
            let mut finer: Option<Surface> = None;
            for (i, cut) in cuts.into_iter().enumerate() {
                let on = finer.as_ref().unwrap_or(s);
                let (next, was, taken) = match cut {
                    Taken::Cut(o, n, only) => {
                        let Ok((m, was, taken)) = on.cut_area(o, n, &only, &mask) else { continue };
                        (Some(on.divided_into(m)), was, taken)
                    }
                    Taken::Area(picks, i) => (None, std::mem::take(&mut mask), picks.triangles(on, i)),
                };
                let now = next.as_ref().unwrap_or(on);
                let spot = toggle.filter(|_| i == last).and_then(|p| now.tree.nearest(&now.m, p));
                let erase = spot.is_some_and(|h| was[h.tri]);
                mask = was.iter().zip(&taken).map(|(w, t)| if *t { !erase } else { *w }).collect();
                finer = next.or(finer);
            }
            (finer.map(|s| s.m), mask)
        });
    }

    /// Nothing can be cut as painted, so what was missed is worth pointing out.
    pub fn blocked(&self) -> bool {
        self.paint_shown() && !self.checking() && self.busy.is_none() && match &self.ready {
            Some(Ok(r)) => r.plan.peel.is_some(),
            Some(Err(_)) => self.paint.as_ref().is_some_and(|p| p.any()),
            None => false,
        }
    }

    /// Marks what Fill gaps would paint while the pointer is on it.
    pub fn ask_missed(&mut self, on: bool) {
        if let Some(p) = self.paint.as_mut().filter(|p| p.asked != on) {
            p.asked = on;
            self.mark_missed();
        }
    }

    fn mark_missed(&mut self) {
        let mark = self.blocked() && self.tool != Tool::Part || self.paint.as_ref().is_some_and(|p| p.asked);
        if let Some(p) = self.paint.as_mut().filter(|p| p.marked != (mark && !p.missed.0.is_empty())) {
            p.marked ^= true;
            self.repaint_mask();
        }
    }

    /// Changes the paint in the background: gets the surface and what is painted.
    pub fn change_paint(&mut self, what: &'static str, f: impl FnOnce(&Surface, Vec<bool>) -> (Option<TriMesh>, Vec<bool>) + Send + 'static) {
        if self.busy.is_some() {
            return;
        }
        let Some(p) = self.paint_on() else { return };
        let (on, mask) = (p.surf.clone(), p.mask.clone());
        let coat = self.current().and_then(|p| p.coat.clone());
        self.work(what, move || {
            let (finer, mask) = f(&on, mask);
            let finer = finer.map(|m| {
                let coat = color::matched(&[(&*on, coat.as_deref())], &m).map(Arc::new);
                (Arc::new(on.divided_into(m)), coat)
            });
            Done::Painted { finer, mask, on }
        });
    }

    fn painted(&mut self, on: Arc<Surface>, finer: Option<(Arc<Surface>, Option<Arc<Coat>>)>, mask: Vec<bool>) {
        if !self.paint.as_ref().is_some_and(|p| Arc::ptr_eq(&p.surf, &on)) {
            return;
        }
        // Saying nothing would look like the mouse wasn't heard.
        if let Some((erase, true)) = self.paint.as_mut().and_then(|p| p.framed.take().map(|e| (e, finer.is_none() && p.mask == mask))) {
            return self.say(if erase { "Nothing in there is painted." } else { "There is nothing new to paint in there. Draw round a piece of the model you can see, or choose “Behind it too”." }, true);
        }
        let grown = self.paint.as_mut().map_or(0, |p| if std::mem::take(&mut p.growing) { p.grown + 1 } else { 0 });
        self.begin_paint();
        if let Some(p) = &mut self.paint {
            p.grown = grown;
            let was = std::mem::replace(&mut p.mask, mask);
            if let Some((s, _)) = &finer {
                p.surf = s.clone();
            }
            if !p.pulls.is_empty() {
                let near = |t: &usize| p.pulls.iter().any(|q| p.surf.m.centroid(*t).distance(q.at) < q.reach);
                let was = |t: usize| if finer.is_none() { was[t] } else { on.tree.nearest(&on.m, p.surf.m.centroid(t)).is_some_and(|h| was[h.tri]) };
                let new: Vec<usize> = (0..p.mask.len()).filter(near).filter(|&t| was(t) != p.mask[t]).collect();
                p.let_go(new.into_iter());
            }
            p.pulls.append(&mut self.inks.back);
            if let Some((s, coat)) = finer {
                self.replace_surface(s, coat);
            }
        }
        if self.tool == Tool::Color {
            return self.color_painted();
        }
        self.look_over(false);
        self.repaint_mask();
        self.preview();
    }

    pub fn fill_gaps(&mut self) {
        let wide = self.prefs.gap_width;
        self.change_paint("Filling gaps", move |s, mut mask| {
            s.gaps(&mask, wide, true).into_iter().for_each(|t| mask[t] = true);
            (None, mask)
        });
    }

    /// Takes the area next to the painted one that belongs to it most, or lets go of the one that
    /// belongs to it least. Where there is none, the edge moves a little instead.
    pub fn grow_paint(&mut self, out: bool) {
        if self.busy.is_some() || !self.paint.as_ref().is_some_and(|p| p.any()) {
            return;
        }
        let grown = self.paint.as_ref().map_or(0, |p| p.grown);
        if !out && grown > 0 {
            return self.undo();
        }
        let level = self.prefs.area_size / 100.0;
        let Some(by) = self.current().map(|p| p.bounds.size().length() * GROW) else { return };
        self.change_paint(if out { "Growing the selection" } else { "Shrinking the selection" }, move |s, mut mask| {
            let turn = |m: &mut Vec<bool>| m.iter_mut().filter(|_| !out).for_each(|m| *m = !*m);
            turn(&mut mask);
            let mut finer = None;
            match s.next_area(&s.areas().divide(level), &mask) {
                Some(l) => l.into_iter().for_each(|t| mask[t] = true),
                None => (finer, mask) = s.grow(&mask, by),
            }
            turn(&mut mask);
            (finer, mask)
        });
        if let Some(p) = self.paint.as_mut().filter(|_| out) {
            p.growing = true;
        }
    }

    /// Paints or erases what is inside a frame drawn on the screen.
    pub fn paint_frame(&mut self, rect: egui::Rect, outline: Vec<Pos2>, erase: bool) {
        let Some(off) = self.current().filter(|p| !p.pin).map(|p| self.part_offset(p)) else { return };
        let all = outline.iter().fold(egui::Rect::NOTHING, |r, p| r.union(egui::Rect::from_min_max(*p, *p)));
        if outline.len() < 3 || all.width().max(all.height()) < 4.0 {
            return;
        }
        let (cam, section, behind) = (self.cam, self.section, self.prefs.behind);
        let line: Vec<DVec2> = outline.iter().map(|p| DVec2::new(p.x as f64, p.y as f64)).collect();
        if let Some(p) = self.paint_on() {
            p.framed = Some(erase);
        }
        self.change_paint("Selecting", move |s, mut mask| {
            let flat = |p: DVec3| cam.project(rect, p + off).map(|p| DVec2::new(p.x as f64, p.y as f64));
            // Fine where the frame passes, so the paint ends where it was drawn.
            let cell = cam.pixel(rect, s.m.bounds().center() + off) * 6.0;
            let crossed = |m: &TriMesh, t: usize| {
                let [a, b, c] = m.tri(t);
                if a.distance(b).max(b.distance(c)).max(c.distance(a)) <= cell || (!behind && m.normal(t).dot(cam.eye() - off - a) <= 0.0) {
                    return f64::INFINITY;
                }
                let on = [a, b, c].map(flat);
                let [Some(a), Some(b), Some(c)] = on else { return f64::INFINITY };
                if crosses(&line, [a, b, c]) { cell } else { f64::INFINITY }
            };
            let finer = s.refine(crossed, &mut mask).map(Surface::new);
            let on = finer.as_ref().unwrap_or(s);
            let sight = |p: DVec3| {
                let d = (p + off - cam.eye()).normalize_or(DVec3::Z);
                let hidden = section.map(|s| s.plane()).is_some_and(|(n, at)| (p + off).dot(n) > at + 1e-6);
                let o = if hidden { None } else { crate::viewport::into_view(section, cam.eye(), d) };
                Some((o? - off, d))
            };
            on.framed(&line, flat, (!behind).then_some(&sight)).into_iter().for_each(|t| mask[t] = !erase);
            (finer.map(|s| s.m), mask)
        });
    }

    /// Whether there is anything to clear.
    pub fn can_clear(&self) -> bool {
        self.busy.is_none() && !self.parts.is_empty() && (self.placing_key || self.tugging || !self.also.is_empty() || match self.tool {
            Tool::Part | Tool::Slice if self.plane.is_some() => true,
            Tool::Part | Tool::Slice | Tool::Paint | Tool::Outline => self.paint.as_ref().is_some_and(|p| p.any() || !p.stops.is_empty()),
            Tool::Plane | Tool::Printer => true,
            Tool::Joint => self.joinery.open.is_some(),
            Tool::Color => false,
            Tool::Shape => self.shaping.at.is_some(),
            Tool::Flatten => self.flat.by > 0.0,
        })
    }

    /// Lets go of what was set up last: more chosen parts first, then a line being drawn, then the
    /// cut or the paint. Paint comes back with undo.
    pub fn clear(&mut self) {
        if !self.can_clear() {
            return;
        }
        if std::mem::take(&mut self.placing_key) || std::mem::take(&mut self.tugging) {
            return;
        }
        if !self.also.is_empty() {
            self.also.clear();
            return self.preview();
        }
        match self.tool {
            Tool::Part | Tool::Slice if self.plane.is_some() => {
                self.natural.choice = None;
                self.plane = None;
                self.only.clear();
                self.preview();
            }
            Tool::Part | Tool::Slice | Tool::Paint | Tool::Outline => match self.paint.as_mut().filter(|p| !p.stops.is_empty()) {
                Some(p) => {
                    p.stops.clear();
                    p.line.clear();
                }
                None => {
                    self.erase = false;
                    self.change_mask(|_| false);
                }
            },
            Tool::Plane => {
                self.center_plane(None);
                self.preview();
            }
            Tool::Printer => self.count_grid(),
            Tool::Joint => self.let_go(),
            Tool::Color => {}
            Tool::Shape => {
                self.shaping.at = None;
                self.preview();
            }
            Tool::Flatten => self.set_flat(0.0),
        }
    }

    /// How far beside a fold a single point of the outline is a slip.
    fn snap_height(&self) -> Option<f64> {
        let size = self.current()?.bounds.size().length();
        self.prefs.snap.then(|| (size / 60.0).max(self.prefs.material().thinnest * 3.0))
    }

    /// Where a point of the outline lands that is clicked close to a fold or an edge.
    pub fn fold_near(&self, h: &keymaster_core::bvh::Hit) -> Option<DVec3> {
        let p = self.current().filter(|_| self.prefs.snap)?;
        let reach = self.cam.pixel(self.view, h.p + self.part_offset(p)) * 14.0;
        // Closer than the thinnest wall there is nothing to print between the seam and the fold.
        let reach = reach.max(self.prefs.material().thinnest);
        self.paint.as_ref().map_or(&p.surf, |p| &p.surf).crease_near(h, reach.min(p.bounds.size().length() / 40.0))
    }

    /// Next corner of a drawn outline; clicking the first one again closes it.
    pub fn outline_click(&mut self, eye: DVec3, dir: DVec3, close: bool) {
        let snap = self.snap_height();
        let Some(size) = self.current().map(|p| p.bounds.size().length()) else { return };
        let Some(p) = self.paint_on() else { return };
        let fine = size / 90.0;
        if !close {
            let Some(h) = p.surf.pick(eye, dir) else { return };
            let fold = self.fold_near(&h);
            let at = fold.unwrap_or(h.p);
            self.refine(move |m, i| if closest_on_tri(at, m.tri(i)).distance(at) < fine * 2.0 { fine } else { f64::INFINITY });
            let p = self.paint.as_mut().unwrap();
            let Some(h) = p.surf.pick(eye, dir) else { return };
            let c = fold.and_then(|q| p.surf.creased_corner(q, h.tri, q.distance(h.p).max(fine))).unwrap_or_else(|| p.surf.nearest_corner(&h));
            if p.stops.last() == Some(&c) {
                return;
            }
            p.stops.push(c);
        } else if p.stops.len() < 3 {
            return self.say("Click at least three points before closing the outline.", true);
        }
        // Coarse models get finer triangles along the line, so it can run straight.
        for _ in 0..4 {
            let p = self.paint.as_mut().unwrap();
            p.line = route(&p.surf, &p.stops, close, snap);
            let on: std::collections::HashSet<u32> = p.line.iter().copied().collect();
            if !self.refine(|m, i| if m.t[i].iter().any(|k| on.contains(k)) { fine } else { f64::INFINITY }) {
                break;
            }
        }
        if close {
            let p = self.paint.as_mut().unwrap();
            p.line = route(&p.surf, &p.stops, true, snap);
            let inside = p.surf.enclosed(&p.line);
            p.stops.clear();
            p.line.clear();
            match inside {
                Some(tris) => {
                    self.begin_paint();
                    let p = self.paint.as_mut().unwrap();
                    tris.into_iter().for_each(|t| p.mask[t] = true);
                    self.look_over(false);
                    self.repaint_mask();
                    self.preview();
                }
                None => self.say("That outline doesn't close off an area. Take it all the way around the part.", true),
            }
        }
    }

    pub fn outline_back(&mut self) {
        let snap = self.snap_height();
        if let Some(p) = &mut self.paint {
            p.stops.pop();
            p.line = route(&p.surf, &p.stops, false, snap);
        }
    }

    /// A click on a limb puts the plane squarely across it.
    pub fn across_limb(&mut self, eye: DVec3, dir: DVec3) {
        let Some(p) = self.current().filter(|p| !p.pin) else { return };
        let found = p.surf.pick(eye, dir).and_then(|h| p.surf.limb(&h).map(|l| (h.p, l)));
        match found {
            Some((at, (o, n))) => {
                self.drop_paint();
                self.plane = Some((o, n));
                self.only = vec![at];
                self.preview();
            }
            None => self.say("No way around the model was found there. Try a narrower spot.", true),
        }
    }
}

fn route(s: &Surface, stops: &[u32], close: bool, snap: Option<f64>) -> Vec<u32> {
    let n = stops.len();
    let legs = if close { n } else { n.saturating_sub(1) };
    let mut out = Vec::new();
    for i in 0..legs {
        if let Some(p) = s.path(stops[i], stops[(i + 1) % n], snap.is_some()) {
            out.extend(&p[..p.len() - 1]);
        }
    }
    if !close {
        out.extend(stops.last());
    }
    match snap {
        Some(high) => s.without_spurs(&out, stops, close, high),
        None => out,
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _: &Context, raw: &mut egui::RawInput) {
        if self.script.is_some() {
            raw.events.append(&mut self.feed.0);
        }
    }

    fn save(&mut self, s: &mut dyn eframe::Storage) {
        if self.script.is_none() {
            eframe::set_value(s, "prefs", &self.prefs);
        }
    }

    /// Scripts leave the person's settings alone.
    fn persist_egui_memory(&self) -> bool {
        self.script.is_none()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.dark = ui.visuals().dark_mode;
        self.poll();
        self.follow_tug();
        self.follow_way();
        self.follow_edge();
        self.resync_joint();
        self.find_joints();
        self.follow_flat();
        crate::script::step(self);
        self.keys_and_drops();
        self.panels(ui);
        if self.ctx.input(|i| i.viewport().close_requested()) && !self.saved && !self.leaving && self.script.is_none() {
            self.ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.dialog = Dialog::Quit;
        }
    }
}
