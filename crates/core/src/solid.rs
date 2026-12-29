//! Bridge to the boolean kernel (manifold-rust).

use crate::bvh::Bvh;
use crate::mesh::{Aabb, TriMesh};
use glam::{DAffine3, DVec3};
use manifold_rust::manifold::Manifold;
use manifold_rust::types::{BooleanEngine, Error, MeshGL64, OpType};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};

fn to_kernel(m: &TriMesh) -> Result<Manifold, String> {
    let gl = MeshGL64 {
        num_prop: 3,
        vert_properties: m.v.iter().flat_map(|p| [p.x, p.y, p.z]).collect(),
        tri_verts: m.t.iter().flat_map(|t| t.map(|k| k as u64)).collect(),
        ..Default::default()
    };
    let strict = Manifold::from_mesh_gl64(&gl);
    if strict.status() == Error::NoError {
        return Ok(strict);
    }
    let soup = Manifold::from_mesh_gl64_robust(&gl);
    match soup.status() {
        Error::NoError => Ok(soup),
        e => Err(format!("The part isn't a closed solid ({}).", e.to_str())),
    }
}

fn from_kernel(m: &Manifold) -> TriMesh {
    let gl = m.get_mesh_gl64(-1);
    let n = gl.num_prop as usize;
    // Vertices split for properties are stitched back together.
    let mut remap: Vec<u32> = (0..gl.num_vert() as u32).collect();
    for (f, t) in gl.merge_from_vert.iter().zip(&gl.merge_to_vert) {
        remap[*f as usize] = *t as u32;
    }
    let mut out = TriMesh {
        v: gl.vert_properties.chunks_exact(n).map(|p| DVec3::new(p[0], p[1], p[2])).collect(),
        t: gl
            .tri_verts
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]].map(|k| remap[k as usize]))
            .collect(),
    };
    out.compact();
    out
}

/// From this many loose shells on, only those a tool reaches go to the kernel.
const MANY: usize = 48;

/// A solid of many loose shells as the ones that reach into the tools' boxes and the rest. The
/// kernel takes all memory there is when a sculpt of thousands of shells goes in whole, and what a
/// tool doesn't reach comes out as it went in anyway. `None` where there are few.
fn reached(base: &TriMesh, tools: &[&TriMesh]) -> Option<(TriMesh, TriMesh)> {
    let (of, n) = base.shells(&base.neighbors());
    if n < MANY {
        return None;
    }
    let mut size = vec![Aabb::EMPTY; n];
    for (t, s) in of.iter().enumerate() {
        base.tri(t).into_iter().for_each(|p| size[*s as usize].add(p));
    }
    let boxes: Vec<Aabb> = tools.iter().map(|t| t.bounds().grown(1e-3)).collect();
    let hit: Vec<bool> = size.iter().map(|b| boxes.iter().any(|t| t.overlaps(b))).collect();
    let part = |want: bool| base.subset((0..base.t.len()).filter(|t| hit[of[*t] as usize] == want));
    Some((part(true), part(false)))
}

/// `base` plus every solid in `add`, minus every solid in `cut`.
pub fn combine(base: &TriMesh, add: &[TriMesh], cut: &[TriMesh]) -> Result<TriMesh, String> {
    if add.is_empty() && cut.is_empty() {
        return Ok(base.clone());
    }
    let tools: Vec<&TriMesh> = add.iter().chain(cut).collect();
    if let Some((near, rest)) = reached(base, &tools) {
        let mut out = match (near.t.is_empty(), add.is_empty()) {
            (false, _) => combine_all(&near, add, cut)?,
            // Nothing there to cut from, and what is added stands by itself.
            (true, false) => combine_all(&add[0], &add[1..], cut)?,
            (true, true) => TriMesh::default(),
        };
        out.append(&rest);
        return Ok(out);
    }
    combine_all(base, add, cut)
}

/// The same solids in as few meshes as it takes, so that a large model is worked through less often.
/// Only what is clear of each other shares one, and what isn't keeps its order.
fn apart(list: &[TriMesh]) -> Vec<TriMesh> {
    let mut all: Vec<(TriMesh, Vec<Aabb>)> = Vec::new();
    for m in list {
        let b = m.bounds().grown(0.01);
        let at = all.iter().rposition(|(_, l)| l.iter().any(|o| o.overlaps(&b))).map_or(0, |i| i + 1);
        if at == all.len() {
            all.push(Default::default());
        }
        all[at].0.append(m);
        all[at].1.push(b);
    }
    all.into_iter().map(|a| a.0).collect()
}

