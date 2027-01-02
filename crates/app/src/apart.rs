//! Takes models apart the way people do, for `--review` with CASES=apart: every limb and the head,
//! one after the other, in several orders, with an undo on the way. Before every cut it points at
//! several spots on everything that is still on the model and compares what would be taken with what
//! the same spot took on the whole model. What was cut before must not change that.
//!
//! One line per cut (`cut`), one per part that is no longer picked the same (`PICK`), and a sum.

use crate::model::{self, Beside, Part};
use crate::natural::Found;
use crate::review::{asked, line, measure, picture, settings, spec_of};
use keymaster_core::glam::DVec3;
use keymaster_core::parts::Neck;
use keymaster_core::select::Surface;
use rayon::prelude::*;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// What the Part tool knows about one surface.
struct Known {
    s: Arc<Surface>,
    found: Found,
}

impl Known {
    fn new(p: &mut Part) -> Known {
        let found = Found::on(p, None);
        found.known_to(p);
        Known { s: p.surf.clone(), found }
    }

    fn mask(&self, i: usize) -> Vec<bool> {
        self.found.mask(&self.s, i)
    }

    fn neck(&self, i: usize) -> Option<&Neck> {
        self.found.picks.all()[i].neck.map(|k| &self.found.picks.natural.all()[k])
    }

    fn kind(&self, i: usize) -> String {
        match self.neck(i) {
            Some(k) => format!("joint at {:.1} toward {:.2}", k.at(), k.n),
            None => "area".into(),
        }
    }

    /// Triangles that reach across the joint a pick comes off at. They count for neither side.
    fn across(&self, i: usize) -> Vec<bool> {
        let m = &self.s.m;
        let Some(k) = self.neck(i) else { return vec![false; m.t.len()] };
        let over = |p: DVec3| (p - k.at()).dot(k.n) > 0.0;
        (0..m.t.len()).map(|t| m.tri(t).map(over)).map(|o| o[0] != o[1] || o[1] != o[2]).collect()
    }

    fn first(&self, p: DVec3, t: usize) -> Option<usize> {
        self.found.picks.at(&self.s, p, self.s.m.normal(t), t).map(|(l, f)| l[f])
    }
}

/// A part to take off: what it is on the whole model and where to point at it.
struct Aim {
    mask: Vec<bool>,
    across: Vec<bool>,
    spots: Vec<DVec3>,
    at: DVec3,
    share: f64,
    /// Joint or area, and where it comes off.
    kind: String,
    neck: Option<Neck>,
}

/// The largest things a first click takes that aren't most of the model.
fn aims(k: &Known) -> Vec<Aim> {
    const SPOTS: usize = 6;
    let m = &k.s.m;
    let area = |t: usize| m.cross(t).length() / 2.0;
    let total: f64 = (0..m.t.len()).map(area).sum();
    // Spots spread evenly over the surface, as many as are needed to hit every limb.
    let mut next = 0.0;
    let mut spots = Vec::new();
    let mut sum = 0.0;
    for t in 0..m.t.len() {
        sum += area(t);
        if sum >= next {
            spots.push(t);
            next = sum + total / 1500.0;
        }
    }
    let took: Vec<(usize, usize)> = spots.into_par_iter().filter_map(|t| Some((t, k.first(m.centroid(t), t)?))).collect();
    let mut firsts: Vec<usize> = took.iter().map(|x| x.1).collect();
    firsts.sort_unstable();
    firsts.dedup();
    let mut list: Vec<(usize, Vec<bool>, f64)> = firsts
        .into_iter()
        .map(|i| (i, k.mask(i)))
        .map(|(i, on)| (i, (0..on.len()).filter(|&t| on[t]).map(area).sum::<f64>() / total, on))
        .filter(|x| (0.012..0.36).contains(&x.1))
        .map(|(i, share, on)| (i, on, share))
        .collect();
    list.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut out: Vec<(usize, Aim)> = Vec::new();
    for (i, mask, share) in list {
        // A hand on an arm comes off with it.
        let inside = |a: &Aim| (0..mask.len()).filter(|&t| mask[t] && a.mask[t]).map(area).sum::<f64>() > share * total * 0.3;
        if out.iter().any(|(_, a)| inside(a)) {
            continue;
        }
        let own: Vec<DVec3> = took.iter().filter(|x| x.1 == i).map(|x| m.centroid(x.0)).collect();
        // Far from each other, beginning anywhere.
        let mut spots = vec![own[own.len() / 2]];
        while spots.len() < SPOTS.min(own.len()) {
            let far = |p: &DVec3| spots.iter().map(|q| q.distance(*p)).fold(f64::INFINITY, f64::min);
            let Some(p) = own.iter().max_by(|a, b| far(a).total_cmp(&far(b))) else { break };
            spots.push(*p);
        }
        let at = own.iter().sum::<DVec3>() / own.len() as f64;
        out.push((i, Aim { mask, across: k.across(i), spots, at, share, kind: k.kind(i), neck: k.neck(i).cloned() }));
    }
    out.into_iter().map(|x| x.1).collect()
}

