//! What a single click takes: joints and folded areas together.

mod common;
use common::*;
use keymaster_core::cut::cut_painted;
use keymaster_core::glam::DVec3;
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::parts::Natural;
use keymaster_core::picks::Picks;
use keymaster_core::repair::repair;
use keymaster_core::select::Surface;
use keymaster_core::solid;
use std::sync::Arc;

fn fine(m: TriMesh, long: f64) -> Surface {
    let mut none = vec![false; m.t.len()];
    let s = Surface::new(m);
    match s.refine(|_, _| long, &mut none) {
        Some(m) => Surface::new(m),
        None => s,
    }
}

struct Model {
    s: Surface,
    joints: Vec<Vec<u32>>,
    picks: Picks,
}

impl Model {
    fn new(s: Surface) -> Model {
        let n = Arc::new(Natural::new(&s));
        let joints = n.triangles(&s);
        let picks = Picks::new(&s, n, &joints);
        Model { s, joints, picks }
    }

    /// The picks at the spot nearest to a point, smallest first, and which one a click takes.
    fn at(&self, p: DVec3) -> Option<(Vec<usize>, usize)> {
        let h = self.s.tree.nearest(&self.s.m, p).unwrap();
        self.picks.at(&self.s, h.p, self.s.m.normal(h.tri), h.tri)
    }

    fn mask(&self, i: usize) -> Vec<bool> {
        match self.picks.all()[i].neck {
            None => self.picks.triangles(&self.s, i),
            Some(k) => (0..self.s.m.t.len()).map(|t| self.joints[k].contains(&(t as u32))).collect(),
        }
    }

    /// Whether what a click takes has these spots, and not those.
    fn takes(&self, at: DVec3, with: &[DVec3], without: &[DVec3]) {
        let (list, first) = self.at(at).unwrap_or_else(|| panic!("nothing at {at}"));
        let on = self.mask(list[first]);
        let has = |p: &DVec3| on[self.s.tree.nearest(&self.s.m, *p).unwrap().tri];
        with.iter().for_each(|p| assert!(has(p), "a click at {at} leaves out {p}"));
        without.iter().for_each(|p| assert!(!has(p), "a click at {at} takes {p} along"));
    }
}

/// Every area a click can take comes off as a closed solid, and nothing is lost.
fn all_come_off(m: &Model) {
    let whole = m.s.m.volume();
    for i in (0..m.picks.all().len()).filter(|&i| m.picks.all()[i].neck.is_none()) {
        let (cut, _) = cut_painted(&m.s, &m.s.seam_field(&m.mask(i), 14)).unwrap_or_else(|e| panic!("area {i}: {e:?}"));
        assert!(cut.parts.len() > 1);
        cut.parts.iter().for_each(|p| assert_solid(p, &format!("area {i}")));
        near(cut.parts.iter().map(|p| p.volume()).sum(), whole, whole * 1e-6, "volume");
    }
}

/// A shield lying flat against a body has no narrow place, only a fold round it.
#[test]
fn what_lies_flat_is_taken_whole() {
    let body = tube(&[(DVec3::Z * -30.0, 14.0), (DVec3::Z * 30.0, 14.0)], 48);
    let shield = box_mesh(DVec3::new(-11.0, -18.0, -16.0), DVec3::new(11.0, -11.0, 16.0));
    let m = Model::new(fine(solid::combine(&body, &[shield], &[]).unwrap(), 1.6));
    m.takes(DVec3::new(0.0, -18.0, 0.0), &[DVec3::new(9.0, -18.0, 14.0), DVec3::new(-11.0, -16.5, -10.0)], &[DVec3::new(0.0, 14.0, 0.0), DVec3::Z * 30.0]);
    all_come_off(&m);
}

/// The leg comes with its foot, and the foot is the smaller part.
#[test]
fn a_limb_brings_what_hangs_on_it() {
    let body = ball(DVec3::ZERO, 22.0, 48);
    let leg = tube(&[(DVec3::X * 14.0, 7.0), (DVec3::X * 48.0, 7.0)], 32);
    let foot = ball(DVec3::X * 54.0, 11.0, 36);
    let m = Model::new(fine(solid::combine(&body, &[leg, foot], &[]).unwrap(), 1.6));
    m.takes(DVec3::new(34.0, 7.0, 0.0), &[DVec3::X * 65.0, DVec3::new(34.0, -7.0, 0.0)], &[DVec3::X * -22.0]);
    let (list, _) = m.at(DVec3::X * 65.0).expect("the foot is found");
    assert!(list.len() > 1, "foot, then leg");
    assert!(m.at(DVec3::X * -22.0).is_none_or(|(l, i)| m.picks.all()[l[i]].share > 0.3), "the body is no area");
    all_come_off(&m);
}

#[test]
fn a_flat_patch_is_no_part() {
    let m = Model::new(Surface::new(ball(DVec3::ZERO, 30.0, 48)));
    assert!(m.at(DVec3::X * 30.0).is_none());
}

/// A faint fold across a head doesn't make the face a part before the head is.
#[test]
fn a_face_brings_its_head() {
    let (neck, head, face) = (tube(&[(DVec3::X * 14.0, 6.0), (DVec3::X * 40.0, 6.0)], 32), ball(DVec3::X * 46.0, 13.0, 48), ball(DVec3::X * 53.0, 12.5, 48));
    let m = Model::new(fine(solid::combine(&ball(DVec3::ZERO, 22.0, 48), &[neck, head, face], &[]).unwrap(), 1.6));
    let tip = DVec3::X * 65.5;
    m.takes(tip, &[DVec3::new(43.0, 0.0, 12.6)], &[DVec3::X * -22.0]);
    let (list, first) = m.at(tip).unwrap();
    assert!(first > 0 && m.picks.all()[list[first - 1]].neck.is_none(), "the face is still one step smaller");
}

/// Loose blocks go with the one they hang on.
#[test]
fn blocks_beyond_a_block_come_along() {
    let m = Model::new(Surface::new(repair(robot()).0));
    let on = |name: &str| robot_block(name);
    m.takes(on("right forearm"), &[on("palm")], &[on("head"), on("left forearm")]);
}

/// Picks still hold after triangles were divided.
#[test]
fn picks_outlast_finer_triangles() {
    let m = Model::new(fine(solid::combine(&ball(DVec3::ZERO, 20.0, 40), &[ball(DVec3::Z * 25.0, 11.0, 36)], &[]).unwrap(), 2.4));
    let now = m.s.refined(|_, _| 1.4, &mut vec![false; m.s.m.t.len()]).expect("divided");
    assert!(m.picks.fits(&now));
    assert!(!m.picks.fits(&Surface::new(now.m.clone())));
}
