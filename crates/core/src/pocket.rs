//! Pockets for joints whose edge is sturdy already, such as an arm that stands on a flat wall.
//!
//! The part goes on straight down into the other one, in the outline of its own end, and the other
//! one gets a pocket of just that shape. Where something is close by, such as an edge of the model
//! or a gap beside the seam, the pocket keeps clear of it and leaves a ledge there, so it has one
//! depth and a flat floor all over and no thin walls. It is worked out on a grid over the cut face.

use crate::bvh::Bvh;
use crate::cap;
use crate::cut::{CutFace, Pieces};
use crate::mesh::TriMesh;
use crate::recess::{larger, Recess, SMALL};
use crate::shells::tolerance;
use crate::solid;
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::collections::HashMap;

/// Depths tried, as shares of the full one.
const DEPTHS: [f64; 2] = [1.0, 0.6];
/// How far inside the seam the pocket starts. Nobody sees that little, and the two parts still
/// share their edge.
const INSET: f64 = 0.05;
/// The part goes on from this far above the cut face, so both make one solid.
const ROOT: f64 = 0.1;
/// How uneven a face may be for a flat floor, against the depth.
const LEVEL: f64 = 1.0;
/// Share of a face that has to come out level. Single dents say nothing about the rest.
const MOST: f64 = 0.96;
/// Share of the way round that the pocket has to follow. A cut through the middle of a limb has
/// nothing beside it to sink into.
const ROUND: f64 = 0.5;
/// How far the pocket may be from the seam and still follow it, more than the least there is.
const BESIDE: f64 = 0.3;
/// Shortest way round a face worth one, against the depth.
const LEAST: f64 = 8.0;
/// Finest grid, in millimeters, and about how many spots it has at most.
const CELL: f64 = 0.15;
const SPOTS: f64 = 5000.0;
/// Radius of the curves the pocket makes round what is in its way.
const SMOOTH: f64 = 2.5;
/// Directions looked in for what is beside a spot.
const AROUND: usize = 12;
/// Corners that lie this close to a straight line are left out.
const STRAIGHT: f64 = 0.015;

/// A face less even than this gets a level one first.
const EVEN: f64 = 0.02;
/// How far round the seam that reaches, so nothing thin is left standing there.
const OVER: f64 = 0.01;

/// Lets one part of a face into the other. `None` where there is no room for it.
pub(crate) fn pocket(p: &Pieces, i: usize, r: &Recess) -> Option<(CutFace, TriMesh, TriMesh)> {
    let f = &p.faces[i];
    let (pa, pb) = (&p.parts[f.a], &p.parts[f.b]);
    let rim: f64 = (0..f.outline[0].len()).map(|k| f.outline[0][k].distance(f.outline[0][(k + 1) % f.outline[0].len()])).sum();
    let r = Recess { depth: r.depth.min(rim * SMALL * larger(r.depth)), ..*r };
    if rim < r.depth.max(0.5) * LEAST {
        return None;
    }
    let trees = (Bvh::new(pa), Bvh::new(pb));
    DEPTHS.iter().find_map(|k| {
        let r = Recess { depth: r.depth * k, ..r };
        // The part that finds more room in the other one goes in, the smaller one if both do.
        let mut both: Vec<(Plan, bool)> = [true, false]
            .into_iter()
            .filter_map(|a_goes| {
                let (goes, takes) = if a_goes { ((pa, &trees.0), (pb, &trees.1)) } else { ((pb, &trees.1), (pa, &trees.0)) };
                Some((planned(f, goes, takes, &r, if a_goes { 1.0 } else { -1.0 })?, a_goes))
            })
            .collect();
        let small = pa.volume() < pb.volume();
        both.sort_by(|a, b| {
            let near = (a.0.share - b.0.share).abs() < 0.1;
            if near { (b.1 == small).cmp(&(a.1 == small)) } else { b.0.share.total_cmp(&a.0.share) }
        });
        both.into_iter().find_map(|(plan, a_goes)| made(f, (pa, pb), &plan, a_goes))
    })
}

/// The pocket and what goes in it, each a solid that reaches over the cut face.
struct Plan {
    hole: TriMesh,
    plug: TriMesh,
    /// What goes over to the part that goes in, so that the face is level.
    slab: Option<TriMesh>,
    /// The outline of the plug.
    outline: Vec<Vec<DVec2>>,
    skin: TriMesh,
    /// How much of the way round the face it follows.
    share: f64,
}

