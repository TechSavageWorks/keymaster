//! Colors on a surface: reading them from pictures and paint, keeping them on new meshes, and
//! bringing them down to as many as a printer has filaments.

use crate::bvh::Bvh;
use crate::mesh::{TriMesh, NONE};
use crate::select::{split, Surface};
use glam::DVec3;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// A color, one per triangle. 0 is none, everything else has the top byte set.
pub type Ink = u32;

pub const BARE: Ink = 0;
/// Set in `Coat::was` where a person chose the color, which stays as it is.
const BY_HAND: Ink = 0x0100_0000;
const SOLID: Ink = 0xff00_0000;
/// Most colors a slicer takes.
pub const MOST: usize = 16;
/// Colors closer than this look like one that is only lit differently.
const ALIKE: f64 = 13.0;

pub fn ink(rgb: [u8; 3]) -> Ink {
    SOLID | (rgb[0] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[2] as u32
}

pub fn rgb(i: Ink) -> [u8; 3] {
    [(i >> 16) as u8, (i >> 8) as u8, i as u8]
}

/// `#RRGGBB`, with or without the sign, and with or without an opacity at the end.
pub fn from_hex(s: &str) -> Option<Ink> {
    let s = s.trim().trim_start_matches('#');
    if !(s.len() == 6 || s.len() == 8) || !s.is_ascii() {
        return None;
    }
    u32::from_str_radix(&s[..6], 16).ok().map(|v| SOLID | v)
}

pub fn hex(i: Ink) -> String {
    format!("#{:06X}", i & 0xff_ffff)
}

/// A color to compare by eye: distances are about how different two look (Lab).
fn lab(i: Ink) -> DVec3 {
    let l = rgb(i).map(|c| {
        let c = c as f64 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    });
    let x = (0.4124 * l[0] + 0.3576 * l[1] + 0.1805 * l[2]) / 0.9505;
    let y = 0.2126 * l[0] + 0.7152 * l[1] + 0.0722 * l[2];
    let z = (0.0193 * l[0] + 0.1192 * l[1] + 0.9505 * l[2]) / 1.089;
    let [x, y, z] = [x, y, z].map(|t| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 });
    DVec3::new(116.0 * y - 16.0, 500.0 * (x - y), 200.0 * (y - z))
}

/// How different two colors look. Light and shadow painted into a picture count for less than a
/// change of color.
pub fn apart(a: Ink, b: Ink) -> f64 {
    let d = lab(a) - lab(b);
    (d * DVec3::new(0.65, 1.0, 1.0)).length()
}

/// How different two colors are for a filament. Pictures have light and shadow painted in, so the
/// same color in the dark is much the same one. Between black, gray and white the light is all
/// there is.
fn unlike(a: Ink, b: Ink) -> f64 {
    let (dark, light) = if lab(a).x < lab(b).x { (a, b) } else { (b, a) };
    let (d, l) = (rgb(dark).map(|c| c as f64), rgb(light).map(|c| c as f64));
    let sum = |c: [f64; 3]| c[0] * 0.3 + c[1] * 0.6 + c[2] * 0.1;
    let shade = sum(d) / sum(l).max(1.0);
    let shaded = ink(l.map(|c| (c * shade).round().clamp(0.0, 255.0) as u8));
    let (la, lb) = (lab(a), lab(b));
    let vivid = (la.y.hypot(la.z).min(lb.y.hypot(lb.z)) / 40.0).min(1.0);
    apart(a, b).min(apart(shaded, dark) + (la.x - lb.x).abs() * (0.65 - 0.35 * vivid))
}

/// How finely colors divide a model of this size, mm.
fn fine(size: f64) -> f64 {
    (size / 350.0).max(0.25)
}

/// A picture wrapped round a model.
pub struct Picture {
    pub wide: usize,
    pub high: usize,
    pub rgb: Vec<u8>,
    /// It repeats beyond its edges, across and up, rather than going on with the last pixel.
    pub repeats: [bool; 2],
}

impl Picture {
    pub fn decode(bytes: &[u8]) -> Result<Picture, String> {
        let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
        let mut l = image::Limits::default();
        (l.max_image_width, l.max_image_height) = (Some(16_384), Some(16_384));
        l.max_alloc = Some(2 << 30);
        r.limits(l);
        let i = r.decode().map_err(|e| e.to_string())?.into_rgb8();
        Ok(Picture { wide: i.width() as usize, high: i.height() as usize, rgb: i.into_raw(), repeats: [true; 2] })
    }

    /// The pixel at a place from 0 to 1, counted from the top left.
    fn at(&self, uv: [f32; 2]) -> [f32; 3] {
        let place = |t: f32, n: usize, repeats: bool| {
            let t = if !t.is_finite() { 0.0 } else if repeats { t.rem_euclid(1.0) } else { t.clamp(0.0, 1.0) };
            ((t * n as f32) as usize).min(n - 1)
        };
        let k = (place(uv[1], self.high, self.repeats[1]) * self.wide + place(uv[0], self.wide, self.repeats[0])) * 3;
        [0, 1, 2].map(|c| self.rgb[k + c] as f32)
    }
}

