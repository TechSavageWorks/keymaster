//! Times every step on a big made-up model, or on files given as arguments.
#[path = "../tests/common/mod.rs"]
mod common;
use keymaster_core::glam::DVec3;
use keymaster_core::{cut::*, io, joints::*, repair::repair, select::Surface, solid};
use std::time::Instant;

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    let mut models = Vec::new();
    if files.is_empty() {
        models.push(("ball".to_string(), common::ball(DVec3::ZERO, 50.0, 500)));
        let f = common::figure();
        let s = Surface::new(f);
        let m = s.refine(|_, _| true, 0.45, &mut vec![false; s.m.t.len()]).unwrap();
        models.push(("figure of overlapping shells".to_string(), m));
    }
    for f in files {
        for l in io::load(f.as_ref()).unwrap() {
            models.push((l.name, l.mesh));
        }
    }
    for (name, m) in models {
        println!("{name}: {} triangles", m.t.len());
        let mut t = Instant::now();
        let mut lap = |what: &str| {
            println!("  {what}: {} ms", t.elapsed().as_millis());
            t = Instant::now();
        };
        let (m, r) = repair(m);
        lap("repair");
        println!("  {r:?} closed {}", m.health().closed());
        let s = Surface::new(m);
        lap("index");
        let b = s.m.bounds();
        let f = plane_field(&s.m, b.center() + b.size() * 0.013, DVec3::new(0.1, 0.05, 1.0).normalize());
        let p = cut(&s.m, &s.nb, &f, None, true).unwrap();
        lap("cut");
        let k = Settings::default();
        let j = place(&s.m, &s.tree, &p.faces, &k);
        lap("place keys");
        let b = build(&p, &j, &k);
        lap("build keys");
        println!("  {} parts, {} keys, {:?}, closed {:?}", b.parts.len(), j.len(), b.warnings, b.parts.iter().map(|p| p.health().closed()).collect::<Vec<_>>());
        if s.m.t.len() < 400_000 {
            let u = solid::unite(&s.m);
            lap("merge shells");
            println!("  {:?}", u.map(|u| (u.t.len(), u.volume())));
        }
    }
}
