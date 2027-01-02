//! Cuts models every way the tools can, without a window, and measures what comes out:
//! `Keymaster --review <folder> model.stl ...`. One line per cut goes to `<folder>/review.tsv`,
//! and a picture of both sides of each cut to `<folder>/<model>/`. CASES picks the kinds of cut
//! (plane, part, area, blob, slice, printer, and turns when asked for), MOST how many of each, PICTURES=0 leaves pictures out.
//! EDIT=1 also changes every joint by hand afterwards, twice, and measures the parts again.
//! EDIT=edge only moves the outer edges. RESIZE=0.6 also resizes all parts together and says what
//! became of them. SHAPE=cut or star sets the shape of the keys.
//!
//! Everything is measured on the finished parts, keys included, with code of its own, so that it
//! doesn't repeat what the cut believed while it was planned.

use crate::model::{self, Beside, Dragged, Fit, Part, Plan, Spec};
use keymaster_core::bvh::Bvh;
use keymaster_core::cap;
use keymaster_core::fit;
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{Kind, Settings, Shape, FILAMENT, RESIN};
use keymaster_core::mesh::TriMesh;
use keymaster_core::parts::Natural;
use keymaster_core::picks::Picks;
use keymaster_core::select::{Shift, Surface};
use keymaster_core::slide;
use keymaster_core::thin;
use rayon::prelude::*;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// What was measured on one cut.
#[derive(Default)]
pub(crate) struct Seen {
    parts: usize,
    open: usize,
    /// Share of the volume that is gone or new.
    volume: f64,
    /// Shells smaller than anything worth printing that the model didn't have.
    flecks: usize,
    loose: usize,
    /// Parts smaller than anything worth printing.
    crumbs: usize,
    /// How deep finished parts lie in each other, mm, and how much of the surface does.
    overlap: f64,
    overlap_share: f64,
    /// Share of the surface that catches on the best way off, and how deep.
    stuck: f64,
    stuck_deep: f64,
    /// Width of the strip along the seam that is thinner than prints, mm on average.
    feather: f64,
    unrest: f64,
    worst: f64,
    /// How far a cut face leaves the model, mm.
    out: f64,
    /// How much longer the seam is than a smooth line along it.
    jag: f64,
    keys: usize,
    refused: usize,
    bare: (usize, usize),
    fit: Option<Fit>,
    holes: bool,
    /// Shells that run into each other count twice until keys melt them.
    shells: bool,
    none: bool,
    warnings: Vec<String>,
    pub secs: f64,
}

struct Solid<'a> {
    m: &'a TriMesh,
    tree: Bvh,
}

