//! Reading STL, OBJ, 3MF and GLB; writing STL, 3MF and ZIP.

use crate::color::{self, from_hex, ink, Brushed, Coat, Dye, Dyes, Ink, Picture};
use crate::gltf;
use crate::mesh::TriMesh;
use glam::{DAffine3, DMat3, DVec3};
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, Write};
use std::path::Path;
use std::sync::Arc;
use zip::write::SimpleFileOptions;

pub struct Loaded {
    pub name: String,
    pub mesh: TriMesh,
    /// Colors, where the file has any.
    pub dyes: Option<Dyes>,
    /// Something the person should know about it.
    pub note: Option<String>,
}

pub const EXTENSIONS: &[&str] = &["stl", "obj", "3mf", "glb", "gltf"];

pub fn load(path: &Path) -> Result<Vec<Loaded>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("The file could not be read: {e}"))?;
    let name = path.file_stem().map_or("Model".into(), |s| s.to_string_lossy().into_owned());
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    parse_in(&bytes, &ext, &name, path.parent())
}

pub fn parse(bytes: &[u8], ext: &str, name: &str) -> Result<Vec<Loaded>, String> {
    parse_in(bytes, ext, name, None)
}

/// The same for a file in a folder, which may hold more that belongs to it.
fn parse_in(bytes: &[u8], ext: &str, name: &str, dir: Option<&Path>) -> Result<Vec<Loaded>, String> {
    let mut list = match ext {
        "stl" => vec![Loaded { name: name.into(), mesh: read_stl(bytes)?, dyes: None, note: None }],
        "obj" => {
            let (mesh, dyes) = read_obj(bytes, dir)?;
            vec![Loaded { name: name.into(), mesh, dyes: Some(dyes), note: None }]
        }
        "3mf" => read_3mf(bytes, name)?,
        "glb" | "gltf" => gltf::read(bytes, name, dir)?,
        _ => return Err("Keymaster opens STL, OBJ, 3MF and GLB files.".into()),
    };
    drop_plain(&mut list);
    if list.iter().all(|l| l.mesh.t.is_empty()) {
        return Err("The file has no triangles in it.".into());
    }
    Ok(list.into_iter().filter(|l| !l.mesh.t.is_empty()).collect())
}

/// One gray for all of it is what programs write when nobody chose a color.
fn drop_plain(list: &mut [Loaded]) {
    let mut only = None;
    for d in list.iter().flat_map(|l| &l.dyes).flat_map(|d| &d.of) {
        let i = match d {
            Dye::Bare => color::BARE,
            Dye::One(i) => *i,
            _ => return,
        };
        if *only.get_or_insert(i) != i {
            return;
        }
    }
    let c = only.map_or([0; 3], color::rgb);
    if c.iter().max().unwrap() - c.iter().min().unwrap() < 12 {
        list.iter_mut().for_each(|l| l.dyes = None);
    }
}

fn read_stl(b: &[u8]) -> Result<TriMesh, String> {
    let mut v: Vec<DVec3> = Vec::new();
    // Some binary files begin with "solid" too, so trust the size first.
    let count = b.get(80..84).map(|c| u32::from_le_bytes(c.try_into().unwrap()) as usize);
    let binary = count.is_some_and(|n| 84 + n * 50 <= b.len() && n > 0)
        && !(b.starts_with(b"solid") && find(&b[..b.len().min(2048)], b"facet"));
    if binary {
        let n = count.unwrap();
        v.reserve(n * 3);
        for t in b[84..84 + n * 50].chunks_exact(50) {
            for c in t[12..48].chunks_exact(12) {
                let f = |i: usize| f32::from_le_bytes(c[i..i + 4].try_into().unwrap()) as f64;
                v.push(DVec3::new(f(0), f(4), f(8)));
            }
        }
    } else {
        let s = String::from_utf8_lossy(b);
        let mut w = s.split_ascii_whitespace();
        while let Some(t) = w.next() {
            if t.eq_ignore_ascii_case("vertex") {
                let mut f = || w.next().and_then(|x| x.parse::<f64>().ok());
                match (f(), f(), f()) {
                    (Some(x), Some(y), Some(z)) => v.push(DVec3::new(x, y, z)),
                    _ => return Err("The STL file is damaged.".into()),
                }
            }
        }
        if v.is_empty() {
            return Err("The file isn't a readable STL, or it was cut short.".into());
        }
    }
    v.truncate(v.len() / 3 * 3);
    let t = (0..v.len() as u32 / 3).map(|i| [i * 3, i * 3 + 1, i * 3 + 2]).collect();
    Ok(TriMesh { v, t })
}

