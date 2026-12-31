//! Keys in a shape of your own: the outline of any small model, seen from above.
//!
//! A key has to be seen whole from its middle, so that a larger outline always goes round a smaller
//! one. What an outline hides behind itself is filled up.

use crate::cap::{clearance, inside, seg_dist, signed_area};
use crate::cut::{plane_field, rings};
use crate::grips::seen_from;
use crate::mesh::TriMesh;
use glam::{DVec2, DVec3};
use std::sync::Mutex;

/// An outline for a width of one, counterclockwise round its middle. Two are the same where all
/// their corners are.
#[derive(Clone, Copy)]
pub struct Own(&'static [DVec2]);

static ALL: Mutex<Vec<&'static [DVec2]>> = Mutex::new(Vec::new());

impl Own {
    /// Kept as long as the program runs. There are only ever a few.
    pub fn new(l: &[DVec2]) -> Own {
        let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = all.iter().find(|k| **k == l) {
            return Own(k);
        }
        let k: &'static [DVec2] = Box::leak(l.to_vec().into_boxed_slice());
        all.push(k);
        Own(k)
    }

    pub fn line(&self) -> &'static [DVec2] {
        self.0
    }
}

impl PartialEq for Own {
    fn eq(&self, o: &Own) -> bool {
        std::ptr::eq(self.0, o.0)
    }
}
impl Eq for Own {}
impl std::hash::Hash for Own {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.0.as_ptr().hash(h);
    }
}
impl std::fmt::Debug for Own {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Own({} corners)", self.0.len())
    }
}

/// Every side runs past the middle at least this far, against the width.
const PAST: f64 = 0.2;
/// Corners that matter less than this, against the width, are left out.
const NEAR: f64 = 0.002;
/// Corners stand this close, against the width.
const STEP: f64 = 0.02;
/// Longest a key may be, against its width.
const LONG: f64 = 4.0;

/// The outline of a model halfway up, ready for [`Own`], and whether something had to be filled.
pub fn outline_of(m: &TriMesh) -> Result<(Vec<DVec2>, bool), &'static str> {
    const NONE: &str = "This model has no closed outline halfway up. Use a small solid shape that stands upright.";
    let nb = m.neighbors();
    let b = m.bounds();
    // Just off the middle, where many shapes have corners.
    let at = b.center() + DVec3::Z * b.size().z * 0.0137;
    let found = rings(m, &nb, &plane_field(m, at, DVec3::Z));
    let l = found
        .iter()
        .map(|r| r.p.iter().map(|p| p.truncate()).collect::<Vec<DVec2>>())
        .filter(|l| l.len() > 2)
        .max_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs()))
        .ok_or(NONE)?;
    plain(&l).ok_or(NONE)
}

/// Makes an outline fit for a key.
pub fn plain(l: &[DVec2]) -> Option<(Vec<DVec2>, bool)> {
    let extent = |l: &[DVec2]| l.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
    let (lo, hi) = extent(l);
    let size = hi - lo;
    let wide = size.min_element();
    let area = signed_area(l);
    if wide.is_nan() || wide <= 1e-6 || area.abs() < size.x * size.y * 0.02 {
        return None;
    }
    // One wide, longest along x, round its middle.
    let turned = |p: DVec2| if size.y > size.x { DVec2::new(p.y, -p.x) } else { p };
    let mut l: Vec<DVec2> = l.iter().map(|p| turned((*p - (lo + hi) / 2.0) / wide)).collect();
    if area < 0.0 {
        l.reverse();
    }
    let (mut c, room) = seen_from(&l, &[]);
    if room < PAST {
        // It hides something from everywhere: from the roomiest spot, then.
        let (lo, hi) = extent(&l);
        let spot = |i: usize| lo + (hi - lo) * DVec2::new((i % 60) as f64 + 0.5, (i / 60) as f64 + 0.5) / 60.0;
        let loops = [l.clone()];
        c = (0..3600).map(spot).filter(|p| inside(*p, &l)).max_by(|a, b| clearance(*a, &loops).total_cmp(&clearance(*b, &loops)))?;
    }
    l.iter_mut().for_each(|p| *p -= c);
    let l = thinned(&l);

    // As seen from the middle: the furthest in every direction, and every side at least so far past
    // the middle.
    let past = room.clamp(PAST * 0.5, PAST);
    let mut ways: Vec<f64> = l.iter().map(|p| p.to_angle()).chain((0..180).map(|i| (i as f64 / 90.0 - 1.0) * std::f64::consts::PI)).collect();
    ways.sort_by(f64::total_cmp);
    ways.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    let n = l.len();
    let far = |a: f64| {
        let way = DVec2::from_angle(a);
        let mut t: f64 = past;
        for i in 0..n {
            let (p, q) = (l[i], l[(i + 1) % n]);
            let (x, y) = (way.perp_dot(p), way.perp_dot(q));
            if x.min(y) <= 1e-9 && x.max(y) >= -1e-9 {
                let k = if (y - x).abs() < 1e-12 { 0.0 } else { (-x / (y - x)).clamp(0.0, 1.0) };
                t = t.max(way.dot(p.lerp(q, k)));
            }
        }
        t
    };
    let first: Vec<f64> = ways.iter().map(|a| far(*a)).collect();
    // The line from a far corner that just touches the circle round the middle.
    let reach = |a: f64, b: f64, r: f64| {
        let off = (a - b + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU) - std::f64::consts::PI;
        let whole = (past / r).min(1.0).acos();
        if off.abs() < whole { past / (whole - off.abs()).cos() } else { 0.0 }
    };
    let full: Vec<DVec2> = ways.iter().zip(&first).map(|(a, r)| DVec2::from_angle(*a) * ways.iter().zip(&first).map(|(b, q)| reach(*a, *b, *q)).fold(*r, f64::max)).collect();
    let filled = signed_area(&full) > signed_area(&l) * 1.02;
    let out = thinned(&full);
    let (lo, hi) = extent(&out);
    let size = hi - lo;
    if out.len() < 3 || size.max_element() > size.min_element() * LONG {
        return None;
    }
    let by = size.min_element();
    let out: Vec<DVec2> = out.into_iter().map(|p| p / by).collect();
    // A wider one is worked out corner by corner, so the sides need some too.
    let n = out.len();
    let sides = (0..n).flat_map(|i| {
        let (a, b) = (out[i], out[(i + 1) % n]);
        let k = (a.distance(b) / STEP).ceil().max(1.0) as usize;
        // Few digits, so it is the same one after it was saved and read again.
        (0..k).map(move |j| (a.lerp(b, j as f64 / k as f64) * 1e5).round() / 1e5)
    });
    Some((sides.collect(), filled))
}

/// Without the corners that lie on a straight line.
fn thinned(l: &[DVec2]) -> Vec<DVec2> {
    let mut l = l.to_vec();
    l.dedup_by(|a, b| a.distance(*b) < 1e-7);
    // The least important first, so a circle stays round.
    while l.len() > 3 {
        let n = l.len();
        let off = |i: usize| seg_dist(l[i], l[(i + n - 1) % n], l[(i + 1) % n]);
        let (i, d) = (0..n).map(|i| (i, off(i))).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        if d > NEAR && n < 200 || d > NEAR * 4.0 {
            break;
        }
        l.remove(i);
    }
    l
}
