//! Made-up shapes with the features real sculpts have.
#![allow(dead_code)]
use keymaster_core::glam::DVec3;
use keymaster_core::mesh::{box_mesh, TriMesh};

pub fn cube(s: f64) -> TriMesh {
    box_mesh(DVec3::splat(-s / 2.0), DVec3::splat(s / 2.0))
}

/// Closed tube of round sections along a path of (center, radius).
pub fn tube(path: &[(DVec3, f64)], n: usize) -> TriMesh {
    let mut m = TriMesh::default();
    let mut u = DVec3::ZERO;
    for (i, &(c, r)) in path.iter().enumerate() {
        let a = path[i.saturating_sub(1)].0;
        let b = path[(i + 1).min(path.len() - 1)].0;
        let d = (b - a).normalize();
        u = if i == 0 { d.any_orthonormal_vector() } else { (u - d * u.dot(d)).normalize() };
        let v = d.cross(u);
        for k in 0..n {
            let a = std::f64::consts::TAU * k as f64 / n as f64;
            m.v.push(c + (u * a.cos() + v * a.sin()) * r);
        }
    }
    let n = n as u32;
    let rows = path.len() as u32;
    let (lo, hi) = (m.v.len() as u32, m.v.len() as u32 + 1);
    m.v.push(path[0].0);
    m.v.push(path[path.len() - 1].0);
    for k in 0..n {
        let j = (k + 1) % n;
        m.t.push([lo, j, k]);
        m.t.push([hi, (rows - 1) * n + k, (rows - 1) * n + j]);
        for r in 0..rows - 1 {
            let (a, b) = (r * n, (r + 1) * n);
            m.t.push([a + k, a + j, b + j]);
            m.t.push([a + k, b + j, b + k]);
        }
    }
    m
}

pub fn ball(c: DVec3, r: f64, n: usize) -> TriMesh {
    let path: Vec<(DVec3, f64)> = (0..=n)
        .map(|i| {
            let a = std::f64::consts::PI * (i as f64 / n as f64 * 0.98 + 0.01);
            (c - DVec3::Z * (r * a.cos()), r * a.sin())
        })
        .collect();
    tube(&path, n * 2)
}

pub fn joined(list: &[TriMesh]) -> TriMesh {
    let mut m = TriMesh::default();
    list.iter().for_each(|l| m.append(l));
    m
}

/// A figure from overlapping shells: body, head, two arms and two legs.
pub fn figure() -> TriMesh {
    let limb = |a: DVec3, b: DVec3, r0: f64, r1: f64| {
        let path: Vec<_> = (0..=24)
            .map(|i| {
                let t = i as f64 / 24.0;
                (a.lerp(b, t), (r0 + (r1 - r0) * t) * (1.0 + 0.12 * (t * 9.0).sin()))
            })
            .collect();
        tube(&path, 40)
    };
    let v = DVec3::new;
    joined(&[
        limb(v(0., 0., 40.), v(0., 0., 80.), 13., 15.),
        ball(v(0., 0., 94.), 11., 24),
        limb(v(0., 0., 78.), v(0., 0., 88.), 6., 6.),
        limb(v(11., 0., 74.), v(42., 4., 56.), 6., 4.),
        limb(v(-11., 0., 74.), v(-42., 4., 56.), 6., 4.),
        limb(v(6., 0., 44.), v(9., 0., 0.), 7.5, 5.),
        limb(v(-6., 0., 44.), v(-9., 0., 0.), 7.5, 5.),
    ])
}

pub fn assert_solid(m: &TriMesh, what: &str) {
    let h = m.health();
    assert!(h.closed(), "{what}: {h:?}");
    assert!(m.volume() > 0.0, "{what}: volume {}", m.volume());
}

pub fn near(a: f64, b: f64, tol: f64, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} is not within {tol} of {b}");
}