/// A grid over the face, with a number at every spot: positive inside the pocket.
struct Grid {
    o: DVec2,
    cell: f64,
    w: usize,
    h: usize,
    g: Vec<f64>,
}

impl Grid {
    fn at(&self, i: usize) -> DVec2 {
        self.o + DVec2::new((i % self.w) as f64, (i / self.w) as f64) * self.cell
    }
}

/// `into` is which way along the face's normal the pocket goes.
fn planned(f: &CutFace, goes: (&TriMesh, &Bvh), takes: (&TriMesh, &Bvh), r: &Recess, into: f64) -> Option<Plan> {
    let d = r.depth;
    let (lo, hi) = f.outline[0].iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(a, b), p| (a.min(*p), b.max(*p)));
    let size = hi - lo;
    let cell = (size.x * size.y / SPOTS).sqrt().max(CELL);
    let edges = (SMOOTH / cell).ceil() as usize + 2;
    let (w, h) = ((size.x / cell).ceil() as usize + 1 + edges * 2, (size.y / cell).ceil() as usize + 1 + edges * 2);
    let mut grid = Grid { o: lo - DVec2::splat(cell * edges as f64), cell, w, h, g: vec![] };
    let edge: Vec<f64> = (0..w * h).into_par_iter().map(|i| cap::clearance(grid.at(i), &f.outline)).collect();
    let on: Vec<usize> = (0..w * h).filter(|&i| edge[i] > 0.0).collect();

    // The floor is level, along the plane that fits the face best.
    let level = level(&on.par_iter().map(|&i| (grid.at(i), f.height(grid.at(i)) * into)).collect::<Vec<_>>())?;
    let mut by: Vec<f64> = on.par_iter().map(|&i| f.height(grid.at(i)) * into - level(grid.at(i))).collect();
    by.sort_unstable_by(f64::total_cmp);
    let spot = |k: f64| by[((by.len() - 1) as f64 * k) as usize];
    // How far the face lies off that, and what stands up the most. The floor lies below all of it.
    let (off, top) = ((-spot(1.0 - MOST)).max(spot(MOST)).max(0.0), ROOT - spot(0.0).min(0.0));
    if off > d * LEVEL || top > d * LEVEL * 2.0 || spot(1.0) > off + d - r.gap {
        return None;
    }
    let at = |p: DVec2, z: f64| f.frame.at(p, (level(p) + z) * into);
    let way = f.frame.n * into;
    let (sides, tol) = ((0..AROUND).map(|k| DVec2::from_angle(k as f64 * std::f64::consts::TAU / AROUND as f64)).collect::<Vec<_>>(), tolerance(&takes.0.bounds()));
    let (m, tree) = takes;
    let free = |p: DVec2| {
        let deep = [0.3, 0.6, 1.0].map(|k| k * d + off);
        goes.1.winding(goes.0, at(p, -off - ROOT)) > 0
            && deep.iter().all(|z| tree.winding(m, at(p, *z)) > 0)
            && tree.way_out(m, at(p, deep[0]), way, tol).is_none_or(|t| t > deep[2] - deep[0] + r.wall)
            && deep.iter().all(|z| {
                let o = at(p, *z);
                sides.iter().all(|s| tree.way_out(m, o, f.frame.u * s.x + f.frame.v * s.y, tol).is_none_or(|t| t > z.min(d) - INSET))
            })
    };
    let shut: Vec<bool> = (0..w * h).into_par_iter().map(|i| edge[i] > INSET && !free(grid.at(i))).collect();
    // A ray may graze an edge, so a single spot says nothing.
    let sure = |i: usize| shut[i] && [i - 1, i + 1, i - w, i + w, i - w - 1, i - w + 1, i + w - 1, i + w + 1].iter().filter(|&&k| shut[k]).count() > 1;
    let blocked: Vec<DVec2> = on.iter().filter(|&&i| sure(i)).map(|&i| grid.at(i)).collect();
    let far = |p: DVec2, l: &[DVec2]| l.iter().map(|q| q.distance_squared(p)).fold(f64::INFINITY, f64::min).sqrt();
    // Round what is in the way the line runs smoothly, or its spots would show in it.
    let clear: Vec<f64> = (0..w * h).into_par_iter().map(|i| if edge[i] > -SMOOTH { far(grid.at(i), &blocked) } else { 0.0 }).collect();
    let open: Vec<DVec2> = (0..w * h).filter(|&i| clear[i] > SMOOTH + cell).map(|i| grid.at(i)).collect();
    grid.g = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let round = if clear[i] > SMOOTH + cell { clear[i] - cell } else { SMOOTH - far(grid.at(i), &open) };
            if edge[i] > 0.0 { round.min(edge[i] - INSET) } else { edge[i] - INSET }
        })
        .collect();

    // Only what is wide enough to print, in one piece.
    let wide = r.wall.max(0.4) + r.gap;
    let core = largest(&grid, wide)?;
    let g: Vec<f64> = (0..w * h).into_par_iter().map(|i| if grid.g[i] > 0.0 { grid.g[i].min(wide * 2.0 - far(grid.at(i), &core)) } else { grid.g[i] }).collect();
    grid.g = g;
    let (hole, plug) = (outlined(&grid, 0.0)?, outlined(&grid, r.gap)?);

    let (mut near, mut all) = (0.0, 0.0);
    for l in &f.outline {
        for k in 0..l.len() {
            let (a, b) = (l[k], l[(k + 1) % l.len()]);
            let n = (a.distance(b) / cell).ceil().max(1.0);
            for j in 0..n as usize {
                all += a.distance(b) / n;
                let c = cap::clearance(a.lerp(b, (j as f64 + 0.5) / n), &hole);
                near += if c.abs() < INSET + BESIDE { a.distance(b) / n } else { 0.0 };
            }
        }
    }
    let share = near / all;
    if share < ROUND {
        return None;
    }
    let block = |l: &[Vec<DVec2>], top: f64, low: f64| -> Option<(TriMesh, Vec<[u32; 3]>)> {
        let ring = |z: f64| l.iter().map(|l| l.iter().map(|p| at(*p, z)).collect()).collect::<Vec<Vec<DVec3>>>();
        let t = cap::fill(&ring(0.0), &f.frame, false);
        if t.rough || !t.extra.is_empty() {
            return None;
        }
        let v: Vec<DVec3> = ring(low).into_iter().chain(ring(top)).flatten().collect();
        let n = v.len() as u32 / 2;
        let mut open = t.t.clone();
        let mut from = 0;
        for l in l {
            let k = l.len() as u32;
            for i in 0..k {
                let (a, b) = (from + i, from + (i + 1) % k);
                open.extend([[b, a, a + n], [b, a + n, b + n]]);
            }
            from += k;
        }
        let mut m = TriMesh { v, t: open.clone() };
        m.t.extend(t.t.iter().map(|t| [t[0] + n, t[2] + n, t[1] + n]));
        if m.volume() < 0.0 {
            m.flip();
        }
        m.health().closed().then_some((m, open))
    };
    let deep = off + d;
    // A face that isn't level would leave a thin rim standing round the pocket.
    // Tiny steps in the seam may leave no room for going round it.
    let slab = || [OVER, OVER * 0.3, 0.0].iter().find_map(|by| block(&grown(&f.outline, *by), -top, off));
    let slab = if (top - ROOT).max(spot(1.0)) > EVEN { Some(slab()?.0) } else { None };
    let (plug_block, _) = block(&plug, -off - ROOT, deep - r.gap)?;
    let (hole_block, _) = block(&hole, -top, deep)?;
    // What the face looks like now: the ledge, the wall and the floor.
    let (dish, open) = block(&hole, off, deep)?;
    let mut skin = TriMesh { v: dish.v, t: open };
    let mut ledge: Vec<Vec<DVec3>> = f.outline.iter().map(|l| l.iter().map(|p| at(*p, off)).collect()).collect();
    ledge.push(hole[0].iter().rev().map(|p| at(*p, off)).collect());
    let t = cap::fill(&ledge, &f.frame, false);
    if !t.rough && t.extra.is_empty() {
        skin.append(&TriMesh { v: ledge.concat(), t: t.t });
    }
    skin.compact();
    Some(Plan { hole: hole_block, plug: plug_block, slab, outline: plug, skin, share })
}

