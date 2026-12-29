//! Reading GLB and glTF, with colors from materials, pictures and corners.

use crate::color::{ink, Dye, Dyes, Ink, Picture};
use crate::io::Loaded;
use crate::mesh::TriMesh;
use glam::{DAffine3, DMat3, DMat4, DQuat, DVec3};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

const DAMAGED: &str = "The GLB file is damaged.";

struct File<'a> {
    json: Value,
    buffers: Vec<Vec<u8>>,
    dir: Option<&'a Path>,
}

fn list<'v>(v: &'v Value, k: &str) -> &'v [Value] {
    v[k].as_array().map_or(&[], |a| a)
}

fn int(v: &Value) -> Option<usize> {
    v.as_u64().map(|n| n as usize)
}

fn numbers(v: &Value) -> Vec<f64> {
    v.as_array().map_or(vec![], |a| a.iter().filter_map(|x| x.as_f64()).collect())
}

/// `data:` addresses and files beside this one. Nothing is ever fetched.
fn fetch(uri: &str, dir: Option<&Path>) -> Result<Vec<u8>, String> {
    if let Some(d) = uri.strip_prefix("data:") {
        let (_, b) = d.split_once(";base64,").ok_or(DAMAGED)?;
        return base64(b).ok_or_else(|| DAMAGED.into());
    }
    beside(uri, dir).ok_or_else(|| format!("{uri} belongs to this model and has to be in the same folder. A GLB file has everything in one."))
}

/// A file that another one names, in its folder or below. Names from other computers are tried
/// without their folders too.
pub(crate) fn beside(name: &str, dir: Option<&Path>) -> Option<Vec<u8>> {
    let dir = dir?;
    let name = unescaped(name).replace('\\', "/");
    let inside = Path::new(&name).components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir));
    let last = name.rsplit('/').next()?;
    let whole = (inside && !name.contains(':')).then(|| std::fs::read(dir.join(&name)).ok()).flatten();
    whole.or_else(|| if last.is_empty() || last == ".." || last.contains(':') { None } else { std::fs::read(dir.join(last)).ok() })
}

fn unescaped(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let code = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| s.into())
}

fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut bits, mut n) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        };
        bits = bits << 6 | v as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

impl File<'_> {
    fn view(&self, i: usize) -> Option<(&[u8], usize)> {
        let v = &self.json["bufferViews"][i];
        let from = int(&v["byteOffset"]).unwrap_or(0);
        let b = self.buffers.get(int(&v["buffer"])?)?;
        Some((b.get(from..from.checked_add(int(&v["byteLength"])?)?)?, int(&v["byteStride"]).unwrap_or(0)))
    }

    /// The numbers of an accessor, so many to an entry, with whole numbers scaled where it says so.
    fn read(&self, i: usize) -> Option<(Vec<f64>, usize)> {
        let a = &self.json["accessors"][i];
        let n = int(&a["count"])?;
        let wide = match a["type"].as_str()? {
            "SCALAR" => 1,
            "VEC2" => 2,
            "VEC3" => 3,
            "VEC4" => 4,
            "MAT4" => 16,
            _ => return None,
        };
        let scaled = a["normalized"].as_bool().unwrap_or(false);
        let mut out = match int(&a["bufferView"]) {
            Some(v) => {
                let (b, stride) = self.view(v)?;
                self.raw(b.get(int(&a["byteOffset"]).unwrap_or(0)..)?, stride, n, wide, int(&a["componentType"])?, scaled)?
            }
            // No more than fits in the file, or a few bytes could ask for any amount of memory.
            None if n <= 50_000_000 => vec![0.0; n * wide],
            None => return None,
        };
        let s = &a["sparse"];
        if s.is_object() {
            let m = int(&s["count"])?;
            let part = |k: &str, wide: usize, kind: usize, scaled: bool| {
                let (b, _) = self.view(int(&s[k]["bufferView"])?)?;
                self.raw(b.get(int(&s[k]["byteOffset"]).unwrap_or(0)..)?, 0, m, wide, kind, scaled)
            };
            let at = part("indices", 1, int(&s["indices"]["componentType"])?, false)?;
            let new = part("values", wide, int(&a["componentType"])?, scaled)?;
            for (k, v) in at.iter().zip(new.chunks_exact(wide)) {
                out.get_mut(*k as usize * wide..(*k as usize + 1) * wide)?.copy_from_slice(v);
            }
        }
        Some((out, wide))
    }

    fn raw(&self, b: &[u8], stride: usize, n: usize, wide: usize, kind: usize, scaled: bool) -> Option<Vec<f64>> {
        let size = match kind {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            _ => return None,
        };
        let step = if stride == 0 { size * wide } else { stride };
        if n == 0 {
            return Some(vec![]);
        }
        if (n - 1).checked_mul(step)?.checked_add(size * wide)? > b.len() {
            return None;
        }
        let one = |at: usize| -> f64 {
            let b = &b[at..at + size];
            let (v, most) = match kind {
                5120 => (b[0] as i8 as f64, 127.0),
                5121 => (b[0] as f64, 255.0),
                5122 => (i16::from_le_bytes([b[0], b[1]]) as f64, 32767.0),
                5123 => (u16::from_le_bytes([b[0], b[1]]) as f64, 65535.0),
                5125 => (u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64, 1.0),
                _ => (f32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f64, 1.0),
            };
            if scaled { (v / most).max(-1.0) } else { v }
        };
        Some((0..n).flat_map(|i| (0..wide).map(move |k| i * step + k * size)).map(one).collect())
    }

    fn picture(&self, texture: usize) -> Option<Picture> {
        let t = &self.json["textures"][texture];
        let own = int(&t["source"]).or_else(|| int(&t["extensions"]["EXT_texture_webp"]["source"]))?;
        let i = &self.json["images"][own];
        let bytes = match int(&i["bufferView"]) {
            Some(v) => self.view(v)?.0.to_vec(),
            None => fetch(i["uri"].as_str()?, self.dir).ok()?,
        };
        let mut p = Picture::decode(&bytes).ok()?;
        let s = int(&t["sampler"]).map_or(&Value::Null, |s| &self.json["samplers"][s]);
        p.repeats = [&s["wrapS"], &s["wrapT"]].map(|w| int(w) != Some(33071));
        Some(p)
    }
}