fn combine_all(base: &TriMesh, add: &[TriMesh], cut: &[TriMesh]) -> Result<TriMesh, String> {
    if add.is_empty() && cut.is_empty() {
        return Ok(base.clone());
    }
    let mut m = to_kernel(base)?;
    for (list, op) in [(add, OpType::Add), (cut, OpType::Subtract)] {
        for s in apart(list) {
            m = m.boolean_with_engine(&to_kernel(&s)?, op, BooleanEngine::Auto);
            if m.status() != Error::NoError {
                return Err(format!("A joint could not be built ({}).", m.status().to_str()));
            }
        }
    }
    if m.is_empty() {
        return Err("A joint could not be built.".into());
    }
    Ok(from_kernel(&m))
}

/// What two solids have in common.
pub fn common(a: &TriMesh, b: &TriMesh) -> Result<TriMesh, String> {
    if let Some((near, _)) = reached(b, &[a]) {
        return if near.t.is_empty() { Err("Nothing in common.".into()) } else { common_all(a, &near) };
    }
    common_all(a, b)
}

fn common_all(a: &TriMesh, b: &TriMesh) -> Result<TriMesh, String> {
    let m = to_kernel(a)?.boolean_with_engine(&to_kernel(b)?, OpType::Intersect, BooleanEngine::Auto);
    match m.status() {
        Error::NoError if !m.is_empty() => Ok(from_kernel(&m)),
        e => Err(e.to_str().into()),
    }
}

/// What it takes to close a cut again: solids that fill the room its keys took, and one a
/// hair thick that bridges the cut face itself.
#[derive(Clone, Debug, Default)]
pub struct Seam {
    pub keys: Vec<TriMesh>,
    pub bridge: TriMesh,
    /// What fills the places of chips, see `chips`. They reach up to the surface.
    pub mends: Vec<TriMesh>,
    /// What fills the room between two faces that were shaped by hand, see `shape`.
    pub sheet: Option<TriMesh>,
    /// For a joint that moves: a spot in each of both parts. The mends then hold all that was there
    /// before, and go back in where both spots are solid.
    pub between: Option<[DVec3; 2]>,
}

impl Seam {
    pub fn transformed(&self, m: &DAffine3) -> Seam {
        let all = |l: &[TriMesh]| l.iter().map(|k| k.transformed(m)).collect();
        Seam { keys: all(&self.keys), bridge: self.bridge.transformed(m), mends: all(&self.mends), sheet: self.sheet.as_ref().map(|s| s.transformed(m)), between: self.between.map(|l| l.map(|p| m.transform_point3(p))) }
    }
}

/// Half the thickness of a bridge.
const HAIR: f64 = 1e-3;

/// A lens over a cut face: thin inside, nothing at the rim. The two faces of a cut agree
/// only up to rounding, so without it a crack with no thickness could stay in the solid.
pub fn bridge(skin: &TriMesh, n: DVec3) -> TriMesh {
    let edge = |a: u32, b: u32| (a.min(b), a.max(b));
    let mut uses: HashMap<(u32, u32), u32> = HashMap::new();
    for t in &skin.t {
        (0..3).for_each(|k| *uses.entry(edge(t[k], t[(k + 1) % 3])).or_default() += 1);
    }
    let rim: HashSet<u32> = uses.iter().filter(|e| *e.1 == 1).flat_map(|e| [e.0 .0, e.0 .1]).collect();
    // Every triangle is split round its middle, so nothing but the rim itself has no thickness.
    let mut v = skin.v.clone();
    let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
    let mut t = Vec::with_capacity(skin.t.len() * 6);
    for c in &skin.t {
        let m = v.len() as u32;
        v.push(c.iter().map(|&k| skin.v[k as usize]).sum::<DVec3>() / 3.0);
        for k in 0..3 {
            let (a, b) = (c[k], c[(k + 1) % 3]);
            if uses[&edge(a, b)] == 1 {
                t.push([a, b, m]);
                continue;
            }
            let h = *mids.entry(edge(a, b)).or_insert_with(|| {
                v.push((skin.v[a as usize] + skin.v[b as usize]) * 0.5);
                v.len() as u32 - 1
            });
            t.extend([[a, h, m], [h, b, m]]);
        }
    }
    let below = v.len() as u32;
    let low = |k: u32| if rim.contains(&k) { k } else { k + below };
    let under: Vec<[u32; 3]> = t.iter().map(|t| [low(t[0]), low(t[2]), low(t[1])]).collect();
    let up = |s: f64| {
        let rim = &rim;
        move |(k, p): (usize, &DVec3)| if rim.contains(&(k as u32)) { *p } else { *p + n * (HAIR * s) }
    };
    let mut all: Vec<DVec3> = v.iter().enumerate().map(up(1.0)).collect();
    all.extend(v.iter().enumerate().map(up(-1.0)));
    t.extend(under);
    TriMesh::from_shared(&all, t)
}

