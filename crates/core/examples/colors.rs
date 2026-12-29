//! What becomes of the colors of a file: how many, how finely they divide the model, how long it
//! takes. `cargo run --release -p keymaster-core --example colors -- model.glb out.3mf`
use keymaster_core::select::Surface;
use keymaster_core::{color, io, repair};
use std::time::Instant;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let at = Instant::now();
    let l = io::load(std::path::Path::new(&a[0])).unwrap();
    for l in l {
        println!("{}: {} triangles, read in {:.1?}", l.name, l.mesh.t.len(), at.elapsed());
        let Some(dyes) = l.dyes else { println!("  no colors"); continue };
        let at = Instant::now();
        let m = repair::repair(l.mesh.clone()).0;
        println!("  repaired in {:.1?}", at.elapsed());
        let at = Instant::now();
        let (m, coat) = color::dressed(&l.mesh, &dyes, m);
        println!("  {} triangles in {:.1?}, closed {}", m.t.len(), at.elapsed(), m.health().closed());
        let Some(coat) = coat else { continue };
        let s = Surface::new(m);
        for n in [None, Some(12), Some(3)] {
            let at = Instant::now();
            let c = &color::fewer(&[(&s, &coat)], n)[0];
            let l: Vec<String> = color::used([(&s.m, c)]).iter().map(|(i, a)| format!("{} {a:.0}", color::hex(*i))).collect();
            println!("  {n:?}: {} in {:.1?}", l.join(", "), at.elapsed());
            if let (None, Some(to)) = (n, a.get(1)) {
                let at = Instant::now();
                io::write_3mf_colored(&mut std::fs::File::create(to).unwrap(), &[(l.len().to_string(), &s.m, Some(c))], true).unwrap();
                println!("  written in {:.1?}", at.elapsed());
            }
        }
    }
}
