//! Made-up shapes with the features real sculpts have.
#![allow(dead_code)]
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::solid;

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

/// A toy robot from separate blocks, the way hard-surface models are usually made. Some
/// blocks sink into their neighbor, some only rest against it. The blocks, by name, are in
/// the order of [`ROBOT`].
pub fn robot() -> TriMesh {
    let b = |c: [f64; 3], s: [f64; 3]| {
        let (c, s) = (DVec3::from(c), DVec3::from(s) / 2.0);
        box_mesh(c - s, c + s)
    };
    let mut list = vec![
        b([0., 0., 75.], [40., 22., 34.]),   // chest
        b([0., 0., 98.], [16., 16., 18.]),   // head
        b([-5., -9., 100.], [3., 4., 3.]),   // eye
        b([0., 0., 54.], [26., 16., 12.]),   // hips
        b([-9., 0., 25.], [13., 15., 50.]),  // legs
        b([9., 0., 25.], [13., 15., 50.]),
        b([-27., 0., 78.], [16., 12., 12.]), // left arm
        b([-31., 0., 60.], [11., 11., 28.]),
        b([27., 0., 78.], [16., 12., 12.]),  // right arm
        b([31., 0., 60.], [11., 11., 28.]),
        b([31., 0., 40.], [9., 11., 14.]),   // right palm, up inside the forearm
        b([25.5, 0., 36.], [4., 3., 8.]),    // thumb
    ];
    // Fingers rest flush against the bottom of the palm.
    list.extend((0..4).map(|i| b([31., -4.2 + 2.8 * i as f64, 28.5], [6., 2.6, 9.])));
    joined(&list)
}

pub const ROBOT: [&str; 16] = [
    "chest", "head", "eye", "hips", "left leg", "right leg", "left shoulder", "left forearm", "right shoulder",
    "right forearm", "palm", "thumb", "finger 1", "finger 2", "finger 3", "finger 4",
];
/// Middle of each block of the robot.
pub fn robot_block(name: &str) -> DVec3 {
    let i = ROBOT.iter().position(|n| *n == name).unwrap();
    let m = robot();
    m.v[i * 8..i * 8 + 8].iter().sum::<DVec3>() / 8.0
}

/// A squat robot in one piece, the way models for printing are often shared: blocks merged
/// into a single shell, legs spread, thighs sunk into wide boots and up under a skirt.
pub fn trooper() -> TriMesh {
    let v = DVec3::new;
    let b = |c: [f64; 3], s: [f64; 3], turn: f64| {
        let (c, s) = (DVec3::from(c), DVec3::from(s) / 2.0);
        box_mesh(-s, s).transformed(&(DAffine3::from_translation(c) * DAffine3::from_rotation_y(turn.to_radians())))
    };
    // A box that gets wider toward the bottom.
    let boot = |x: f64, turn: f64| {
        let mut m = box_mesh(v(-6., -7., 0.), v(6., 7., 34.));
        m.v.iter_mut().filter(|p| p.z < 1.0).for_each(|p| *p *= DVec3::new(1.6, 1.7, 1.0));
        m.transformed(&(DAffine3::from_translation(v(x, 0., 0.)) * DAffine3::from_rotation_y(f64::to_radians(turn))))
    };
    let mut list = vec![
        b([0., 0., 98.], [38., 24., 28.], 0.),  // chest
        b([0., 0., 80.], [22., 16., 14.], 0.),  // waist
        b([0., 0., 72.], [34., 20., 9.], 0.),   // skirt
        b([0., 0., 114.], [14., 14., 8.], 0.),  // neck
        ball(v(0., 0., 130.), 15., 24),         // helmet
    ];
    for k in [-1.0, 1.0] {
        list.extend([
            b([k * 12.0, 0., 50.], [9., 10., 50.], -k * 14.0), // thigh
            boot(k * 20.0, -k * 9.0),
            tube(&[(v(k * 21., -2., 14.), 6.), (v(k * 34., -2., 14.), 6.)], 40), // wheel
            b([k * 26.5, 0., 102.], [17., 16., 17.], 0.), // shoulder
            b([k * 29., 0., 90.], [7., 7., 14.], -k * 8.0), // elbow
            b([k * 31., 0., 74.], [13., 13., 26.], -k * 8.0), // forearm
            b([k * 33., 0., 58.], [7., 8., 14.], -k * 8.0), // hand
            tube(&[(v(k * 15., 0., 130.), 5.), (v(k * 18., 0., 130.), 5.)], 32), // ear
            b([k * 17., 0., 140.], [2.5, 2.5, 30.], 0.), // antenna
        ]);
    }
    solid::combine(&list.remove(0), &list, &[]).unwrap()
}