/// How far a bridge may reach into each part where their faces have come apart. Welding and
/// booleans can move a corner of a face by a hundredth of a millimeter.
const APART: f64 = 0.05;

/// A bridge that reaches further into both parts. The rim stays where it is, since the surfaces
/// above and below it cancel out there, and beside it the bridge rises gently, or it would come
/// out of a sharp edge.
fn swollen(m: &TriMesh) -> TriMesh {
    let mut out = vec![(DVec3::ZERO, 0.0, f64::MAX); m.v.len()];
    for (i, t) in m.t.iter().enumerate() {
        let c = m.cross(i);
        for k in 0..3 {
            let o = &mut out[t[k] as usize];
            o.0 += c;
            o.1 += c.length();
            let long = |j: usize| m.v[t[k] as usize].distance(m.v[t[j] as usize]);
            o.2 = o.2.min(long((k + 1) % 3)).min(long((k + 2) % 3));
        }
    }
    let far = |(n, size, edge): &(DVec3, f64, f64)| *n * ((edge * 0.1).min(APART) / size.max(1e-12));
    let v: Vec<DVec3> = m.v.iter().zip(&out).map(|(p, o)| *p + far(o)).collect();
    TriMesh::from_shared(&v, m.t.clone())
}

/// Makes one solid of several parts. Where parts were cut from each other the cut closes
/// again, keys and all, while hollows that belong to the model stay.
pub fn rejoin(parts: &[&TriMesh], seams: &[&Seam]) -> Result<TriMesh, String> {
    let (first, rest) = parts.split_first().ok_or("Nothing to combine.")?;
    let trees: Vec<Bvh> = parts.par_iter().map(|m| Bvh::new(m)).collect();
    // Only seams with a part on both sides have solid all round. Corners can lie on the seam
    // or the surface, middles of triangles don't. Bridges run across keys and through what was
    // shaped by hand, so those count too.
    let mut fill: Vec<TriMesh> = Vec::new();
    let mut key_trees: Vec<Bvh> = Vec::new();
    for stage in 0..3 {
        // What else closes the same seam stands beside it: what fills a pocket goes round the
        // keys and round what was shaped on its floor, and none of them lies in a part there.
        let fits = |k: &TriMesh, beside: &[&TriMesh]| {
            let next: Vec<(&TriMesh, Bvh)> = beside.iter().map(|m| (*m, Bvh::new(m))).collect();
            let solid = |p: DVec3| {
                parts.iter().zip(&trees).any(|(m, t)| t.winding(m, p) > 0)
                    || fill.iter().zip(&key_trees).any(|(m, t)| t.winding(m, p) > 0)
                    || next.iter().any(|(m, t)| t.winding(m, p) > 0)
            };
            // By size: where it comes out at the seam it can have many tiny triangles, and a
            // pocket that was left open for those would be a slit all through the solid.
            let size = |i: usize| k.cross(i).length();
            let held: f64 = (0..k.t.len()).into_par_iter().filter(|&i| solid(k.centroid(i))).map(size).sum();
            held > (0..k.t.len()).map(size).sum::<f64>() * 0.95
        };
        let mut got: Vec<TriMesh> = Vec::new();
        let mut mends: Vec<TriMesh> = Vec::new();
        for s in seams.iter().filter(|s| s.between.is_none()) {
            let sheet: Vec<&TriMesh> = s.sheet.iter().collect();
            match stage {
                0 => got.extend(s.keys.iter().filter(|k| fits(k, &[&sheet[..], &[&s.bridge]].concat())).cloned()),
                1 => got.extend(s.sheet.iter().filter(|k| fits(k, &[&s.bridge])).cloned()),
                // Every change to a part can leave its cut face a little off the plane, so what
                // is too thin to reach both parts is tried once more, a little thicker.
                _ => {
                    let thicker = || Some(swollen(&s.bridge)).filter(|b| fits(b, &sheet));
                    if let Some(b) = Some(s.bridge.clone()).filter(|b| fits(b, &sheet)).or_else(thicker) {
                        got.push(b);
                        mends.extend(s.mends.iter().cloned());
                    }
                }
            }
        }
        key_trees.extend(got.iter().map(Bvh::new));
        fill.extend(got);
        fill.extend(mends);
    }
    let solid = |p: DVec3| parts.iter().zip(&trees).any(|(m, t)| t.winding(m, p) > 0);
    for s in seams.iter().filter(|s| s.between.is_some_and(|l| l.into_iter().all(solid))) {
        fill.extend(s.mends.iter().cloned().chain([s.bridge.clone()]));
    }
    // They go in before the parts meet. Joining the parts first would leave a film between
    // the two cut faces, and booleans on a film go wrong.
    let m = combine(first, &fill, &[])?;
    let rest: Vec<TriMesh> = rest.iter().map(|m| (*m).clone()).collect();
    let m = combine(&m, &rest, &[])?;
    // Specks of nothing between two fills. Real hollows stay.
    let m = without_pockets(m.clone(), &m);
    if m.health().closed() && m.volume() > 0.0 {
        Ok(m)
    } else {
        Err("These parts could not be made into one solid.".into())
    }
}

