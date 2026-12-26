//! Reading STL, OBJ and 3MF; writing STL, 3MF and ZIP.

use crate::mesh::TriMesh;
use glam::{DAffine3, DMat3, DVec3};
use quick_xml::events::{BytesStart, Event};
use std::collections::HashMap;
use std::io::{Cursor, Read, Seek, Write};
use std::path::Path;
use zip::write::SimpleFileOptions;

pub struct Loaded {
    pub name: String,
    pub mesh: TriMesh,
}

pub const EXTENSIONS: &[&str] = &["stl", "obj", "3mf"];

pub fn load(path: &Path) -> Result<Vec<Loaded>, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("The file could not be read: {e}"))?;
    let name = path.file_stem().map_or("Model".into(), |s| s.to_string_lossy().into_owned());
    let ext = path.extension().map_or(String::new(), |e| e.to_string_lossy().to_lowercase());
    parse(&bytes, &ext, &name)
}

pub fn parse(bytes: &[u8], ext: &str, name: &str) -> Result<Vec<Loaded>, String> {
    let list = match ext {
        "stl" => vec![Loaded { name: name.into(), mesh: read_stl(bytes)? }],
        "obj" => vec![Loaded { name: name.into(), mesh: read_obj(bytes)? }],
        "3mf" => read_3mf(bytes, name)?,
        _ => return Err("Keymaster opens STL, OBJ and 3MF files.".into()),
    };
    if list.iter().all(|l| l.mesh.t.is_empty()) {
        return Err("The file has no triangles in it.".into());
    }
    Ok(list.into_iter().filter(|l| !l.mesh.t.is_empty()).collect())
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

fn read_obj(b: &[u8]) -> Result<TriMesh, String> {
    let s = String::from_utf8_lossy(b);
    let mut m = TriMesh::default();
    for l in s.lines() {
        let mut w = l.split_ascii_whitespace();
        match w.next() {
            Some("v") => {
                let c: Vec<f64> = w.take(3).filter_map(|x| x.parse().ok()).collect();
                if c.len() < 3 {
                    return Err("The OBJ file is damaged.".into());
                }
                m.v.push(DVec3::new(c[0], c[1], c[2]));
            }
            Some("f") => {
                let n = m.v.len() as i64;
                let f: Option<Vec<u32>> = w
                    .map(|x| {
                        let i: i64 = x.split('/').next()?.parse().ok()?;
                        let i = if i < 0 { n + i } else { i - 1 };
                        (0..n).contains(&i).then_some(i as u32)
                    })
                    .collect();
                let f = f.ok_or("The OBJ file is damaged.")?;
                for k in 2..f.len() {
                    m.t.push([f[0], f[k - 1], f[k]]);
                }
            }
            _ => {}
        }
    }
    Ok(m)
}

#[derive(Default)]
struct Object {
    name: Option<String>,
    mesh: TriMesh,
    /// (path, id, transform)
    parts: Vec<(Option<String>, u32, DAffine3)>,
}

type Objects = HashMap<(String, u32), Object>;

fn read_3mf(b: &[u8], fallback: &str) -> Result<Vec<Loaded>, String> {
    let bad = |e: &dyn std::fmt::Display| format!("The 3MF file is damaged: {e}");
    let mut z = zip::ZipArchive::new(Cursor::new(b)).map_err(|e| bad(&e))?;
    let files: Vec<String> = z.file_names().filter(|n| n.ends_with(".model")).map(String::from).collect();
    let mut objects = Objects::new();
    let mut build: Vec<(Option<String>, u32, DAffine3, String)> = Vec::new();
    let mut unit = 1.0;
    for f in files {
        let mut s = Vec::new();
        z.by_name(&f).map_err(|e| bad(&e))?.take(4 << 30).read_to_end(&mut s).map_err(|e| bad(&e))?;
        let path = format!("/{}", f.trim_start_matches('/'));
        read_model(&s, &path, &mut objects, &mut build, &mut unit).map_err(|e| bad(&e))?;
    }
    if build.is_empty() {
        build = objects.keys().map(|(p, i)| (Some(p.clone()), *i, DAffine3::IDENTITY, p.clone())).collect();
        build.sort_by_key(|b| b.1);
    }
    let mut out = Vec::new();
    let total = build.len();
    for (path, id, tf, from) in build {
        let key = (path.unwrap_or(from), id);
        let mut mesh = TriMesh::default();
        gather(&objects, &key, tf, 0, &mut mesh);
        mesh.v.iter_mut().for_each(|p| *p *= unit);
        let name = objects.get(&key).and_then(|o| o.name.clone()).unwrap_or_else(|| {
            if total == 1 { fallback.into() } else { format!("{fallback} {}", out.len() + 1) }
        });
        out.push(Loaded { name, mesh });
    }
    Ok(out)
}

fn gather(objects: &Objects, key: &(String, u32), tf: DAffine3, depth: usize, out: &mut TriMesh) {
    let Some(o) = objects.get(key) else { return };
    if depth > 16 {
        return;
    }
    out.append(&o.mesh.transformed(&tf));
    for (p, id, t) in &o.parts {
        let path = p.clone().unwrap_or_else(|| key.0.clone());
        gather(objects, &(path, *id), tf * *t, depth + 1, out);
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
    xml: &[u8], path: &str, objects: &mut Objects,
    build: &mut Vec<(Option<String>, u32, DAffine3, String)>, unit: &mut f64,
) -> Result<(), String> {
    let mut r = quick_xml::Reader::from_reader(xml);
    let mut cur: Option<(u32, Object)> = None;
    loop {
        let e = r.read_event().map_err(|e| e.to_string())?;
        match &e {
            Event::Eof => break,
            Event::End(x) if x.local_name().as_ref() == b"object" => {
                if let Some((id, o)) = cur.take() {
                    objects.insert((path.into(), id), o);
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
                        cur = Some((id, Object { name: attr(x, "name").filter(|n| !n.is_empty()), ..Default::default() }));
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
    write_3mf_at(w, parts, &vec![DVec3::ZERO; parts.len()])
}

/// The same with the parts side by side on the floor, ready to slice. Left in place they stand
/// in each other, which slicers refuse to print.
pub fn write_3mf_apart(w: impl Write + Seek, parts: &[(String, &TriMesh)]) -> Result<(), String> {
    let boxes: Vec<_> = parts.iter().map(|p| p.1.bounds()).collect();
    write_3mf_at(w, parts, &crate::fit::side_by_side(&boxes))
}

fn write_3mf_at(w: impl Write + Seek, parts: &[(String, &TriMesh)], to: &[DVec3]) -> Result<(), String> {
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
    for (i, (name, m)) in parts.iter().enumerate() {
        let _ = write!(s, "<object id=\"{}\" name=\"{}\" type=\"model\"><mesh><vertices>\n", i + 1, escape(name));
        for p in &m.v {
            let _ = writeln!(s, "<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", p.x as f32, p.y as f32, p.z as f32);
        }
        s.push_str("</vertices><triangles>\n");
        for t in &m.t {
            let _ = writeln!(s, "<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\"/>", t[0], t[1], t[2]);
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

pub fn zz_stl(m: &TriMesh) -> Vec<u8> { stl_bytes(m) }
