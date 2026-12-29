//! Several parts picked or painted at once that don't touch: each is cut off by itself, one after
//! the other, and all of them come off with one press.

use crate::model::{plan_area, solid, works, worthless, Edge, Fit, Plan, Spec};
use keymaster_core::bvh::Bvh;
use keymaster_core::cut::{self, CutFace, Pieces};
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{self, Settings};
use keymaster_core::mesh::TriMesh;
use keymaster_core::select::Surface;
use keymaster_core::slide;
use keymaster_core::shells::tolerance;
use std::collections::HashMap;
use std::sync::Arc;

/// Paint smaller than this share of the largest area is a slip of the brush.
const SLIP: f64 = 0.02;
/// More areas than this aren't tried one by one.
const MOST: usize = 12;
/// And for no more than this many is it worth looking for a way to divide them, as that is slow.
const FEW: usize = 3;

/// Plans every separate area by itself where all at once doesn't work. `all` is what came of that.
/// What is no part of its own is left out. `None` when there is only one area, none works, or it
/// comes to no more than what there was.
pub fn one_by_one(s: &Arc<Surface>, spec: &Spec, k: &Settings, all: Option<&Plan>) -> Option<Result<Plan, String>> {
    let Spec::Painted { mask, smooth, flat, shift } = spec else { return None };
    let areas = s.separate_areas(mask);
    // With everything painted there is nothing for the parts to come off.
    if areas.len() < 2 || !mask.contains(&false) {
        return None;
    }
    let mut left: Vec<usize> = Vec::new();
    let together = all.map(|p| (p, by_part(s, &areas, &p.pieces))).filter(|(_, g)| g.len() > 1);
    let mut groups = match together {
        Some((p, groups)) => {
            // By itself, a skin or a dab comes out the same again. Only a seam right on the edge of
            // the paint may do better when it gives way a little, and there it is tried.
            let bad = if *smooth > 1 { worthless(&p.pieces, k.thinnest) } else { vec![false; p.pieces.parts.len()] };
            let (no, yes): (Vec<_>, Vec<_>) = groups.into_iter().partition(|(i, _)| bad[*i]);
            left.extend(no.into_iter().flat_map(|g| g.1));
            yes.into_iter().map(|g| g.1).collect()
        }
        None => areas,
    };
    if groups.is_empty() {
        return None;
    }
    let size = |l: &[usize]| l.iter().map(|&t| s.m.cross(t).length()).sum::<f64>();
    groups.sort_by(|a, b| size(b).total_cmp(&size(a)));
    let least = size(&groups[0]) * SLIP;
    let tried = groups.iter().take(MOST).take_while(|g| size(g) >= least).count();
    let of = &|on: &[usize], n: usize| {
        let mut mask = vec![false; n];
        on.iter().for_each(|&t| mask[t] = true);
        mask
    };
    let groups = &groups;
    // A loose lasso over a detailed model. Nothing in it is a part, and each area takes long.
    let ragged = |g: &Vec<usize>| slide::ragged(&cut::rings(&s.m, &s.nb, &s.seam_moved(&of(g, s.m.t.len()), *smooth, shift)));
    if groups[..tried].iter().any(ragged) {
        return None;
    }
    let painted = &|mask: Vec<bool>| Spec::Painted { mask: Arc::new(mask), smooth: *smooth, flat: *flat, shift: shift.clone() };
    let planned = |which: &[usize], split: bool| -> Vec<Option<Plan>> {
        std::thread::scope(|at_once| {
            let jobs: Vec<_> = which.iter().map(|&i| at_once.spawn(move || plan_area(s, &painted(of(&groups[i], s.m.t.len())), k, split).ok().filter(solid))).collect();
            jobs.into_iter().map(|j| j.join().ok().flatten()).collect()
        })
    };
    let mut own = planned(&(0..tried).collect::<Vec<_>>(), false);
    let stuck: Vec<usize> = (0..tried).filter(|&i| own[i].as_ref().is_some_and(|p| !works(p))).collect();
    // A box or lasso can catch bits of many things at once. Then it stays at saying so.
    if stuck.len() <= FEW {
        for (&i, p) in stuck.iter().zip(planned(&stuck, true)) {
            if p.as_ref().is_some_and(works) {
                own[i] = p;
            }
        }
    }
    // The seams and what is painted are shown on the whole part, so those come from here.
    left.extend(groups[tried..].iter().flatten());
    let mut plan: Option<Plan> = None;
    for (g, p) in groups.iter().zip(own) {
        let Some(p) = p else {
            left.extend(g);
            continue;
        };
        let Some(sum) = &mut plan else {
            plan = Some(p);
            continue;
        };
        // Cuts that don't come near each other are simply both made. Otherwise the second one is made
        // on what the first left.
        if let Some(both) = side_by_side(s, &sum.pieces, &p.pieces) {
            sum.pieces = both;
            add(sum, p.rings, p.edge, p.layer, p.stray, p.fit, p.stays);
            continue;
        }
        let body = body_under(s, g, &sum.pieces);
        let from = Arc::new(Surface::new(sum.pieces.parts[body].clone()));
        from.came_from(s);
        let on = carried(s, &of(g, s.m.t.len()), &from);
        match plan_area(&from, &painted(on), k, matches!(p.fit, Fit::InTwo | Fit::BitStays)).ok().filter(solid) {
            Some(next) => {
                sum.pieces = joined(std::mem::take(&mut sum.pieces), body, next.pieces);
                add(sum, p.rings, p.edge, next.layer, next.stray, next.fit, next.stays);
            }
            None => left.extend(g),
        }
    }
    let mut plan = plan?;
    if all.is_some_and(solid) && (plan.fit == Fit::Stuck || !left.is_empty()) {
        return None;
    }
    plan.joints = joints::place(&s.m, &s.tree, &plan.pieces.faces, k);
    plan.reach = keymaster_core::hinge::reach(&plan.pieces, &plan.joints, k);
    plan.stray |= !left.is_empty();
    plan.left = left;
    Some(Ok(plan))
}