/// How one triangle of a file is colored.
#[derive(Clone, Debug, PartialEq)]
pub enum Dye {
    Bare,
    One(Ink),
    /// A color at each corner.
    Corners([Ink; 3]),
    /// Which picture, where the corners are on it, and a color it is multiplied with.
    Picture { of: u32, uv: [[f32; 2]; 3], tint: Ink },
    /// Painted in a slicer, which divides triangles: how, and what each number stands for.
    Brushed { of: u32 },
}

/// What a file says about the colors of its triangles, in their order.
#[derive(Default)]
pub struct Dyes {
    pub of: Vec<Dye>,
    pub pictures: Vec<Arc<Picture>>,
    pub brushed: Vec<Brushed>,
}

/// One triangle divided by the brush of a slicer.
pub struct Brushed {
    /// Bits as the slicer writes them.
    code: Vec<u8>,
    /// The filament of the part, then all of them.
    inks: Arc<Vec<Ink>>,
}

impl Brushed {
    /// From the attribute slicers write. The first of `inks` is for what isn't painted.
    pub fn read(s: &str, inks: &Arc<Vec<Ink>>) -> Option<Brushed> {
        let code: Option<Vec<u8>> = s.chars().rev().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
        code.filter(|c| !c.is_empty()).map(|code| Brushed { code, inks: inks.clone() })
    }

    /// The color, when all of the triangle has the same.
    pub fn plain(&self) -> Option<Ink> {
        (self.code[0] & 3 == 0).then(|| self.leaf(&mut 0))
    }

    fn leaf(&self, at: &mut usize) -> Ink {
        let c = self.code.get(*at).copied().unwrap_or(0);
        *at += 1;
        let mut n = (c >> 2) as usize;
        if n == 3 {
            let more = self.code.get(*at).copied().unwrap_or(0) as usize;
            *at += 1;
            n += more;
        }
        self.inks.get(n).or(self.inks.first()).copied().unwrap_or(BARE)
    }

    /// Goes past a triangle and all it is divided into.
    fn skip(&self, at: &mut usize) {
        let mut left = 1;
        while left > 0 && *at < self.code.len() {
            left -= 1;
            match self.code[*at] & 3 {
                0 => {
                    self.leaf(at);
                }
                n => {
                    *at += 1;
                    left += n as usize + 1;
                }
            }
        }
    }

    /// The color at a spot, given by how near it is to each corner.
    fn at(&self, spot: DVec3) -> Ink {
        let mut c = [DVec3::X, DVec3::Y, DVec3::Z];
        let mut at = 0;
        // Deeper than any slicer divides.
        for _ in 0..40 {
            let head = self.code.get(at).copied().unwrap_or(0);
            let n = (head & 3) as usize;
            if n == 0 {
                return self.leaf(&mut at);
            }
            at += 1;
            let side = if n == 3 { 0 } else { (head >> 2) as usize % 3 };
            let v = [c[side], c[(side + 1) % 3], c[(side + 2) % 3]];
            let mid = |a: usize, b: usize| (v[a] + v[b]) / 2.0;
            let parts: Vec<[DVec3; 3]> = match n {
                1 => vec![[v[0], v[1], mid(1, 2)], [mid(1, 2), v[2], v[0]]],
                2 => vec![[v[0], mid(0, 1), mid(2, 0)], [mid(0, 1), v[1], mid(2, 0)], [v[1], v[2], mid(2, 0)]],
                _ => vec![[v[0], mid(0, 1), mid(2, 0)], [mid(0, 1), v[1], mid(1, 2)], [mid(1, 2), v[2], mid(2, 0)], [mid(0, 1), mid(1, 2), mid(2, 0)]],
            };
            // How far inside each of them the spot is. They are written last one first.
            let inside = |t: &[DVec3; 3]| {
                let m = glam::DMat3::from_cols(t[0], t[1], t[2]);
                (m.inverse() * spot).min_element()
            };
            let to = (0..parts.len()).max_by(|&a, &b| inside(&parts[a]).total_cmp(&inside(&parts[b]))).unwrap_or(0);
            for _ in to + 1..parts.len() {
                self.skip(&mut at);
            }
            c = parts[to];
        }
        BARE
    }
}

impl Dyes {
    /// Whether there is anything but bare triangles.
    pub fn any(&self) -> bool {
        self.of.iter().any(|d| *d != Dye::Bare)
    }

    /// Colors blend into each other, rather than each being meant exactly.
    fn soft(&self) -> bool {
        self.of.iter().any(|d| matches!(d, Dye::Corners(_) | Dye::Picture { .. }))
    }

    fn at(&self, t: usize, spot: DVec3) -> Ink {
        match &self.of[t] {
            Dye::Bare => BARE,
            Dye::One(i) => *i,
            Dye::Corners(c) => blend(&[(c[0], spot.x), (c[1], spot.y), (c[2], spot.z)]),
            Dye::Picture { of, uv, tint } => {
                let w = spot.as_vec3().to_array();
                let at = [0, 1].map(|k| uv[0][k] * w[0] + uv[1][k] * w[1] + uv[2][k] * w[2]);
                let p = self.pictures[*of as usize].at(at);
                let t = rgb(*tint);
                ink([0, 1, 2].map(|c| (p[c] * t[c] as f32 / 255.0) as u8))
            }
            Dye::Brushed { of } => self.brushed[*of as usize].at(spot),
        }
    }

