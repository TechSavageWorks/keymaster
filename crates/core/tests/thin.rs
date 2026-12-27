mod common;
use common::*;
use keymaster_core::cut::*;
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{self, Material, Settings, FILAMENT, RESIN};
use keymaster_core::mesh::box_mesh;
use keymaster_core::select::Surface;
use keymaster_core::solid;
use keymaster_core::thin::{layer, thin};
use keymaster_core::TriMesh;

fn slab(t: f64) -> TriMesh {
    box_mesh(DVec3::ZERO, DVec3::new(30.0, 20.0, t))
}

#[test]
fn a_nozzle_sets_what_prints() {
    assert_eq!((FILAMENT.thinnest, FILAMENT.smallest), (0.8, 2.0));
    assert!((Material::filament(0.6).thinnest - 1.2).abs() < 1e-9);
    assert!(RESIN.thinnest < FILAMENT.thinnest);
}

#[test]
fn thin_walls_are_found_and_thick_ones_are_not() {
    let s = Surface::new(slab(0.5));
    let t = thin(&s.m, &s.tree, FILAMENT.thinnest);
    let least = t.least().unwrap();
    assert!(t.any() && t.walls.len() == 1 && (least.thick() - 0.5).abs() < 1e-3, "{least:?}");
    assert!((least.from - least.to).truncate().length() < 1e-9, "straight across");
    near(t.area, 1200.0, 20.0, "both sides of it");
    assert_eq!(t.on.iter().filter(|o| **o).count(), 4, "but not its edges");
    assert!(!thin(&s.m, &s.tree, RESIN.thinnest).any(), "it prints in resin");
    let s = Surface::new(slab(2.0));
    assert!(!thin(&s.m, &s.tree, FILAMENT.thinnest).any());
}

/// A sharp edge or a round shape is no wall, and neither is a plate sunk into something thick.
#[test]
fn edges_and_buried_plates_are_no_thin_walls() {
    for m in [ball(DVec3::ZERO, 10.0, 40), {
        let mut m = cube(20.0);
        m.append(&box_mesh(DVec3::splat(4.0), DVec3::new(9.0, 9.0, 4.4)));
        m
    }] {
        let s = Surface::new(m);
        assert!(!thin(&s.m, &s.tree, 0.8).any());
    }
}

/// A thin ridge on a thick block can't break off. A fin that stands as thin, but high, can.
#[test]
fn raised_detail_is_no_thin_wall() {
    let block = box_mesh(DVec3::ZERO, DVec3::new(30.0, 20.0, 10.0));
    let with = |high: f64| {
        let ridge = box_mesh(DVec3::new(5.0, 8.0, 5.0), DVec3::new(25.0, 8.3, 10.0 + high));
        let s = Surface::new(solid::combine(&block, &[ridge], &[]).unwrap());
        thin(&s.m, &s.tree, RESIN.thinnest)
    };
    let low = with(0.3);
    assert!(low.only_detail() && low.walls.is_empty() && !low.on.contains(&true), "{:.1} mm²", low.area);
    let high = with(4.0);
    assert!(high.any() && high.walls.len() == 1 && !high.only_detail());
    assert!((high.least().unwrap().thick() - 0.3).abs() < 1e-6);
    near(high.area, 160.0, 8.0, "all of the fin, both sides");
}

/// A spike is thin at its tip because it ends there. A blade that stays thin is a wall.
#[test]
fn a_tip_is_no_thin_wall() {
    let wedge = |top: f64| {
        let mut m = box_mesh(DVec3::ZERO, DVec3::new(3.0, 3.0, 20.0));
        m.v.iter_mut().filter(|v| v.z > 10.0).for_each(|v| (v.x, v.y) = (1.5 + (v.x - 1.5) * top, 1.5 + (v.y - 1.5) * top));
        let s = Surface::new(m);
        thin(&s.m, &s.tree, RESIN.thinnest).walls.len()
    };
    assert_eq!(wedge(0.05), 0);
    let mut rod = cube(10.0);
    rod.append(&box_mesh(DVec3::new(0.0, 0.0, 9.0), DVec3::new(0.3, 0.3, 20.0)));
    let s = Surface::new(rod);
    assert_eq!(thin(&s.m, &s.tree, RESIN.thinnest).walls.len(), 1);
}

#[test]
fn a_cut_just_under_the_surface_is_noticed() {
    let s = Surface::new(slab(20.0));
    let at = |z: f64| {
        let f = plane_field(&s.m, DVec3::new(0.0, 0.0, z), DVec3::Z);
        let p = cut_shells(&s.m, &s.nb, s.shells(), &f, None, true, Reach::Everywhere).unwrap();
        layer(&s.m, &s.tree, &p.faces, FILAMENT.thinnest)
    };
    assert!((at(19.5).unwrap() - 0.5).abs() < 1e-3);
    assert_eq!(at(10.0), None);
    assert_eq!(at(18.0), None);
}

/// Keys get shorter where a part is thin, rather than small all over.
#[test]
fn keys_use_the_room_there_is() {
    let k = Settings { gap: RESIN.gap, wall: RESIN.wall, smallest: RESIN.smallest, ..Settings::default() };
    let key = |swap: bool| {
        let k = Settings { swap, ..k.clone() };
        let s = Surface::new(box_mesh(DVec3::ZERO, DVec3::new(20.0, 20.0, 38.0)));
        let f = plane_field(&s.m, DVec3::Z * 30.0, DVec3::Z);
        let p = cut_shells(&s.m, &s.nb, s.shells(), &f, None, true, Reach::Everywhere).unwrap();
        let j = joints::place(&s.m, &s.tree, &p.faces, &k);
        assert_eq!(j.len(), 1);
        let b = joints::build(&p, &j, &k);
        assert!(b.parts.iter().all(|m| m.health().closed() && m.volume() > 0.0));
        j[0].clone()
    };
    let mut j = [key(false), key(true)];
    j.sort_by(|a, b| a.length.total_cmp(&b.length));
    let [shallow, deep] = j;
    near(deep.length, deep.width * k.length_ratio, 1e-6, "full length");
    assert!(shallow.width > deep.width * 0.99 && shallow.length < 7.0, "{shallow:?}");
}

/// A cut through a ball gets close to the skin all around, but only at the edge.
#[test]
fn grazing_a_curve_is_no_layer() {
    let s = Surface::new(ball(DVec3::ZERO, 10.0, 60));
    let at = |z: f64| {
        let f = plane_field(&s.m, DVec3::new(0.0, 0.0, z), DVec3::Z);
        let p = cut_shells(&s.m, &s.nb, s.shells(), &f, None, true, Reach::Everywhere).unwrap();
        layer(&s.m, &s.tree, &p.faces, FILAMENT.thinnest)
    };
    assert_eq!(at(0.3), None);
    assert_eq!(at(7.5), None);
    assert!(at(9.6).is_some(), "but a sliver off the top is one");
}