fn find(h: &[u8], n: &[u8]) -> bool {
    h.windows(n.len()).any(|w| w == n)
}

/// What a material file says: a color, or a picture.
#[derive(Clone, Default)]
struct Material {
    color: Option<Ink>,
    picture: Option<u32>,
}

fn materials(text: &str, dir: Option<&Path>, dyes: &mut Dyes, out: &mut HashMap<String, Material>) {
    let mut known: HashMap<String, Option<u32>> = HashMap::new();
    let mut name = String::new();
    for l in text.lines().map(str::trim) {
        let (k, rest) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
        let rest = rest.trim();
        match k {
            "newmtl" => {
                name = rest.into();
                out.insert(name.clone(), Material::default());
            }
            "Kd" => {
                let c: Vec<f64> = rest.split_ascii_whitespace().filter_map(|x| x.parse().ok()).collect();
                if let ([r, g, b], Some(m)) = (&c[..], out.get_mut(&name)) {
                    m.color = Some(ink([*r, *g, *b].map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)));
                }
            }
            "map_Kd" => {
                // Options stand before the name, which may have spaces in it.
                let words: Vec<&str> = rest.split_ascii_whitespace().collect();
                let file = if rest.starts_with('-') { words.last().copied().unwrap_or("") } else { rest };
                let of = *known.entry(file.into()).or_insert_with(|| {
                    let p = Picture::decode(&gltf::beside(file, dir)?).ok()?;
                    dyes.pictures.push(Arc::new(p));
                    Some(dyes.pictures.len() as u32 - 1)
                });
                if let Some(m) = out.get_mut(&name) {
                    m.picture = of;
                }
            }
            _ => {}
        }
    }
}

fn read_obj(b: &[u8], dir: Option<&Path>) -> Result<(TriMesh, Dyes), String> {
    let s = String::from_utf8_lossy(b);
    let mut m = TriMesh::default();
    let mut dyes = Dyes::default();
    let mut known: HashMap<String, Material> = HashMap::new();
    let mut now = Material::default();
    let mut uv: Vec<[f32; 2]> = Vec::new();
    // Colors of the corners, as some sculpting programs write them after the place.
    let mut own: Vec<[f64; 3]> = Vec::new();
    for l in s.lines() {
        let mut w = l.split_ascii_whitespace();
        match w.next() {
            Some("v") => {
                let c: Vec<f64> = w.take(6).filter_map(|x| x.parse().ok()).collect();
                if c.len() < 3 {
                    return Err("The OBJ file is damaged.".into());
                }
                m.v.push(DVec3::new(c[0], c[1], c[2]));
                if let [_, _, _, r, g, b] = c[..] {
                    if own.len() + 1 == m.v.len() {
                        own.push([r, g, b]);
                    }
                }
            }
            Some("vt") => {
                let c: Vec<f32> = w.take(2).filter_map(|x| x.parse().ok()).collect();
                // Pictures are counted from the top here.
                uv.push([c.first().copied().unwrap_or(0.0), 1.0 - c.get(1).copied().unwrap_or(0.0)]);
            }
            Some("mtllib") => {
                let file = l.trim().trim_start_matches("mtllib").trim();
                if let Some(t) = gltf::beside(file, dir) {
                    materials(&String::from_utf8_lossy(&t), dir, &mut dyes, &mut known);
                }
            }
            Some("usemtl") => now = known.get(l.trim().trim_start_matches("usemtl").trim()).cloned().unwrap_or_default(),
            Some("f") => {
                let (n, nt) = (m.v.len() as i64, uv.len() as i64);
                let place = |x: &str, n: i64| {
                    let i: i64 = x.parse().ok()?;
                    let i = if i < 0 { n + i } else { i - 1 };
                    (0..n).contains(&i).then_some(i as u32)
                };
                let f: Option<Vec<(u32, Option<u32>)>> = w
                    .map(|x| {
                        let mut x = x.split('/');
                        let v = place(x.next()?, n)?;
                        Some((v, x.next().and_then(|t| place(t, nt))))
                    })
                    .collect();
                let f = f.ok_or("The OBJ file is damaged.")?;
                for k in 2..f.len() {
                    let c = [f[0], f[k - 1], f[k]];
                    m.t.push(c.map(|c| c.0));
                    let at = match c.map(|c| c.1) {
                        [Some(a), Some(b), Some(c)] => Some([a, b, c].map(|t| uv[t as usize])),
                        _ => None,
                    };
                    dyes.of.push(match (now.picture, at, now.color) {
                        (Some(of), Some(uv), _) => Dye::Picture { of, uv, tint: ink([255; 3]) },
                        (_, _, Some(i)) => Dye::One(i),
                        _ => Dye::Bare,
                    });
                }
            }
            _ => {}
        }
    }
    if own.len() == m.v.len() && !own.is_empty() && dyes.of.iter().all(|d| !matches!(d, Dye::Picture { .. })) {
        // From 0 to 1, or to 255.
        let most = if own.iter().flatten().any(|c| *c > 1.0) { 1.0 } else { 255.0 };
        let at = |k: u32| ink(own[k as usize].map(|c| (c * most).round().clamp(0.0, 255.0) as u8));
        dyes.of = m
            .t
            .iter()
            .map(|t| match t.map(at) {
                [a, b, c] if a == b && b == c => Dye::One(a),
                c => Dye::Corners(c),
            })
            .collect();
    }
    Ok((m, dyes))
}