    /// Adds those of another mesh put behind this one.
    pub fn append(&mut self, o: &Dyes) {
        let (p, b) = (self.pictures.len() as u32, self.brushed.len() as u32);
        self.pictures.extend(o.pictures.iter().cloned());
        self.brushed.extend(o.brushed.iter().map(|b| Brushed { code: b.code.clone(), inks: b.inks.clone() }));
        self.of.extend(o.of.iter().map(|d| match d {
            Dye::Picture { of, uv, tint } => Dye::Picture { of: of + p, uv: *uv, tint: *tint },
            Dye::Brushed { of } => Dye::Brushed { of: of + b },
            d => d.clone(),
        }));
    }
}

/// The average of some colors.
fn blend(l: &[(Ink, f64)]) -> Ink {
    let mut sum = DVec3::ZERO;
    let mut all = 0.0;
    for (i, w) in l.iter().filter(|l| l.0 != BARE) {
        let c = rgb(*i);
        sum += DVec3::new(c[0] as f64, c[1] as f64, c[2] as f64) * w.max(0.0);
        all += w.max(0.0);
    }
    if all <= 0.0 {
        return BARE;
    }
    ink((sum / all).to_array().map(|c| c.round().clamp(0.0, 255.0) as u8))
}

/// The colors of a surface, one for each triangle.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Coat {
    pub now: Vec<Ink>,
    /// As they were read from the file, so that taking fewer colors can be undone.
    pub was: Vec<Ink>,
}

impl Coat {
    /// The same all over, given as `main` says it.
    pub fn all(n: usize, (now, was): (Ink, Ink)) -> Coat {
        Coat { now: vec![now; n], was: vec![was; n] }
    }

    /// How many colors came from a file, however many of them are left.
    pub fn from_file(&self) -> std::collections::HashSet<Ink> {
        self.was.iter().copied().filter(|i| *i != BARE && !is_by_hand(*i)).collect()
    }

    /// Colors some triangles by hand.
    pub fn paint(&mut self, tris: impl IntoIterator<Item = usize>, i: Ink) {
        for t in tris {
            (self.now[t], self.was[t]) = (i, by_hand(i));
        }
    }

    /// Changes one color into another wherever it is.
    pub fn swap(&mut self, from: Ink, to: Ink) {
        let all: Vec<usize> = (0..self.now.len()).filter(|&t| self.now[t] == from).collect();
        self.paint(all, to);
    }

    pub fn any(&self) -> bool {
        self.now.iter().any(|i| *i != BARE)
    }

    /// The coat after its triangles were divided: `from` says which one each came from.
    pub fn picked(&self, from: &[u32]) -> Coat {
        Coat { now: from.iter().map(|&t| self.now[t as usize]).collect(), was: from.iter().map(|&t| self.was[t as usize]).collect() }
    }

    /// The color most of a surface has.
    pub fn main(&self, m: &TriMesh) -> (Ink, Ink) {
        let l = most(self.now.iter().zip(&self.was).enumerate().map(|(t, (a, b))| ((*a, *b), m.cross(t).length())));
        l.unwrap_or((BARE, BARE))
    }
}

fn by_hand(i: Ink) -> Ink {
    // Bare by hand is still by hand.
    BY_HAND | i & 0xff_ffff | if i == BARE { 0x0200_0000 } else { 0 }
}

fn is_by_hand(i: Ink) -> bool {
    i != BARE && i & SOLID != SOLID
}

fn most<T: Copy + Eq + std::hash::Hash + Ord>(l: impl Iterator<Item = (T, f64)>) -> Option<T> {
    let mut sum: HashMap<T, f64> = HashMap::new();
    l.for_each(|(i, w)| *sum.entry(i).or_default() += w);
    sum.into_iter().max_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0))).map(|x| x.0)
}

/// Finds the triangle of a surface that a triangle of another mesh lies on.
struct Finder<'a> {
    m: &'a TriMesh,
    tree: &'a Bvh,
    /// Two spots closer than this are the same.
    same: f64,
}

impl<'a> Finder<'a> {
    fn new(m: &'a TriMesh, tree: &'a Bvh) -> Finder<'a> {
        Finder { m, tree, same: (m.bounds().size().max_element() * 3e-6).max(0.002) }
    }

    fn at(&self, p: DVec3, n: DVec3, reach: f64) -> Option<usize> {
        let near = |r: f64, least: f64| {
            let score = |t: &usize| {
                let far = crate::bvh::closest_on_tri(p, self.m.tri(*t)).distance(p);
                self.m.normal(*t).dot(n) - far / r * 0.5
            };
            let l = self.tree.in_sphere(self.m, p, r).into_iter();
            l.filter(|&t| self.m.normal(t).dot(n) > least).max_by(|a, b| score(a).total_cmp(&score(b)))
        };
        near(self.same, 0.5).or_else(|| if reach > self.same { near(reach, 0.8) } else { None })
    }
}

