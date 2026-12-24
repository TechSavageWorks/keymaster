//! Makes the dragon used in tests on real builds and in the screenshots.
//! `cargo run --release -p keymaster-core --example sample -- dragon.stl [height in mm] [cells]`

use keymaster_core::glam::{dvec3, DVec3};
use keymaster_core::io::stl_bytes;
use keymaster_core::mesh::TriMesh;
use rayon::prelude::*;
use std::collections::HashMap;

mod dragon;
use dragon::{Dragon, HI, LO};

/// Cells in a block: blocks far from the skin are skipped whole.
const B: usize = 8;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let height: f64 = a.get(1).and_then(|x| x.parse().ok()).unwrap_or(150.0);
    let cells: usize = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(240);
    let h = (HI.z - LO.z) / cells as f64;
    let n = ((HI - LO) / h).ceil().as_uvec3() + 2;
    let (nx, ny, nz) = (n.x as usize, n.y as usize, n.z as usize);
    let at = |i: usize, j: usize, k: usize| LO + dvec3(i as f64, j as f64, k as f64) * h;
    let dragon = Dragon::new();
    // Values at the grid's corners.
    let mut val = vec![1f32; nx * ny * nz];
    val.par_chunks_mut(nx * ny * B).enumerate().for_each(|(c, part)| {
        for (y, x) in (0..ny).step_by(B).flat_map(|y| (0..nx).step_by(B).map(move |x| (y, x))) {
            let mid = at(x, y, c * B) + DVec3::splat((B - 1) as f64 * 0.5 * h);
            let d = dragon.distance(mid);
            let near = d.abs() < B as f64 * h * 1.3 + 0.12;
            for k in 0..part.len() / (nx * ny) {
                for j in y..(y + B).min(ny) {
                    for i in x..(x + B).min(nx) {
                        part[(k * ny + j) * nx + i] = if near { dragon.distance(at(i, j, c * B + k)) } else { d } as f32;
                    }
                }
            }
        }
    });
    let id = |i: usize, j: usize, k: usize| (k * ny + j) * nx + i;
    // Marching tetrahedra: always closed, whatever the shape.
    let mut points: Vec<DVec3> = vec![];
    let mut seen: HashMap<(usize, usize), u32> = HashMap::new();
    let mut tris = vec![];
    const TETS: [[usize; 4]; 6] = [[0, 1, 3, 7], [0, 3, 2, 7], [0, 2, 6, 7], [0, 6, 4, 7], [0, 4, 5, 7], [0, 5, 1, 7]];
    for k in 0..nz - 1 {
        for j in 0..ny - 1 {
            for i in 0..nx - 1 {
                let c: [(usize, DVec3); 8] = std::array::from_fn(|b| {
                    let (x, y, z) = (i + (b & 1), j + (b >> 1 & 1), k + (b >> 2));
                    (id(x, y, z), at(x, y, z))
                });
                let inside = c.iter().filter(|x| val[x.0] < 0.0).count();
                if inside == 0 || inside == 8 {
                    continue;
                }
                let mut edge = |a: usize, b: usize| {
                    let (p, q) = if c[a].0 < c[b].0 { (c[a], c[b]) } else { (c[b], c[a]) };
                    *seen.entry((p.0, q.0)).or_insert_with(|| {
                        let (u, w) = (val[p.0] as f64, val[q.0] as f64);
                        points.push(p.1.lerp(q.1, (u / (u - w)).clamp(0.02, 0.98)));
                        points.len() as u32 - 1
                    })
                };
                for t in TETS {
                    let (i, o): (Vec<usize>, Vec<usize>) = t.iter().partition(|&&v| val[c[v].0] < 0.0);
                    if i.is_empty() || o.is_empty() {
                        continue;
                    }
                    let (from, to) = (c[i[0]].1, c[o[0]].1);
                    let mut put = |a: u32, b: u32, c: u32| tris.push((a, b, c, from, to));
                    match i.len() {
                        1 => put(edge(i[0], o[0]), edge(i[0], o[1]), edge(i[0], o[2])),
                        3 => put(edge(i[0], o[0]), edge(i[2], o[0]), edge(i[1], o[0])),
                        2 => {
                            let q = [edge(i[0], o[0]), edge(i[0], o[1]), edge(i[1], o[1]), edge(i[1], o[0])];
                            put(q[0], q[1], q[2]);
                            put(q[0], q[2], q[3]);
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    // Face away from the corner that is inside.
    let tris = tris
        .into_iter()
        .map(|(a, b, c, from, to)| {
            let [p, q, r] = [a, b, c].map(|i| points[i as usize]);
            let n = (q - p).cross(r - p);
            let away = if n.dot(p - from).abs() > n.dot(to - p).abs() { p - from } else { to - p };
            if n.dot(away) < 0.0 { [a, c, b] } else { [a, b, c] }
        })
        .collect();
    let low = points.iter().fold(f64::INFINITY, |a, p| a.min(p.z));
    let high = points.iter().fold(f64::NEG_INFINITY, |a, p| a.max(p.z));
    let s = height / (high - low);
    points.iter_mut().for_each(|p| *p = (*p - DVec3::Z * low) * s);
    let (mesh, _) = keymaster_core::repair::repair(TriMesh { v: points, t: tris });
    println!("{} triangles, {:.0} mm3, closed {}", mesh.t.len(), mesh.volume(), mesh.health().closed());
    std::fs::write(a.first().map_or("dragon.stl", |x| x), stl_bytes(&mesh)).unwrap();
}