impl<'a> Solid<'a> {
    fn new(m: &'a TriMesh) -> Solid<'a> {
        Solid { m, tree: Bvh::new(m) }
    }
    fn inside(&self, p: DVec3) -> bool {
        self.tree.winding(self.m, p) > 0
    }
    fn far(&self, p: DVec3) -> f64 {
        self.tree.nearest(self.m, p).map_or(f64::INFINITY, |h| h.p.distance(p))
    }
}

/// Resizes finished parts and measures them again.
fn resized(parts: &[Part], by: f64, whole: f64) -> String {
    let t = Instant::now();
    let lap = |l: &[&Part]| (0..l.len()).flat_map(|i| (0..i).map(move |j| (i, j))).map(|(i, j)| keymaster_core::solid::common(l[i].mesh(), l[j].mesh()).map_or(0.0, |m| m.volume())).sum::<f64>();
    let model::Done::Resized { parts: new, warn, .. } = crate::resize::resized(parts.to_vec(), by) else { return "NOT RESIZED".into() };
    let secs = t.elapsed().as_secs_f64();
    let real = |l: &[Part]| -> Vec<Part> { l.iter().filter(|p| !p.pin).cloned().collect() };
    let (old, now) = (real(parts), real(&new));
    let open = new.iter().filter(|p| !p.mesh().health().closed() || p.mesh().volume() <= 0.0).count();
    let (was, is) = (lap(&old.iter().collect::<Vec<_>>()) * by.powi(3), lap(&now.iter().collect::<Vec<_>>()));
    let gaps = |l: &[Part]| {
        let mut g: Vec<String> = crate::joint::find(l).iter().filter(|s| !s.link.contact.joints.is_empty()).map(|s| format!("{:.2}", s.link.contact.settings.gap)).collect();
        g.sort();
        g.join(" ")
    };
    let one = match model::combine(now, &Beside::default()) {
        model::Done::Combined { part, .. } => part.mesh().volume() / (whole * by.powi(3)) - 1.0,
        _ => f64::NAN,
    };
    format!("resized {by}: {secs:.1}s, OPEN {open}, in each other {was:.3} then {is:.3}, gaps {} then {}, again one {one:+.4}, {}", gaps(parts), gaps(&new), warn.unwrap_or_default())
}

/// Spots spread over a surface: the middle of about `n` triangles, largest counted most.
fn spots(m: &TriMesh, n: usize) -> Vec<(DVec3, DVec3, f64)> {
    let areas: Vec<f64> = (0..m.t.len()).map(|t| m.cross(t).length() / 2.0).collect();
    let all: f64 = areas.iter().sum();
    let step = all / n.max(1) as f64;
    let (mut out, mut acc) = (Vec::new(), step / 2.0);
    for (t, a) in areas.iter().enumerate() {
        acc += a;
        while acc >= step {
            acc -= step;
            let [a, b, c] = m.tri(t);
            // A different place in each triangle.
            let k = out.len() as f64 * 0.618_033_988_75;
            let (u, v) = ((k.fract() * 0.6 + 0.2), ((k * 7.0).fract() * 0.6 + 0.2));
            let (u, v) = if u + v > 1.0 { (1.0 - u, 1.0 - v) } else { (u, v) };
            out.push((a + (b - a) * u + (c - a) * v, m.normal(t), step));
        }
    }
    out
}

/// How deep `a` lies in `b`, and the share of its surface that does.
fn overlap(a: &TriMesh, b: &Solid) -> (f64, f64) {
    let l = spots(a, 20000);
    let deep: Vec<f64> = l.par_iter().filter(|s| b.inside(s.0)).map(|s| b.far(s.0)).filter(|d| *d > 0.03).collect();
    (deep.iter().copied().fold(0.0, f64::max), deep.len() as f64 / l.len().max(1) as f64)
}

/// How much of `a` runs into `b` when it is moved along `d`: share of spots and how deep.
/// `bare` is `a` without its keys.
fn blocked(l: &[(DVec3, DVec3, f64)], bare: &TriMesh, b: &Solid, d: DVec3) -> (f64, f64) {
    // Once it has gone its own length it is out, and can be turned away from what lies further on.
    // So are keys that reach past it: they come out of holes no deeper than they are long.
    let long = |l: &mut dyn Iterator<Item = f64>| l.fold((f64::INFINITY, f64::NEG_INFINITY), |a, h| (a.0.min(h), a.1.max(h)));
    let (own, all) = (long(&mut bare.v.iter().map(|p| p.dot(d))), long(&mut l.iter().map(|s| s.0.dot(d))));
    let travel = (own.1 - own.0).max(own.0 - all.0 + 1.0).max(all.1 - own.1 + 1.0);
    let hit: Vec<f64> = l
        .par_iter()
        .filter_map(|s| {
            // Where the surface faces away from the way it goes, the part itself comes first.
            let hits = b.tree.hits(b.m, s.0, d);
            let mut inside: i32 = hits.iter().map(|h| if h.1 { -1 } else { 1 }).sum();
            let mut from = 0.0;
            let mut deep = 0.0f64;
            for &(t, enters) in &hits {
                if inside > 0 && t - from > 0.2 && from < travel {
                    let t = t.min(travel);
                    // Its depth, not its length: a ray along a wall stays a hair inside for long.
                    let n = ((t - from) / 0.5).ceil().min(12.0) as usize;
                    for i in 0..n {
                        deep = deep.max(b.far(s.0 + d * (from + (t - from) * (i as f64 + 0.5) / n as f64)));
                    }
                }
                inside += if enters { 1 } else { -1 };
                from = t;
            }
            (deep > 0.2).then_some(deep)
        })
        .collect();
    (hit.len() as f64 / l.len().max(1) as f64, hit.iter().copied().fold(0.0, f64::max))
}

/// The best straight way to take `a` off `b`.
fn way_off(a: &TriMesh, bare: &TriMesh, b: &Solid, first: &[DVec3]) -> (DVec3, f64, f64) {
    let few = spots(a, 500);
    let many = spots(a, 5000);
    let mut all: Vec<(f64, DVec3)> = first.iter().copied().chain(slide::ball(160)).map(|d| (blocked(&few, bare, b, d).0, d)).collect();
    all.sort_by(|x, y| x.0.total_cmp(&y.0));
    all.iter()
        .take(4)
        .map(|x| {
            let (share, deep) = blocked(&many, bare, b, x.1);
            (x.1, share, deep)
        })
        .min_by(|x, y| x.1.total_cmp(&y.1))
        .unwrap()
}

/// How much longer a closed line is than the same line with its teeth smoothed away.
fn jagged(ring: &[DVec3]) -> f64 {
    const STEP: f64 = 0.25;
    let n = ring.len();
    let length: f64 = (0..n).map(|i| ring[i].distance(ring[(i + 1) % n])).sum();
    if length < 8.0 {
        return 0.0;
    }
    let mut even = Vec::new();
    let mut left = 0.0;
    for i in 0..n {
        let (p, q) = (ring[i], ring[(i + 1) % n]);
        let l = p.distance(q);
        while left < l {
            even.push(p + (q - p) * (left / l.max(1e-12)));
            left += STEP;
        }
        left -= l;
    }
    let m = even.len();
    let soft: Vec<DVec3> = (0..m).map(|i| (even[(i + m - 1) % m] + even[i] * 2.0 + even[(i + 1) % m]) / 4.0).collect();
    // How much it turns, over the one full turn any closed line makes.
    let turn: f64 = (0..m).map(|i| (soft[i] - soft[(i + m - 1) % m]).angle_between(soft[(i + 1) % m] - soft[i])).filter(|a| a.is_finite()).sum();
    ((turn - std::f64::consts::TAU) / length).max(0.0)
}

fn tiny_shells(m: &TriMesh) -> usize {
    let nb = m.neighbors();
    let (of, n) = m.shells(&nb);
    let mut size = vec![keymaster_core::mesh::Aabb::EMPTY; n];
    for (t, s) in of.iter().enumerate() {
        m.tri(t).into_iter().for_each(|p| size[*s as usize].add(p));
    }
    size.iter().filter(|b| b.size().max_element() < 1.0).count()
}

pub(crate) fn measure(whole: &Surface, plan: &Plan, parts: &[Part], warnings: Vec<String>) -> Seen {
    let k = &plan.settings;
    let real: Vec<&Part> = parts.iter().filter(|p| !p.pin).collect();
    let mut s = Seen { shells: whole.shells().count > 1 || whole.m.shells(&whole.nb).1 > 1, none: k.kind == Kind::None, holes: matches!(k.kind, Kind::Dowel | Kind::Magnet), parts: real.len(), fit: Some(plan.fit), warnings, ..Default::default() };
    s.open = real.iter().filter(|p| !p.mesh().health().closed() || p.mesh().volume() <= 0.0).count();
    let (was, now) = (whole.m.volume(), real.iter().map(|p| p.mesh().volume()).sum::<f64>());
    s.volume = (now - was) / was.abs().max(1e-9);
    s.flecks = real.iter().map(|p| tiny_shells(p.mesh())).sum::<usize>().saturating_sub(tiny_shells(&whole.m));
    s.crumbs = real.iter().filter(|p| p.bounds.size().max_element() < 2.0 || p.mesh().volume() < 4.0).count();
    s.keys = plan.joints.iter().filter(|j| j.problem.is_none()).count();
    s.refused = plan.joints.len() - s.keys;
    s.bare = plan.unkeyed();
    // A key that stands on nothing is a loose piece inside its neighbor.
    let loose = |p: &&Part| p.mesh().shells(&p.surf.nb).1;
    s.loose = if s.shells { 0 } else { real.iter().map(loose).sum::<usize>().saturating_sub(plan.pieces.parts.iter().map(|m| m.shells(&m.neighbors()).1).sum()) };
    let solids: Vec<Solid> = real.iter().map(|p| Solid::new(p.mesh())).collect();
    let before = Solid { m: &whole.m, tree: Bvh::new(&whole.m) };

    // Faces of the cut itself.
    let mut skins = TriMesh::default();
    for f in plan.pieces.faces.iter().filter(|f| f.a != f.b) {
        skins.append(&f.skin);
        s.unrest = s.unrest.max(cap::unrest(&f.skin));
        s.worst = s.worst.max(cap::worst_spot(&f.skin));
        let out = f.skin.v.par_iter().filter(|p| !before.inside(**p)).map(|p| before.far(*p)).reduce(|| 0.0, f64::max);
        s.out = s.out.max(out);
    }
    s.jag = plan.rings.iter().map(|r| jagged(r)).fold(0.0, f64::max);

    if std::env::var("WAYS").is_ok() {
        for (a, b, w) in slide::ways(&plan.pieces) {
            let (pa, pb) = (&plan.pieces.parts[a], Solid::new(&plan.pieces.parts[b]));
            let mine = blocked(&spots(pa, 5000), pa, &pb, w.d);
            let back = blocked(&spots(pa, 5000), pa, &pb, -w.d);
            let done = blocked(&spots(real[a].mesh(), 5000), pa, &solids[b], w.d);
            let l = spots(pa, 5000);
            for t in [0.0, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0] {
                let deep: Vec<f64> = l.par_iter().map(|s| s.0 + w.d * t).filter(|p| pb.inside(*p)).map(|p| pb.far(p)).filter(|x| *x > 0.2).collect();
                println!("    moved {t} mm: {:.3} of its surface inside the other, up to {:.2} mm deep", deep.len() as f64 / l.len() as f64, deep.iter().copied().fold(0.0, f64::max));
            }
            println!("  way {a} off {b}: d {:.3} theirs share {:.4} deep {:.2} free {} | mine planned {:.3}/{:.2}, backwards {:.3}/{:.2}, finished {:.3}/{:.2}; volumes {:.0} {:.0}", w.d, w.share, w.deep, w.free(), mine.0, mine.1, back.0, back.1, done.0, done.1, pa.volume(), pb.m.volume());
        }
    }
    // Pairs that touch.
    let meant: Vec<DVec3> = slide::ways(&plan.pieces).into_iter().map(|w| w.2.d).collect();
    let mut pairs: Vec<(usize, usize)> = plan.pieces.faces.iter().filter(|f| f.a != f.b).map(|f| (f.a.min(f.b), f.a.max(f.b))).collect();
    pairs.sort_unstable();
    pairs.dedup();
    for &(a, b) in &pairs {
        if a >= real.len() || b >= real.len() {
            continue;
        }
        let (small, large) = if real[a].mesh().volume() < real[b].mesh().volume() { (a, b) } else { (b, a) };
        let (deep, share) = overlap(real[small].mesh(), &solids[large]);
        let (deep2, share2) = overlap(real[large].mesh(), &solids[small]);
        s.overlap = s.overlap.max(deep).max(deep2);
        s.overlap_share = s.overlap_share.max(share).max(share2);
        let first: Vec<DVec3> = plan.pieces.faces.iter().filter(|f| (f.a.min(f.b), f.a.max(f.b)) == (a, b)).flat_map(|f| [f.frame.n, -f.frame.n]).collect();
        // The way the plan means them to go is tried too, measured on the finished parts.
        let first: Vec<DVec3> = first.into_iter().chain(meant.iter().flat_map(|d| [*d, -*d])).collect();
        let (_, share, deep) = way_off(real[small].mesh(), &plan.pieces.parts[small], &solids[large], &first);
        if share > s.stuck {
            (s.stuck, s.stuck_deep) = (share, deep);
        }
    }

    // Edges along the seam that are too thin to print and weren't before.
    if !skins.t.is_empty() {
        let near = Bvh::new(&skins);
        let seam: f64 = plan.rings.iter().map(|r| (0..r.len()).map(|i| r[i].distance(r[(i + 1) % r.len()])).sum::<f64>()).sum();
        let mut thin_area = 0.0;
        for (p, own) in real.iter().zip(&solids) {
            let m = p.mesh();
            thin_area += (0..m.t.len())
                .into_par_iter()
                .filter_map(|t| {
                    let c = m.centroid(t);
                    if !near.within(&skins, c, 3.0) {
                        return None;
                    }
                    thin::across(m, &own.tree, t, c, k.thinnest)?;
                    // Thin in the model already.
                    let h = before.tree.nearest(before.m, c)?;
                    let old = h.p.distance(c) < 0.02 && thin::across(before.m, &before.tree, h.tri, h.p, k.thinnest * 1.2).is_some();
                    (!old).then(|| m.cross(t).length() / 2.0)
                })
                .sum::<f64>();
        }
        s.feather = thin_area / seam.max(1.0) / 2.0;
    }
    s
}

// ---- Pictures

fn shade(parts: &[(&Solid, DVec3, Vec<bool>)], eye: DVec3, w: usize, c: DVec3, r: f64) -> Vec<[u8; 3]> {
    let up = if eye.z.abs() > 0.9 { DVec3::Y } else { DVec3::Z };
    let right = up.cross(eye).normalize();
    let top = eye.cross(right);
    (0..w * w)
        .into_par_iter()
        .map(|i| {
            let (u, v) = ((i % w) as f64 / w as f64 * 2.0 - 1.0, 1.0 - (i / w) as f64 / w as f64 * 2.0);
            let o = c + eye * r * 4.0 + (right * u + top * v) * r;
            let hit = parts.iter().enumerate().filter_map(|(k, (s, by, _))| s.tree.ray(s.m, o - *by, -eye, 0.0, f64::INFINITY).map(|h| (k, h))).min_by(|a, b| a.1.t.total_cmp(&b.1.t));
            let Some((k, h)) = hit else { return [250, 250, 252] };
            let n = parts[k].0.m.normal(h.tri);
            let light = 0.25 + 0.75 * n.dot((eye + top * 0.6 + right * 0.3).normalize()).max(0.0);
            let col = if parts[k].2[h.tri] { [0.98, 0.72, 0.30] } else if k == 0 { [0.55, 0.62, 0.78] } else { [0.62, 0.74, 0.60] };
            col.map(|c| (c * light * 255.0) as u8)
        })
        .collect()
}

/// Both sides of the largest cut face, each part by itself and both a little apart.
pub(crate) fn picture(whole: &Surface, plan: &Plan, parts: &[Part], to: &Path) {
    let w: usize = std::env::var("SIZE").ok().and_then(|m| m.parse().ok()).unwrap_or(440);
    let real: Vec<&Part> = parts.iter().filter(|p| !p.pin).collect();
    let area = |f: &keymaster_core::cut::CutFace| (0..f.skin.t.len()).map(|t| f.skin.cross(t).length()).sum::<f64>();
    let Some(f) = plan.pieces.faces.iter().filter(|f| f.a != f.b && f.a < real.len() && f.b < real.len()).max_by(|f, g| area(f).total_cmp(&area(g))) else { return };
    let before = Solid::new(&whole.m);
    let new = |m: &TriMesh| -> Vec<bool> { (0..m.t.len()).into_par_iter().map(|t| before.far(m.centroid(t)) > 0.02).collect() };
    let (a, b) = (Solid::new(real[f.a].mesh()), Solid::new(real[f.b].mesh()));
    let (na, nb) = (new(a.m), new(b.m));
    let bounds = f.skin.bounds();
    let (c, r) = (bounds.center(), (bounds.size().length() * 0.75).max(4.0));
    let n = f.frame.n;
    let side = if n.z.abs() > 0.9 { DVec3::X } else { DVec3::Z.cross(n).normalize() };
    let tilt = |d: DVec3| (d + side * 0.45 + side.cross(d) * 0.3).normalize();
    let zero = DVec3::ZERO;
    let panels = [
        shade(&[(&a, zero, na.clone())], tilt(n), w, c, r),
        shade(&[(&b, zero, nb.clone())], tilt(-n), w, c, r),
        shade(&[(&a, zero, na.clone()), (&b, n * r * 0.5, nb.clone())], (side + n * 0.15 + side.cross(n) * 0.35).normalize(), w, c + n * r * 0.25, r * 1.5),
        shade(&[(&a, zero, na), (&b, zero, nb)], tilt(side.cross(n)), w, c, r * 1.6),
    ];
    let mut raw = vec![0u8; w * 4 * w * 3];
    for (k, p) in panels.iter().enumerate() {
        for (i, px) in p.iter().enumerate() {
            let at = ((i / w) * w * 4 + k * w + i % w) * 3;
            raw[at..at + 3].copy_from_slice(px);
        }
    }
    let _ = image::save_buffer(to, &raw, (w * 4) as u32, w as u32, image::ColorType::Rgb8);
}


// ---- Made-up models

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn within(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
    fn way(&mut self) -> DVec3 {
        loop {
            let d = DVec3::new(self.within(-1.0, 1.0), self.within(-1.0, 1.0), self.within(-1.0, 1.0));
            if d.length() > 0.2 && d.length() < 1.0 {
                return d.normalize();
            }
        }
    }
}

/// Closed tube of round sections along a path of (center, radius), with `n` sides.
pub(crate) fn tube(path: &[(DVec3, f64)], n: usize) -> TriMesh {
    let mut m = TriMesh::default();
    let mut u = DVec3::ZERO;
    for (i, &(c, r)) in path.iter().enumerate() {
        let a = path[i.saturating_sub(1)].0;
        let b = path[(i + 1).min(path.len() - 1)].0;
        let d = (b - a).normalize();
        u = if i == 0 { d.any_orthonormal_vector() } else { (u - d * u.dot(d)).normalize() };
        let v = d.cross(u);
        for k in 0..n {
            let a = std::f64::consts::TAU * k as f64 / n as f64;
            m.v.push(c + (u * a.cos() + v * a.sin()) * r);
        }
    }
    let n = n as u32;
    let rows = path.len() as u32;
    let (lo, hi) = (m.v.len() as u32, m.v.len() as u32 + 1);
    m.v.push(path[0].0);
    m.v.push(path[path.len() - 1].0);
    for k in 0..n {
        let j = (k + 1) % n;
        m.t.push([lo, j, k]);
        m.t.push([hi, (rows - 1) * n + k, (rows - 1) * n + j]);
        for r in 0..rows - 1 {
            let (a, b) = (r * n, (r + 1) * n);
            m.t.push([a + k, a + j, b + j]);
            m.t.push([a + k, b + j, b + k]);
        }
    }
    m
}

/// A model made from a seed: `level` 1 is one plain shape, 5 a figure of dozens of pieces. The
/// seed also picks the kind: round limbs or blocks, melted into one skin or left as shells that
/// run into each other, smooth or with sculpted detail, solid or hollow.
pub fn made_up(seed: u64, level: usize) -> (TriMesh, String) {
    let mut d = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    (0..8).for_each(|_| { d.next(); });
    let blocks = d.next() < 0.45;
    let melted = d.next() < 0.6;
    let detail = !blocks && melted && d.next() < 0.5;
    let hollow = melted && d.next() < 0.2;
    let count = [1, 3, 6, 12, 25][level.clamp(1, 5) - 1];
    let sides = if detail { 40 } else { [12, 16, 24][(d.next() * 3.0) as usize % 3] };
    // Each piece: where it is, how large, and the mesh.
    let mut pieces: Vec<(DVec3, f64, TriMesh)> = Vec::new();
    for i in 0..count {
        let (from, size) = if i == 0 { (DVec3::ZERO, 22.0) } else {
            let p = &pieces[(d.next() * pieces.len() as f64) as usize % pieces.len()];
            (p.0, p.1)
        };
        let out = d.way();
        let r = if i == 0 { size } else { size * d.within(0.3, 0.75) };
        let mesh = if blocks {
            let half = DVec3::new(d.within(0.5, 1.2), d.within(0.5, 1.2), d.within(0.5, 1.6)) * r * 0.8;
            let c = from + out * (size * 0.7 + half.min_element() * d.within(0.2, 0.9)) * if i == 0 { 0.0 } else { 1.0 };
            let b = keymaster_core::mesh::box_mesh(-half, half);
            // Most blocks stand square, some are turned.
            let turn = if d.next() < 0.3 { keymaster_core::glam::DQuat::from_axis_angle(d.way(), d.within(0.2, 1.2)) } else { keymaster_core::glam::DQuat::IDENTITY };
            pieces.push((c, half.max_element(), b.transformed(&keymaster_core::glam::DAffine3::from_rotation_translation(turn, c))));
            continue;
        } else if i == 0 {
            let n = 14;
            tube(&(0..=n).map(|k| { let a = std::f64::consts::PI * (k as f64 / n as f64 * 0.98 + 0.01); (DVec3::Z * (-r * 1.3 * a.cos()), r * a.sin()) }).collect::<Vec<_>>(), sides * 2)
        } else {
            // A limb: starts inside what it grows from, bends, and gets thinner or ends in a knob.
            let steps = 3 + (d.next() * 4.0) as usize;
            let long = size * d.within(1.2, 3.0);
            let knob = d.next() < 0.3;
            let mut at = from + out * size * 0.3;
            let mut dir = out;
            let mut path = Vec::new();
            for k in 0..=steps {
                let f = k as f64 / steps as f64;
                let thick = if knob && k + 1 >= steps { r * 0.75 } else { r * (0.55 - 0.3 * f) };
                path.push((at, thick.max(1.2)));
                dir = (dir + d.way() * 0.45).normalize();
                at += dir * long / steps as f64;
            }
            let end = path.last().unwrap().0;
            pieces.push((end, r * 0.5, tube(&path, sides)));
            continue;
        };
        pieces.push((from, r, mesh));
    }
    let mut m = TriMesh::default();
    pieces.iter().for_each(|p| m.append(&p.2));
    m.weld();
    if melted {
        if let Ok(u) = keymaster_core::solid::unite(&m) {
            m = u;
        }
    }
    if hollow {
        let b = m.bounds();
        let inner = keymaster_core::mesh::box_mesh(b.center() - b.size() * 0.12, b.center() + b.size() * 0.12);
        if let Ok(h) = keymaster_core::solid::combine(&m, &[], &[inner]) {
            m = h;
        }
    }
    if detail {
        // Finer triangles, then folds and bumps as a sculpt has them.
        let fine = m.bounds().size().length() / 110.0;
        let s = Surface::new(m);
        let mut none: Vec<bool> = vec![false; s.m.t.len()];
        m = s.refine(|_, _| fine, &mut none).unwrap_or(s.m.clone());
        let n = m.vertex_normals();
        let (a, b, c) = (d.way() * 0.35, d.way() * 0.8, d.within(0.3, 0.9));
        for (p, n) in m.v.iter_mut().zip(n) {
            let wave = (p.dot(a)).sin() * (p.dot(b) + 1.3).sin() + 0.4 * (p.dot(b) * 2.1).sin();
            *p += n * wave * c;
        }
    }
    let size = m.bounds().size().max_element();
    let m = m.transformed(&keymaster_core::glam::DAffine3::from_scale(DVec3::splat(d.within(60.0, 160.0) / size)));
    let kind = format!("{}{}{}{}", if blocks { "blocks" } else { "limbs" }, if melted { " melted" } else { " shells" }, if detail { " sculpted" } else { "" }, if hollow { " hollow" } else { "" });
    (m, kind)
}

// ---- The cuts

struct Case {
    tool: &'static str,
    what: String,
    spec: Spec,
}

fn cases(s: &Arc<Surface>, kinds: &[&str], most: usize) -> Vec<Case> {
    let mut out = Vec::new();
    let b = s.m.bounds();
    let has = |k: &str| kinds.is_empty() || kinds.contains(&k);
    if has("plane") {
        let dirs = [DVec3::Z, DVec3::X, DVec3::Y, DVec3::new(1.0, 0.0, 1.0).normalize(), DVec3::new(0.3, 1.0, 0.5).normalize(), DVec3::new(-0.6, 0.4, 0.7).normalize()];
        for (i, n) in dirs.into_iter().enumerate().take(most) {
            let at = [0.5007, 0.31, 0.72][i % 3];
            out.push(Case { tool: "plane", what: format!("{i}"), spec: Spec::Plane { o: b.min + b.size() * at, n, only: vec![] } });
        }
    }
    if has("part") {
        let natural = Arc::new(Natural::new(s));
        let tris = natural.triangles(s);
        let picks = Picks::new(s, natural.clone(), &tris);
        let all = picks.all();
        // Spread over the sizes, small to large.
        let take: Vec<usize> = (0..all.len().min(most)).map(|i| i * all.len() / all.len().min(most)).collect();
        for i in take {
            let spec = spec_of(s, &natural, &tris, &picks, i, 14);
            out.push(Case { tool: "part", what: format!("{i} {}", if all[i].neck.is_some() { "joint" } else { "area" }), spec });
        }
    }
    if has("area") {
        let areas = s.areas();
        for (li, level) in [0.0, 0.35, 0.7].into_iter().enumerate() {
            let by_patch = areas.divide(level);
            let of: Vec<u32> = areas.patch.iter().map(|p| by_patch[*p as usize]).collect();
            let n = of.iter().copied().max().map_or(0, |m| m as usize + 1);
            let mut size = vec![0.0; n];
            (0..s.m.t.len()).for_each(|t| size[of[t] as usize] += s.m.cross(t).length() / 2.0);
            let all: f64 = size.iter().sum();
            let mut order: Vec<usize> = (0..n).filter(|a| size[*a] > all * 0.002 && size[*a] < all * 0.45).collect();
            order.sort_by(|x, y| size[*x].total_cmp(&size[*y]));
            let m = (most / 3).max(1).min(order.len());
            for i in 0..m {
                let a = order[i * order.len() / m] as u32;
                let mask: Vec<bool> = of.iter().map(|x| *x == a).collect();
                out.push(Case { tool: "area", what: format!("level {li} area {a}"), spec: Spec::Painted { mask: Arc::new(mask), smooth: if li == 0 { 1 } else { 14 }, flat: false, shift: Shift::default() } });
            }
        }
    }
    if has("blob") {
        // What a person with a round brush leaves: everything within reach of a spot, edges anywhere.
        let size = b.size().length();
        for i in 0..most {
            let t = (i * 7919 + 13) * s.m.t.len() / (most * 7919 + 13).max(1) % s.m.t.len();
            let c = s.m.centroid(t);
            let r = size * [0.06, 0.1, 0.16][i % 3];
            let mask: Vec<bool> = (0..s.m.t.len()).map(|u| s.m.centroid(u).distance(c) < r).collect();
            out.push(Case { tool: "blob", what: format!("{i} r {r:.1}"), spec: Spec::Painted { mask: Arc::new(mask), smooth: 14, flat: i % 2 == 1, shift: Shift::default() } });
        }
    }
    if std::env::var("PULL").is_ok() {
        out.iter_mut().for_each(|c| pulled(s, c));
    }
    out
}

/// Clicks with the Part tool, each on what the last cut left, finished with keys and all. CLICKS
/// says where, as rays `x,y,z,dx,dy,dz` with spaces between. Without it, spots all over the model
/// are clicked in turn that take off a part of some size.
fn in_turn(from: &Part, name: &str, dir: &Path, smooth: usize, most: usize, pictures: bool, say: &mut impl FnMut(String)) {
    let rays: Vec<(DVec3, DVec3)> = std::env::var("CLICKS").map_or(vec![], |l| {
        let n = |r: &str| r.split(',').filter_map(|x| x.parse().ok()).collect::<Vec<f64>>();
        l.split_whitespace().map(n).filter(|r| r.len() == 6).map(|r| (DVec3::from_slice(&r), DVec3::from_slice(&r[3..]))).collect()
    });
    let (mut k, set) = settings(8);
    asked(&mut k);
    let all = from.surf.whole();
    let mut body = from.clone();
    let mut tried: Vec<DVec3> = Vec::new();
    for i in 0..if rays.is_empty() { most } else { rays.len() } {
        let s = body.surf.clone();
        let found = crate::natural::Found::on(&body, None);
        found.known_to(&mut body);
        let (picks, natural, tris) = (&found.picks, &found.picks.natural, found.joints());
        let spot = match rays.get(i) {
            Some((o, d)) => s.pick(*o, *d).map(|h| (h.p, h.tri)),
            // The largest part a click takes that isn't half the model, at a spot not tried yet.
            None => {
                let share = |p: DVec3, t: usize| picks.at(&s, p, s.m.normal(t), t).map(|(l, f)| picks.all()[l[f]].share * s.m.volume() / all);
                let l: Vec<(DVec3, usize)> = (0..s.m.t.len()).step_by((s.m.t.len() / 1500).max(1)).map(|t| (s.m.centroid(t), t)).collect();
                let far = |p: DVec3| tried.iter().all(|q| q.distance(p) > 2.0);
                l.into_iter().filter(|x| far(x.0)).filter_map(|x| share(x.0, x.1).filter(|a| *a < 0.3).map(|a| (a, x))).max_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
            }
        };
        let Some((p, t)) = spot else { break };
        tried.push(p);
        let Some((l, first)) = picks.at(&s, p, s.m.normal(t), t) else { continue };
        let pick = &picks.all()[l[first]];
        let spec = spec_of(&s, natural, tris, picks, l[first], smooth);
        let what = format!("{i} smooth {smooth} {} at {:.0}", if pick.neck.is_some() { "joint" } else { "area" }, p);
        let t = Instant::now();
        let done = model::guarded(|| {
            let mut plan = model::plan(&s, &spec, &k)?;
            plan.lay_out(DVec3::ZERO, &Beside::default(), false);
            let (parts, warnings) = model::finish(&body, &plan, &Beside::default());
            let secs = t.elapsed().as_secs_f64();
            let mut seen = measure(&s, &plan, &parts, warnings);
            seen.secs = secs;
            save(&parts, &format!("turn-{smooth}-{i}-"));
            if pictures {
                picture(&s, &plan, &parts, &dir.join(format!("turn-{smooth}-{i}.png")));
            }
            Ok::<_, String>((seen, parts))
        });
        match done.unwrap_or_else(|e| Err(format!("PANIC {e}"))) {
            Ok((seen, parts)) => {
                say(line(name, "turn", &what, &set, &Ok(seen)));
                if let Some(b) = parts.into_iter().filter(|p| !p.pin).max_by(|a, b| a.mesh().volume().total_cmp(&b.mesh().volume())) {
                    body = b;
                }
            }
            Err(e) => say(line(name, "turn", &what, &set, &Err(e))),
        }
    }
}

/// Writes the parts to the folder SAVE.
fn save(parts: &[Part], name: &str) {
    if let Ok(to) = std::env::var("SAVE") {
        for (i, p) in parts.iter().enumerate() {
            let _ = std::fs::write(format!("{to}/{name}{i}.stl"), keymaster_core::io::stl_bytes(p.mesh()));
        }
    }
}

pub(crate) fn spec_of(s: &Surface, natural: &Natural, tris: &[Vec<u32>], picks: &Picks, i: usize, smooth: usize) -> Spec {
    match picks.all()[i].neck {
        Some(j) => {
            let k = &natural.all()[j];
            let mut mask = vec![false; s.m.t.len()];
            tris[j].iter().for_each(|&t| mask[t as usize] = true);
            Spec::Joint { o: k.at(), n: k.n, only: k.spots.clone(), mask: Arc::new(mask), smooth }
        }
        None => Spec::Painted { mask: Arc::new(picks.triangles(s, i)), smooth, flat: false, shift: Shift::default() },
    }
}

/// The same cut with its seam dragged at two places, once to each side.
fn pulled(s: &Arc<Surface>, c: &mut Case) {
    let Spec::Painted { mask, smooth, flat, shift } = &mut c.spec else { return };
    let size = s.m.bounds().size().length();
    let reach = size * 0.05;
    *flat = false;
    for (k, side) in [(0.2, true), (0.7, false)] {
        let seam = Dragged::new(s, mask, *smooth, shift, 0.4, size * 0.3);
        let Some(ring) = seam.rings().into_iter().max_by_key(|r| r.len()) else { return };
        let from = ring[(ring.len() as f64 * k) as usize];
        // A painted or bare triangle about as far away as a person would drag.
        let off = |t: &usize| (s.m.centroid(*t).distance(from) - reach * 0.6).abs();
        let to = (0..s.m.t.len()).filter(|&t| mask[t] == side).min_by(|a, b| off(a).total_cmp(&off(b)));
        if let Some((pull, _)) = to.and_then(|t| seam.to(s.m.centroid(t), reach)) {
            c.what += &format!(" pull {:.1}", pull.by);
            shift.pulls.push(pull);
        }
    }
}

pub(crate) fn settings(i: usize) -> (Settings, String) {
    let resin = i % 2 == 0;
    let m = if resin { RESIN } else { FILAMENT };
    let shapes = [Shape::Square, Shape::Round, Shape::Hex, Shape::DShape, Shape::Slot, Shape::Cross];
    let kinds = [Kind::Peg, Kind::Peg, Kind::Peg, Kind::Dowel, Kind::Peg, Kind::Magnet, Kind::Peg, Kind::None];
    let (shape, kind) = (shapes[i / 2 % shapes.len()], kinds[i % kinds.len()]);
    let k = Settings { kind, shape, gap: m.gap, wall: m.wall, smallest: m.smallest, thinnest: m.thinnest, recess: if i % 5 == 4 { 0.0 } else { m.recess }, ..Default::default() };
    let name = format!("{} {:?} {:?}{}", if resin { "resin" } else { "filament" }, kind, shape, if k.recess == 0.0 { " no-recess" } else { "" });
    (k, name)
}

/// Settings changed from outside, to see what each step does to a cut.
pub(crate) fn asked(k: &mut Settings) {
    if std::env::var("RECESS").as_deref() == Ok("0") { k.recess = 0.0 }
    match std::env::var("SHAPE").as_deref() {
        Ok("cut") => k.shape = Shape::Cut,
        Ok("star") => k.shape = crate::own::star(),
        _ => {}
    }
    if std::env::var("KEYS").as_deref() == Ok("0") { k.kind = Kind::None }
    if let Ok(style) = std::env::var("MOVING") {
        use keymaster_core::hinge::Style;
        (k.kind, k.recess) = (Kind::Moving, 0.0);
        (k.moving.style, k.moving.bend) = match style.as_str() { "hinge" => (Style::Hinge, 60.0), "turn" => (Style::Turn, 0.0), _ => (Style::Ball, 25.0) };
    }
    if std::env::var("SLIDE").as_deref() == Ok("0") { k.slide = false }
}

pub(crate) fn line(model: &str, tool: &str, what: &str, set: &str, r: &Result<Seen, String>) -> String {
    let mut l = format!("{model}\t{tool}\t{what}\t{set}\t");
    match r {
        Err(e) => {
            let _ = write!(l, "REFUSED\t{e}");
        }
        Ok(s) => {
            let mut flags = Vec::new();
            if s.open > 0 { flags.push("OPEN") }
            if s.volume.abs() > 0.02 && !s.holes && !s.shells { flags.push("VOLUME") }
            if s.flecks > 0 { flags.push("FLECKS") }
            if s.loose > 0 { flags.push("LOOSE") }
            if s.crumbs > 0 { flags.push("CRUMBS") }
            if s.overlap > 0.1 && s.overlap_share > 0.002 { flags.push("OVERLAP") }
            if s.stuck > 0.01 && s.stuck_deep > 0.3 { flags.push(if s.fit == Some(Fit::Stuck) { "STUCK-SAID" } else { "CATCHES" }) }
            if s.feather > 0.25 { flags.push("FEATHER") }
            if s.worst > 4.0 || s.unrest > 3.0 { flags.push("ROUGH") }
            if s.out > 0.3 { flags.push("OUT") }
            if s.jag > 0.3 && tool != "plane" { flags.push("JAGGED") }
            if s.keys == 0 && s.bare.0 + s.bare.1 > 0 && !s.none { flags.push("NOKEY") }
            if s.warnings.iter().any(|w| w.starts_with("peel")) { flags = vec!["SKIN"] }
            if !s.warnings.is_empty() { flags.push("WARNED") }
            let _ = write!(
                l,
                "{}\tparts {} open {} vol {:+.4} flecks {} crumbs {} overlap {:.2}/{:.4} stuck {:.3}/{:.2} feather {:.2} unrest {:.1} worst {:.1} out {:.2} jag {:.3} keys {} refused {} bare {:?} fit {:?} {:.1}s {}",
                if flags.is_empty() { "ok".to_string() } else { flags.join(",") },
                s.parts, s.open, s.volume, s.flecks, s.crumbs, s.overlap, s.overlap_share, s.stuck, s.stuck_deep, s.feather, s.unrest, s.worst, s.out, s.jag, s.keys, s.refused, s.bare, s.fit.unwrap(), s.secs,
                s.warnings.join(" | ")
            );
        }
    }
    l
}

pub fn run(args: &[String]) {
    let Some((to, files)) = args.split_first() else { return eprintln!("--review <folder> <models>") };
    let to = Path::new(to);
    let _ = std::fs::create_dir_all(to);
    let kinds = std::env::var("CASES").unwrap_or_default();
    let kinds: Vec<&str> = kinds.split(',').filter(|k| !k.is_empty()).collect();
    let most: usize = std::env::var("MOST").ok().and_then(|m| m.parse().ok()).unwrap_or(6);
    let pictures = std::env::var("PICTURES").as_deref() != Ok("0");
    let mut log = std::fs::OpenOptions::new().create(true).append(true).open(to.join("review.tsv")).unwrap();
    let mut say = |l: String| {
        println!("{l}");
        let _ = writeln!(log, "{l}");
        let _ = log.flush();
    };
    let mut count = 0;
    for f in files {
        // `random:<seed>:<level>` makes a model up.
        let loaded = match f.strip_prefix("random:").and_then(|r| r.split_once(':')) {
            Some((seed, level)) => {
                let (seed, level) = (seed.parse().unwrap_or(1), level.parse().unwrap_or(3));
                match model::guarded(|| made_up(seed, level)) {
                    Ok((m, kind)) => {
                        say(format!("random_{seed}_{level}\tmade\t\t\tNOTE\t{kind}"));
                        if let Ok(to) = std::env::var("KEEP") {
                            let _ = std::fs::write(format!("{to}/random_{seed}_{level}.stl"), keymaster_core::io::stl_bytes(&m));
                        }
                        let (m, _) = keymaster_core::repair::repair(m);
                        model::Done::Loaded { parts: vec![Part::new(format!("random_{seed}_{level}"), 0, m)], notes: vec![], errors: vec![] }
                    }
                    Err(e) => {
                        say(format!("random_{seed}_{level}\tmade\t\t\tPANIC\t{e}"));
                        continue;
                    }
                }
            }
            None => model::load(vec![f.into()], 0),
        };
        let model::Done::Loaded { parts, errors, .. } = loaded else { continue };
        errors.iter().for_each(|e| say(format!("{f}\tload\t\t\tNOTE\t{e}")));
        for mut part in parts.into_iter().take(1) {
            if std::env::var("PULL").is_ok() {
                // The app makes the triangles finer round a drag, or the line couldn't bend.
                let fine = part.surf.m.bounds().size().length() * 0.012;
                let long = |m: &TriMesh, t: usize| {
                    let [a, b, c] = m.tri(t);
                    if a.distance(b).max(b.distance(c)).max(c.distance(a)) > fine { fine } else { f64::INFINITY }
                };
                if let Some(s) = part.surf.refined(long, &mut vec![false; part.surf.m.t.len()]) {
                    part = Part::new(part.name.clone(), 0, s.m);
                }
            }
            let name: String = if f.starts_with("random:") { part.name.clone() } else { Path::new(f).file_stem().map_or("model".into(), |n| n.to_string_lossy().chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect()) };
            let s = &part.surf;
            say(format!("{name}\tload\t\t\tNOTE\t{} triangles, {} shells, {:.0} mm, closed {}", s.m.t.len(), s.shells().count, s.m.bounds().size(), s.m.health().closed()));
            let dir = to.join(&name);
            let _ = std::fs::create_dir_all(&dir);
            if kinds.contains(&"apart") {
                if let Err(e) = model::guarded(|| crate::apart::run(&part, &name, &dir, pictures, &mut say)) {
                    say(format!("{name}\tapart\t\t\tPANIC\t{e}"));
                }
                continue;
            }
            let list = match model::guarded(|| cases(s, &kinds, most)) {
                Ok(l) => l,
                Err(e) => {
                    say(format!("{name}\tcases\t\t\tPANIC\t{e}"));
                    continue;
                }
            };
            let only = std::env::var("ONLY").unwrap_or_default();
            for c in list {
                count += 1;
                if !only.is_empty() && only != format!("{} {}", c.tool, c.what) {
                    continue;
                }
                let (mut k, set) = settings(count);
                asked(&mut k);
                let t = Instant::now();
                let done = model::guarded(|| {
                    let mut plan = model::plan(s, &c.spec, &k)?;
                    plan.lay_out(DVec3::ZERO, &Beside::default(), false);
                    let (parts, warnings) = model::finish(&part, &plan, &Beside::default());
                    let secs = t.elapsed().as_secs_f64();
                    let mut seen = measure(s, &plan, &parts, warnings);
                    seen.secs = secs;
                    if plan.stray { seen.warnings.push("stray".into()) }
                    if let Some(p) = plan.peel { seen.warnings.push(format!("peel {p:.2}")) }
                    if let Some(p) = plan.layer { seen.warnings.push(format!("layer {p:.2}")) }
                    save(&parts, "part");
                    if pictures {
                        picture(s, &plan, &parts, &dir.join(format!("{}-{}.png", c.tool, c.what.replace(' ', "_"))));
                    }
                    if let Some(by) = std::env::var("RESIZE").ok().and_then(|b| b.parse::<f64>().ok()) {
                        seen.warnings.push(resized(&parts, by, s.m.volume()));
                    }
                    let edited = std::env::var("EDIT").is_ok().then(|| {
                        let (parts, words) = crate::joint::tried(parts, count, true);
                        let mut seen = measure(s, &plan, &parts, words);
                        if pictures {
                            picture(s, &plan, &parts, &dir.join(format!("{}-{}-edited.png", c.tool, c.what.replace(' ', "_"))));
                        }
                        let real: Vec<Part> = parts.into_iter().filter(|p| !p.pin).collect();
                        if let (true, model::Done::Combined { part, .. }) = (real.len() > 1, model::combine(real, &Beside::default())) {
                            let (m, was) = (part.mesh(), s.m.volume());
                            seen.warnings.push(format!("again one: {} shells, closed {}, vol {:+.4}", part.surf.shells().count, m.health().closed(), (m.volume() - was) / was));
                        }
                        seen
                    });
                    Ok::<_, String>((seen, edited))
                });
                let r = match done {
                    Ok(r) => r,
                    Err(e) => Err(format!("PANIC {e}")),
                };
                let (r, edited) = match r {
                    Ok((s, e)) => (Ok(s), e),
                    Err(e) => (Err(e), None),
                };
                say(line(&name, c.tool, &c.what, &set, &r));
                if let Some(e) = edited {
                    say(line(&name, "  edited", &c.what, &set, &Ok(e)));
                }
            }
            let has = |k: &str| kinds.is_empty() || kinds.contains(&k);
            // Limbs off one after another, the way a person takes a figure apart.
            if kinds.contains(&"turns") {
                for smooth in [14, 1] {
                    in_turn(&part, &name, &dir, smooth, most, pictures, &mut say);
                }
            }
            // Slices and printer blocks: many flat cuts in turn.
            let b = part.bounds;
            let mut grids: Vec<(&str, Vec<(DVec3, DVec3)>)> = Vec::new();
            if has("slice") {
                let axis = (0..3).max_by(|x, y| b.size()[*x].total_cmp(&b.size()[*y])).unwrap();
                grids.push(("slice", fit::even(b.min, b.max, axis, 3).into_iter().map(|o| (o, DVec3::AXES[axis])).collect()));
            }
            if has("printer") {
                let bed = DVec3::splat(b.size().max_element() * 0.62);
                grids.push(("printer", fit::planes(b.min, b.max, bed, 2.0)));
            }
            for (tool, planes) in grids {
                count += 1;
                let (k, set) = settings(count);
                let t = Instant::now();
                let r = model::guarded(|| model::many(&part, &planes, DVec3::ZERO, &k, &Beside::default()));
                let l = match r {
                    Err(e) => format!("{name}\t{tool}\t{}\t{set}\tPANIC\t{e}", planes.len()),
                    Ok((parts, w)) => {
                        let real: Vec<&Part> = parts.iter().filter(|p| !p.pin).collect();
                        let open = real.iter().filter(|p| !p.mesh().health().closed() || p.mesh().volume() <= 0.0).count();
                        let solids: Vec<Solid> = real.iter().map(|p| Solid::new(p.mesh())).collect();
                        let mut deep = 0.0f64;
                        let mut stuck = (0.0f64, 0.0f64);
                        for i in 0..real.len() {
                            for j in 0..real.len() {
                                if i != j && real[i].bounds.grown(0.5).overlaps(&real[j].bounds) {
                                    let o = overlap(real[i].mesh(), &solids[j]);
                                    if o.1 > 0.002 { deep = deep.max(o.0) }
                                    if i < j {
                                        let w = way_off(real[i].mesh(), real[i].mesh(), &solids[j], &[DVec3::X, -DVec3::X, DVec3::Y, -DVec3::Y, DVec3::Z, -DVec3::Z]);
                                        if w.1 > stuck.0 { stuck = (w.1, w.2) }
                                    }
                                }
                            }
                        }
                        let vol = (real.iter().map(|p| p.mesh().volume()).sum::<f64>() - part.mesh().volume()) / part.mesh().volume();
                        let mut flags = Vec::new();
                        if open > 0 { flags.push("OPEN") }
                        if vol.abs() > 0.02 { flags.push("VOLUME") }
                        if deep > 0.1 { flags.push("OVERLAP") }
                        if stuck.0 > 0.01 && stuck.1 > 0.3 { flags.push("STUCK") }
                        if !w.is_empty() { flags.push("WARNED") }
                        format!("{name}\t{tool}\t{} planes\t{set}\t{}\tparts {} open {open} vol {vol:+.4} overlap {deep:.2} stuck {:.3}/{:.2} pins {} {:.1}s {}", planes.len(), if flags.is_empty() { "ok".into() } else { flags.join(",") }, real.len(), stuck.0, stuck.1, parts.len() - real.len(), t.elapsed().as_secs_f64(), w.join(" | "))
                    }
                };
                say(l);
            }
        }
    }
}
