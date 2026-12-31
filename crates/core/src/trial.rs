//! A small print to find the gap that suits a printer: a strip with one socket per gap, and a key
//! to try in each. Both are made by the same code as the keys of a cut, so what fits here fits
//! there.

use crate::cap::Frame;
use crate::cut::CutFace;
use crate::joints::{body, loft, outline, Joint, Kind, Settings, Shape};
use crate::mesh::{box_mesh, TriMesh};
use crate::solid;
use glam::{DVec2, DVec3};
use std::f64::consts::{FRAC_PI_2, TAU};

/// How many gaps one strip tries.
pub const TRIES: usize = 6;
/// Width of the key, unless it has to be thicker to print. About what a figure's limb gets.
const WIDTH: f64 = 6.0;
/// Dots that number the sockets, on the front of the strip.
const DOT: f64 = 0.7;

/// The gaps on one strip, per side: around what usually suits the material, in even steps.
pub fn gaps(resin: bool) -> [f64; TRIES] {
    std::array::from_fn(|i| (if resin { 5.0 } else { 10.0 } + 5.0 * i as f64) / 100.0)
}

pub struct Trial {
    /// Lies along X with its sockets up. The first gap is on the left, with one dot on the front.
    pub strip: TriMesh,
    /// The key on a grip, standing beside the strip. None for magnets: the real one is tried.
    pub key: Option<TriMesh>,
    /// Middle of each socket, on top of the strip.
    pub sockets: [DVec3; TRIES],
}

/// A strip and a key of the kind and shape in the settings. Keys shaped like the cut are tried as
/// a square one: only the gap matters.
pub fn trial(s: &Settings, gaps: &[f64; TRIES]) -> Result<Trial, String> {
    if matches!(s.kind, Kind::None | Kind::Moving) {
        return Err("There is no key to try.".into());
    }
    let magnet = s.kind == Kind::Magnet;
    let shape = if magnet { Shape::Round } else if s.shape == Shape::Cut { Shape::Square } else { s.shape };
    let s = Settings { shape, swap: false, ..s.clone() };
    let mut j = Joint::new(0, DVec2::ZERO, FRAC_PI_2, if magnet { s.magnet_width } else { WIDTH.max(s.smallest) });
    j.length = if magnet { s.magnet_height } else { (j.width * s.length_ratio).clamp(4.0, 9.0) };

    let turn = DVec2::from_angle(j.angle);
    let half = outline(shape, j.width, 0.0).into_iter().fold(DVec2::ZERO, |a, p| a.max(turn.rotate(p).abs()));
    let most = gaps.iter().copied().fold(0.0, f64::max);
    let wall = (s.wall * 1.5).max(2.0);
    // Room for three dots side by side as well.
    let step = ((half.x + most) * 2.0 + wall).max(DOT * 11.0);
    let deep = half.y + most + wall;
    let tall = (j.length + most + s.wall.max(1.2)).max(DOT * 8.0);

    let sockets = std::array::from_fn(|i| DVec3::new((i as f64 + 0.5 - TRIES as f64 / 2.0) * step, 0.0, tall));
    let mut holes = vec![];
    for (i, (at, gap)) in sockets.iter().zip(gaps).enumerate() {
        holes.push(body(&face(*at, -DVec3::Z), &j, &s, true, 0.5, *gap, !magnet && s.kind == Kind::Peg));
        for k in 0..=i {
            // Rows of three, each in the middle.
            let (row, rows) = (k / 3, i / 3 + 1);
            let in_row = if row + 1 < rows { 3 } else { i % 3 + 1 };
            let x = at.x + ((k % 3) as f64 - (in_row - 1) as f64 / 2.0) * DOT * 3.2;
            let z = tall / 2.0 - (row as f64 - (rows - 1) as f64 / 2.0) * DOT * 3.2;
            let f = Frame::new(DVec3::new(x, -deep, z), DVec3::Y);
            let ring: Vec<DVec2> = (0..20).map(|a| DVec2::from_angle(TAU * a as f64 / 20.0) * DOT).collect();
            holes.push(loft(&f, DVec2::ZERO, 0.0, &[(-0.5, ring.clone()), (DOT * 0.9, ring)]));
        }
    }
    let x = step * TRIES as f64 / 2.0 + wall / 2.0;
    let block = box_mesh(DVec3::new(-x, -deep, 0.0), DVec3::new(x, deep, tall));
    let strip = solid::combine(&block, &[], &holes)?;

    let key = if magnet {
        None
    } else {
        let grip = DVec2::new(half.x.max(4.0) + 2.0, half.y.max(4.0) + 2.0);
        let at = DVec3::new(0.0, deep + 5.0 + grip.y, 5.0);
        let plate = box_mesh(at - grip.extend(5.0), at + grip.extend(0.0));
        let peg = body(&face(at, DVec3::Z), &j, &s, true, 0.5, 0.0, s.kind == Kind::Peg);
        Some(solid::combine(&plate, &[peg], &[])?)
    };
    Ok(Trial { strip, key, sockets })
}

/// A level cut face at a spot.
fn face(o: DVec3, n: DVec3) -> CutFace {
    CutFace { frame: Frame::new(o, n), outline: vec![], skin: TriMesh::default(), a: 0, b: 1, flat: true, keys: true, fill: None, relief: None, sunk: None }
}