fn add(sum: &mut Plan, rings: Vec<Vec<DVec3>>, edge: Edge, layer: Option<f64>, stray: bool, fit: Fit, stays: Option<TriMesh>) {
    sum.rings.extend(rings);
    sum.edge.extend(edge);
    sum.layer = [sum.layer, layer].into_iter().flatten().reduce(f64::min);
    sum.stray |= stray;
    if let Some(more) = &stays {
        sum.stays.get_or_insert_default().append(more);
    }
    sum.fit = [Fit::Stuck, Fit::InTwo, Fit::BitStays].into_iter().find(|f| [sum.fit, fit].contains(f)).unwrap_or(Fit::Slides);
}

/// Two cuts through the same part, each with one piece that stays, as one cut. `None` where both
/// change the same spot of the surface.
fn side_by_side(s: &Surface, a: &Pieces, b: &Pieces) -> Option<Pieces> {
    let key = |m: &TriMesh, t: usize| {
        let v = m.tri(t).map(|p| (p + 0.0).to_array().map(f64::to_bits));
        let k = (0..3).min_by_key(|&k| v[k]).unwrap_or(0);
        [v[k], v[(k + 1) % 3], v[(k + 2) % 3]]
    };
    let body = |p: &Pieces| {
        let mut rest = (0..p.parts.len()).filter(|&i| !p.positive[i]);
        rest.next().filter(|_| rest.next().is_none())
    };
    let [ia, ib] = [body(a)?, body(b)?];
    let was: HashMap<_, usize> = (0..s.m.t.len()).map(|t| (key(&s.m, t), t)).collect();
    // What each leaves of the surface, and what it adds.
    let changes = |m: &TriMesh| {
        let mut there = vec![false; s.m.t.len()];
        let mut new = Vec::new();
        for t in 0..m.t.len() {
            match was.get(&key(m, t)) {
                Some(&t) if !there[t] => there[t] = true,
                _ => new.push(t),
            }
        }
        (there, m.subset(new))
    };
    let ((on_a, new_a), (on_b, new_b)) = (changes(&a.parts[ia]), changes(&b.parts[ib]));
    if (0..on_a.len()).any(|t| !on_a[t] && !on_b[t]) {
        return None;
    }
    let mut m = s.m.subset((0..on_a.len()).filter(|&t| on_a[t] && on_b[t]));
    m.append(&new_a);
    m.append(&new_b);
    m.weld();
    let off = |p: &TriMesh| s.m.volume() - p.volume();
    let right = s.m.volume() - off(&a.parts[ia]) - off(&b.parts[ib]);
    if !m.health().closed() || (m.volume() - right).abs() > s.m.volume() * 1e-6 {
        return None;
    }
    // The second cut goes in the place of the piece that stays in the first.
    let mut now = b.clone();
    now.parts[ib] = m;
    Some(joined(a.clone(), ia, now))
}

