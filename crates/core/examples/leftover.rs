//! Cuts parts off one after the other, largest first, and looks for the parts of what is left
//! each time. With FRESH, as if nothing was
//! known about it; with CUTS, only so many cuts. Says which of the first places are no longer found, and which are new.
#[path = "../tests/common/mod.rs"]
mod common;
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::{cut::*, io, joints::*, parts::{Natural, Place}, repair::repair, select::Surface, TriMesh};

fn main() {
    let mut models: Vec<(String, TriMesh)> = vec![("robot".into(), common::robot()), ("trooper".into(), common::trooper()), ("figure".into(), common::figure())];
    let files: Vec<String> = std::env::args().skip(1).collect();
    if !files.is_empty() {
        models.clear();
    }
    for f in files {
        models.extend(io::load(f.as_ref()).unwrap().into_iter().map(|l| (l.name, l.mesh)));
    }
    let k = Settings { gap: RESIN.gap, wall: RESIN.wall, smallest: RESIN.smallest, largest: 8.0, ..Settings::default() };
    let (mut lost, mut fresh, mut seen) = (0, 0, 0);
    for (name, m) in models {
        let (mut m, _) = repair(m);
        let size = m.bounds().size().max_element();
        if !(20.0..500.0).contains(&size) {
            m = m.transformed(&DAffine3::from_scale(DVec3::splat(150.0 / size)));
        }
        let whole = Surface::new(m);
        let first = Natural::new(&whole);
        println!("{name}: {} places", first.all().len());
        let mut known = first.places();
        let mut left: Vec<_> = first.all().iter().filter(|k| !k.rest).cloned().collect();
        let mut pieces = vec![whole];
        let mut cuts = std::env::var("CUTS").ok().and_then(|c| c.parse().ok()).unwrap_or(usize::MAX);
        while let Some(c) = left.pop().filter(|_| cuts > 0) {
            cuts -= 1;
            if c.share < 0.02 {
                break;
            }
            let Some(at) = pieces.iter().position(|p| p.tree.winding(&p.m, c.at()) > 0) else { continue };
            let s = pieces.swap_remove(at);
            let f = plane_field(&s.m, c.at(), c.n);
            let on = rings_near(&s.m, &rings(&s.m, &s.nb, &f), c.at(), c.n, &c.spots);
            let Ok(p) = cut_shells(&s.m, &s.nb, s.shells(), &f, Some(&on), true, Reach::Here) else { pieces.push(s); continue };
            known.extend(p.faces.iter().map(Place::of_cut));
            let j = place(&s.m, &s.tree, &p.faces, &k);
            for m in build(&p, &j, &k).parts {
                let s = Surface::new(m);
                let n = if std::env::var("FRESH").is_ok() { Natural::new(&s) } else { Natural::of_piece(&s, &known) };
                let same = |a: &keymaster_core::parts::Neck, b: &keymaster_core::parts::Neck| a.at().distance(b.at()) < a.width.min(b.width) * 0.6 && a.n.dot(b.n).abs() > 0.85;
                for o in left.iter().filter(|o| o.share > 0.004 && s.tree.winding(&s.m, o.at()) > 0) {
                    seen += 1;
                    if !n.all().iter().any(|x| same(x, o)) {
                        lost += 1;
                        println!("  after the cut at {:.0}: lost {:.0} facing {:.2} ({:.1}%, {:.1}x)", c.at(), o.at(), o.n, o.share * 100.0, o.clear);
                    }
                }
                for x in n.all().iter().filter(|x| !x.rest && x.share > 0.004 && !left.iter().any(|o| same(x, o))) {
                    fresh += 1;
                    println!("  after the cut at {:.0}: new {:.0} facing {:.2} ({:.1}%, {:.1}x)", c.at(), x.at(), x.n, x.share * 100.0, x.clear);
                }
                pieces.push(s);
            }
        }
    }
    println!("{lost} of {seen} lost, {fresh} new");
}
