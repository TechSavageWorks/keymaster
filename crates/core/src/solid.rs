//! Bridge to the boolean kernel (manifold-rust).

use crate::mesh::TriMesh;
use glam::DVec3;
use manifold_rust::manifold::Manifold;
use manifold_rust::types::{BooleanEngine, Error, MeshGL64, OpType};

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

/// `base` plus every solid in `add`, minus every solid in `cut`.
pub fn combine(base: &TriMesh, add: &[TriMesh], cut: &[TriMesh]) -> Result<TriMesh, String> {
    if add.is_empty() && cut.is_empty() {
        return Ok(base.clone());
    }
    let mut m = to_kernel(base)?;
    for (list, op) in [(add, OpType::Add), (cut, OpType::Subtract)] {
        for s in list {
            m = m.boolean_with_engine(&to_kernel(s)?, op, BooleanEngine::Auto);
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

/// Merges overlapping shells into one solid with a single outer surface.
pub fn unite(m: &TriMesh) -> Result<TriMesh, String> {
    let k = to_kernel(m)?.rebuild_solid(manifold_rust::types::WindingRule::Positive);
    match k.status() {
        Error::NoError if !k.is_empty() => Ok(from_kernel(&k)),
        e => Err(format!("The shells could not be merged ({}).", e.to_str())),
    }
}
