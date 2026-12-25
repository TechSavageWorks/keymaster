//! Lists the natural parts found in made-up models, or in files given as arguments, and
//! draws them from two sides into `<name>.ppm` in the folder named by PICTURES. With PROFILE set,
//! also lists how large the cross section is on the way past each cut, from two widths before it
//! to two after it, against the cut itself.
#[path = "../tests/common/mod.rs"]
mod common;
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::cut::{plane_rings, rings_near};
use keymaster_core::{io, parts::Natural, repair::repair, select::Surface, TriMesh};
use rayon::prelude::*;
use std::time::Instant;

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
    for (name, m) in models {
        let (mut m, r) = repair(m);
        let size = m.bounds().size().max_element();
        // Test files come in any unit.
        if !(20.0..500.0).contains(&size) {
            m = m.transformed(&DAffine3::from_scale(DVec3::splat(150.0 / size)));
        }
        let s = Surface::new(m);
        println!("{name}: {} triangles, {} shells, {:.0}, {}", s.m.t.len(), s.shells().count, s.m.bounds().size(), r.summary().unwrap_or_default());
        let t = Instant::now();
        let n = Natural::new(&s);
        println!("  worked out in {} ms", t.elapsed().as_millis());
        for k in n.all() {
            println!("  at {:.1}, facing {:.2}: takes {:.1}%, {:.1}x larger past it, {} rings", k.at(), k.n, k.share * 100.0, k.clear, k.rings.len());
            if std::env::var("PROFILE").is_ok() {
                let size = |by: f64| {
                    let at = k.at() + k.n * by;
                    let all = plane_rings(&s, at, k.n);
                    rings_near(&s.m, &all, at, k.n, &[at])
                        .into_iter()
                        .map(|i| {
                            let p = &all[i].p;
                            (0..p.len()).map(|j| (p[j] - at).cross(p[(j + 1) % p.len()] - at)).sum::<DVec3>().dot(k.n).abs() / 2.0
                        })
                        .sum::<f64>()
                };
                let own = size(0.0);
                let l: Vec<String> = (-8..=8).map(|i| format!("{:.2}", size(k.width * i as f64 * 0.25) / own)).collect();
                println!("    {:.1} mm wide, {} spots: {}", k.width, k.spots.len(), l.join(" "));
            }
        }
        if let Ok(to) = std::env::var("PICTURES") {
            draw(&s, &n, &format!("{to}/{name}.ppm"));
        }
    }
}

fn draw(s: &Surface, n: &Natural, to: &str) {
    const W: usize = 520;
    let up_y = std::env::var("UP").is_ok_and(|u| u == "y");
    let b = s.m.bounds();
    let (c, r) = (b.center(), b.size().length() * 0.5);
    let up = if up_y { DVec3::Y } else { DVec3::Z };
    let front = if up_y { DVec3::Z } else { -DVec3::Y };
    let px: Vec<[u8; 3]> = (0..W * W * 2)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % (W * 2), i / (W * 2));
            let side = if x >= W { -1.0 } else { 1.0 };
            let eye = (front * side + up.cross(front) * side * 0.5 + up * 0.25).normalize();
            let right = up.cross(eye).normalize();
            let top = eye.cross(right);
            let (u, v) = ((x % W) as f64 / W as f64 * 2.0 - 1.0, 1.0 - y as f64 / W as f64 * 2.0);
            let Some(h) = s.pick(c + eye * r * 2.0 + (right * u + top * v) * r * 0.9, -eye) else { return [24, 26, 32] };
            let nn = s.m.normal(h.tri);
            let light = 0.35 + 0.65 * nn.dot((eye + top * 0.5).normalize()).max(0.0);
            let on = n.at(h.p, nn);
            let col = on.first().map_or([0.75, 0.75, 0.75], |k| {
                let i = *k as f64;
                [0.0, 0.33, 0.67].map(|o| 0.5 + 0.45 * (std::f64::consts::TAU * (i * 0.381966 + o)).cos())
            });
            col.map(|c| (c * light * 255.0) as u8)
        })
        .collect();
    let mut out = format!("P6 {} {W} 255\n", W * 2).into_bytes();
    out.extend(px.into_iter().flatten());
    std::fs::write(to, out).unwrap();
}