fn made(f: &CutFace, (pa, pb): (&TriMesh, &TriMesh), p: &Plan, a_goes: bool) -> Option<(CutFace, TriMesh, TriMesh)> {
    /// How far what closes the pocket again reaches into both parts.
    const HAIR: f64 = 1e-3;
    let (goes, takes) = if a_goes { (pa, pb) } else { (pb, pa) };
    let bridge = solid::bridge(&f.skin, f.frame.n);
    let grown = |m: &TriMesh| {
        let mut m = m.clone();
        let normals = m.vertex_normals();
        m.v.iter_mut().zip(&normals).for_each(|(v, n)| *v += *n * HAIR);
        m
    };
    let one = std::slice::from_ref;
    let (goes_now, takes_now, fill) = if let Some(slab) = &p.slab {
        let all = solid::combine(slab, one(&p.hole), &[]).ok()?;
        let more = solid::combine(&grown(slab), &[grown(&p.hole)], &[]).ok()?;
        let (left, goes) = rayon::join(
            || solid::combine(takes, &[], &[all]).ok(),
            || {
                let fill = solid::common(takes, &more).ok()?;
                // The bridge comes first: a film between two faces that all but agree goes wrong.
                let more = solid::combine(&solid::common(&fill, slab).ok()?, one(&p.plug), &[]).ok()?;
                let more = solid::combine(&bridge, &[more], &[]).ok()?;
                Some((solid::combine(goes, &[more], &[]).ok()?, fill))
            },
        );
        let (goes, fill) = goes?;
        (goes, left?, fill)
    } else {
        let (goes, takes) = rayon::join(|| solid::combine(goes, one(&p.plug), &[]), || solid::combine(takes, &[], one(&p.hole)));
        (goes.ok()?, takes.ok()?, solid::combine(&bridge, &[grown(&p.hole)], &[]).ok()?)
    };
    let good = |m: &TriMesh| m.health().closed() && m.volume() > 0.0;
    if !good(&goes_now) || !good(&takes_now) || goes_now.volume() <= goes.volume() || takes_now.volume() >= takes.volume() {
        return None;
    }
    let face = CutFace { outline: p.outline.clone(), skin: p.skin.clone(), flat: false, fill: Some(fill), ..f.clone() };
    Some(if a_goes { (face, goes_now, takes_now) } else { (face, takes_now, goes_now) })
}