/// Colors a new mesh made from other ones: by place, wherever it still has their surface. What
/// wasn't there before, such as a cut face, gets the color most of it has.
pub fn carried(from: &[(&Surface, Option<&Coat>)], to: TriMesh) -> (TriMesh, Option<Coat>) {
    if !from.iter().any(|f| f.1.is_some_and(|c| c.any())) {
        return (to, None);
    }
    let to = from.iter().filter_map(|f| Some((f.0, f.1?))).fold(to, |m, (s, c)| bordered(s, c, m));
    let c = matched(from, &to);
    (to, c)
}

/// The same for a mesh that stays as it is. Large triangles across a border get one color.
pub fn matched(from: &[(&Surface, Option<&Coat>)], to: &TriMesh) -> Option<Coat> {
    /// How far a surface may have been moved, such as beside a seam that was cleaned, mm.
    const MOVED: f64 = 0.15;
    if to.t.is_empty() || !from.iter().any(|f| f.1.is_some_and(|c| c.any())) {
        return None;
    }
    let finders: Vec<Finder> = from.iter().map(|f| Finder::new(&f.0.m, &f.0.tree)).collect();
    let found: Vec<Option<(Ink, Ink)>> = (0..to.t.len())
        .into_par_iter()
        .map(|t| {
            let (p, n) = (to.centroid(t), to.normal(t));
            // Exactly there first, on any of them.
            let hit = |reach: f64| finders.iter().zip(from).find_map(|(f, s)| f.at(p, n, reach).map(|k| s.1.map_or((BARE, BARE), |c| (c.now[k], c.was[k]))));
            hit(0.0).or_else(|| hit(MOVED))
        })
        .collect();
    let main = most(found.iter().enumerate().filter_map(|(t, f)| f.map(|f| (f, to.cross(t).length())))).unwrap_or((BARE, BARE));
    let (now, was) = found.into_iter().map(|f| f.unwrap_or(main)).unzip();
    Some(Coat { now, was })
}

/// What is known for each triangle of a surface, on another mesh of the same surface.
pub fn by_place<T: Copy + Send + Sync>(from: &Surface, what: &[T], to: &TriMesh, or: T) -> Vec<T> {
    let f = Finder::new(&from.m, &from.tree);
    (0..to.t.len()).into_par_iter().map(|t| f.at(to.centroid(t), to.normal(t), 0.0).map_or(or, |k| what[k])).collect()
}

