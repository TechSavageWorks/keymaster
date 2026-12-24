//! The sample dragon: a horned dragon sitting on a rock, described as a distance to its skin.
//! It faces -y, z is up, and one unit is about a centimeter.

use keymaster_core::bvh::Bvh;
use keymaster_core::glam::{dvec3 as v, DVec3};
use keymaster_core::mesh::TriMesh;
use std::f64::consts::{PI, TAU};

/// Room for the whole statue.
pub const LO: DVec3 = v(-8.6, -5.6, -0.3);
pub const HI: DVec3 = v(8.6, 7.2, 17.2);

fn join(a: f64, b: f64, k: f64) -> f64 {
    let h = (k - (a - b).abs()).max(0.0) / k;
    a.min(b) - h * h * k * 0.25
}
fn carve(a: f64, b: f64, k: f64) -> f64 {
    -join(-a, b, k)
}
fn step(a: f64, b: f64, x: f64) -> f64 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}
/// A rod from `a` to `b`, `ra` thick at one end and `rb` at the other.
fn rod(p: DVec3, a: DVec3, b: DVec3, ra: f64, rb: f64) -> f64 {
    let t = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
    p.distance(a.lerp(b, t)) - (ra + (rb - ra) * t)
}
/// A rod that swells in the middle.
fn muscle(p: DVec3, a: DVec3, b: DVec3, r: f64) -> f64 {
    let t = ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
    p.distance(a.lerp(b, t)) - r * (0.45 + 0.55 * (t * PI).sin())
}
fn ball(p: DVec3, c: DVec3, r: DVec3) -> f64 {
    let q = p - c;
    let (a, b) = ((q / r).length(), (q / (r * r)).length());
    if b < 1e-9 { -r.min_element() } else { a * (a - 1.0) / b }
}
/// A flat blade: like a rod, `thin` times thinner along `side`.
fn blade(p: DVec3, a: DVec3, b: DVec3, side: DVec3, r: f64, thin: f64) -> f64 {
    let q = p + side * ((p - a).dot(side) * (thin - 1.0));
    rod(q, a, b, r, 0.03) / thin.sqrt()
}
fn noise(i: i64) -> f64 {
    let x = (i.wrapping_mul(0x9E37_79B9_7F4A_7C15_u64 as i64)) as u64;
    let x = (x ^ (x >> 31)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    ((x ^ (x >> 29)) >> 11) as f64 / (1u64 << 53) as f64
}

/// Overlapping scales, 0 at the root of each scale and 1 at its tip. `u` runs along the limb.
fn scale(u: f64, w: f64) -> f64 {
    for back in [1.0, 0.0] {
        let row = u.floor() - back;
        let shift = 0.5 * row.rem_euclid(2.0);
        let c = (w - shift) - (w - shift).round();
        let along = (u - row) / (1.7 - 0.9 * (2.0 * c.abs()).powf(1.7));
        if along < 1.0 {
            return along * (1.0 - 1.1 * c * c);
        }
    }
    0.0
}

/// Where a point is on a limb.
#[derive(Clone, Copy)]
struct On {
    d: f64,
    /// 0 to 1 from the first point to the last.
    t: f64,
    /// Length so far, measured in thicknesses, so scales shrink with the limb.
    u: f64,
    r: f64,
    /// Angle around the limb; 0 is its back.
    a: f64,
}

/// A smooth curve with a thickness.
struct Limb {
    p: Vec<DVec3>,
    r: Vec<f64>,
    up: Vec<DVec3>,
    u: Vec<f64>,
    /// A ball around every eight pieces, to skip the far ones.
    far: Vec<(DVec3, f64)>,
}

impl Limb {
    fn new(points: &[(DVec3, f64, DVec3)], pieces: usize) -> Limb {
        let n = points.len() - 1;
        let get = |i: i64| points[i.clamp(0, n as i64) as usize];
        let (mut p, mut r, mut up) = (vec![], vec![], vec![]);
        for i in 0..=n * pieces {
            let (k, t) = ((i / pieces) as i64, (i % pieces) as f64 / pieces as f64);
            let q = [get(k - 1), get(k), get(k + 1), get(k + 2)];
            let w = [
                -0.5 * t + t * t - 0.5 * t * t * t,
                1.0 - 2.5 * t * t + 1.5 * t * t * t,
                0.5 * t + 2.0 * t * t - 1.5 * t * t * t,
                -0.5 * t * t + 0.5 * t * t * t,
            ];
            p.push((0..4).map(|i| q[i].0 * w[i]).sum::<DVec3>());
            r.push((0..4).map(|i| q[i].1 * w[i]).sum::<f64>().max(0.02));
            up.push(q[1].2.lerp(q[2].2, t));
        }
        let mut u = vec![0.0];
        for i in 1..p.len() {
            u.push(u[i - 1] + p[i].distance(p[i - 1]) * 2.0 / (r[i] + r[i - 1]));
        }
        let far = (0..p.len() - 1)
            .step_by(8)
            .map(|i| {
                let j = (i + 8).min(p.len() - 1);
                let c = (p[i] + p[j]) * 0.5;
                (c, (i..=j).map(|k| p[k].distance(c) + r[k]).fold(0.0, f64::max))
            })
            .collect();
        Limb { p, r, up, u, far }
    }
    /// A limb whose back always faces the same way.
    fn plain(points: &[(DVec3, f64)], up: DVec3) -> Limb {
        Limb::new(&points.iter().map(|x| (x.0, x.1, up)).collect::<Vec<_>>(), 10)
    }
    fn at(&self, t: f64) -> (DVec3, DVec3, DVec3, f64) {
        let x = t * (self.p.len() - 1) as f64;
        let i = (x as usize).min(self.p.len() - 2);
        let f = x - i as f64;
        let dir = (self.p[i + 1] - self.p[i]).normalize();
        let up = self.up[i].lerp(self.up[i + 1], f).reject_from(dir).normalize();
        (self.p[i].lerp(self.p[i + 1], f), dir, up, self.r[i] + (self.r[i + 1] - self.r[i]) * f)
    }
    /// `None` when the limb is further away than `reach`.
    fn on(&self, q: DVec3, reach: f64) -> Option<On> {
        let mut best = (reach, 0, 0.0);
        for (g, (c, r)) in self.far.iter().enumerate() {
            if q.distance(*c) - r > best.0 {
                continue;
            }
            for i in g * 8..(g * 8 + 8).min(self.p.len() - 1) {
                let (a, b) = (self.p[i], self.p[i + 1]);
                let t = ((q - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0);
                let d = q.distance(a.lerp(b, t)) - (self.r[i] + (self.r[i + 1] - self.r[i]) * t);
                if d < best.0 {
                    best = (d, i, t);
                }
            }
        }
        if best.0 >= reach {
            return None;
        }
        let (d, i, f) = best;
        let t = (i as f64 + f) / (self.p.len() - 1) as f64;
        let (c, dir, up, r) = self.at(t);
        let o = q - c;
        let a = o.dot(dir.cross(up)).atan2(o.dot(up));
        Some(On { d, t, u: self.u[i] + (self.u[i + 1] - self.u[i]) * f, r, a })
    }
    /// Covered in scales, `n` around.
    fn scaly(&self, q: DVec3, reach: f64, n: f64, high: f64) -> f64 {
        self.on(q, reach + 0.2).map_or(reach + 0.2, |o| o.d - skin(&o, n, high))
    }
}

fn skin(o: &On, n: f64, high: f64) -> f64 {
    let size = TAU * o.r / n;
    high * size * (scale(o.u * n / TAU, o.a * n / TAU) - 0.3)
}

pub struct Dragon {
    spine: Limb,
    spikes: Vec<(DVec3, DVec3, DVec3, f64)>,
    fore: Limb,
    hind: Limb,
    arm: Limb,
    fingers: Vec<Limb>,
    skin: TriMesh,
    tree: Bvh,
    horns: Vec<(Limb, f64)>,
    rocks: Vec<(DVec3, f64, Vec<(DVec3, f64)>)>,
}

const NECK: DVec3 = v(0.15, -1.75, 13.35);

impl Dragon {
    pub fn new() -> Dragon {
        let back = v(0.0, 1.0, 0.25);
        let z = DVec3::Z;
        let spine = Limb::new(
            &[
                (NECK, 0.60, v(0.0, 0.5, 1.0)),
                (v(0.08, -1.05, 13.25), 0.66, v(0.0, 0.7, 1.0)),
                (v(0.0, -0.45, 12.35), 0.70, v(0.0, 1.0, 0.45)),
                (v(0.0, -0.55, 11.1), 0.80, back),
                (v(0.0, -0.85, 9.8), 1.0, v(0.0, 1.0, 0.0)),
                (v(0.0, -0.55, 8.4), 1.45, v(0.0, 1.0, 0.2)),
                (v(0.0, 0.25, 6.9), 1.72, v(0.0, 1.0, 0.5)),
                (v(0.0, 1.35, 5.3), 1.50, v(0.0, 1.0, 0.7)),
                (v(0.0, 2.45, 3.9), 1.42, v(0.0, 0.9, 0.8)),
                (v(0.15, 3.9, 2.75), 1.12, v(0.0, 0.6, 1.0)),
                (v(1.0, 5.15, 1.6), 0.90, z),
                (v(2.9, 5.35, 0.95), 0.76, z),
                (v(4.7, 4.1, 0.75), 0.64, z),
                (v(5.5, 1.9, 0.62), 0.54, z),
                (v(5.2, -0.5, 0.52), 0.45, z),
                (v(4.1, -2.7, 0.46), 0.37, z),
                (v(2.3, -4.0, 0.42), 0.29, z),
                (v(0.4, -4.3, 0.55), 0.21, z),
                (v(-1.0, -4.0, 1.0), 0.13, v(0.3, 0.0, 1.0)),
            ],
            12,
        );
        let mut spikes = vec![];
        let mut t = 0.045;
        while t < 0.93 {
            let (p, dir, up, r) = spine.at(t);
            let big = (0.42 + 0.75 * step(0.0, 0.3, t)) * (1.0 - 0.72 * step(0.42, 0.95, t));
            let root = p + up * (r - 0.12);
            spikes.push((root, root + (up * 0.95 + dir * 0.75) * big, dir.cross(up), 0.36 * big));
            t += 0.011 + 0.0145 * big;
        }

        let x = DVec3::X;
        let fore = Limb::plain(
            &[
                (v(1.05, -0.35, 8.1), 0.80),
                (v(1.65, 0.0, 7.0), 0.74),
                (v(1.95, 0.35, 5.75), 0.56),
                (v(1.9, -0.35, 4.6), 0.47),
                (v(1.75, -1.25, 3.45), 0.37),
                (v(1.72, -1.6, 2.75), 0.40),
            ],
            x,
        );
        let hind = Limb::plain(
            &[
                (v(1.0, 2.6, 4.2), 1.15),
                (v(1.9, 1.7, 4.5), 1.12),
                (v(2.45, 0.55, 4.45), 0.80),
                (v(2.55, 0.95, 3.6), 0.56),
                (v(2.5, 1.55, 2.9), 0.42),
                (v(2.5, 1.2, 2.5), 0.42),
            ],
            x,
        );

        // Wings: an arm, a hand of four fingers, and skin between them.
        let (root, elbow, wrist) = (v(0.75, 1.15, 8.0), v(2.35, 2.55, 9.9), v(3.35, 1.55, 12.9));
        let arm = Limb::plain(
            &[(root, 0.62), (v(1.55, 2.05, 8.8), 0.50), (elbow, 0.36), (v(2.9, 2.2, 11.4), 0.33), (wrist, 0.27)],
            x,
        );
        let hand: [[DVec3; 3]; 4] = [
            [v(4.7, 1.5, 15.6), v(6.4, 2.2, 16.7), v(8.0, 3.4, 16.2)],
            [v(5.2, 1.9, 13.6), v(7.0, 2.8, 13.0), v(8.1, 4.2, 11.2)],
            [v(4.7, 2.3, 11.8), v(6.1, 3.3, 10.2), v(6.8, 4.6, 8.0)],
            [v(3.8, 2.6, 10.9), v(4.6, 3.6, 8.7), v(4.7, 4.7, 6.2)],
        ];
        let mut fingers: Vec<Limb> = hand
            .iter()
            .map(|f| Limb::plain(&[(wrist, 0.23), (f[0], 0.155), (f[1], 0.125), (f[2], 0.05)], x))
            .collect();
        // The last edge runs down the flank and has no finger on it.
        fingers.push(Limb::plain(
            &[(wrist, 0.1), (elbow, 0.1), (v(1.5, 2.6, 7.6), 0.1), (v(1.0, 2.6, 5.4), 0.1)],
            x,
        ));
        let mut skin = TriMesh { v: vec![], t: vec![] };
        const N: usize = 26;
        for (k, pair) in fingers.windows(2).enumerate() {
            let base = skin.v.len() as u32;
            let deep = [0.20, 0.20, 0.20, 0.24][k];
            for i in 0..=N {
                for j in 0..=N {
                    let (s, w) = (i as f64 / N as f64, j as f64 / N as f64);
                    let arch = 4.0 * w * (1.0 - w);
                    let along = s * (1.0 - deep * arch.sqrt().min(arch * 1.4));
                    let (a, b) = (pair[0].at(along).0, pair[1].at(along).0);
                    let puff = v(0.25, 0.85, -0.15) * (0.42 * arch * (s * PI * 0.8).sin());
                    skin.v.push(a.lerp(b, w) + puff);
                }
            }
            let n = N as u32 + 1;
            for i in 0..N as u32 {
                for j in 0..N as u32 {
                    let q = base + i * n + j;
                    skin.t.push([q, q + n, q + n + 1]);
                    skin.t.push([q, q + n + 1, q + 1]);
                }
            }
        }
        fingers.pop();
        let tree = Bvh::new(&skin);

        // Horns, in the head's own frame: it looks along -y from the back of the skull.
        let mut horns = vec![
            (Limb::plain(&[(v(0.34, 0.28, 0.42), 0.27), (v(0.62, 0.95, 0.86), 0.235), (v(0.95, 1.85, 1.02), 0.17), (v(1.1, 2.7, 1.55), 0.09), (v(1.0, 3.2, 2.3), 0.025)], z), 1.0),
            (Limb::plain(&[(v(0.55, 0.3, 0.12), 0.17), (v(0.95, 0.85, 0.2), 0.13), (v(1.3, 1.5, 0.2), 0.08), (v(1.45, 2.0, 0.5), 0.02)], z), 1.0),
        ];
        for (a, b, r) in [
            (v(0.62, 0.1, -0.2), v(1.25, 0.95, -0.25), 0.14),
            (v(0.6, 0.0, -0.5), v(1.08, 0.75, -0.72), 0.12),
            (v(0.5, -0.25, -0.78), v(0.82, 0.35, -1.12), 0.10),
            (v(0.36, -0.85, -0.98), v(0.52, -0.45, -1.32), 0.075),
        ] {
            let mid = a.lerp(b, 0.55) + v(0.07, -0.05, -0.05);
            horns.push((Limb::plain(&[(a, r), (mid, r * 0.65), (b, 0.02)], z), 0.0));
        }

        // The rock: blocks cut by flat faces.
        let mut rocks = vec![];
        for (i, (c, r)) in [
            (v(0.2, 1.0, 0.7), 3.15),
            (v(1.6, -1.2, 0.6), 1.95),
            (v(-1.7, -1.3, 0.7), 2.0),
            (v(-2.6, 1.6, 0.3), 2.0),
            (v(2.6, 1.6, 0.6), 1.9),
            (v(0.1, -2.4, 0.0), 1.7),
            (v(-1.2, 3.3, 0.1), 2.0),
            (v(-3.5, -0.6, -0.2), 1.35),
        ]
        .into_iter()
        .enumerate()
        {
            let n = 26;
            let faces = (0..n)
                .map(|k| {
                    let z = 1.0 - 2.0 * (k as f64 + 0.5) / n as f64;
                    let a = k as f64 * 2.399 + i as f64 * 1.3;
                    let m = (1.0 - z * z).sqrt();
                    let id = (i * 100 + k) as i64;
                    let dir = v(m * a.cos(), m * a.sin(), z) + (v(noise(id), noise(id + 7000), noise(id + 9000)) - 0.5) * 0.5;
                    (dir.normalize(), r * (0.76 + 0.2 * noise(id + 3000)))
                })
                .collect();
            rocks.push((c, r, faces));
        }
        Dragon { spine, spikes, fore, hind, arm, fingers, skin, tree, horns, rocks }
    }

    /// Distance to the statue's surface, negative inside.
    pub fn distance(&self, p: DVec3) -> f64 {
        let m = v(p.x.abs(), p.y, p.z);
        let far = 1.6;
        let mut d = self.body(p, m, far);
        d = d.min(self.wings(m, far));
        let feet = self.feet(m, far);
        d = join(d, feet, 0.12);
        d = join(d, self.head(p, far), 0.16);
        d = d.min(self.rock(p, far));
        d.max(-p.z)
    }

    fn body(&self, p: DVec3, m: DVec3, far: f64) -> f64 {
        let mut d = far;
        if let Some(o) = self.spine.on(p, far) {
            let n = 30.0;
            let front = PI - o.a.abs();
            // Broad plates down the throat, belly and tail, scales everywhere else.
            let wide = 0.62 + 0.12 * step(0.2, 0.35, o.t) * step(0.75, 0.5, o.t);
            let plate = (o.u * 3.1).rem_euclid(1.0);
            let plates = 0.085 * o.r.min(1.3) * (plate.powf(0.8) * step(1.0, 0.86, plate) + 0.25);
            let edge = step(wide - 0.06, wide + 0.02, front);
            let groove = 0.05 * o.r * (1.0 - step(0.0, 0.07, (front - wide).abs()));
            d = o.d - plates * (1.0 - edge) - skin(&o, n, 0.30) * edge + groove;
        }
        // Chest and shoulders, then the limbs with their muscles.
        d = join(d, ball(p, v(0.0, -0.75, 7.9), v(1.3, 1.25, 1.6)), 0.5);
        let mut leg = self.fore.scaly(m, far, 22.0, 0.30);
        leg = join(leg, muscle(m, v(1.35, -0.45, 8.3), v(1.95, 0.35, 6.0), 0.78) - self.rough(m), 0.3);
        leg = join(leg, muscle(m, v(2.05, 0.35, 5.7), v(1.85, -0.75, 4.1), 0.52) - self.rough(m) * 0.7, 0.2);
        leg = join(leg, rod(m, v(1.95, 0.5, 5.75), v(1.98, 1.15, 5.95), 0.24, 0.03), 0.15);
        d = join(d, leg, 0.35);
        let mut leg = self.hind.scaly(m, far, 26.0, 0.30);
        leg = join(leg, muscle(m, v(1.35, 3.0, 3.4), v(2.45, 0.6, 4.75), 1.12) - self.rough(m), 0.35);
        leg = join(leg, rod(m, v(2.5, 1.6, 2.95), v(2.55, 2.3, 3.25), 0.24, 0.03), 0.15);
        d = join(d, leg, 0.3);
        for (a, b, side, r) in &self.spikes {
            if p.distance(*a) < far + 1.4 {
                d = join(d, blade(p, *a, *b, *side, *r, 2.6), 0.06);
            }
        }
        // The tail ends in a barbed blade.
        let (tip, dir, up, _) = self.spine.at(0.985);
        if p.distance(tip) < 2.6 {
            let side = dir.cross(up);
            let end = tip + dir * 1.5;
            d = join(d, blade(p, tip - dir * 0.1, end, up, 0.34, 2.4), 0.1);
            for s in [-1.0, 1.0] {
                d = join(d, blade(p, tip + dir * 0.15, tip + side * (0.85 * s) - dir * 0.35, up, 0.24, 2.2), 0.08);
            }
        }
        d
    }

    /// Scales for the big muscles, laid flat against the side of the body.
    fn rough(&self, m: DVec3) -> f64 {
        0.095 * (scale((8.6 - m.z) * 3.1 + m.y * 0.8, m.y * 3.0 - m.z * 0.6) - 0.35)
    }

    fn feet(&self, m: DVec3, far: f64) -> f64 {
        let mut d = far;
        for (ankle, size) in [(v(1.72, -1.7, 2.65), 1.0), (v(2.5, 1.05, 2.4), 1.12)] {
            if m.distance(ankle) > far + 2.4 {
                continue;
            }
            d = join(d, ball(m, ankle + v(0.0, -0.18, -0.12) * size, v(0.52, 0.62, 0.36) * size), 0.15);
            for (turn, long) in [(-0.62f64, 0.88), (-0.12, 1.05), (0.42, 0.95), (2.5, 0.55)] {
                let dir = v(turn.sin(), -turn.cos(), 0.0);
                let at = |f: f64, up: f64| ankle + (dir * (f * long) + DVec3::Z * up) * size;
                let (a, b, c) = (at(0.3, -0.1), at(0.72, 0.1), at(1.08, -0.2));
                d = join(d, rod(m, a, b, 0.25 * size, 0.21 * size), 0.1);
                d = join(d, rod(m, b, c, 0.22 * size, 0.19 * size), 0.05);
                d = join(d, rod(m, c + DVec3::Z * 0.07, at(1.42, -0.12), 0.145 * size, 0.09 * size), 0.03);
                d = join(d, rod(m, at(1.42, -0.12), at(1.66, -0.42), 0.09 * size, 0.02), 0.05);
            }
        }
        d
    }

    fn wings(&self, m: DVec3, far: f64) -> f64 {
        let mut d = self.arm.scaly(m, far, 18.0, 0.28);
        d = join(d, muscle(m, v(0.8, 1.0, 7.9), v(2.2, 2.5, 9.7), 0.56) - self.rough(m) * 0.7, 0.25);
        for f in &self.fingers {
            if let Some(o) = f.on(m, far) {
                // Knuckles where the bones meet.
                let knuckle = 0.05 * (1.0 - step(0.0, 0.035, (o.t - 1.0 / 3.0).abs())) + 0.04 * (1.0 - step(0.0, 0.03, (o.t - 2.0 / 3.0).abs()));
                d = join(d, o.d - knuckle, 0.1);
            }
        }
        d = join(d, rod(m, v(3.35, 1.5, 12.95), v(3.05, 0.95, 13.6), 0.19, 0.12), 0.1);
        d = join(d, rod(m, v(3.05, 0.95, 13.6), v(3.0, 0.35, 13.65), 0.12, 0.02), 0.05);
        if m.x > 0.3 {
            if let Some(h) = self.tree.nearest(&self.skin, m) {
                if h.t < far {
                    // Fine creases that fan out from the wrist.
                    let o = m - v(3.35, 1.55, 12.9);
                    let a = o.z.atan2(o.x);
                    let crease = 0.018 * (a * 46.0 + (o.length() * 1.7).sin()).sin() * step(0.8, 2.5, o.length());
                    d = join(d, h.p.distance(m) - 0.085 - crease, 0.14);
                }
            }
        }
        d
    }

    fn head(&self, p: DVec3, far: f64) -> f64 {
        let o = p - NECK - v(0.0, -0.25, 0.1);
        if o.length() > far + 4.6 {
            return far;
        }
        // Turned a little to the side, chin down, and a bit larger than drawn.
        let (yaw, pitch, big) = (0.30f64, 0.16f64, 1.22);
        let o = v(o.x * yaw.cos() + o.y * yaw.sin(), o.y * yaw.cos() - o.x * yaw.sin(), o.z);
        let o = v(o.x, o.y * pitch.cos() + o.z * pitch.sin(), o.z * pitch.cos() - o.y * pitch.sin()) / big;
        let m = v(o.x.abs(), o.y, o.z);

        // Skull and upper jaw.
        let mut d = ball(m, v(0.0, -0.05, 0.05), v(0.66, 0.85, 0.56));
        d = join(d, rod(v(m.x * 0.86, m.y, m.z * 1.25), v(0.0, -0.6, 0.0), v(0.0, -2.05, -0.22), 0.50, 0.33), 0.25);
        d = join(d, ball(m, v(0.16, -2.2, -0.12), v(0.19, 0.24, 0.17)), 0.16);
        d = join(d, rod(m, v(0.0, -0.5, 0.42), v(0.0, -1.95, 0.14), 0.13, 0.08), 0.12);
        d = join(d, ball(m, v(0.46, 0.0, -0.3), v(0.33, 0.55, 0.42)), 0.18);
        // Lip.
        d = join(d, rod(m, v(0.47, -0.45, -0.3), v(0.27, -2.05, -0.36), 0.12, 0.10), 0.08);
        // Lower jaw, open.
        let hinge = v(0.42, -0.05, -0.55);
        let chin = v(0.17, -1.72, -1.22);
        let mut jaw = rod(m, hinge, chin, 0.24, 0.155);
        jaw = join(jaw, rod(v(m.x * 0.8, m.y, m.z), v(0.0, -0.35, -0.78), v(0.0, -1.7, -1.27), 0.25, 0.17), 0.14);
        jaw = join(jaw, rod(m, v(0.0, -1.72, -1.32), v(0.0, -1.78, -1.68), 0.11, 0.02), 0.09);
        d = join(d, jaw, 0.1);
        d = join(d, ball(m, v(0.0, -0.1, -0.5), v(0.42, 0.5, 0.5)), 0.2);
        // The mouth: roof and floor, then a tongue.
        d = carve(d, rod(v(m.x * 0.95, m.y, m.z * 1.1), v(0.0, -0.75, -0.62), v(0.0, -2.3, -0.88), 0.17, 0.30), 0.07);
        d = join(d, rod(v(m.x * 0.6, m.y, m.z), v(0.0, -0.55, -0.72), v(0.0, -1.35, -0.88), 0.12, 0.09), 0.05);
        d = join(d, rod(v(m.x * 0.7, m.y, m.z), v(0.0, -1.35, -0.88), v(0.0, -1.95, -0.80), 0.09, 0.03), 0.05);
        // Scales on the crown and cheeks, fading out toward the snout.
        let fade = step(-1.1, -0.2, m.y);
        d -= 0.05 * fade * (scale(m.y * 5.0 + 9.0, m.x.atan2(m.z + 0.1) * 3.2) - 0.3);
        // Wrinkles over the snout.
        if m.z > -0.2 {
            let w = step(-0.75, -1.0, m.y) * step(-2.0, -1.75, m.y);
            d -= 0.028 * w * (m.y * 19.0 + m.x * 5.0).sin();
        }
        // Eyes under heavy brows.
        let eye = v(0.44, -0.66, 0.15);
        d = carve(d, m.distance(eye + v(0.10, -0.03, 0.0)) - 0.21, 0.06);
        let mut look = m.distance(eye) - 0.185;
        let side = m - eye;
        look = carve(look, ball(side, v(0.185, -0.045, 0.0), v(0.07, 0.028, 0.12)), 0.01);
        d = d.min(look);
        d = join(d, rod(m, v(0.34, -1.05, 0.22), v(0.56, -0.62, 0.40), 0.07, 0.13), 0.1);
        d = join(d, rod(m, v(0.56, -0.62, 0.40), v(0.74, 0.12, 0.38), 0.13, 0.03), 0.1);
        d = join(d, rod(m, v(0.42, -0.98, 0.0), v(0.62, -0.42, -0.03), 0.05, 0.07), 0.05);
        // Nostrils.
        d = carve(d, rod(m, v(0.27, -2.42, -0.02), v(0.33, -2.2, 0.08), 0.065, 0.04), 0.04);
        // Small horns along the nose.
        for (y, z, r) in [(-2.0, 0.08, 0.17), (-1.55, 0.27, 0.12), (-1.15, 0.38, 0.10)] {
            d = join(d, rod(o, v(0.0, y, z), v(0.0, y + r * 0.9, z + r * 2.1), r * 0.75, 0.02), 0.05);
        }
        // Teeth: fangs in front, smaller behind.
        for i in 0..8 {
            let t = i as f64 / 7.0;
            let long = [0.34, 0.17, 0.26, 0.16, 0.19, 0.13, 0.14, 0.10][i];
            let a = v(0.235 + 0.18 * t, -2.12 + 1.25 * t, -0.42 + 0.05 * t);
            d = join(d, rod(m, a, a + v(0.0, 0.05, -long), 0.066, 0.012), 0.02);
            let long = [0.30, 0.15, 0.22, 0.14, 0.15, 0.11, 0.09, 0.07][i];
            let a = v(0.19 + 0.19 * t, -1.74 + 0.98 * t, -1.10 + 0.31 * t);
            d = join(d, rod(m, a, a + v(0.03, 0.04, long), 0.06, 0.012), 0.02);
        }
        for (h, ridged) in &self.horns {
            if let Some(o) = h.on(m, far) {
                let ring = (o.u * 1.55).rem_euclid(1.0);
                d = join(d, o.d - ridged * 0.13 * o.r * (ring - 0.5) * step(1.0, 0.9, ring) * step(1.0, 0.75, o.t), 0.07);
            }
        }
        (d * big).min(far)
    }

    fn rock(&self, p: DVec3, far: f64) -> f64 {
        let mut d = far;
        for (c, r, faces) in &self.rocks {
            let q = p - *c;
            if q.length() - r > d {
                continue;
            }
            let mut e = f64::NEG_INFINITY;
            for (n, h) in faces {
                e = -join(-e, h - q.dot(*n), 0.07);
            }
            d = join(d, e, 0.05);
        }
        // Flat where the dragon sits, with shallow layers in the stone.
        let layer = 0.04 * ((p.z * 5.0 + 0.7 * (p.x * 0.9).sin() + 0.5 * (p.y * 1.3).cos()).sin()).max(-0.4);
        carve(d + layer, p.z.mul_add(-1.0, 2.22), 0.1)
    }
}