/// How much what a pick takes is what it took on the whole model, from 0 to 1. Only what is left of
/// the old surface counts.
fn alike(now: &[bool], across: &[bool], was: &Aim, from: &[Option<u32>], s: &Surface) -> f64 {
    let (mut both, mut any) = (0.0, 0.0);
    for t in 0..now.len() {
        let Some(o) = from[t].filter(|o| !across[t] && !was.across[*o as usize]) else { continue };
        let area = s.m.cross(t).length();
        both += if now[t] && was.mask[o as usize] { area } else { 0.0 };
        any += if now[t] || was.mask[o as usize] { area } else { 0.0 };
    }
    both / f64::max(any, 1e-12)
}

/// The triangle of the whole model each one of a piece lies on.
fn origin(s: &Surface, whole: &Surface) -> Vec<Option<u32>> {
    (0..s.m.t.len())
        .into_par_iter()
        .map(|t| {
            let c = s.m.centroid(t);
            let h = whole.tree.nearest_within(&whole.m, c, 0.01)?;
            (whole.m.normal(h.tri).dot(s.m.normal(t)) > 0.9).then_some(h.tri as u32)
        })
        .collect()
}

pub fn run(part: &Part, name: &str, dir: &Path, pictures: bool, say: &mut impl FnMut(String)) {
    let (mut k, set) = settings(8);
    asked(&mut k);
    let smooth: usize = std::env::var("SMOOTH").ok().and_then(|m| m.parse().ok()).unwrap_or(1);
    let mut whole = part.clone();
    let first = Known::new(&mut whole);
    let aims = aims(&first);
    let about = |a: &Aim| format!("{:.0} ({:.1}%)", a.at, a.share * 100.0);
    say(format!("{name}\tapart\t\t\tNOTE\t{} parts: {}", aims.len(), aims.iter().map(about).collect::<Vec<_>>().join(", ")));
    let n = aims.len();
    // Largest first and smallest first, each begun at other places too. With both arms, then both legs,
    // then the head, as most people do it.
    let most: usize = std::env::var("ORDERS").ok().and_then(|m| m.parse().ok()).unwrap_or(6);
    let mut orders: Vec<Vec<usize>> = Vec::new();
    for i in 0..n * 2 {
        let mut order: Vec<usize> = (0..n).collect();
        order.rotate_left(i / 2 * 3 % n);
        if i % 2 == 1 { order.reverse() }
        if !orders.contains(&order) { orders.push(order) }
    }
    // `TAKE=5;0,2,5` takes just these parts off, in just these orders.
    if let Ok(take) = std::env::var("TAKE") {
        orders = take.split(';').map(|o| o.split(',').filter_map(|i| i.trim().parse().ok()).filter(|i| *i < n).collect()).collect();
    }
    let (mut wrong, mut asked, mut bad, mut cuts) = (0, 0, 0, 0);
    for (o, order) in orders.into_iter().take(most).enumerate() {
        let mut body = whole.clone();
        for (step, &i) in order.iter().enumerate() {
            // The first time in every order as after an undo: the joints are known already.
            let now = Known::new(&mut body);
            let from = origin(&now.s, &first.s);
            let mut mine = None;
            let mut free: Vec<usize> = Vec::new();
            for &j in &order[step..] {
                // With all else gone, the last one is all there is.
                let (own, all) = (0..from.len()).filter_map(|t| Some((t, from[t]?))).fold((0.0, 0.0), |s, (t, o)| {
                    let area = now.s.m.cross(t).length();
                    (s.0 + if aims[j].mask[o as usize] { area } else { 0.0 }, s.1 + area)
                });
                if own > all * 0.95 {
                    continue;
                }
                // A cut before may have taken most of it along. Nobody can pick what is gone.
                let had: f64 = (0..aims[j].mask.len()).filter(|&t| aims[j].mask[t]).map(|t| first.s.m.cross(t).length()).sum();
                if own < had * 0.5 {
                    say(format!("{name}\tapart\torder {o} step {step} {}\t\tNOTE\tmostly gone with a cut before", about(&aims[j])));
                    continue;
                }
                let mut off = Vec::new();
                for p in &aims[j].spots {
                    let Some(h) = now.s.tree.nearest(&now.s.m, *p).filter(|h| h.p.distance(*p) < 0.05) else { continue };
                    asked += 1;
                    let got = now.first(h.p, h.tri);
                    // The same cut is the same part, whichever side the triangles right at it are
                    // counted to. What else the part takes along still counts.
                    let cut = |k: &Neck| aims[j].neck.as_ref().is_some_and(|o| o.at().distance(k.at()) < 0.05 && o.n.dot(k.n) > 0.9999 && o.spots.len() == k.spots.len());
                    let same = got.map_or(0.0, |g| {
                        let same = alike(&now.mask(g), &now.across(g), &aims[j], &from, &now.s);
                        if same > 0.93 && now.neck(g).is_some_and(cut) { 1.0 } else { same }
                    });
                    // A joint the model didn't have may stand for the same part once it came free.
                    let freed = got.and_then(|g| now.neck(g)).is_some_and(|k| !first.found.picks.natural.all().iter().any(|o| o.at().distance(k.at()) < o.width * 0.3 && o.n.dot(k.n).abs() > 0.9));
                    if freed && (0.9..0.975).contains(&same) {
                        if !free.contains(&j) { free.push(j) }
                    } else if same < 0.975 {
                        wrong += 1;
                        let what = got.map_or("nothing".into(), |g| format!("{:.1}% at a{} {}", now.found.picks.all()[g].share * 100.0, if freed { " new" } else { "n old" }, now.kind(g)));
                        off.push(format!("{p:.0} {what}, {:.0}% alike", same * 100.0));
                    }
                    // The spot people would click first is the one that is used.
                    if j == i && mine.is_none() {
                        mine = got;
                    }
                }
                if !off.is_empty() {
                    say(format!("{name}\tapart\torder {o} step {step} {}\t\tPICK\t{} of {} spots, was {}: {}", about(&aims[j]), off.len(), aims[j].spots.len(), aims[j].kind, off.join("; ")));
                }
            }
            for &j in &free {
                say(format!("{name}\tapart\torder {o} step {step} {}\t\tNOTE\ttaken at a joint that came free: look at it", about(&aims[j])));
            }
            let what = format!("order {o} step {step} {}", about(&aims[i]));
            let Some(got) = mine else { continue };
            let spec = spec_of(&now.s, &now.found.picks.natural, now.found.joints(), &now.found.picks, got, smooth);
            say(format!("{name}\tapart\t{what}\t\tNOTE\ttakes {:.1}% at a {}", now.found.picks.all()[got].share * 100.0, now.kind(got)));
            let t = Instant::now();
            let done = model::guarded(|| {
                let mut plan = model::plan(&now.s, &spec, &k)?;
                plan.lay_out(DVec3::ZERO, &Beside::default(), false);
                let (parts, warnings) = model::finish(&body, &plan, &Beside::default());
                let mut seen = measure(&now.s, &plan, &parts, warnings);
                seen.secs = t.elapsed().as_secs_f64();
                if pictures {
                    picture(&now.s, &plan, &parts, &dir.join(format!("apart-{o}-{step}.png")));
                }
                Ok::<_, String>((seen, parts))
            });
            cuts += 1;
            match done.unwrap_or_else(|e| Err(format!("PANIC {e}"))) {
                Ok((seen, parts)) => {
                    let l = line(name, "apart", &what, &set, &Ok(seen));
                    bad += !l.contains("\tok\t") as usize;
                    say(l);
                    // Goes on with the piece most of the rest is on.
                    let rest: Vec<DVec3> = order[step + 1..].iter().flat_map(|&j| aims[j].spots.clone()).collect();
                    let on = |p: &Part| rest.iter().filter(|q| p.surf.tree.nearest(p.mesh(), **q).is_some_and(|h| h.p.distance(**q) < 0.05)).count();
                    match parts.into_iter().filter(|p| !p.pin).max_by_key(on) {
                        Some(p) => body = p,
                        None => break,
                    }
                }
                Err(e) => {
                    bad += 1;
                    say(line(name, "apart", &what, &set, &Err(e)));
                }
            }
        }
    }
    say(format!("{name}\tapart\tsum\t\tSUM\t{wrong} of {asked} spots picked something else, {bad} of {cuts} cuts flagged"));
}