/// Puts back the borders between colors that run across a flat face. Booleans make few large
/// triangles of such a face, whatever was drawn on it.
fn bordered(s: &Surface, c: &Coat, m: TriMesh) -> TriMesh {
    const FLAT: f64 = 1.0 - 1e-6;
    let mut edges: Vec<(u32, u32, DVec3)> = Vec::new();
    for (t, nb) in s.nb.iter().enumerate() {
        for k in 0..3 {
            let o = nb[k];
            if o != NONE && o as usize > t && c.now[o as usize] != c.now[t] && s.m.normal(t).dot(s.m.normal(o as usize)) > FLAT {
                edges.push((s.m.t[t][k], s.m.t[t][(k + 1) % 3], s.m.normal(t)));
            }
        }
    }
    if edges.is_empty() {
        return m;
    }
    let bits = |p: DVec3| p.to_array().map(|x| (x * 1e5).round() as i64);
    let there: std::collections::HashSet<([i64; 3], [i64; 3])> = m.t.iter().flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]).map(|(a, b)| (bits(m.v[a as usize]), bits(m.v[b as usize]))).collect();
    let lines: Vec<([DVec3; 2], DVec3)> = edges
        .into_iter()
        .map(|(a, b, n)| ([s.m.v[a as usize], s.m.v[b as usize]], n))
        .filter(|(l, _)| !there.contains(&(bits(l[0]), bits(l[1]))) && !there.contains(&(bits(l[1]), bits(l[0]))))
        .collect();
    drop(there);
    if lines.is_empty() {
        return m;
    }
    let same = (m.bounds().size().max_element() * 3e-6).max(1e-4);
    let tree = Bvh::new(&m);
    // Which lines run over each triangle.
    let hits: Vec<Vec<usize>> = lines.par_iter().map(|(l, n)| tree.in_sphere(&m, (l[0] + l[1]) / 2.0, l[0].distance(l[1]) / 2.0 + same).into_iter().filter(|&t| m.normal(t).dot(*n) > 0.9999).collect()).collect();
    let mut on: Vec<Vec<u32>> = vec![vec![]; m.t.len()];
    hits.iter().enumerate().for_each(|(i, l)| l.iter().for_each(|&t| on[t].push(i as u32)));
    drop(hits);
    let mut m = m;
    // How far inside of each side of a triangle a spot is.
    let sides = |m: &TriMesh, t: usize| {
        let (v, n) = (m.tri(t), m.cross(t));
        let n = if n.length() < same * same { None } else { Some(n.normalize()) };
        let side: [DVec3; 3] = [0, 1, 2].map(|k| n.map_or(DVec3::ZERO, |n| n.cross(v[(k + 1) % 3] - v[k]).normalize_or_zero()));
        (v, n, side)
    };
    for _ in 0..200 {
        // Ends of lines inside of triangles come first, one in each at a time, then where lines
        // cross the sides.
        type New = (Option<DVec3>, Vec<((u32, u32), DVec3)>);
        let found: Vec<New> = (0..m.t.len())
            .into_par_iter()
            .map(|t| {
                let (mut inner, mut mids) = (None, Vec::new());
                if on[t].is_empty() {
                    return (inner, mids);
                }
                let (v, Some(n), side) = sides(&m, t) else { return (inner, mids) };
                let inside = |p: DVec3| [0, 1, 2].map(|k| (p - v[k]).dot(side[k]));
                let mid = (v[0] + v[1] + v[2]) / 3.0;
                let mut add = |k: usize, p: DVec3| {
                    let (a, b) = (v[k], v[(k + 1) % 3]);
                    let along = (p - a).dot((b - a).normalize_or_zero());
                    if along > same && along < a.distance(b) - same {
                        let e = (m.t[t][k], m.t[t][(k + 1) % 3]);
                        mids.push(((e.0.min(e.1), e.0.max(e.1)), a + (b - a).normalize() * along));
                    }
                };
                for &i in &on[t] {
                    let ends = lines[i as usize].0;
                    if ends.iter().any(|e| (*e - v[0]).dot(n).abs() > same * 3.0) {
                        continue;
                    }
                    let far = ends.map(inside);
                    for (p, d) in ends.iter().zip(&far) {
                        let near = (0..3).min_by(|&a, &b| d[a].total_cmp(&d[b])).unwrap();
                        if d[near] > same {
                            // The one closest to the middle leaves the best triangles.
                            if inner.is_none_or(|q: DVec3| p.distance_squared(mid) < q.distance_squared(mid)) {
                                inner = Some(*p);
                            }
                        } else if d[near] > -same {
                            // On a side, which it divides unless it is at a corner.
                            add(near, *p);
                        }
                    }
                    for k in 0..3 {
                        let (d, f) = (far[0][k], far[1][k]);
                        if d.min(f) < -same && d.max(f) > same {
                            let x = ends[0] + (ends[1] - ends[0]) * (d / (d - f));
                            if inside(x).iter().all(|d| *d > -same) {
                                add(k, x);
                            }
                        }
                    }
                }
                (inner, mids)
            })
            .collect();
        let any = found.iter().any(|f| f.0.is_some());
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        if !any {
            for (e, p) in found.iter().flat_map(|f| &f.1) {
                mids.entry(*e).or_insert_with(|| {
                    m.v.push(*p);
                    m.v.len() as u32 - 1
                });
            }
            if mids.is_empty() {
                break;
            }
        }
        let mut t = Vec::with_capacity(m.t.len() + 64);
        let mut of: Vec<(usize, bool)> = Vec::with_capacity(m.t.len() + 64);
        for (i, c) in m.t.iter().enumerate() {
            let before = t.len();
            if let Some(p) = found[i].0 {
                m.v.push(p);
                let p = m.v.len() as u32 - 1;
                t.extend([[c[0], c[1], p], [c[1], c[2], p], [c[2], c[0], p]]);
            } else {
                let e = [0, 1, 2].map(|k| mids.get(&(c[k].min(c[(k + 1) % 3]), c[k].max(c[(k + 1) % 3]))).copied());
                split(c, e, &m.v, &mut t);
            }
            of.resize(t.len(), (i, t.len() - before > 1));
        }
        m.t = t;
        // Only the lines that run over a piece go on with it.
        on = of
            .into_par_iter()
            .enumerate()
            .map(|(t, (i, new))| {
                if !new || on[i].is_empty() {
                    return on[i].clone();
                }
                let (v, _, side) = sides(&m, t);
                let past = |l: &[DVec3; 2]| (0..3).any(|k| l.iter().all(|p| (*p - v[k]).dot(side[k]) < -same));
                on[i].iter().copied().filter(|l| !past(&lines[*l as usize].0)).collect()
            })
            .collect();
    }
    m
}

/// Spots spread over a triangle, by how near they are to each corner.
fn spots(n: usize) -> Vec<DVec3> {
    let mut out = Vec::new();
    for i in 0..n {
        for j in 0..n - i {
            let (a, b) = ((i as f64 + 1.0 / 3.0) / n as f64, (j as f64 + 1.0 / 3.0) / n as f64);
            out.push(DVec3::new(a, b, 1.0 - a - b));
        }
    }
    out
}

fn spot_on(p: DVec3, [a, b, c]: [DVec3; 3]) -> DVec3 {
    let n = (b - a).cross(c - a);
    let k = n.length_squared();
    if k == 0.0 {
        return DVec3::splat(1.0 / 3.0);
    }
    let v = DVec3::new((c - b).cross(p - b).dot(n), (a - c).cross(p - c).dot(n), (b - a).cross(p - a).dot(n)) / k;
    let v = v.max(DVec3::ZERO);
    v / v.element_sum().max(1e-12)
}