/// What a triangle says about its color: a group and the entries of its corners, and what the
/// brush of a slicer left on it.
#[derive(Clone, Copy, Default)]
struct Mark {
    group: Option<u32>,
    at: [u32; 3],
    /// Which of the object's brushed triangles.
    brushed: Option<u32>,
}

#[derive(Default)]
struct Object {
    name: Option<String>,
    mesh: TriMesh,
    marks: Vec<Mark>,
    brushed: Vec<String>,
    /// Group and entry for triangles that don't say.
    group: Option<(u32, u32)>,
    /// (path, id, transform)
    parts: Vec<(Option<String>, u32, DAffine3)>,
}

/// Something triangles take their color from.
enum Group {
    Inks(Vec<Ink>),
    /// The picture's id and places on it.
    Places(u32, Vec<[f32; 2]>),
    Picture(String),
    /// Several groups at once, and which entry of each.
    Many(Vec<u32>, Vec<Vec<u32>>),
}

type Objects = HashMap<(String, u32), Object>;
type Groups = HashMap<(String, u32), Group>;

/// What slicers note beside the model: their filaments, and which one each part gets.
#[derive(Default)]
struct Slicer {
    inks: Vec<Ink>,
    /// By object: its filament, and those of its parts by id.
    objects: HashMap<u32, (usize, HashMap<u32, usize>)>,
    /// By object: from which triangle to which, and the filament.
    ranges: HashMap<u32, Vec<(usize, usize, usize)>>,
    /// Shapes that only change settings and are not printed.
    helpers: std::collections::HashSet<u32>,
}

