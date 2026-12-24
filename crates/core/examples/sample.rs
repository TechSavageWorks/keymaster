//! Makes the little dragon used in tests on real builds and in the screenshots.
//! `cargo run --release -p keymaster-core --example sample -- dragon.stl [height in mm] [cells]`

use keymaster_core::glam::{dvec3, DVec3};
use keymaster_core::io::stl_bytes;
use keymaster_core::mesh::TriMesh;
use std::collections::HashMap;

fn cone(p: DVec3, a: DVec3, b: DVec3, ra: f64, rb: f64) -> f64 {
    let t = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
    p.distance(a.lerp(b, t)) - (ra + (rb - ra) * t)
}
fn ball(p: DVec3, c: DVec3, r: DVec3) -> f64 {
    let k = (p - c) / r;
    (k.length() - 1.0) * r.min_element() * (0.6 + 0.4 * k.length().min(1.0))
}
fn join(a: f64, b: f64, k: f64) -> f64 {
    let h = (0.5 + 0.5 * (b - a) / k).clamp(0.0, 1.0);
    b + (a - b) * h - k * h * (1.0 - h)
}

fn dragon(p: DVec3) -> f64 {
    let m = dvec3(p.x.abs(), p.y, p.z); // left and right are alike
    let v = dvec3;
    let mut d = ball(p, v(0.0, 0.0, 2.6), v(1.35, 1.2, 1.75));
    d = join(d, cone(p, v(0.0, -0.1, 4.0), v(0.0, -0.45, 5.3), 0.72, 0.62), 0.5);
    d = join(d, ball(p, v(0.0, -0.65, 6.1), v(1.05, 1.05, 0.95)), 0.35);
    d = join(d, ball(p, v(0.0, -1.7, 5.85), v(0.72, 0.8, 0.5)), 0.4);
    d = join(d, cone(m, v(0.42, 0.0, 6.75), v(0.85, 0.75, 7.9), 0.3, 0.07), 0.15);
    d = join(d, cone(m, v(0.85, -0.45, 6.2), v(1.65, 0.1, 6.5), 0.3, 0.08), 0.2);
    d = join(d, cone(m, v(1.0, -0.2, 3.7), v(2.15, -0.75, 3.55), 0.45, 0.33), 0.25);
    d = join(d, cone(m, v(2.15, -0.75, 3.55), v(2.75, -1.35, 4.5), 0.33, 0.24), 0.12);
    for a in [-0.5f64, 0.0, 0.5] {
        d = join(d, cone(m, v(2.75, -1.35, 4.5), v(2.8 + 0.42 * a, -1.6 + 0.2 * a.abs(), 5.05), 0.18, 0.05), 0.1);
    }
    d = join(d, ball(m, v(1.0, -0.05, 1.45), v(0.8, 0.95, 1.0)), 0.3);
    d = join(d, cone(m, v(1.1, -0.1, 1.2), v(1.15, -0.1, 0.45), 0.5, 0.42), 0.2);
    d = join(d, ball(m, v(1.15, -0.5, 0.38), v(0.58, 0.95, 0.42)), 0.15);
    let tail = |t: f64| v(1.9 * (t * 2.6).sin() * t, 0.8 + 3.2 * t, 1.5 - 1.25 * t.powf(0.6) + 1.5 * t.powi(4));
    for i in 0..14 {
        let (a, b) = (i as f64 / 14.0, (i + 1) as f64 / 14.0);
        d = join(d, cone(p, tail(a), tail(b), 0.82 - 0.66 * a, 0.82 - 0.66 * b), 0.08);
    }
    // Wings: three fingers with skin between them.
    let (root, wrist) = (v(0.5, 0.9, 3.9), v(2.0, 1.75, 5.6));
    d = join(d, cone(m, root, wrist, 0.3, 0.2), 0.25);
    let tips = [v(4.3, 2.3, 6.3), v(4.1, 2.3, 4.4), v(2.7, 1.9, 3.2)];
    for t in tips {
        d = join(d, cone(m, wrist, t, 0.18, 0.06), 0.08);
    }
    for (a, b) in [(tips[0], tips[1]), (tips[1], tips[2]), (tips[2], root)] {
        d = join(d, triangle(m, wrist, a, b.lerp(wrist, 0.06)) - 0.09, 0.08);
    }
    for i in 0..9 {
        let t = i as f64 / 8.0;
        let at = if t < 0.6 { v(0.0, 0.35 + 1.1 * (t / 0.6 * 3.0).sin().max(0.0) * 0.8, 6.6 - 4.2 * t / 0.6) } else { tail((t - 0.6) / 0.4 * 0.75) + v(0.0, 0.0, 0.45) };
        let s = 0.36 - 0.2 * t;
        d = join(d, cone(p, at, at + v(0.0, 0.5, 0.55) * (1.2 - t * 0.7), s, 0.05), 0.12);
    }
    // Eyes, nostrils and belly bands.
    d = join(d, (m - v(0.52, -1.35, 6.45)).length() - 0.23, 0.04);
    d = d.max(0.09 - (m - v(0.25, -2.45, 6.05)).length());
    if p.y < -0.6 && p.z > 1.4 && p.z < 4.4 && p.x.abs() < 0.9 {
        let w = (1.0 - (p.x / 0.9).powi(2)) * ((-0.6 - p.y) * 3.0).min(1.0);
        d += 0.035 * w * (p.z * 13.0).sin().max(0.0);
    }
    d.max(-p.z + 0.12)
}

fn triangle(p: DVec3, a: DVec3, b: DVec3, c: DVec3) -> f64 {
    keymaster_core::bvh::closest_on_tri(p, [a, b, c]).distance(p)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let height: f64 = a.get(1).and_then(|x| x.parse().ok()).unwrap_or(120.0);
    let cells: usize = a.get(2).and_then(|x| x.parse().ok()).unwrap_or(240);
    let (lo, hi) = (dvec3(-4.9, -3.2, -0.2), dvec3(4.9, 4.9, 8.4));
    let h = (hi.z - lo.z) / cells as f64;
    let n = ((hi - lo) / h).ceil().as_uvec3() + 2;
    let (nx, ny, nz) = (n.x as usize, n.y as usize, n.z as usize);
    let at = |i: usize, j: usize, k: usize| lo + dvec3(i as f64, j as f64, k as f64) * h;
    // Values at the grid's corners, four slabs at a time.
    let mut val = vec![0f32; nx * ny * nz];
    std::thread::scope(|s| {
        for (c, part) in val.chunks_mut(nx * ny * nz.div_ceil(4)).enumerate() {
            s.spawn(move || {
                for (q, x) in part.iter_mut().enumerate() {
                    let k = c * nz.div_ceil(4) + q / (nx * ny);
                    *x = dragon(lo + dvec3((q % nx) as f64, (q / nx % ny) as f64, k as f64) * h) as f32;
                }
            });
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
    let mesh = TriMesh { v: points, t: tris };
    println!("{} triangles, {:.0} mm3, closed {}", mesh.t.len(), mesh.volume(), mesh.health().closed());
    std::fs::write(a.first().map_or("dragon.stl", |x| x), stl_bytes(&mesh)).unwrap();
}