/// Areas that come off together in the same part, such as the blocks an arm is made of, are one.
/// Each comes with the number of that part.
fn by_part(s: &Surface, areas: &[Vec<usize>], p: &Pieces) -> Vec<(usize, Vec<usize>)> {
    let parts: Vec<_> = (0..p.parts.len()).filter(|&i| p.positive[i]).map(|i| (&p.parts[i], Bvh::new(&p.parts[i]))).collect();
    let own: Vec<usize> = (0..p.parts.len()).filter(|&i| p.positive[i]).collect();
    let mut out: Vec<(usize, Vec<usize>)> = own.into_iter().map(|i| (i, Vec::new())).collect();
    for a in areas {
        if let Some(i) = nearest(&parts, middle(s, a)) {
            out[i].1.extend(a);
        }
    }
    out.retain(|g| !g.1.is_empty());
    out
}

/// The painted areas that stay on the model after a cut.
pub fn left_on(s: &Surface, mask: &[bool], p: &Pieces) -> Vec<usize> {
    let parts: Vec<_> = p.parts.iter().map(|m| (m, Bvh::new(m))).collect();
    s.separate_areas(mask).into_iter().filter(|a| nearest(&parts, middle(s, a)).is_some_and(|i| !p.positive[i])).flatten().collect()
}

/// A spot on an area. The largest triangle is the least likely to be right at a seam.
fn middle(s: &Surface, on: &[usize]) -> DVec3 {
    on.iter().copied().max_by(|x, y| s.m.cross(*x).length().total_cmp(&s.m.cross(*y).length())).map_or(DVec3::ZERO, |t| s.m.centroid(t))
}

/// The piece that an area is still on, among those that stay.
fn body_under(s: &Surface, on: &[usize], p: &Pieces) -> usize {
    let rest: Vec<usize> = (0..p.parts.len()).filter(|&i| !p.positive[i]).collect();
    if rest.len() < 2 {
        return rest.first().copied().unwrap_or(p.parts.len() - 1);
    }
    let parts: Vec<_> = rest.iter().map(|&i| (&p.parts[i], Bvh::new(&p.parts[i]))).collect();
    rest[nearest(&parts, middle(s, on)).unwrap_or(0)]
}

fn nearest(parts: &[(&TriMesh, Bvh)], c: DVec3) -> Option<usize> {
    let far = |(m, tree): &(&TriMesh, Bvh)| tree.nearest(m, c).map_or(f64::INFINITY, |h| h.p.distance(c));
    (0..parts.len()).min_by(|a, b| far(&parts[*a]).total_cmp(&far(&parts[*b])))
}

/// The same paint on a piece of the surface.
fn carried(s: &Surface, on: &[bool], to: &Surface) -> Vec<bool> {
    let near = tolerance(&s.m.bounds());
    (0..to.m.t.len())
        .map(|t| {
            let c = to.m.centroid(t);
            s.tree.nearest(&s.m, c).is_some_and(|h| on[h.tri] && h.p.distance(c) < near && s.m.normal(h.tri).dot(to.m.normal(t)) > 0.9)
        })
        .collect()
}

