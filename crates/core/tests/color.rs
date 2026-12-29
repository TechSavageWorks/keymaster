//! Colors read from files, kept through cuts, and written again.
mod common;
use common::*;
use keymaster_core::color::*;
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::io::*;
use keymaster_core::repair::repair;
use keymaster_core::select::Surface;
use keymaster_core::{cut, solid, TriMesh};
use std::io::Cursor;

const RED: Ink = 0xffd2_322d;
const BLUE: Ink = 0xff2d_5fc8;
const GOLD: Ink = 0xfff5_c328;

/// What of a surface has a color, square mm.
fn area(m: &TriMesh, c: &Coat, i: Ink) -> f64 {
    c.now.iter().enumerate().filter(|x| *x.1 == i).map(|(t, _)| m.cross(t).length() / 2.0).sum()
}

fn whole(m: &TriMesh) -> f64 {
    (0..m.t.len()).map(|t| m.cross(t).length() / 2.0).sum()
}

/// Reads a file the way the program does.
fn opened(b: &[u8], ext: &str) -> (TriMesh, Option<Coat>) {
    let l = parse(b, ext, "x").unwrap().remove(0);
    let (m, _) = repair(l.mesh.clone());
    let (m, c) = match &l.dyes {
        Some(d) => dressed(&l.mesh, d, m),
        None => (m, None),
    };
    assert_solid(&m, "opened");
    if let Some(c) = &c {
        assert_eq!((c.now.len(), c.was.len()), (m.t.len(), m.t.len()));
    }
    (m, c)
}

/// Colors a mesh by where its triangles are.
fn coated(m: &TriMesh, f: impl Fn(DVec3) -> Ink) -> Coat {
    let now: Vec<Ink> = (0..m.t.len()).map(|t| f(m.centroid(t))).collect();
    Coat { was: now.clone(), now }
}

fn saved(parts: &[(&str, &TriMesh, Option<&Coat>)], apart: bool) -> Vec<u8> {
    let mut w = Cursor::new(vec![]);
    write_3mf_colored(&mut w, &parts.iter().map(|p| (p.0.to_string(), p.1, p.2)).collect::<Vec<_>>(), apart).unwrap();
    w.into_inner()
}

