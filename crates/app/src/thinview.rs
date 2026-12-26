//! Thin spots: walls too thin to print, shown in red over the parts.

use crate::app::App;
use crate::model::{guarded, Done};
use crate::render::GpuMesh;
use keymaster_core::mesh::TriMesh;
use keymaster_core::thin::thin;
use std::collections::HashMap;
use std::sync::Arc;

/// The thin walls of one surface, lifted a hair so they show on top of it.
pub struct Found {
    pub mesh: TriMesh,
    /// The thinnest, where there is enough of it to matter.
    pub least: Option<f64>,
}

#[derive(Default)]
pub struct ThinView {
    pub on: bool,
    /// By surface, for one limit. `None` where it couldn't be worked out.
    found: HashMap<usize, Option<Found>>,
    limit: f64,
    seeking: Option<usize>,
    pub gpu: HashMap<usize, GpuMesh>,
}

impl App {
    pub fn finding_thin(&self) -> bool {
        self.thin.seeking.is_some()
    }

    /// Checks the parts that are shown, one after the other.
    pub fn find_thin(&mut self) {
        let limit = self.prefs.material().thinnest;
        if limit != self.thin.limit {
            self.thin.limit = limit;
            self.thin.found.clear();
            self.thin.gpu.clear();
        }
        if !self.thin.on || self.thin.seeking.is_some() {
            return;
        }
        let new = |s: usize| !self.thin.found.contains_key(&s);
        let Some(s) = self.parts.iter().filter(|p| p.visible && new(Arc::as_ptr(&p.surf) as usize)).map(|p| p.surf.clone()).next() else { return };
        self.thin.seeking = Some(Arc::as_ptr(&s) as usize);
        let (tx, ctx) = self.sender();
        std::thread::spawn(move || {
            let found = guarded(|| {
                let t = thin(&s.m, &s.tree, limit);
                let up = s.m.bounds().size().max_element() * 2e-4;
                let mut mesh = TriMesh::default();
                for i in (0..t.on.len()).filter(|&i| t.any() && t.on[i]) {
                    let k = mesh.v.len() as u32;
                    mesh.v.extend(s.m.tri(i).map(|p| p + s.m.normal(i) * up));
                    mesh.t.push([k, k + 1, k + 2]);
                }
                Found { least: t.any().then_some(t.least), mesh }
            })
            .ok();
            let _ = tx.send(Done::Thin(s, limit, found));
            ctx.request_repaint();
        });
    }

    pub fn thin_found(&mut self, key: usize, limit: f64, found: Option<Found>) {
        self.thin.seeking = None;
        if limit == self.thin.limit && self.parts.iter().any(|p| Arc::as_ptr(&p.surf) as usize == key) {
            if let Some(f) = found.as_ref().filter(|f| !f.mesh.t.is_empty()) {
                self.thin.gpu.insert(key, self.render.upload(&f.mesh, None));
            }
            self.thin.found.insert(key, found);
        }
    }

    /// Forgets surfaces that are gone.
    pub fn trim_thin(&mut self, live: &[usize]) {
        self.thin.found.retain(|k, _| live.contains(k));
        self.thin.gpu.retain(|k, _| live.contains(k));
    }

    /// What was found on the parts that are shown, and whether it is bad news.
    pub fn thin_words(&self) -> (String, bool) {
        let limit = self.prefs.material().thinnest;
        if self.finding_thin() {
            return (format!("Looking for walls under {limit:.1} mm…"), false);
        }
        let shown = || self.parts.iter().filter(|p| p.visible).map(|p| self.thin.found.get(&(Arc::as_ptr(&p.surf) as usize)).and_then(|f| f.as_ref()));
        let n = shown().flatten().filter(|f| f.least.is_some()).count();
        match shown().flatten().filter_map(|f| f.least).reduce(f64::min) {
            Some(l) => {
                let on = if shown().count() > 1 { format!(" on {n} {}", if n == 1 { "part" } else { "parts" }) } else { String::new() };
                let l = if l < 0.1 { "less than 0.1".into() } else { format!("{l:.1}") };
                (format!("Red walls{on} are under {limit:.1} mm and may not print. The thinnest is {l} mm."), true)
            }
            None if shown().any(|f| f.is_none()) => ("Some parts couldn't be checked for thin walls.".into(), true),
            None => (format!("No walls under {limit:.1} mm."), false),
        }
    }
}
