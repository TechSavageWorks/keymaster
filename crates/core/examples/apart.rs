//! Takes models apart at every natural part, keys included, and checks that each piece can be
//! printed. Writes the pieces to the folder named by OUT. MATERIAL=filament for filament keys.
#[path = "../tests/common/mod.rs"]
mod common;
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::{cut::*, io, joints::*, parts::Natural, repair::repair, select::Surface, TriMesh};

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
    let resin = std::env::var("MATERIAL").as_deref() != Ok("filament");
    let kind = if resin { RESIN } else { FILAMENT };
    let k = Settings { gap: kind.gap, wall: kind.wall, smallest: kind.smallest, largest: 7.0, ..Settings::default() };
    let mut bad = 0;
    for (name, m) in models {
        let (mut m, _) = repair(m);
        let size = m.bounds().size().max_element();
        if !(20.0..500.0).contains(&size) {
            m = m.transformed(&DAffine3::from_scale(DVec3::splat(150.0 / size)));
        }
        let whole = m.health();
        let s = Surface::new(m);
        let n = Natural::new(&s);
        let volume = s.m.volume();
        let mut pieces = vec![s];
        let (mut keys, mut bare, mut problems) = (0, 0, Vec::new());
        for (i, c) in n.all().iter().enumerate() {
            let Some(at) = pieces.iter().position(|p| p.tree.winding(&p.m, c.at()) > 0) else {
                problems.push(format!("cut {i}: its place is gone"));
                continue;
            };
            let s = &pieces[at];
            let f = plane_field(&s.m, c.at(), c.n);
            let all = rings(&s.m, &s.nb, &f);
            let on = rings_near(&s.m, &all, c.at(), c.n, &c.spots);
            let p = match cut_shells(&s.m, &s.nb, s.shells(), &f, Some(&on), true, Reach::Here) {
                Ok(p) => p,
                Err(e) => {
                    problems.push(format!("cut {i} at {:.1}: {e}", c.at()));
                    continue;
                }
            };
            let (was, now): (f64, f64) = (s.m.volume(), p.parts.iter().map(|m| m.volume()).sum());
            if (was - now).abs() > was.abs() * 1e-6 {
                problems.push(format!("cut {i}: volume {was:.2} became {now:.2}"));
            }
            if p.parts.len() != 2 {
                problems.push(format!("cut {i} at {:.1}: {} parts", c.at(), p.parts.len()));
            }
            let j = place(&s.m, &s.tree, &p.faces, &k);
            keys += j.iter().filter(|j| j.problem.is_none()).count();
            bare += j.iter().all(|j| j.problem.is_some()) as usize;
            let b = build(&p, &j, &k);
            problems.extend(b.warnings.iter().map(|w| format!("cut {i}: {w}")));
            for m in &b.parts {
                if m.volume() <= 0.0 || whole.closed() && !m.health().closed() {
                    problems.push(format!("cut {i} at {:.1}: a part isn't solid, {:?}", c.at(), m.health()));
                }
            }
            pieces.swap_remove(at);
            pieces.extend(b.parts.into_iter().map(Surface::new));
        }
        let total: f64 = pieces.iter().map(|p| p.m.volume()).sum();
        println!("{name}: {} parts, {keys} keys, {bare} cuts too small for one, volume {:.2}% of the model", pieces.len(), total / volume * 100.0);
        problems.iter().for_each(|p| println!("  {p}"));
        bad += problems.len();
        if let Ok(to) = std::env::var("OUT") {
            for (i, p) in pieces.iter().enumerate() {
                std::fs::write(format!("{to}/{name}-{i}.stl"), io::stl_bytes(&p.m)).unwrap();
            }
            let list: Vec<(String, &TriMesh)> = pieces.iter().enumerate().map(|(i, p)| (format!("{name} {i}"), &p.m)).collect();
            io::write_3mf_apart(&mut std::fs::File::create(format!("{to}/{name}.3mf")).unwrap(), &list).unwrap();
        }
    }
    println!("{bad} problems");
}
