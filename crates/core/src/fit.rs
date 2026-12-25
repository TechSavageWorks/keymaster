//! Cutting a model to pieces that fit a printer.

use crate::mesh::Aabb;
use glam::DVec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Printer {
    pub name: &'static str,
    pub bed: [f64; 3],
    pub resin: bool,
}

const fn p(name: &'static str, x: f64, y: f64, z: f64, resin: bool) -> Printer {
    Printer { name, bed: [x, y, z], resin }
}

pub const PRINTERS: &[Printer] = &[
    p("Bambu Lab A1 mini", 180.0, 180.0, 180.0, false),
    p("Bambu Lab A1 / P1 / X1", 256.0, 256.0, 256.0, false),
    p("Creality Ender 3", 220.0, 220.0, 250.0, false),
    p("Creality CR-10", 300.0, 300.0, 400.0, false),
    p("Prusa MK4", 250.0, 210.0, 220.0, false),
    p("Prusa XL", 360.0, 360.0, 360.0, false),
    p("Anycubic Photon Mono 4", 153.4, 87.0, 165.0, true),
    p("Elegoo Mars 4", 153.4, 77.8, 175.0, true),
    p("Elegoo Saturn 4", 218.9, 122.9, 220.0, true),
];

/// Evenly spaced planes (point, normal) that bring every piece inside the build volume.
pub fn planes(min: DVec3, max: DVec3, bed: DVec3, margin: f64) -> Vec<(DVec3, DVec3)> {
    let size = max - min;
    let room = (bed - DVec3::new(2.0, 2.0, 1.0) * margin).max(DVec3::splat(5.0));
    let mut out = Vec::new();
    for (k, n) in [DVec3::X, DVec3::Y, DVec3::Z].into_iter().enumerate() {
        let count = (size[k] / room[k] - 1e-9).ceil().max(1.0) as usize;
        out.extend(even(min, max, k, count - 1).into_iter().map(|o| (o, n)));
    }
    out
}

/// Points for `count` evenly spaced planes along an axis.
pub fn even(min: DVec3, max: DVec3, axis: usize, count: usize) -> Vec<DVec3> {
    (1..=count)
        .map(|i| {
            let mut o = (min + max) * 0.5;
            o[axis] = min[axis] + (max[axis] - min[axis]) * i as f64 / (count + 1) as f64;
            o
        })
        .collect()
}
/// Moves that set parts down side by side on the floor, in rows, so none stands in another.
pub fn side_by_side(parts: &[Aabb]) -> Vec<DVec3> {
    const APART: f64 = 5.0;
    let area: f64 = parts.iter().map(|b| (b.size().x + APART) * (b.size().y + APART)).sum();
    let widest = parts.iter().map(|b| b.size().x).fold(0.0, f64::max);
    let wide = (area.sqrt() * 1.1).max(widest);
    // Deepest first keeps the rows tight.
    let mut order: Vec<usize> = (0..parts.len()).collect();
    order.sort_by(|&a, &b| parts[b].size().y.total_cmp(&parts[a].size().y).then(a.cmp(&b)));
    let mut out = vec![DVec3::ZERO; parts.len()];
    let (mut x, mut y, mut deep) = (0.0, 0.0, 0.0);
    for i in order {
        let (b, s) = (parts[i], parts[i].size());
        if x > 0.0 && x + s.x > wide + 1e-9 {
            y += deep + APART;
            (x, deep) = (0.0, 0.0);
        }
        out[i] = DVec3::new(x, y, 0.0) - b.min;
        x += s.x + APART;
        deep = f64::max(deep, s.y);
    }
    out
}