/// Puts the colors of a file on the mesh that was made of it. Triangles are divided where a color
/// ends inside of them, down to what a printer can show.
pub fn dressed(raw: &TriMesh, dyes: &Dyes, m: TriMesh) -> (TriMesh, Option<Coat>) {
    /// Most triangles that dividing along the borders of clearly different colors may lead to, and
    /// along those of shades that only show when more colors are asked for.
    const ENOUGH: usize = 1_500_000;
    const SHADES: usize = 100_000;
    if dyes.of.len() != raw.t.len() || !dyes.any() || m.t.is_empty() {
        return (m, None);
    }
    let tree = Bvh::new(raw);
    let find = Finder::new(raw, &tree);
    let size = m.bounds().size().max_element();
    let fine = fine(size);
    let from: Vec<u32> = (0..m.t.len()).into_par_iter().map(|t| find.at(m.centroid(t), m.normal(t), 0.0).map_or(NONE, |t| t as u32)).collect();
    let many = |m: &TriMesh, t: usize| {
        let [a, b, c] = m.tri(t);
        ((a.distance(b).max(b.distance(c)).max(c.distance(a)) / fine) as usize).clamp(2, 40)
    };
    let seen = |m: &TriMesh, t: usize, from: u32, n: usize| -> Vec<Ink> {
        if from == NONE {
            return vec![];
        }
        let own = raw.tri(from as usize);
        let v = m.tri(t);
        match dyes.of[from as usize] {
            Dye::Bare => vec![BARE],
            Dye::One(i) => vec![i],
            _ => spots(n).into_iter().map(|s| dyes.at(from as usize, spot_on(v[0] * s.x + v[1] * s.y + v[2] * s.z, own))).collect(),
        }
    };
    // As few colors as a printer has, before anything is divided along their borders.
    let soft = dyes.soft();
    let whole: Vec<Vec<(Ink, f64)>> = (0..m.t.len())
        .into_par_iter()
        .map(|t| {
            let l = seen(&m, t, from[t], many(&m, t).min(12));
            let w = m.cross(t).length() / l.len().max(1) as f64;
            l.into_iter().map(|i| (i, w)).collect()
        })
        .collect();
    let mut sum: HashMap<Ink, f64> = HashMap::new();
    whole.iter().flatten().for_each(|(i, w)| *sum.entry(*i).or_default() += w);
    let exact = !soft && sum.len() <= 64;
    let palette = if exact { sum.keys().copied().collect() } else { palette(&sum, MOST) };
    let near: HashMap<Ink, Ink> = if exact { HashMap::new() } else { sum.keys().map(|i| (*i, nearest(&palette, *i))).collect() };
    let settle = |i: Ink| if exact { i } else { near.get(&i).copied().unwrap_or_else(|| nearest(&palette, i)) };
    // The few that are shown at first. Shades of one color flicker from pixel to pixel in many
    // pictures, and following all of that would make a huge mesh of a small one.
    let few = if exact {
        HashMap::new()
    } else {
        let mut list: HashMap<Ink, f64> = HashMap::new();
        sum.iter().for_each(|(i, w)| *list.entry(settle(*i)).or_default() += w);
        list.remove(&BARE);
        let mut list: Vec<(Ink, f64)> = list.into_iter().collect();
        list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
        merged(list, &[], None)
    };
    drop(whole);

    let (mut m, mut from) = (m, from);
    let single = |f: u32| f == NONE || matches!(dyes.of[f as usize], Dye::Bare | Dye::One(_));
    for shades in [false, true] {
        if shades && exact {
            break;
        }
        let limit = if shades { SHADES } else { ENOUGH };
        let settle = |i: Ink| if shades { settle(i) } else { few.get(&settle(i)).copied().unwrap_or(settle(i)) };
        // What is known to have one color isn't looked at again.
        let mut open: Vec<bool> = from.iter().map(|f| !single(*f)).collect();
        for _ in 0..24 {
            let long: Vec<Option<(u32, u32)>> = (0..m.t.len())
                .into_par_iter()
                .map(|t| {
                    if !open[t] {
                        return None;
                    }
                    let v = m.t[t];
                    let side = |k: usize| m.v[v[k] as usize].distance(m.v[v[(k + 1) % 3] as usize]);
                    let k = (0..3).max_by(|&a, &b| side(a).total_cmp(&side(b)))?;
                    if side(k) <= fine {
                        return None;
                    }
                    let l = seen(&m, t, from[t], many(&m, t));
                    let first = settle(*l.first()?);
                    let other = l.iter().filter(|i| settle(**i) != first).count();
                    // A few stray pixels aren't worth a corner, but a large triangle can hide a bite
                    // out of a border in a small share of itself.
                    let share = if shades { 0.12 } else { (fine * fine / m.cross(t).length()).min(0.05) };
                    (other as f64 > share * l.len() as f64).then(|| (v[k].min(v[(k + 1) % 3]), v[k].max(v[(k + 1) % 3])))
                })
                .collect();
            long.iter().zip(&mut open).for_each(|(l, o)| *o = l.is_some());
            // Every new corner makes about two more triangles.
            if m.t.len() + long.iter().flatten().count() * 2 > limit {
                break;
            }
            let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
            for e in long.into_iter().flatten() {
                mids.entry(e).or_insert_with(|| {
                    m.v.push((m.v[e.0 as usize] + m.v[e.1 as usize]) / 2.0);
                    m.v.len() as u32 - 1
                });
            }
            if mids.is_empty() {
                break;
            }
            let (mut t, mut f, mut o) = (Vec::with_capacity(m.t.len() * 2), Vec::with_capacity(m.t.len() * 2), Vec::with_capacity(m.t.len() * 2));
            for (i, c) in m.t.iter().enumerate() {
                let e = [0, 1, 2].map(|k| mids.get(&(c[k].min(c[(k + 1) % 3]), c[k].max(c[(k + 1) % 3]))).copied());
                let before = t.len();
                split(c, e, &m.v, &mut t);
                f.resize(t.len(), from[i]);
                o.resize(t.len(), open[i] || t.len() - before > 1 && !single(from[i]));
            }
            (m.t, from, open) = (t, f, o);
        }
    }
    let mut was: Vec<Ink> = (0..m.t.len())
        .into_par_iter()
        .map(|t| most(seen(&m, t, from[t], many(&m, t).min(8)).into_iter().map(|i| (settle(i), 1.0))).unwrap_or(NONE))
        .collect();
    // Filled holes and the like.
    let main = most(was.iter().enumerate().filter(|x| *x.1 != NONE).map(|(t, i)| (*i, m.cross(t).length()))).unwrap_or(BARE);
    was.iter_mut().filter(|i| **i == NONE).for_each(|i| *i = main);
    if soft {
        let nb = m.neighbors();
        tidy(&m, &nb, &mut was, 3.0 * fine * fine, |_| false);
    }
    let coat = Coat { now: was.clone(), was };
    (m, coat.any().then_some(coat))
}