/// The outline of a face, a little larger all round.
fn grown(l: &[Vec<DVec2>], by: f64) -> Vec<Vec<DVec2>> {
    l.iter()
        .enumerate()
        .map(|(k, l)| {
            let mut l = l.clone();
            l.dedup_by(|a, b| a.distance(*b) < 1e-6);
            // Out of the first line, into the others.
            let by = if (cap::signed_area(&l) > 0.0) == (k == 0) { by } else { -by };
            let n = l.len();
            let out = |a: DVec2, b: DVec2| -(b - a).perp().normalize_or_zero();
            (0..n)
                .map(|i| {
                    let (u, v) = (out(l[(i + n - 1) % n], l[i]), out(l[i], l[(i + 1) % n]));
                    l[i] + (u + v) / (1.0 + u.dot(v)).max(0.3) * by
                })
                .collect()
        })
        .collect()
}

/// The plane through spots on a face, as heights.
fn level(l: &[(DVec2, f64)]) -> Option<impl Fn(DVec2) -> f64 + Sync> {
    let n = l.len() as f64;
    if l.len() < 16 {
        return None;
    }
    let (c, z) = l.iter().fold((DVec2::ZERO, 0.0), |(c, z), p| (c + p.0 / n, z + p.1 / n));
    let (mut xx, mut xy, mut yy, mut xz, mut yz) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (p, h) in l {
        let (q, h) = (*p - c, h - z);
        (xx, xy, yy, xz, yz) = (xx + q.x * q.x, xy + q.x * q.y, yy + q.y * q.y, xz + q.x * h, yz + q.y * h);
    }
    let det = xx * yy - xy * xy;
    let by = if det > 1e-9 { DVec2::new(xz * yy - yz * xy, yz * xx - xz * xy) / det } else { DVec2::ZERO };
    Some(move |p: DVec2| z + by.dot(p - c))
}

/// The spots deeper inside than `by`, of the largest piece they make.
fn largest(grid: &Grid, by: f64) -> Option<Vec<DVec2>> {
    let (w, g) = (grid.w, &grid.g);
    let (label, n) = crate::mesh::flood(g.len(), |i, next| {
        if g[i] > by {
            // The grid has a margin, so these are all on it.
            [i - 1, i + 1, i - w, i + w].into_iter().filter(|&k| g[k] > by).for_each(next);
        }
    });
    let mut size = vec![0usize; n];
    (0..g.len()).filter(|&i| g[i] > by).for_each(|i| size[label[i] as usize] += 1);
    let best = (0..n).max_by_key(|&k| size[k]).filter(|&k| size[k] > 0)?;
    Some((0..g.len()).filter(|&i| g[i] > by && label[i] as usize == best).map(|i| grid.at(i)).collect())
}