fn zipped(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut z = zip::ZipWriter::new(Cursor::new(vec![]));
    for (n, t) in files {
        z.start_file(*n, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(t.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// A mesh as 3MF, with something in the object and in each triangle.
fn model(m: &TriMesh, resources: &str, object: &str, tri: impl Fn(usize) -> String) -> String {
    let v: String = m.v.iter().map(|p| format!("<vertex x=\"{}\" y=\"{}\" z=\"{}\"/>", p.x, p.y, p.z)).collect();
    let t: String = m.t.iter().enumerate().map(|(i, t)| format!("<triangle v1=\"{}\" v2=\"{}\" v3=\"{}\" {}/>", t[0], t[1], t[2], tri(i))).collect();
    format!("<?xml version=\"1.0\"?><model unit=\"millimeter\" xmlns:m=\"m\" xmlns:slic3rpe=\"s\"><resources>{resources}<object id=\"9\" type=\"model\" {object}><mesh><vertices>{v}</vertices><triangles>{t}</triangles></mesh></object></resources><build><item objectid=\"9\"/></build></model>")
}

#[test]
fn glb_with_a_picture_is_divided_along_its_colors() {
    // Left half red, right half blue, on a cube of twelve triangles.
    let m = cube(30.0);
    let (b, _) = glb(&m, &Skin::Picture(&[210, 50, 45, 45, 95, 200], 2, 1, &|p| [(p.x / 30.0 + 0.5) as f32, 0.5]));
    let (m, c) = opened(&b, "glb");
    let c = c.expect("colors");
    let u = used([(&m, &c)]);
    assert_eq!(u.len(), 2, "{u:?}");
    near(area(&m, &c, u[0].0), whole(&m) / 2.0, 0.03, "half each");
    assert!(u.iter().all(|u| apart(u.0, RED) < 3.0 || apart(u.0, BLUE) < 3.0), "{u:x?}");
    near(m.volume(), 27_000.0, 0.01, "volume");
    // It stands up, as the file has Y for that.
    near(m.bounds().size().z, 30.0, 1e-4, "size");
}

#[test]
fn glb_keeps_plain_and_corner_colors() {
    let m = figure();
    let (b, _) = glb(&m, &Skin::Corners(&|p| if p.z > m.bounds().center().z { [0.8, 0.02, 0.02] } else { [0.02, 0.1, 0.6] }));
    let (o, c) = opened(&b, "glb");
    near(o.volume(), m.volume(), 0.1, "volume");
    let s = Surface::new(o.clone());
    let few = fewer(&[(&s, &c.unwrap())], None);
    let u = used([(&o, &few[0])]);
    assert!((2..=6).contains(&u.len()), "{u:x?}");
    // Nobody chose a color here.
    let (b, _) = glb(&m, &Skin::Plain([1.0, 1.0, 1.0]));
    assert!(opened(&b, "glb").1.is_none());
    let (b, _) = glb(&m, &Skin::Plain([1.0, 0.0, 0.0]));
    assert_eq!(used([(&o, &opened(&b, "glb").1.unwrap())]).len(), 1);
}

#[test]
fn glb_sizes_make_sense() {
    let at = |s: f64| {
        let (b, _) = glb(&cube(s), &Skin::Plain([1.0; 3]));
        let l = parse(&b, "glb", "x").unwrap().remove(0);
        (l.mesh.bounds().size().max_element(), l.note.is_some())
    };
    // The helper writes meters.
    near(at(80.0).0, 80.0, 1e-3, "meters");
    assert!(!at(80.0).1);
    near(at(80_000.0).0, 80.0, 1e-3, "millimeters");
    assert!(at(2_000.0).1);
    near(at(2_000.0).0, 150.0, 1e-3, "made for a screen");
}

#[test]
fn damaged_glb_files_give_an_error_not_a_crash() {
    let (good, json) = glb(&cube(10.0), &Skin::Picture(&[1, 2, 3], 1, 1, &|_| [0.0; 2]));
    for ext in ["glb", "gltf"] {
        for b in [&b""[..], b"garbage", b"glTF", b"{}", b"[]", b"{\"meshes\":7}", &[0u8; 90], &[255u8; 200]] {
            assert!(parse(b, ext, "x").is_err(), "{ext} {b:?}");
        }
    }
    for n in 0..good.len() {
        // Cut short anywhere, and any byte changed: whatever comes of it, no crash.
        assert!(parse(&good[..n], "glb", "x").is_err(), "{n}");
        for by in [1, 128] {
            let mut b = good.clone();
            b[n] ^= by;
            let _ = parse(&b, "glb", "x");
        }
    }
    // Numbers that point outside of the file, or ask for everything there is.
    for (from, to) in [("\"count\":", "\"count\":99999999999"), ("\"byteLength\":", "\"byteLength\":18446744073709551615"), ("\"bufferView\":", "\"bufferView\":77"), ("\"source\":", "\"source\":5"), ("\"POSITION\":", "\"POSITION\":44")] {
        let b = glb_of(&json.replace(from, to), &[0; 64]);
        let _ = parse(&b, "glb", "x");
    }
    let _ = parse(&glb_of("{\"nodes\":[{\"children\":[0],\"mesh\":0}],\"scenes\":[{\"nodes\":[0]}],\"meshes\":[{}]}", &[]), "glb", "x");
}

#[test]
fn threemf_keeps_colors_both_ways() {
    let m = figure();
    let mid = m.bounds().center().z;
    let c = coated(&m, |p| if p.z > mid { RED } else if p.x > 0.0 { BLUE } else { GOLD });
    let b = ball(DVec3::X * 90.0, 8.0, 12);
    for (n, file) in [saved(&[("a", &m, Some(&c)), ("b", &b, None)], false), saved(&[("a", &m, Some(&c)), ("b", &b, None)], true)].into_iter().enumerate() {
        let l = parse(&file, "3mf", "x").unwrap();
        assert_eq!(l.len(), 2);
        let (o, d) = dressed(&l[0].mesh, l[0].dyes.as_ref().unwrap(), l[0].mesh.clone());
        let d = d.unwrap();
        assert_solid(&o, "colored");
        for i in [RED, BLUE, GOLD] {
            near(area(&o, &d, i), area(&m, &c, i), 1e-3, &format!("{n} {}", hex(i)));
        }
    }
    // Without any color the file is as it always was.
    let mut w = Cursor::new(vec![]);
    write_3mf(&mut w, &[("a".into(), &m)]).unwrap();
    assert_eq!(saved(&[("a", &m, None)], false), w.into_inner());
}

#[test]
fn threemf_colors_of_every_kind_are_read() {
    let m = cube(20.0);
    let two = |x: &TriMesh, c: Option<Coat>| {
        let c = c.expect("colors");
        let u = used([(x, &c)]);
        assert_eq!(u.iter().map(|u| hex(u.0)).collect::<std::collections::BTreeSet<_>>().len(), 2, "{u:x?}");
        near(area(x, &c, RED), whole(x) / 6.0, 1e-6, "one side red");
        near(area(x, &c, BLUE), whole(x) * 5.0 / 6.0, 1e-6, "the rest blue");
    };
    let mats = "<basematerials id=\"1\"><base name=\"a\" displaycolor=\"#D2322D\"/><base name=\"b\" displaycolor=\"#2D5FC8FF\"/></basematerials>";
    let inks = "<m:colorgroup id=\"1\"><m:color color=\"#D2322DFF\"/><m:color color=\"#2D5FC8\"/></m:colorgroup>";
    for r in [mats, inks] {
        let t = model(&m, r, "pid=\"1\" pindex=\"1\"", |i| if i < 2 { "pid=\"1\" p1=\"0\"".into() } else { String::new() });
        let (o, c) = opened(&zipped(&[("3D/3dmodel.model", &t)]), "3mf");
        two(&o, c);
    }
    // What slicers leave with their brush: whole triangles, here of the first and the second filament.
    let settings = "{\"filament_colour\":[\"#2D5FC8\",\"#D2322D\"]}";
    let t = model(&m, "", "", |i| if i < 2 { "paint_color=\"8\"".into() } else { String::new() });
    let (o, c) = opened(&zipped(&[("3D/3dmodel.model", &t), ("Metadata/project_settings.config", settings)]), "3mf");
    two(&o, c);
    // The same model with the second filament, painted with the first, as the other family writes it.
    let own = "<config><object id=\"9\"><metadata key=\"extruder\" value=\"1\"/><volume firstid=\"0\" lastid=\"1\"><metadata type=\"volume\" key=\"extruder\" value=\"2\"/></volume></object></config>";
    let t = model(&m, "", "", |_| String::new());
    let (o, c) = opened(&zipped(&[("3D/3dmodel.model", &t), ("Metadata/Slic3r_PE.config", "; extruder_colour = #2D5FC8;#D2322D\n"), ("Metadata/Slic3r_PE_model.config", own)]), "3mf");
    two(&o, c);
}

#[test]
fn a_triangle_the_brush_divided_is_divided_here_too() {
    // Split on all three sides, the middle one painted: written last child first, read from the end.
    let m = cube(20.0);
    let t = model(&m, "", "", |i| if i == 0 { "slic3rpe:mmu_segmentation=\"00083\"".into() } else { String::new() });
    let (o, c) = opened(&zipped(&[("3D/3dmodel.model", &t), ("Metadata/project_settings.config", "{\"filament_colour\":[\"#2D5FC8\",\"#D2322D\"]}")]), "3mf");
    let c = c.unwrap();
    near(area(&o, &c, RED), 200.0 / 4.0, 0.12, "the middle quarter");
    near(o.volume(), 8000.0, 1e-9, "volume");
}

#[test]
fn obj_colors_come_from_corners_and_materials() {
    let m = cube(20.0);
    let dir = std::env::temp_dir().join(format!("keymaster-obj-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("my box.mtl"), "newmtl one\nKd 0.8235 0.196 0.1765\nnewmtl two\nKd 0.1765 0.3725 0.7843\n").unwrap();
    let mut t = String::from("mtllib my box.mtl\n");
    m.v.iter().for_each(|p| t += &format!("v {} {} {}\n", p.x, p.y, p.z));
    m.t.iter().enumerate().for_each(|(i, c)| t += &format!("usemtl {}\nf {} {} {}\n", if i < 2 { "one" } else { "two" }, c[0] + 1, c[1] + 1, c[2] + 1));
    std::fs::write(dir.join("box.obj"), &t).unwrap();
    let l = load(&dir.join("box.obj")).unwrap().remove(0);
    std::fs::remove_dir_all(&dir).unwrap();
    let c = dressed(&l.mesh, l.dyes.as_ref().unwrap(), l.mesh.clone()).1.unwrap();
    near(area(&l.mesh, &c, RED), 400.0, 1e-6, "one side");
    // Alone, without the file that has the materials, it opens all the same.
    assert!(opened(t.as_bytes(), "obj").1.is_none());
    let mut t = String::new();
    m.v.iter().for_each(|p| t += &format!("v {} {} {} {}\n", p.x, p.y, p.z, if p.z > 0.0 { "1 0 0" } else { "0 0 1" }));
    m.t.iter().for_each(|c| t += &format!("f {} {} {}\n", c[0] + 1, c[1] + 1, c[2] + 1));
    let (o, c) = opened(t.as_bytes(), "obj");
    let c = c.unwrap();
    let s = Surface::new(o.clone());
    let c = fewer(&[(&s, &c)], Some(2)).remove(0);
    let u = used([(&o, &c)]);
    // They blend on the way, so each has about half.
    near(u[0].1, 1200.0, 250.0, "one end");
    assert_eq!(u.len(), 2);
}

#[test]
fn colors_stay_in_place_when_a_model_is_cut_and_joined() {
    let s = Surface::new(figure());
    let mid = s.m.bounds().center();
    let c = coated(&s.m, |p| if p.x > 0.0 { RED } else { BLUE });
    let f = cut::plane_field(&s.m, mid, DVec3::Z);
    let p = cut::cut(&s.m, &s.nb, &f, None, true).unwrap();
    let mut got = [0.0; 2];
    for m in p.parts.clone() {
        let (m, c) = carried(&[(&s, Some(&c))], m);
        let (m, c) = (&m, c.unwrap());
        got[0] += area(m, &c, RED);
        got[1] += area(m, &c, BLUE);
        // Nothing is left bare, cut faces neither.
        near(got[0] + got[1], got.iter().sum(), 1e-9, "all");
        assert!(!c.now.contains(&BARE));
        for (t, i) in c.now.iter().enumerate() {
            let at = m.centroid(t);
            if (at.z - mid.z).abs() > 0.01 && at.x.abs() > 1.0 {
                assert_eq!(*i, if at.x > 0.0 { RED } else { BLUE }, "{at}");
            }
        }
    }
    assert!(carried(&[(&s, None)], p.parts[0].clone()).1.is_none());
}

/// A box whose faces are divided into squares.
fn sheet_box(s: f64, n: usize) -> TriMesh {
    let mut m = cube(s);
    let mut none = vec![(); m.t.len()];
    while let Some(d) = Surface::new(m.clone()).refine(|_, _| s / n as f64 * 1.5, &mut none) {
        m = d;
    }
    m
}

#[test]
fn colors_survive_the_booleans() {
    // Large flat faces with a color border on them, which booleans like to join into one.
    let (b, _) = glb(&cube(30.0), &Skin::Picture(&[210, 50, 45, 45, 95, 200], 2, 1, &|p| [(p.x / 30.0 + 0.5) as f32, 0.5]));
    let (m, c) = opened(&b, "glb");
    let c = c.unwrap();
    let u = used([(&m, &c)]);
    let hole = cube(6.0).transformed(&DAffine3::from_translation(DVec3::new(0.0, 3.0, 13.0)));
    let s = Surface::new(m);
    let cut = solid::combine(&s.m, &[], &[hole]).unwrap();
    assert_solid(&cut, "with a pocket");
    let (cut, k) = carried(&[(&s, Some(&c))], cut);
    let k = k.unwrap();
    assert_solid(&cut, "with its colors");
    near(cut.volume(), 27_000.0 - 180.0, 0.01, "volume");
    // Half of the hole is taken from each, and its walls and floor have the color of most.
    let got: Vec<f64> = u.iter().map(|u| area(&cut, &k, u.0)).collect();
    near(got.iter().copied().fold(f64::INFINITY, f64::min), u[0].1 - 18.0, 0.05, "one color");
    near(got.iter().copied().fold(0.0, f64::max), u[0].1 - 18.0 + 156.0, 0.05, "the other");
    // A border that turns inside of a face, with corners in the middle of it.
    let f = Surface::new(sheet_box(30.0, 12));
    let c = coated(&f.m, |p| if p.x.abs() < 7.0 && p.y.abs() < 7.0 && p.z > 14.9 { RED } else { BLUE });
    let was = area(&f.m, &c, RED);
    let plain = solid::combine(&f.m, &[], &[cube(6.0).transformed(&DAffine3::from_translation(DVec3::new(10.5, 10.5, 13.0)))]).unwrap();
    let (m, c) = carried(&[(&f, Some(&c))], plain);
    assert_solid(&m, "a square on it");
    near(area(&m, &c.unwrap(), RED), was, 0.05, "the square");
}

#[test]
fn fewer_colors_keep_what_a_person_chose() {
    let s = Surface::new(figure());
    let b = s.m.bounds();
    let c = coated(&s.m, |p| {
        let k = ((p.z - b.min.z) / b.size().z * 5.99) as u8;
        ink([200, 40 * k, 20])
    });
    for n in [1, 2, 3, 5] {
        assert_eq!(used([(&s.m, &fewer(&[(&s, &c)], Some(n))[0])]).len(), n);
    }
    let mut c = fewer(&[(&s, &c)], Some(2)).remove(0);
    c.paint(0..40, BLUE);
    let one = fewer(&[(&s, &c)], Some(2)).remove(0);
    assert!(one.now[..40].iter().all(|i| *i == BLUE));
    // More again brings back what was there.
    assert_eq!(used([(&s.m, &fewer(&[(&s, &c)], Some(6))[0])]).len(), 6);
}
