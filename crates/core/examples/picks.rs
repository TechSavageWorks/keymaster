//! Lists what a click with Part takes, and draws the model from four sides with every spot in the
//! color of what a first click there takes, into `<name>.ppm` in the folder named by PICTURES.
//! With OFF=x,y,z the part a click nearest to that spot takes is cut off first, and the rest is
//! looked at, as after a cut in the app. ASK=x,y,z[;x,y,z] lists all a click there can take.
#[path = "../tests/common/mod.rs"]
mod common;
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::{cut::*, io, parts::{Natural, Place}, picks::Picks, repair::repair, select::Surface, TriMesh};
use rayon::prelude::*;
use std::sync::Arc;

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    let mut models: Vec<(String, TriMesh)> = Vec::new();
    if files.is_empty() {
        models.push(("robot".into(), common::robot()));
        models.push(("trooper".into(), common::trooper()));
        models.push(("figure".into(), common::figure()));
    }
    for f in files {
        models.extend(io::load(f.as_ref()).unwrap().into_iter().map(|l| (l.name, l.mesh)));
    }
    let spots = |name: &str| -> Vec<DVec3> {
        let all = std::env::var(name).unwrap_or_default();
        all.split(';').filter(|s| !s.is_empty()).map(|s| { let l: Vec<f64> = s.split(',').map(|n| n.trim().parse().unwrap()).collect(); DVec3::new(l[0], l[1], l[2]) }).collect()
    };
    for (name, m) in models {
        let (mut m, _) = repair(m);
        let size = m.bounds().size().max_element();
        // Test files come in any unit.
        if !(20.0..500.0).contains(&size) {
            m = m.transformed(&DAffine3::from_scale(DVec3::splat(150.0 / size)));
        }
        let mut s = Surface::new(m);
        let mut natural = Natural::new(&s);
        let b = s.m.bounds();
        println!("{name}: {} triangles, {} shells, {:.1} to {:.1}", s.m.t.len(), s.shells().count, b.min, b.max);
        for off in spots("OFF") {
            let t = nearest(&s, off);
            let known = natural.places();
            let p = picks(&s, natural);
            let (list, first) = p.at(&s, s.m.centroid(t), s.m.normal(t), t).expect("nothing to cut off there");
            println!("  cut off: {}", told(&p, list[first], &p.all()[list[first]]));
            let done = match p.all()[list[first]].neck.map(|k| &p.natural.all()[k]) {
                Some(k) => {
                    let f = plane_field(&s.m, k.at(), k.n);
                    let on = rings_near(&s.m, &rings(&s.m, &s.nb, &f), k.at(), k.n, &k.spots);
                    cut_shells(&s.m, &s.nb, s.shells(), &f, Some(&on), true, Reach::Here).unwrap()
                }
                None => cut_painted(&s, &s.seam_field(&p.triangles(&s, list[first]), 14)).unwrap().0,
            };
            let places = parts_places(known, &done.faces);
            // What the clicked spot isn't on stays.
            let far = |m: &TriMesh| m.v.iter().map(|v| v.distance(s.m.centroid(t))).fold(f64::INFINITY, f64::min);
            let left = done.parts.into_iter().max_by(|a, b| far(a).total_cmp(&far(b))).unwrap();
            let piece = Surface::new(left);
            piece.came_from(&s);
            s = piece;
            natural = Natural::of_piece(&s, &places);
        }
        let p = picks(&s, natural);
        for (i, k) in p.all().iter().enumerate() {
            println!("  {}", told(&p, i, k));
        }
        for at in spots("ASK") {
            let t = nearest(&s, at);
            println!("  at {:.1}:", s.m.centroid(t));
            if let Some((list, first)) = p.at(&s, s.m.centroid(t), s.m.normal(t), t) {
                list.iter().enumerate().for_each(|(i, &l)| println!("    {} {}", if i == first { ">" } else { " " }, told(&p, l, &p.all()[l])));
            }
        }
        if let Ok(to) = std::env::var("PICTURES") {
            draw(&s, &p, &format!("{to}/{name}.ppm"));
        }
    }
}

fn parts_places(mut known: Vec<Place>, faces: &[CutFace]) -> Vec<Place> {
    known.extend(faces.iter().map(Place::of_cut));
    known
}

fn picks(s: &Surface, n: Natural) -> Picks {
    let joints = n.triangles(s);
    Picks::new(s, Arc::new(n), &joints)
}

fn told(p: &Picks, i: usize, k: &keymaster_core::picks::Pick) -> String {
    match k.neck {
        Some(n) => {
            let n = &p.natural.all()[n];
            format!("{i}: {:.2}%, joint at {:.1} facing {:.2}, {:.1}x, {:.1} wide{}", k.share * 100.0, n.at(), n.n, n.clear, n.width, if n.rest { ", rest" } else { "" })
        }
        None => format!("{i}: {:.2}%, area, stands out {:.2}, fold {:.2}, held {:.2}", k.share * 100.0, k.out, k.fold, k.held),
    }
}

fn nearest(s: &Surface, p: DVec3) -> usize {
    (0..s.m.t.len()).min_by(|&a, &b| s.m.centroid(a).distance(p).total_cmp(&s.m.centroid(b).distance(p))).unwrap()
}

fn draw(s: &Surface, p: &Picks, to: &str) {
    const W: usize = 560;
    let up_y = std::env::var("UP").is_ok_and(|u| u == "y");
    let b = s.m.bounds();
    let (c, r) = (b.center(), b.size().length() * 0.5);
    let up = if up_y { DVec3::Y } else { DVec3::Z };
    let front = if up_y { DVec3::Z } else { -DVec3::Y };
    let px: Vec<[u8; 3]> = (0..W * W * 4)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % (W * 4), i / (W * 4));
            let (sin, cos) = (std::f64::consts::FRAC_PI_2 * (x / W) as f64 + 0.45).sin_cos();
            let eye = (front * cos + up.cross(front) * sin + up * 0.2).normalize();
            let right = up.cross(eye).normalize();
            let top = eye.cross(right);
            let (u, v) = ((x % W) as f64 / W as f64 * 2.0 - 1.0, 1.0 - y as f64 / W as f64 * 2.0);
            let Some(h) = s.pick(c + eye * r * 2.0 + (right * u + top * v) * r * 0.9, -eye) else { return [24, 26, 32] };
            let nn = s.m.normal(h.tri);
            let light = 0.35 + 0.65 * nn.dot((eye + top * 0.5).normalize()).max(0.0);
            let col = p.at(s, h.p, nn, h.tri).map_or([0.75, 0.75, 0.75], |(l, f)| {
                let i = l[f] as f64;
                [0.0, 0.33, 0.67].map(|o| 0.5 + 0.45 * (std::f64::consts::TAU * (i * 0.381966 + o)).cos())
            });
            col.map(|c| (c * light * 255.0) as u8)
        })
        .collect();
    let mut out = format!("P6 {} {W} 255\n", W * 4).into_bytes();
    out.extend(px.into_iter().flatten());
    std::fs::write(to, out).unwrap();
}