fn nearest(palette: &[Ink], i: Ink) -> Ink {
    if i == BARE {
        return BARE;
    }
    palette.iter().copied().filter(|p| *p != BARE).min_by(|a, b| apart(*a, i).total_cmp(&apart(*b, i))).unwrap_or(i)
}

/// The few colors that stand for many, each with how much of the surface has it.
fn palette(sum: &HashMap<Ink, f64>, most: usize) -> Vec<Ink> {
    // Close colors together first, so that a photo's worth of them doesn't take long.
    let mut boxes: HashMap<Ink, Vec<(Ink, f64)>> = HashMap::new();
    let mut all: Vec<(Ink, f64)> = sum.iter().filter(|s| *s.0 != BARE).map(|(i, w)| (*i, *w)).collect();
    all.sort_unstable_by_key(|a| a.0);
    all.iter().for_each(|&(i, w)| boxes.entry(i & 0xfff8_f8f8).or_default().push((i, w)));
    let mut list: Vec<(Ink, f64)> = boxes.values().map(|l| (blend(l), l.iter().map(|x| x.1).sum())).collect();
    list.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let look: Vec<DVec3> = list.iter().map(|l| lab(l.0) * DVec3::new(0.65, 1.0, 1.0)).collect();
    if list.is_empty() {
        return vec![];
    }
    // Start from the color with the most surface, then whatever is worst served by the ones so far.
    let mut mid = vec![look[0]];
    while mid.len() < most.min(list.len()) {
        let far = |k: usize| mid.iter().map(|m| m.distance_squared(look[k])).fold(f64::INFINITY, f64::min) * list[k].1.sqrt();
        let k = (0..look.len()).max_by(|&a, &b| far(a).total_cmp(&far(b))).unwrap_or(0);
        if far(k) == 0.0 {
            break;
        }
        mid.push(look[k]);
    }
    let mut own = vec![0; list.len()];
    for _ in 0..20 {
        own.par_iter_mut().zip(&look).for_each(|(o, l)| *o = (0..mid.len()).min_by(|&a, &b| mid[a].distance_squared(*l).total_cmp(&mid[b].distance_squared(*l))).unwrap_or(0));
        let mut next = vec![(DVec3::ZERO, 0.0); mid.len()];
        own.iter().zip(&look).zip(&list).for_each(|((o, l), w)| {
            next[*o].0 += *l * w.1;
            next[*o].1 += w.1;
        });
        mid.iter_mut().zip(next).filter(|n| n.1 .1 > 0.0).for_each(|(m, n)| *m = n.0 / n.1);
    }
    let mut out: Vec<Ink> = (0..mid.len())
        .map(|k| blend(&list.iter().zip(&own).filter(|x| *x.1 == k).map(|x| *x.0).collect::<Vec<_>>()))
        .filter(|i| *i != BARE)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Colors of some surfaces, most used first, with the area of each in square mm.
pub fn used<'a>(l: impl IntoIterator<Item = (&'a TriMesh, &'a Coat)>) -> Vec<(Ink, f64)> {
    summed(l.into_iter().map(|(m, c)| (m, &c.now[..])), |i| i)
}

fn summed<'a>(l: impl Iterator<Item = (&'a TriMesh, &'a [Ink])>, as_what: impl Fn(Ink) -> Ink) -> Vec<(Ink, f64)> {
    let mut sum: HashMap<Ink, f64> = HashMap::new();
    for (m, c) in l {
        c.iter().enumerate().for_each(|(t, i)| *sum.entry(as_what(*i)).or_default() += m.cross(t).length() / 2.0);
    }
    let mut out: Vec<(Ink, f64)> = sum.into_iter().filter(|s| s.0 != BARE).collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