/// How a GLB file for a test gets its colors.
pub enum Skin<'a> {
    Plain([f64; 3]),
    /// A color at each corner, as light adds up.
    Corners(&'a dyn Fn(DVec3) -> [f32; 3]),
    /// A picture as RGB, how wide and high, and where on it a corner is.
    Picture(&'a [u8], u32, u32, &'a dyn Fn(DVec3) -> [f32; 2]),
}

/// Puts the two parts of a GLB file together.
pub fn glb_of(json: &str, bin: &[u8]) -> Vec<u8> {
    let (mut j, mut b) = (json.as_bytes().to_vec(), bin.to_vec());
    j.resize(j.len().next_multiple_of(4), b' ');
    b.resize(b.len().next_multiple_of(4), 0);
    let mut out = b"glTF\x02\0\0\0".to_vec();
    out.extend((28 + j.len() as u32 + b.len() as u32).to_le_bytes());
    out.extend((j.len() as u32).to_le_bytes());
    out.extend(b"JSON");
    out.extend(j);
    out.extend((b.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(b);
    out
}

/// A mesh in mm as a GLB file, in meters and standing along Y, and what its first part says.
pub fn glb(m: &TriMesh, skin: &Skin) -> (Vec<u8>, String) {
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut add = |b: Vec<u8>| {
        bin.resize(bin.len().next_multiple_of(4), 0);
        views.push(format!("{{\"buffer\":0,\"byteOffset\":{},\"byteLength\":{}}}", bin.len(), b.len()));
        bin.extend(b);
    };
    let floats = |l: Vec<f32>| l.into_iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    add(m.t.iter().flatten().flat_map(|x| x.to_le_bytes()).collect());
    add(floats(m.v.iter().flat_map(|p| [p.x, p.z, -p.y].map(|x| (x / 1000.0) as f32)).collect()));
    let (n, corners) = (m.v.len(), m.t.len() * 3);
    let mut accessors = vec![
        format!("{{\"bufferView\":0,\"componentType\":5125,\"count\":{corners},\"type\":\"SCALAR\"}}"),
        format!("{{\"bufferView\":1,\"componentType\":5126,\"count\":{n},\"type\":\"VEC3\"}}"),
    ];
    let (mut own, mut more, mut material) = (String::new(), String::new(), String::from("{}"));
    match skin {
        Skin::Plain(c) => material = format!("{{\"baseColorFactor\":[{},{},{},1]}}", c[0], c[1], c[2]),
        Skin::Corners(f) => {
            add(floats(m.v.iter().flat_map(|p| f(*p)).collect()));
            accessors.push(format!("{{\"bufferView\":2,\"componentType\":5126,\"count\":{n},\"type\":\"VEC3\"}}"));
            own = ",\"COLOR_0\":2".into();
        }
        Skin::Picture(rgb, w, h, f) => {
            add(floats(m.v.iter().flat_map(|p| f(*p)).collect()));
            accessors.push(format!("{{\"bufferView\":2,\"componentType\":5126,\"count\":{n},\"type\":\"VEC2\"}}"));
            let mut png = std::io::Cursor::new(vec![]);
            image::write_buffer_with_format(&mut png, rgb, *w, *h, image::ExtendedColorType::Rgb8, image::ImageFormat::Png).unwrap();
            add(png.into_inner());
            own = ",\"TEXCOORD_0\":2".into();
            more = ",\"images\":[{\"bufferView\":3,\"mimeType\":\"image/png\"}],\"samplers\":[{\"wrapS\":33071,\"wrapT\":33071}],\"textures\":[{\"source\":0,\"sampler\":0}]".into();
            material = "{\"baseColorTexture\":{\"index\":0}}".into();
        }
    }
    let json = format!(
        "{{\"asset\":{{\"version\":\"2.0\"}},\"scene\":0,\"scenes\":[{{\"nodes\":[0]}}],\"nodes\":[{{\"mesh\":0}}],\"meshes\":[{{\"primitives\":[{{\"attributes\":{{\"POSITION\":1{own}}},\"indices\":0,\"material\":0}}]}}],\"materials\":[{{\"pbrMetallicRoughness\":{material}}}],\"accessors\":[{}],\"bufferViews\":[{}],\"buffers\":[{{\"byteLength\":{}}}]{more}}}",
        accessors.join(","), views.join(","), bin.len()
    );
    (glb_of(&json, &bin), json)
}
