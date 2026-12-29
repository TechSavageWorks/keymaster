use keymaster_core::{flatten::flatten, io, repair, select::Surface};
use std::time::Instant;
/// Flattens each model at several depths, and says what comes out and how long it takes.
fn main() {
    for a in std::env::args().skip(1) {
        for l in io::load(a.as_ref()).unwrap() {
            let (m, _) = repair::repair(l.mesh);
            let s = Surface::new(m);
            let h = s.m.bounds().size().z;
            println!("{} {} triangles, {:.1} mm high, closed {}", l.name, s.m.t.len(), h, s.m.health().closed());
            for k in [0.0, 0.002, 0.005, 0.01, 0.03, 0.1, 0.25, 0.5] {
                let t = Instant::now();
                match flatten(&s, h * k, 0.4) {
                    Ok(f) => println!("  {:6.2} mm {:5.2} s closed {} vol {:.1} spots {} area {:.1} stands {} layer {:?} opened {} pieces {}", h * k, t.elapsed().as_secs_f64(), f.mesh.health().closed(), f.mesh.volume() / s.m.volume(), f.foot.spots, f.foot.area, f.foot.stands, f.layer, f.opened, f.pieces),
                    Err(e) => println!("  {:6.2} {e}", h * k),
                }
            }
        }
    }
}