/// Puts what one piece was cut into in the place of that piece. Parts that come off are listed
/// first, as after any other cut.
fn joined(was: Pieces, body: usize, now: Pieces) -> Pieces {
    let bodies: Vec<usize> = (0..now.parts.len()).filter(|&i| !now.positive[i]).collect();
    let trees: Vec<_> = bodies.iter().map(|&i| (&now.parts[i], Bvh::new(&now.parts[i]))).collect();
    // The faces of the first cut are on one of the new pieces.
    let kept: Vec<usize> = was
        .faces
        .iter()
        .map(|f| {
            let c = f.skin.v.iter().sum::<DVec3>() / f.skin.v.len().max(1) as f64;
            bodies[if trees.len() > 1 { nearest(&trees, c).unwrap_or(0) } else { 0 }]
        })
        .collect();
    drop(trees);
    // Where every piece of both goes: those that come off, then those that stay.
    let all: Vec<(bool, usize, bool)> = (0..was.parts.len()).filter(|&i| i != body).map(|i| (true, i, was.positive[i])).chain((0..now.parts.len()).map(|i| (false, i, now.positive[i]))).collect();
    let order: Vec<(bool, usize, bool)> = all.iter().filter(|x| x.2).chain(all.iter().filter(|x| !x.2)).copied().collect();
    let place = |first: bool, i: usize| order.iter().position(|x| x.0 == first && x.1 == i).unwrap_or(0);
    let mut faces = Vec::new();
    for (f, to) in was.faces.into_iter().zip(kept) {
        let side = |i: usize| if i == body { place(false, to) } else { place(true, i) };
        faces.push(CutFace { a: side(f.a), b: side(f.b), ..f });
    }
    faces.extend(now.faces.into_iter().map(|f| CutFace { a: place(false, f.a), b: place(false, f.b), ..f }));
    let (mut first, mut second): (Vec<_>, Vec<_>) = (was.parts.into_iter().map(Some).collect(), now.parts.into_iter().map(Some).collect());
    let parts = order.iter().filter_map(|&(one, i, _)| if one { first[i].take() } else { second[i].take() }).collect();
    Pieces { parts, positive: order.iter().map(|x| x.2).collect(), faces, mends: vec![], warnings: [was.warnings, now.warnings].concat() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{finish, plan, Beside, Part};
    use keymaster_core::mesh::box_mesh;

    /// A block with an arm on every place, all one solid, divided finely where asked.
    fn armed(arms: &[(DVec3, DVec3)], fine: Option<f64>) -> Arc<Surface> {
        let mut m = box_mesh(DVec3::ZERO, DVec3::new(40.0, 20.0, 40.0));
        arms.iter().for_each(|(a, b)| m.append(&box_mesh(*a, *b)));
        let s = Surface::new(keymaster_core::solid::unite(&m).unwrap());
        let mut none = vec![false; s.m.t.len()];
        Arc::new(match fine.and_then(|f| s.refine(|_, _| f, &mut none)) {
            Some(m) => Surface::new(m),
            None => s,
        })
    }

    fn painted(s: &Surface, smooth: usize, on: impl Fn(DVec3) -> bool) -> Spec {
        Spec::Painted { mask: Arc::new((0..s.m.t.len()).map(|t| on(s.m.centroid(t))).collect()), smooth, flat: false, shift: Default::default() }
    }

    fn whole(s: &Arc<Surface>, p: &Plan, count: usize) {
        assert_eq!((p.pieces.parts.len(), p.left.len()), (count, 0));
        assert!(p.pieces.faces.iter().all(|f| f.a != f.b && f.a < count && f.b < count && p.pieces.positive[f.a] != p.pieces.positive[f.b]));
        let sum: f64 = p.pieces.parts.iter().map(|m| m.volume()).sum();
        assert!((sum - s.m.volume()).abs() < s.m.volume() * 1e-3, "{sum} of {}", s.m.volume());
        let from = Part::new("Block".into(), 0, s.m.clone());
        let (parts, _) = finish(&from, p, &Beside::default());
        assert!(parts.len() == count && parts.iter().all(|p| p.mesh().health().closed() && p.mesh().volume() > 0.0));
    }

    #[test]
    fn parts_that_do_not_touch_come_off_with_one_cut() {
        let arms = [(DVec3::new(-15.0, 6.0, 25.0), DVec3::new(1.0, 14.0, 33.0)), (DVec3::new(39.0, 6.0, 25.0), DVec3::new(55.0, 14.0, 33.0)), (DVec3::new(39.0, 6.0, 5.0), DVec3::new(55.0, 14.0, 13.0))];
        let k = Settings { recess: 0.0, ..Default::default() };
        for fine in [None, Some(2.0)] {
            let s = armed(&arms, fine);
            for smooth in [1, 14] {
                let spec = painted(&s, smooth, |c| c.x < -0.01 || c.x > 40.01);
                whole(&s, &one_by_one(&s, &spec, &k, None).unwrap().unwrap(), 4);
                whole(&s, &plan(&s, &spec, &k).unwrap(), 4);
            }
            // One alone is not several.
            assert!(one_by_one(&s, &painted(&s, 14, |c| c.x < -0.01), &k, None).is_none());
        }
    }

    /// The blocks an arm is made of are one part however many there are.
    #[test]
    fn what_comes_off_together_stays_together() {
        let mut m = box_mesh(DVec3::ZERO, DVec3::new(40.0, 20.0, 40.0));
        for x in [38.0, 52.0] {
            m.append(&box_mesh(DVec3::new(x, 6.0, 25.0), DVec3::new(x + 16.0, 14.0, 33.0)));
        }
        m.append(&box_mesh(DVec3::new(-14.0, 6.0, 25.0), DVec3::new(2.0, 14.0, 33.0)));
        let s = Arc::new(Surface::new(m));
        let spec = painted(&s, 14, |c| c.x < 0.0 || c.x > 40.0 || c.y > 5.0 && c.y < 15.0 && c.z > 24.0 && c.z < 34.0);
        let all = plan(&s, &spec, &Settings::default()).unwrap();
        assert_eq!(all.pieces.parts.len(), 3);
        let Spec::Painted { mask, .. } = &spec else { unreachable!() };
        assert_eq!(by_part(&s, &s.separate_areas(mask), &all.pieces).len(), 2);
    }
}