/// What every color of a list becomes, for `fewer`. `hand` are colors that stay and count.
fn merged(mut list: Vec<(Ink, f64)>, hand: &[(Ink, f64)], most: Option<usize>) -> HashMap<Ink, Ink> {
    // Every color starts by itself; the two that look most alike become one, small ones first.
    let limit = most.unwrap_or(8).max(1);
    let mut to: HashMap<Ink, Ink> = list.iter().map(|l| (l.0, l.0)).collect();
    loop {
        let mut best: Option<(f64, usize, usize)> = None;
        for a in 0..list.len() {
            for b in 0..a {
                let far = unlike(list[a].0, list[b].0);
                let (small, all) = (list[a].1.min(list[b].1), list.iter().map(|l| l.1).sum::<f64>());
                // A color hardly anything has goes sooner.
                let cost = far * (0.35 + 0.65 * (small / all.max(1e-9) / 0.02).min(1.0).sqrt());
                if best.is_none_or(|x| cost < x.0) {
                    best = Some((cost, b, a));
                }
            }
        }
        let Some((cost, a, b)) = best else { break };
        let count = list.len() + hand.iter().filter(|h| !list.iter().any(|l| l.0 == h.0)).count();
        if count <= limit && (most.is_some() || cost > ALIKE) {
            break;
        }
        // The larger one stays as it is: a mixture would be a color that was never there.
        let (keep, gone) = if list[a].1 >= list[b].1 { (a, b) } else { (b, a) };
        let (k, g) = (list[keep].0, list[gone].0);
        list[keep].1 += list[gone].1;
        list.remove(gone);
        to.values_mut().filter(|v| **v == g).for_each(|v| *v = k);
    }
    to
}

/// Brings the colors that came from files down to `most`, over all parts at once. With none, to as
/// many as really look different, eight at most. Colors chosen by hand stay and count.
pub fn fewer(parts: &[(&Surface, &Coat)], most: Option<usize>) -> Vec<Coat> {
    let list = summed(parts.iter().map(|(s, c)| (&s.m, &c.was[..])), |i| if is_by_hand(i) { BARE } else { i });
    let hand = summed(parts.iter().map(|(s, c)| (&s.m, &c.was[..])), |i| if is_by_hand(i) && i & 0x0200_0000 == 0 { i | SOLID } else { BARE });
    let to = merged(list, &hand, most);
    parts
        .par_iter()
        .map(|(s, c)| {
            let now = |i: &Ink| match *i {
                BARE => BARE,
                i if is_by_hand(i) => if i & 0x0200_0000 != 0 { BARE } else { i | SOLID },
                i => to.get(&i).copied().unwrap_or(i),
            };
            let mut now: Vec<Ink> = c.was.iter().map(now).collect();
            if to.iter().any(|t| t.0 != t.1) {
                let size = s.m.bounds().size().max_element();
                tidy(&s.m, &s.nb, &mut now, 3.0 * fine(size).powi(2), |t| is_by_hand(c.was[t]));
            }
            Coat { now, was: c.was.clone() }
        })
        .collect()
}

/// Gives specks of color to what is around them, as no printer shows them and each costs a change
/// of filament.
fn tidy(m: &TriMesh, nb: &[[u32; 3]], c: &mut [Ink], least: f64, keep: impl Fn(usize) -> bool) {
    // Teeth along a border: a small triangle with most of its outline in another color. Every
    // change makes the borders shorter, so this comes to an end.
    for _ in 0..8 {
        let mut changed = false;
        for t in 0..c.len() {
            if (0..3).all(|k| nb[t][k] == NONE || c[nb[t][k] as usize] == c[t]) || keep(t) || m.cross(t).length() / 2.0 > least {
                continue;
            }
            let v = m.tri(t);
            let side = [0, 1, 2].map(|k| v[k].distance(v[(k + 1) % 3]));
            let of = |i: Ink| (0..3).filter(|&k| nb[t][k] != NONE && c[nb[t][k] as usize] == i).map(|k| side[k]).sum::<f64>();
            let to = (0..3).filter(|&k| nb[t][k] != NONE).map(|k| c[nb[t][k] as usize]).find(|&i| i != c[t] && of(i) > side.iter().sum::<f64>() * 0.51);
            if let Some(to) = to {
                c[t] = to;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    for _ in 0..3 {
        let mut seen = vec![false; c.len()];
        let mut changed = false;
        let mut list = Vec::new();
        for s in 0..c.len() {
            if seen[s] {
                continue;
            }
            seen[s] = true;
            list.clear();
            list.push(s);
            let (mut i, mut area, mut held) = (0, 0.0, false);
            let mut round: HashMap<Ink, f64> = HashMap::new();
            while i < list.len() {
                let t = list[i];
                i += 1;
                area += m.cross(t).length() / 2.0;
                held |= keep(t);
                for k in 0..3 {
                    let o = nb[t][k];
                    if o == NONE {
                        continue;
                    }
                    let o = o as usize;
                    if c[o] != c[s] {
                        if area < least {
                            let [a, b] = [m.t[t][k], m.t[t][(k + 1) % 3]].map(|v| m.v[v as usize]);
                            *round.entry(c[o]).or_default() += a.distance(b);
                        }
                    } else if !seen[o] {
                        seen[o] = true;
                        list.push(o);
                    }
                }
            }
            if area < least && !held {
                if let Some(to) = most(round.into_iter()) {
                    list.iter().for_each(|&t| c[t] = to);
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}