/// The lines where the grid crosses a value: the outline, then the holes in it.
fn outlined(grid: &Grid, by: f64) -> Option<Vec<Vec<DVec2>>> {
    let (w, h) = (grid.w, grid.h);
    // Corners of the line lie on sides of the grid, named after their first spot.
    let mut next: HashMap<usize, usize> = HashMap::new();
    let on = |i: usize| grid.g[i] > by;
    for y in 0..h - 1 {
        for x in 0..w - 1 {
            let i = y * w + x;
            let c = [i, i + 1, i + w + 1, i + w];
            let side = [i * 2, (i + 1) * 2 + 1, (i + w) * 2, i * 2 + 1];
            let is = c.map(on);
            // Round the square, the inside on the left: from where the line goes out to where it comes in.
            let outs: Vec<usize> = (0..4).filter(|&k| is[k] && !is[(k + 1) % 4]).collect();
            for k in outs {
                let j = (1..4).map(|j| (k + j) % 4).find(|&j| !is[j] && is[(j + 1) % 4]).unwrap();
                next.insert(side[k], side[j]);
            }
        }
    }
    let place = |s: usize| {
        let (a, b) = (s / 2, if s % 2 == 0 { s / 2 + 1 } else { s / 2 + w });
        let (u, v) = (grid.g[a] - by, grid.g[b] - by);
        grid.at(a).lerp(grid.at(b), (u / (u - v)).clamp(0.02, 0.98))
    };
    let mut loops: Vec<Vec<DVec2>> = Vec::new();
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    for s in starts {
        let (mut l, mut at) = (Vec::new(), s);
        while let Some(n) = next.remove(&at) {
            l.push(place(at));
            at = n;
        }
        let l = plain(&l);
        if l.len() > 2 && cap::signed_area(&l).abs() > grid.cell * grid.cell * 4.0 {
            loops.push(l);
        }
    }
    let k = (0..loops.len()).max_by(|&a, &b| cap::signed_area(&loops[a]).abs().total_cmp(&cap::signed_area(&loops[b]).abs()))?;
    let mut out = vec![loops.swap_remove(k)];
    if cap::signed_area(&out[0]) < 0.0 {
        out[0].reverse();
    }
    for mut l in loops.into_iter().filter(|l| cap::inside(l[0], &out[0])).collect::<Vec<_>>() {
        if cap::signed_area(&l) > 0.0 {
            l.reverse();
        }
        out.push(l);
    }
    Some(out)
}

/// A closed line without the corners it doesn't need.
fn plain(l: &[DVec2]) -> Vec<DVec2> {
    fn run(l: &[DVec2], out: &mut Vec<DVec2>) {
        let (a, b) = (l[0], l[l.len() - 1]);
        let off = |p: DVec2| {
            let d = b - a;
            p.distance(a + d * ((p - a).dot(d) / d.length_squared().max(1e-18)).clamp(0.0, 1.0))
        };
        match (1..l.len() - 1).map(|i| (off(l[i]), i)).max_by(|a, b| a.0.total_cmp(&b.0)) {
            Some((d, i)) if d > STRAIGHT => {
                run(&l[..=i], out);
                run(&l[i..], out);
            }
            _ => out.push(a),
        }
    }
    if l.len() < 4 {
        return l.to_vec();
    }
    // It starts at a corner, the spot furthest from any other.
    let far = |p: DVec2| (0..l.len()).max_by(|&a, &b| l[a].distance_squared(p).total_cmp(&l[b].distance_squared(p))).unwrap();
    let a = far(l[0]);
    let mut l: Vec<DVec2> = [&l[a..], &l[..a]].concat();
    let b = (0..l.len()).max_by(|&i, &j| l[i].distance_squared(l[0]).total_cmp(&l[j].distance_squared(l[0]))).unwrap();
    l.push(l[0]);
    let mut out = Vec::new();
    run(&l[..=b], &mut out);
    run(&l[b..], &mut out);
    out
}
