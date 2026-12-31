//! A key shape of your own, from the outline of any small model.

use crate::app::{App, Prefs, SHAPES};
use crate::model::{guarded, Done};
use crate::theme::{self, hint};
use eframe::egui::*;
use egui_phosphor::regular as icon;
use keymaster_core::glam::DVec2;
use keymaster_core::joints::Shape;
use keymaster_core::mesh::TriMesh;
use keymaster_core::own::{outline_of, Own};
use std::path::PathBuf;

/// Settings remember it by this place, right after the others.
pub const OWN: u8 = SHAPES.len() as u8;

/// An outline from a file, its name, and whether something in it was filled.
pub type Brought = (Vec<DVec2>, String, bool);

impl Prefs {
    /// The key shape in use. One of your own that was never loaded is a square.
    pub fn key_shape(&self) -> Shape {
        if self.shape == OWN { self.own_shape().unwrap_or(Shape::Square) } else { SHAPES[self.shape as usize % SHAPES.len()].0 }
    }

    pub fn own_shape(&self) -> Option<Shape> {
        (self.own.len() > 2).then(|| Shape::Own(Own::new(&self.own.iter().map(|p| DVec2::from(*p)).collect::<Vec<_>>())))
    }
}

/// What a shape is called.
pub fn title(s: Shape) -> &'static str {
    SHAPES.iter().find(|x| x.0 == s).map_or("Your own", |x| x.1)
}

fn read(from: &PathBuf) -> Result<Brought, String> {
    let l = keymaster_core::io::load(from)?;
    let name = l.first().map_or_else(String::new, |l| l.name.clone());
    let mut m = TriMesh::default();
    l.iter().for_each(|l| m.append(&l.mesh));
    m.weld();
    let (line, filled) = outline_of(&m)?;
    Ok((line, name, filled))
}

impl App {
    pub fn ask_own_shape(&mut self) {
        let mut d = rfd::FileDialog::new().set_title("Open a key shape").add_filter("3D models", keymaster_core::io::EXTENSIONS);
        if let Some(f) = &self.prefs.folder {
            d = d.set_directory(f);
        }
        match d.pick_file() {
            Some(f) => self.load_own_shape(f),
            // Nothing to show for it, so the plain one it was.
            None if self.prefs.own.is_empty() => {
                self.prefs.shape = 0;
                self.refresh_keys();
            }
            None => {}
        }
    }

    pub fn load_own_shape(&mut self, from: PathBuf) {
        self.work("Reading the key shape", move || Done::OwnShape(guarded(|| read(&from)).unwrap_or_else(Err)));
    }

    pub fn own_shape_read(&mut self, r: Result<Brought, String>) {
        match r {
            Ok((l, name, filled)) => {
                self.prefs.own = l.iter().map(|p| p.to_array()).collect();
                self.prefs.own_name = name;
                self.prefs.shape = OWN;
                self.keys_by_hand = false;
                self.refresh_keys();
                let more = if filled { " Places hidden behind its edges were filled, so it slides in." } else { "" };
                self.say(format!("Keys have the shape of “{}” now.{more}", self.prefs.own_name), false);
            }
            Err(e) => {
                if self.prefs.own.is_empty() {
                    self.prefs.shape = 0;
                }
                self.say(e, true);
            }
        }
    }

    /// The shape as it is, and a way to another one.
    pub fn own_shape_settings(&mut self, ui: &mut Ui) {
        let pal = theme::of(ui);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(64.0, 64.0), Sense::hover());
            ui.painter().rect(r, 8.0, pal.card, Stroke::new(1.0, pal.line), StrokeKind::Inside);
            let far = self.prefs.own.iter().flatten().fold(0.0f64, |a, x| a.max(x.abs())).max(1e-6);
            let at = |p: &[f64; 2]| r.center() + vec2(p[0] as f32, -p[1] as f32) * (25.0 / far as f32);
            let n = self.prefs.own.len();
            if n > 2 {
                let l: Vec<Pos2> = self.prefs.own.iter().map(at).collect();
                // Seen whole from the middle, so triangles from there fill it.
                let mut m = Mesh::default();
                m.colored_vertex(r.center(), pal.accent);
                l.iter().for_each(|p| m.colored_vertex(*p, pal.accent));
                (0..n as u32).for_each(|i| m.add_triangle(0, i + 1, (i + 1) % n as u32 + 1));
                ui.painter().add(m);
            }
            ui.vertical(|ui| {
                ui.add(Label::new(theme::bold(if n > 2 { self.prefs.own_name.as_str() } else { "No shape yet" })).truncate());
                if ui.button(format!("{}  Open a shape", icon::FOLDER_OPEN)).on_hover_text("Any small STL, OBJ or 3MF model that stands upright").clicked() {
                    self.ask_own_shape();
                }
            });
        });
        hint(ui, "The outline of a small model as seen from above, halfway up. Its size comes from the settings here.");
    }
}

/// A star, to try things with.
pub fn star() -> Shape {
    let l: Vec<DVec2> = (0..10).map(|i| DVec2::from_angle(std::f64::consts::TAU * i as f64 / 10.0) * if i % 2 == 0 { 7.0 } else { 3.5 }).collect();
    Shape::Own(Own::new(&keymaster_core::own::plain(&l).map_or(l, |l| l.0)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use keymaster_core::glam::DVec3;
    use keymaster_core::mesh::box_mesh;

    /// From a file to the settings and back, also after the program was closed.
    #[test]
    fn a_shape_from_a_file_is_remembered() {
        let f = std::env::temp_dir().join(format!("keymaster-own-{}.stl", std::process::id()));
        std::fs::write(&f, keymaster_core::io::stl_bytes(&box_mesh(DVec3::ZERO, DVec3::new(9.0, 6.0, 5.0)))).unwrap();
        let (l, _, filled) = read(&f).unwrap();
        std::fs::remove_file(&f).unwrap();
        assert!(!filled);
        let mut p = Prefs { shape: OWN, ..Prefs::default() };
        assert_eq!(p.settings(false).shape, Shape::Square, "nothing loaded yet");
        p.own = l.iter().map(|p| p.to_array()).collect();
        let s = p.settings(false).shape;
        assert!(matches!(s, Shape::Own(o) if o.line() == l) && title(s) == "Your own");
        let again: Prefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(again.settings(false).shape, s);
        assert!(read(&PathBuf::from("/nowhere/key.stl")).is_err());
    }
}