/// glTF colors are written the way light adds up, others the way screens show them.
fn shown(l: &[f64]) -> Ink {
    let one = |c: f64| {
        let c = c.clamp(0.0, 1.0);
        ((if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
    };
    ink([0, 1, 2].map(|k| one(l.get(k).copied().unwrap_or(1.0))))
}

pub fn read(b: &[u8], name: &str, dir: Option<&Path>) -> Result<Vec<Loaded>, String> {
    let (json, bin) = if b.starts_with(b"glTF") {
        let word = |at: usize| b.get(at..at + 4).map(|w| u32::from_le_bytes(w.try_into().unwrap()) as usize);
        if word(4) != Some(2) {
            return Err("This GLB file is of an old kind that can't be read. Save it again as glTF 2.0.".into());
        }
        let (mut at, mut json, mut bin) = (12, None, None);
        while let (Some(n), Some(kind)) = (word(at), word(at + 4)) {
            let part = b.get(at + 8..(at + 8).saturating_add(n)).ok_or("The GLB file was cut short.")?;
            match kind {
                0x4E4F_534A if json.is_none() => json = Some(part),
                0x004E_4942 if bin.is_none() => bin = Some(part),
                _ => {}
            }
            at += 8 + n.next_multiple_of(4);
        }
        (json.ok_or(DAMAGED)?, bin)
    } else {
        (b, None)
    };
    let json: Value = serde_json::from_slice(json).map_err(|_| DAMAGED)?;
    let packed = |k: &str| list(&json, "extensionsRequired").iter().any(|e| e.as_str().is_some_and(|e| e.contains(k)));
    if packed("draco") || packed("meshopt") {
        return Err("This GLB file is compressed in a way Keymaster can't read. Save it again without mesh compression (Draco or meshopt).".into());
    }
    let mut buffers = Vec::new();
    for (i, x) in list(&json, "buffers").iter().enumerate() {
        buffers.push(match x["uri"].as_str() {
            Some(u) => fetch(u, dir)?,
            None if i == 0 => bin.ok_or(DAMAGED)?.to_vec(),
            None => vec![],
        });
    }
    let f = File { json, buffers, dir };
    let mut s = Scene { f: &f, pictures: HashMap::new(), kept: vec![], out: vec![], place: vec![None; list(&f.json, "nodes").len()] };
    let nodes = list(&f.json, "nodes");
    let scene = &f.json["scenes"][int(&f.json["scene"]).unwrap_or(0)];
    let mut roots: Vec<usize> = list(scene, "nodes").iter().filter_map(int).collect();
    if roots.is_empty() {
        let below: Vec<usize> = nodes.iter().flat_map(|n| list(n, "children").iter().filter_map(int)).collect();
        roots = (0..nodes.len()).filter(|i| !below.contains(i)).collect();
    }
    roots.into_iter().for_each(|r| s.stand(r, DMat4::IDENTITY, 0));
    for i in 0..nodes.len() {
        if let (Some(m), Some(at)) = (int(&nodes[i]["mesh"]), s.place[i]) {
            s.mesh(i, m, at)?;
        }
    }
    let Scene { mut out, kept, .. } = s;
    if out.is_empty() {
        return Err("The file has no triangles in it.".into());
    }
    // Pieces of one thing are one model here, as they are in an STL file.
    let mut mesh = TriMesh::default();
    let mut dyes = Dyes { pictures: kept, ..Default::default() };
    for (m, d) in out.drain(..) {
        mesh.append(&m);
        dyes.of.extend(d);
    }
    let size = mesh.bounds().size().max_element();
    if !size.is_finite() || size <= 0.0 {
        return Err(DAMAGED.into());
    }
    let (by, note) = scale(size);
    mesh.v.iter_mut().for_each(|p| *p *= by);
    Ok(vec![Loaded { name: name.into(), mesh, dyes: dyes.any().then_some(dyes), note }])
}

/// The files count in meters, but most are made for screens, where nobody minds how large.
fn scale(size: f64) -> (f64, Option<String>) {
    const LIKELY: std::ops::RangeInclusive<f64> = 10.0..=600.0;
    const USUAL: f64 = 150.0;
    if LIKELY.contains(&(size * 1000.0)) {
        (1000.0, None)
    } else if LIKELY.contains(&size) {
        (1.0, None)
    } else {
        (USUAL / size, Some(format!("The file doesn't say how large to print it, so its longest side is {USUAL:.0} mm now. Change that with Scale.")))
    }
}

struct Scene<'a> {
    f: &'a File<'a>,
    /// By texture, where it is kept.
    pictures: HashMap<usize, Option<u32>>,
    kept: Vec<Arc<Picture>>,
    out: Vec<(TriMesh, Vec<Dye>)>,
    /// Where each node stands.
    place: Vec<Option<DMat4>>,
}

impl Scene<'_> {
    fn stand(&mut self, i: usize, to: DMat4, depth: usize) {
        // A damaged file may go round in circles.
        if depth > 200 || self.place.get(i).is_none_or(|p| p.is_some()) {
            return;
        }
        let n = &self.f.json["nodes"][i];
        let m = numbers(&n["matrix"]);
        let own = if m.len() == 16 {
            DMat4::from_cols_slice(&m)
        } else {
            let v = |k: &str, or: f64| match numbers(&n[k])[..] {
                [x, y, z] => DVec3::new(x, y, z),
                _ => DVec3::splat(or),
            };
            let r = match numbers(&n["rotation"])[..] {
                [x, y, z, w] if x * x + y * y + z * z + w * w > 1e-12 => DQuat::from_xyzw(x, y, z, w).normalize(),
                _ => DQuat::IDENTITY,
            };
            DMat4::from_scale_rotation_translation(v("scale", 1.0), r, v("translation", 0.0))
        };
        self.place[i] = Some(to * own);
        list(n, "children").iter().filter_map(int).for_each(|c| self.stand(c, to * own, depth + 1));
    }

    fn mesh(&mut self, node: usize, mesh: usize, at: DMat4) -> Result<(), String> {
        let f = self.f;
        // glTF stands upright along Y, prints along Z.
        let up = DAffine3::from_mat3(DMat3::from_cols(DVec3::X, DVec3::Z, DVec3::NEG_Y));
        let skin = int(&f.json["nodes"][node]["skin"]).and_then(|s| self.bones(s));
        for p in list(&f.json["meshes"][mesh], "primitives") {
            let a = &p["attributes"];
            let kind = int(&p["mode"]).unwrap_or(4);
            // Points and lines have nothing to print.
            let (Some(k), 4..=6) = (int(&a["POSITION"]), kind) else { continue };
            let read = |k: &str| int(&a[k]).and_then(|i| f.read(i));
            let (v, 3) = f.read(k).ok_or(DAMAGED)? else { return Err(DAMAGED.into()) };
            let mut m = TriMesh { v: v.chunks_exact(3).map(|p| DVec3::new(p[0], p[1], p[2])).collect(), t: vec![] };
            let n = m.v.len();
            let order: Vec<u32> = match int(&p["indices"]) {
                Some(i) => f.read(i).ok_or(DAMAGED)?.0.into_iter().map(|x| x as u32).collect(),
                None => (0..n as u32).collect(),
            };
            m.t = match kind {
                4 => order.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect(),
                5 => order.windows(3).enumerate().map(|(i, t)| if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] }).collect(),
                _ => order.windows(2).skip(1).map(|t| [order[0], t[0], t[1]]).collect(),
            };
            if m.t.iter().flatten().any(|k| *k as usize >= n) {
                return Err(DAMAGED.into());
            }
            let posed = skin.as_ref().and_then(|b| {
                let ((j, 4), (w, 4)) = (read("JOINTS_0")?, read("WEIGHTS_0")?) else { return None };
                (j.len() == n * 4 && w.len() == n * 4).then(|| {
                    m.v.iter()
                        .enumerate()
                        .map(|(i, p)| {
                            let all: f64 = w[i * 4..i * 4 + 4].iter().sum();
                            let sum: DVec3 = (i * 4..i * 4 + 4).filter_map(|k| Some(b.get(j[k] as usize)?.transform_point3(*p) * w[k])).sum();
                            if all > 1e-9 { sum / all } else { at.transform_point3(*p) }
                        })
                        .collect()
                })
            });
            m = match posed {
                Some(v) => TriMesh { v, t: m.t }.transformed(&up),
                None => m.transformed(&(up * DAffine3::from_mat4(at))),
            };
            // Mirrored triangles were turned round with their corners two and three.
            let own: Vec<[u32; 3]> = m.t.clone();
            let dyes = self.dyes(&f.json["materials"][int(&p["material"]).unwrap_or(usize::MAX)], &read, &own, n);
            self.out.push((m, dyes));
        }
        Ok(())
    }

    /// Where each bone of a posed figure takes the points that hang on it.
    fn bones(&self, skin: usize) -> Option<Vec<DMat4>> {
        let s = &self.f.json["skins"][skin];
        let back = int(&s["inverseBindMatrices"]).and_then(|i| self.f.read(i)).filter(|b| b.1 == 16).map(|b| b.0);
        let bones = list(s, "joints").iter().enumerate().map(|(i, j)| {
            let at = (*self.place.get(int(j)?)?)?;
            Some(match back.as_ref().and_then(|b| b.get(i * 16..i * 16 + 16)) {
                Some(b) => at * DMat4::from_cols_slice(b),
                None => at,
            })
        });
        bones.collect()
    }

    fn dyes(&mut self, material: &Value, read: &dyn Fn(&str) -> Option<(Vec<f64>, usize)>, t: &[[u32; 3]], n: usize) -> Vec<Dye> {
        let old = &material["extensions"]["KHR_materials_pbrSpecularGlossiness"];
        let (p, factor, picture) = if old.is_object() { (old, "diffuseFactor", "diffuseTexture") } else { (&material["pbrMetallicRoughness"], "baseColorFactor", "baseColorTexture") };
        let factor = numbers(&p[factor]);
        let tex = &p[picture];
        if let Some(i) = int(&tex["index"]) {
            let of = match self.pictures.get(&i) {
                Some(of) => *of,
                None => {
                    let of = self.f.picture(i).map(|p| {
                        self.kept.push(Arc::new(p));
                        self.kept.len() as u32 - 1
                    });
                    self.pictures.insert(i, of);
                    of
                }
            };
            let turn = &tex["extensions"]["KHR_texture_transform"];
            let set = int(&turn["texCoord"]).or(int(&tex["texCoord"])).unwrap_or(0);
            if let (Some(of), Some((uv, 2))) = (of, read(&format!("TEXCOORD_{set}"))) {
                if uv.len() == n * 2 {
                    let two = |k: &str, or: f64| match numbers(&turn[k])[..] {
                        [x, y] => [x, y],
                        _ => [or; 2],
                    };
                    let (o, s, (sin, cos)) = (two("offset", 0.0), two("scale", 1.0), turn["rotation"].as_f64().unwrap_or(0.0).sin_cos());
                    let at = |k: u32| {
                        let (x, y) = (uv[k as usize * 2] * s[0], uv[k as usize * 2 + 1] * s[1]);
                        [(x * cos + y * sin + o[0]) as f32, (y * cos - x * sin + o[1]) as f32]
                    };
                    return t.iter().map(|t| Dye::Picture { of, uv: t.map(at), tint: shown(&factor) }).collect();
                }
            }
        }
        if let Some((c, wide)) = read("COLOR_0").filter(|c| c.0.len() == n * c.1 && c.1 >= 3) {
            let at = |k: u32| {
                let c = &c[k as usize * wide..];
                shown(&[0, 1, 2].map(|i| c[i] * factor.get(i).copied().unwrap_or(1.0)))
            };
            return t
                .iter()
                .map(|t| match t.map(at) {
                    [a, b, c] if a == b && b == c => Dye::One(a),
                    c => Dye::Corners(c),
                })
                .collect();
        }
        // No color of its own is not the same as white.
        vec![if factor.len() >= 3 { Dye::One(shown(&factor)) } else { Dye::Bare }; t.len()]
    }
}