impl Slicer {
    fn read(z: &mut zip::ZipArchive<Cursor<&[u8]>>) -> Slicer {
        let mut text = |n: &str| {
            let mut s = Vec::new();
            z.by_name(n).ok()?.take(64 << 20).read_to_end(&mut s).ok()?;
            Some(String::from_utf8_lossy(&s).into_owned())
        };
        let mut out = Slicer::default();
        if let Some(j) = text("Metadata/project_settings.config").and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) {
            out.inks = j["filament_colour"].as_array().map_or(vec![], |a| a.iter().filter_map(|c| from_hex(c.as_str()?)).collect());
        }
        if let Some(t) = text("Metadata/Slic3r_PE.config") {
            let line = |k: &str| {
                let l = t.lines().find_map(|l| l.trim_start_matches([';', ' ']).strip_prefix(k)?.trim_start().strip_prefix('='))?;
                let l: Vec<Option<Ink>> = l.split(';').map(|c| from_hex(c.trim().trim_matches('"'))).collect();
                Some(l)
            };
            let (own, filament) = (line("extruder_colour").unwrap_or_default(), line("filament_colour").unwrap_or_default());
            let n = own.len().max(filament.len());
            out.inks = (0..n).map(|i| own.get(i).copied().flatten().or(filament.get(i).copied().flatten()).unwrap_or(ink([128; 3]))).collect();
        }
        for file in ["Metadata/model_settings.config", "Metadata/Slic3r_PE_model.config"] {
            if let Some(t) = text(file) {
                out.settings(&t);
            }
        }
        out
    }

    fn settings(&mut self, xml: &str) {
        let mut r = quick_xml::Reader::from_str(xml);
        let (mut object, mut part, mut range) = (None, None, None);
        while let Ok(e) = r.read_event() {
            match &e {
                Event::Eof => break,
                Event::End(x) => match x.local_name().as_ref() {
                    b"object" => object = None,
                    b"part" => part = None,
                    b"volume" => range = None,
                    _ => {}
                },
                Event::Start(x) | Event::Empty(x) => {
                    let int = |k: &str| attr(x, k).and_then(|v| v.parse::<u32>().ok());
                    match x.local_name().as_ref() {
                        b"object" => object = int("id"),
                        b"part" => {
                            part = int("id");
                            if let Some(p) = part.filter(|_| attr(x, "subtype").is_some_and(|s| s != "normal_part")) {
                                self.helpers.insert(p);
                            }
                        }
                        b"volume" => range = int("firstid").zip(int("lastid")),
                        b"metadata" if attr(x, "key").as_deref() == Some("extruder") => {
                            let (Some(o), Some(n)) = (object, attr(x, "value").and_then(|v| v.parse::<usize>().ok()).filter(|n| *n > 0)) else { continue };
                            let own = self.objects.entry(o).or_default();
                            match (part, range) {
                                (Some(p), _) => {
                                    own.1.insert(p, n);
                                }
                                (_, Some((a, b))) => self.ranges.entry(o).or_default().push((a as usize, b as usize, n)),
                                _ => own.0 = n,
                            }
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
}

struct Package {
    objects: Objects,
    groups: Groups,
    slicer: Slicer,
    /// Pictures already unpacked, by path and place.
    pictures: HashMap<String, Arc<Picture>>,
}

fn read_3mf(b: &[u8], fallback: &str) -> Result<Vec<Loaded>, String> {
    let bad = |e: &dyn std::fmt::Display| format!("The 3MF file is damaged: {e}");
    let mut z = zip::ZipArchive::new(Cursor::new(b)).map_err(|e| bad(&e))?;
    let files: Vec<String> = z.file_names().filter(|n| n.ends_with(".model")).map(String::from).collect();
    let mut build: Vec<(Option<String>, u32, DAffine3, String)> = Vec::new();
    let mut unit = 1.0;
    let mut p = Package { objects: Objects::new(), groups: Groups::new(), slicer: Slicer::read(&mut z), pictures: HashMap::new() };
    for f in files {
        let mut s = Vec::new();
        z.by_name(&f).map_err(|e| bad(&e))?.take(4 << 30).read_to_end(&mut s).map_err(|e| bad(&e))?;
        let path = format!("/{}", f.trim_start_matches('/'));
        read_model(&s, &path, &mut p.objects, &mut p.groups, &mut build, &mut unit).map_err(|e| bad(&e))?;
    }
    for g in p.groups.values() {
        let Group::Picture(path) = g else { continue };
        let mut s = Vec::new();
        let read = z.by_name(path.trim_start_matches('/')).is_ok_and(|f| f.take(1 << 30).read_to_end(&mut s).is_ok());
        if let (true, Ok(i)) = (read, Picture::decode(&s)) {
            p.pictures.insert(path.clone(), Arc::new(i));
        }
    }
    if build.is_empty() {
        build = p.objects.keys().map(|(p, i)| (Some(p.clone()), *i, DAffine3::IDENTITY, p.clone())).collect();
        build.sort_by_key(|b| b.1);
    }
    // One filament for everything says nothing about color.
    let painted = p.objects.values().any(|o| !o.brushed.is_empty());
    let mut each = p.slicer.objects.values().flat_map(|o| o.1.values().chain([&o.0])).chain(p.slicer.ranges.values().flatten().map(|r| &r.2)).filter(|n| **n > 0);
    let first = each.next().copied();
    if !painted && first.is_none_or(|f| each.all(|n| *n == f)) {
        p.slicer.inks.clear();
    } else if p.slicer.inks.is_empty() {
        // Told apart, at least.
        p.slicer.inks = (0..color::MOST).map(|i| ink(SPARE[i % SPARE.len()])).collect();
    }
    let mut out = Vec::new();
    let total = build.len();
    for (path, id, tf, from) in build {
        let key = (path.unwrap_or(from), id);
        let mut mesh = TriMesh::default();
        let mut dyes = Dyes::default();
        let filament = p.slicer.objects.get(&id).map_or(1, |o| o.0.max(1));
        p.gather(&key, id, filament, tf, 0, &mut mesh, &mut dyes);
        mesh.v.iter_mut().for_each(|p| *p *= unit);
        let name = p.objects.get(&key).and_then(|o| o.name.clone()).unwrap_or_else(|| {
            if total == 1 { fallback.into() } else { format!("{fallback} {}", out.len() + 1) }
        });
        out.push(Loaded { name, mesh, dyes: dyes.any().then_some(dyes), note: None });
    }
    Ok(out)
}

/// For filaments a file gives no color for.
const SPARE: [[u8; 3]; 8] = [[225, 225, 225], [210, 50, 45], [45, 95, 200], [245, 195, 40], [50, 160, 80], [40, 40, 44], [240, 130, 40], [140, 80, 180]];

impl Package {
    #[allow(clippy::too_many_arguments)]
    fn gather(&self, key: &(String, u32), root: u32, filament: usize, tf: DAffine3, depth: usize, out: &mut TriMesh, dyes: &mut Dyes) {
        let Some(o) = self.objects.get(key) else { return };
        if depth > 16 {
            return;
        }
        out.append(&o.mesh.transformed(&tf));
        dyes.append(&self.dyes(key, o, root, filament, tf.matrix3.determinant() < 0.0));
        let parts = self.slicer.objects.get(&root).map(|r| &r.1);
        for (p, id, t) in &o.parts {
            if self.slicer.helpers.contains(id) {
                continue;
            }
            let path = p.clone().unwrap_or_else(|| key.0.clone());
            let own = parts.and_then(|p| p.get(id)).copied().unwrap_or(filament);
            self.gather(&(path, *id), root, own, tf * *t, depth + 1, out, dyes);
        }
    }

    fn dyes(&self, (path, _): &(String, u32), o: &Object, root: u32, filament: usize, mirrored: bool) -> Dyes {
        let mut out = Dyes::default();
        let s = &self.slicer.inks;
        let of = |n: usize| s.get(n - 1).or(s.first()).copied().unwrap_or(color::BARE);
        // What isn't painted has the filament of the part.
        let mut sets: HashMap<usize, Arc<Vec<Ink>>> = HashMap::new();
        let ranges = self.slicer.ranges.get(&root);
        let mut kept: HashMap<&str, u32> = HashMap::new();
        for (t, m) in o.marks.iter().enumerate() {
            let own = ranges.and_then(|r| r.iter().find(|r| r.0 <= t && t <= r.1)).map_or(filament, |r| r.2);
            let brushed = m.brushed.filter(|_| !s.is_empty()).and_then(|b| {
                let set = sets.entry(own).or_insert_with(|| Arc::new([of(own)].into_iter().chain(s.iter().copied()).collect()));
                Brushed::read(&o.brushed[b as usize], set)
            });
            let mut dye = match brushed.as_ref().map(|b| b.plain()) {
                Some(Some(i)) => Dye::One(i),
                Some(None) => {
                    out.brushed.push(brushed.unwrap());
                    Dye::Brushed { of: out.brushed.len() as u32 - 1 }
                }
                None => {
                    let (group, at) = match (m.group, o.group) {
                        (Some(g), _) => (Some(g), m.at),
                        (None, Some((g, i))) => (Some(g), [i; 3]),
                        _ => (None, [0; 3]),
                    };
                    match group.map(|g| self.from_group(path, g, at, &mut out, &mut kept, 0)) {
                        Some(d) if d != Dye::Bare => d,
                        _ if s.is_empty() => Dye::Bare,
                        _ => Dye::One(of(own)),
                    }
                }
            };
            if mirrored {
                // Its triangles were turned round.
                match &mut dye {
                    Dye::Corners(c) => c.swap(1, 2),
                    Dye::Picture { uv, .. } => uv.swap(1, 2),
                    _ => {}
                }
            }
            out.of.push(dye);
        }
        out
    }

    fn from_group<'a>(&'a self, path: &str, group: u32, at: [u32; 3], out: &mut Dyes, kept: &mut HashMap<&'a str, u32>, depth: usize) -> Dye {
        let get = |id: u32| self.groups.get(&(path.to_string(), id));
        match get(group) {
            Some(Group::Inks(l)) => match at.map(|i| l.get(i as usize).copied()) {
                [Some(a), Some(b), Some(c)] if a == b && b == c => Dye::One(a),
                [Some(a), Some(b), Some(c)] => Dye::Corners([a, b, c]),
                _ => Dye::Bare,
            },
            Some(Group::Places(p, l)) => {
                let (Some(Group::Picture(p)), [Some(a), Some(b), Some(c)]) = (get(*p), at.map(|i| l.get(i as usize).copied())) else { return Dye::Bare };
                let Some(i) = self.pictures.get(p) else { return Dye::Bare };
                let of = *kept.entry(p).or_insert_with(|| {
                    out.pictures.push(i.clone());
                    out.pictures.len() as u32 - 1
                });
                Dye::Picture { of, uv: [a, b, c], tint: ink([255; 3]) }
            }
            Some(Group::Many(groups, l)) if depth == 0 => {
                // The last layer lies on top.
                let on = |k: usize| at.map(|i| l.get(i as usize).and_then(|e| e.get(k)).copied().unwrap_or(0));
                (0..groups.len()).rev().map(|k| self.from_group(path, groups[k], on(k), out, kept, 1)).find(|d| *d != Dye::Bare).unwrap_or(Dye::Bare)
            }
            _ => Dye::Bare,
        }
    }
}

fn attr(e: &BytesStart, name: &str) -> Option<String> {
    e.attributes()
        .flatten()
        .find(|a| a.key.local_name().as_ref() == name.as_bytes())
        .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

fn transform(s: Option<String>) -> DAffine3 {
    let n: Vec<f64> = s.iter().flat_map(|s| s.split_ascii_whitespace()).filter_map(|x| x.parse().ok()).collect();
    if n.len() != 12 {
        return DAffine3::IDENTITY;
    }
    DAffine3 {
        matrix3: DMat3::from_cols_slice(&n[..9]),
        translation: DVec3::new(n[9], n[10], n[11]),
    }
}

fn read_model(
    xml: &[u8], path: &str, objects: &mut Objects, groups: &mut Groups,
    build: &mut Vec<(Option<String>, u32, DAffine3, String)>, unit: &mut f64,
) -> Result<(), String> {
    let mut r = quick_xml::Reader::from_reader(xml);
    let mut cur: Option<(u32, Object)> = None;
    let mut group: Option<(u32, Group)> = None;
    let numbers = |s: Option<String>| -> Vec<u32> { s.iter().flat_map(|s| s.split_ascii_whitespace()).filter_map(|x| x.parse().ok()).collect() };
    loop {
        let e = r.read_event().map_err(|e| e.to_string())?;
        match &e {
            Event::Eof => break,
            Event::End(x) if x.local_name().as_ref() == b"object" => {
                if let Some((id, o)) = cur.take() {
                    objects.insert((path.into(), id), o);
                }
            }
            Event::End(x) if matches!(x.local_name().as_ref(), b"basematerials" | b"colorgroup" | b"texture2dgroup" | b"multiproperties") => {
                if let Some((id, g)) = group.take() {
                    groups.insert((path.into(), id), g);
                }
            }
            Event::Start(x) | Event::Empty(x) => {
                let num = |k: &str| attr(x, k).and_then(|v| v.parse::<f64>().ok());
                let int = |k: &str| attr(x, k).and_then(|v| v.parse::<u32>().ok());
                match x.local_name().as_ref() {
                    b"model" => {
                        *unit = match attr(x, "unit").as_deref() {
                            Some("micron") => 0.001,
                            Some("centimeter") => 10.0,
                            Some("inch") => 25.4,
                            Some("foot") => 304.8,
                            Some("meter") => 1000.0,
                            _ => 1.0,
                        }
                    }
                    b"object" => {
                        let id = int("id").ok_or("object without an id")?;
                        let own = int("pid").map(|p| (p, int("pindex").unwrap_or(0)));
                        cur = Some((id, Object { name: attr(x, "name").filter(|n| !n.is_empty()), group: own, ..Default::default() }));
                    }
                    b"basematerials" | b"colorgroup" => group = int("id").map(|i| (i, Group::Inks(vec![]))),
                    b"texture2dgroup" => group = int("id").map(|i| (i, Group::Places(int("texid").unwrap_or(0), vec![]))),
                    b"multiproperties" => group = int("id").map(|i| (i, Group::Many(numbers(attr(x, "pids")), vec![]))),
                    b"texture2d" => {
                        if let (Some(i), Some(p)) = (int("id"), attr(x, "path")) {
                            groups.insert((path.into(), i), Group::Picture(p));
                        }
                    }
                    k @ (b"base" | b"color") => {
                        if let Some((_, Group::Inks(l))) = &mut group {
                            l.push(attr(x, if k == b"base" { "displaycolor" } else { "color" }).and_then(|c| from_hex(&c)).unwrap_or(ink([128; 3])));
                        }
                    }
                    b"tex2coord" => {
                        if let Some((_, Group::Places(_, l))) = &mut group {
                            // Pictures are counted from the top here.
                            l.push([num("u").unwrap_or(0.0) as f32, 1.0 - num("v").unwrap_or(0.0) as f32]);
                        }
                    }
                    b"multi" => {
                        if let Some((_, Group::Many(_, l))) = &mut group {
                            l.push(numbers(attr(x, "pindices")));
                        }
                    }
                    b"vertex" => {
                        if let (Some((_, o)), Some(a), Some(b), Some(c)) = (&mut cur, num("x"), num("y"), num("z")) {
                            o.mesh.v.push(DVec3::new(a, b, c));
                        }
                    }
                    b"triangle" => {
                        if let (Some((_, o)), Some(a), Some(b), Some(c)) = (&mut cur, int("v1"), int("v2"), int("v3")) {
                            if [a, b, c].iter().any(|&k| k as usize >= o.mesh.v.len()) {
                                return Err("a triangle uses a missing point".into());
                            }
                            o.mesh.t.push([a, b, c]);
                            let mut mark = Mark { group: int("pid"), ..Default::default() };
                            if let Some(first) = int("p1") {
                                // Without a group of its own it is an entry in that of the object.
                                mark.group = mark.group.or(o.group.map(|g| g.0));
                                mark.at = [first, int("p2").unwrap_or(first), int("p3").unwrap_or(first)];
                            }
                            if let Some(p) = attr(x, "paint_color").or_else(|| attr(x, "mmu_segmentation")).filter(|p| !p.is_empty()) {
                                mark.brushed = Some(o.brushed.len() as u32);
                                o.brushed.push(p);
                            }
                            o.marks.push(mark);
                        }
                    }
                    b"component" => {
                        if let (Some((_, o)), Some(id)) = (&mut cur, int("objectid")) {
                            o.parts.push((attr(x, "path"), id, transform(attr(x, "transform"))));
                        }
                    }
                    b"item" => {
                        if let Some(id) = int("objectid") {
                            build.push((attr(x, "path"), id, transform(attr(x, "transform")), path.into()));
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(())
}

pub fn stl_bytes(m: &TriMesh) -> Vec<u8> {
    let mut b = Vec::with_capacity(84 + m.t.len() * 50);
    b.extend([0u8; 80]);
    b[..9].copy_from_slice(b"Keymaster");
    b.extend((m.t.len() as u32).to_le_bytes());
    for i in 0..m.t.len() {
        for p in [m.normal(i)].into_iter().chain(m.tri(i)) {
            for c in p.to_array() {
                b.extend((c as f32).to_le_bytes());
            }
        }
        b.extend([0, 0]);
    }
    b
}

fn escape(s: &str) -> String {
    quick_xml::escape::escape(s).into_owned()
}

/// All parts in one 3MF, each its own named object, in place.
pub fn write_3mf(w: impl Write + Seek, parts: &[(String, &TriMesh)]) -> Result<(), String> {
    write_3mf_colored(w, &parts.iter().map(|p| (p.0.clone(), p.1, None)).collect::<Vec<_>>(), false)
}

/// The same with the parts side by side on the floor, see [`write_3mf_colored`].
pub fn write_3mf_apart(w: impl Write + Seek, parts: &[(String, &TriMesh)]) -> Result<(), String> {
    write_3mf_colored(w, &parts.iter().map(|p| (p.0.clone(), p.1, None)).collect::<Vec<_>>(), true)
}

/// Colors for a 3MF, in the order of the filaments they get. Parts and places without a color come
/// first, as the filament slicers use where nothing is said.
pub fn filaments(parts: &[(String, &TriMesh, Option<&Coat>)]) -> Vec<Ink> {
    /// What stands for no color.
    const PLAIN: [u8; 3] = [205, 198, 184];
    let used = color::used(parts.iter().filter_map(|p| Some((p.1, p.2?))));
    if used.is_empty() {
        return vec![];
    }
    let bare = parts.iter().any(|p| p.2.is_none_or(|c| c.now.contains(&color::BARE)));
    let first = bare.then_some(ink(PLAIN));
    first.into_iter().chain(used.into_iter().map(|u| u.0).filter(|i| Some(*i) != first)).collect()
}

/// All parts in one 3MF with their colors, in place, or side by side on the floor, ready to slice.
/// Left in place they stand in each other, which slicers refuse to print.
pub fn write_3mf_colored(w: impl Write + Seek, parts: &[(String, &TriMesh, Option<&Coat>)], apart: bool) -> Result<(), String> {
    let to = if apart {
        let boxes: Vec<_> = parts.iter().map(|p| p.1.bounds()).collect();
        crate::fit::side_by_side(&boxes)
    } else {
        vec![DVec3::ZERO; parts.len()]
    };
    let inks = filaments(parts);
    let place: HashMap<Ink, usize> = inks.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    let mut z = zip::ZipWriter::new(w);
    let o = SimpleFileOptions::default().large_file(true);
    let e = |e: zip::result::ZipError| e.to_string();
    z.start_file("[Content_Types].xml", o).map_err(e)?;
    z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/></Types>"#).map_err(|e| e.to_string())?;
    z.start_file("_rels/.rels", o).map_err(e)?;
    z.write_all(br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/></Relationships>"#).map_err(|e| e.to_string())?;
    z.start_file("3D/3dmodel.model", o).map_err(e)?;
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<model unit=\"millimeter\" xml:lang=\"en-US\" xmlns=\"http://schemas.microsoft.com/3dmanufacturing/core/2015/02\">\n<metadata name=\"Application\">Keymaster</metadata>\n<resources>\n");
    use std::fmt::Write as _;
    let group = parts.len() + 1;
    if !inks.is_empty() {
        s = s.replacen(" xmlns=", " xmlns:m=\"http://schemas.microsoft.com/3dmanufacturing/material/2015/02\" xmlns:slic3rpe=\"http://schemas.slic3r.org/3mf/2017/06\" xmlns=", 1);
        s = s.replacen("<resources>", "<metadata name=\"slic3rpe:MmPaintingVersion\">1</metadata>\n<resources>", 1);
        let _ = write!(s, "<m:colorgroup id=\"{group}\">");
        inks.iter().for_each(|i| {
            let _ = write!(s, "<m:color color=\"{}FF\"/>", color::hex(*i));
        });
        s.push_str("</m:colorgroup>\n");
    }
    // The standard way, and the marks slicers leave with their own brush.
    let marks: Vec<String> = (0..inks.len()).map(|i| {
        let code = match i + 1 {
            n @ 1..=2 => format!("{:X}", n << 2),
            n => format!("{:X}C", (n - 3).min(15)),
        };
        format!(" pid=\"{group}\" p1=\"{i}\" slic3rpe:mmu_segmentation=\"{code}\" paint_color=\"{code}\"")
    }).collect();
    for (i, (name, m, coat)) in parts.iter().enumerate() {
        let main = coat.map_or(0, |c| place.get(&c.main(m).0).copied().unwrap_or(0));
        let own = if inks.is_empty() { String::new() } else { format!(" pid=\"{group}\" pindex=\"{main}\"") };
        let _ = write!(s, "<object id=\"{}\" name=\"{}\" type=\"model\"{own}><mesh><vertices>\n", i + 1, escape(name));
        for p in &m.v {
            let _ = writeln!(s, "<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", p.x as f32, p.y as f32, p.z as f32);
        }
        s.push_str("</vertices><triangles>\n");
        for (k, t) in m.t.iter().enumerate() {
            let mark = if inks.is_empty() { "" } else { &marks[coat.map_or(0, |c| place.get(&c.now[k]).copied().unwrap_or(0))] };
            let _ = writeln!(s, "<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"{mark}/>", t[0], t[1], t[2]);
            if s.len() > 1 << 20 {
                z.write_all(s.as_bytes()).map_err(|e| e.to_string())?;
                s.clear();
            }
        }
        s.push_str("</triangles></mesh></object>\n");
    }
    s.push_str("</resources>\n<build>\n");
    for (i, p) in to.iter().enumerate() {
        let _ = writeln!(s, "<item objectid=\"{}\" transform=\"1 0 0 0 1 0 0 0 1 {} {} {}\"/>", i + 1, p.x as f32, p.y as f32, p.z as f32);
    }
    s.push_str("</build>\n</model>\n");
    z.write_all(s.as_bytes()).map_err(|e| e.to_string())?;
    z.finish().map_err(e)?;
    Ok(())
}

/// Every part as its own STL in one ZIP.
pub fn write_zip(w: impl Write + Seek, parts: &[(String, &TriMesh)]) -> Result<(), String> {
    let mut z = zip::ZipWriter::new(w);
    for (name, m) in unique_names(parts) {
        z.start_file(format!("{name}.stl"), SimpleFileOptions::default()).map_err(|e| e.to_string())?;
        z.write_all(&stl_bytes(m)).map_err(|e| e.to_string())?;
    }
    z.finish().map_err(|e| e.to_string())?;
    Ok(())
}

/// File names Windows accepts, no two alike.
pub fn unique_names<'a>(parts: &[(String, &'a TriMesh)]) -> Vec<(String, &'a TriMesh)> {
    let mut used: std::collections::HashSet<String> = Default::default();
    parts
        .iter()
        .map(|(n, m)| {
            let base = safe_name(n);
            let mut name = base.clone();
            let mut k = 2;
            while !used.insert(name.to_lowercase()) {
                name = format!("{base} ({k})");
                k += 1;
            }
            (name, *m)
        })
        .collect()
}

pub fn safe_name(n: &str) -> String {
    let s: String = n
        .chars()
        .map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c })
        .collect();
    let s = s.trim().trim_end_matches('.').to_string();
    let stem = s.split('.').next().unwrap_or("").to_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if s.is_empty() {
        "Part".into()
    } else if reserved {
        format!("_{s}")
    } else {
        s
    }
}