/// The same solid without the needles that putting parts together leaves along their old seams.
/// The surface moves by `by` at most. `None` where that changes nothing.
pub fn plainer(m: &TriMesh, by: f64) -> Option<TriMesh> {
    let r = from_kernel(&to_kernel(m).ok()?.as_original().simplify(by));
    let near = |a: f64, b: f64| (a - b).abs() <= b.abs() * 1e-3 + 1e-9;
    (r.t.len() < m.t.len() && r.health().closed() && near(r.volume(), m.volume())).then_some(r)
}

/// Merges overlapping shells into one solid with a single outer surface.
pub fn unite(m: &TriMesh) -> Result<TriMesh, String> {
    let k = to_kernel(m)?.rebuild_solid(manifold_rust::types::WindingRule::Positive);
    match k.status() {
        Error::NoError if !k.is_empty() => Ok(without_pockets(from_kernel(&k), m)),
        e => Err(format!("The shells could not be merged ({}).", e.to_str())),
    }
}

/// The largest pocket that is filled, against the solid round it. More than that is a room
/// someone made.
const POCKET: f64 = 0.03;

/// A sealed hollow thinner than this on average, in mm, is a leftover of closing a cut again.
const FILM: f64 = 0.08;

/// Fills the small sealed pockets that melting shells together leaves where they don't quite
/// meet, since resin can't get out of those, and drops flaps with no thickness. `was` is the
/// solid before: hollows it already had belong to the model.
pub fn without_pockets(m: TriMesh, was: &TriMesh) -> TriMesh {
    let shells = |m: &TriMesh| {
        let (label, n) = m.shells(&m.neighbors());
        let mut all = vec![(0.0, Aabb::EMPTY, 0.0); n];
        for (t, &l) in m.t.iter().zip(&label) {
            let [a, b, c] = t.map(|k| m.v[k as usize]);
            let s = &mut all[l as usize];
            s.0 += a.dot(b.cross(c)) / 6.0;
            s.2 += (b - a).cross(c - a).length() / 2.0;
            [a, b, c].into_iter().for_each(|p| s.1.add(p));
        }
        (label, all)
    };
    let (label, now) = shells(&m);
    if now.len() < 2 {
        return m;
    }
    let total = m.volume();
    let least = total * 1e-7;
    let hollows: Vec<Aabb> = shells(was).1.into_iter().filter(|s| s.0 < -least).map(|s| s.1).collect();
    let drop: Vec<bool> = now
        .iter()
        .map(|(v, b, area)| {
            let film = -v * 2.0 < area * FILM;
            v.abs() < least || *v < 0.0 && -v < total * POCKET && (film || !hollows.iter().any(|h| h.overlaps(b)))
        })
        .collect();
    if !drop.contains(&true) {
        return m;
    }
    let rest = m.subset((0..m.t.len()).filter(|&i| !drop[label[i] as usize]));
    // A shell that shares an edge with another can't always go by itself.
    if rest.health().closed() { rest } else { m }
}
