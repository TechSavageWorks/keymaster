//! What a single click takes: joints and folded areas together.

mod common;
use common::*;
use keymaster_core::cut::cut_painted;
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::mesh::{box_mesh, TriMesh};
use keymaster_core::origin::{Origin, Root};
use keymaster_core::parts::{Natural, Place};
use keymaster_core::picks::Picks;
use keymaster_core::repair::repair;
use keymaster_core::select::Surface;
use keymaster_core::solid;
use std::collections::HashSet;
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

/// A click anywhere on a shoulder takes the whole arm, on both sides, whatever its panels look like.
#[test]
fn a_shoulder_brings_its_arm() {
    let mut add = vec![];
    for x in [-1.0, 1.0] {
        let mut block = |a: DVec3, b: DVec3| add.push(box_mesh(DVec3::new((a.x * x).min(b.x * x), a.y, a.z), DVec3::new((a.x * x).max(b.x * x), b.y, b.z)));
        block(DVec3::new(15.0, -4.0, 12.0), DVec3::new(22.0, 4.0, 22.0));
        block(DVec3::new(20.0, -10.0, 5.0), DVec3::new(38.0, 10.0, 27.0));
        // A raised panel, flush with the outer side.
        block(DVec3::new(24.0, -15.0, 7.0), DVec3::new(38.0, -9.0, 25.0));
        block(DVec3::new(25.0, -5.0, -2.0), DVec3::new(33.0, 5.0, 6.0));
        block(DVec3::new(20.0, -9.0, -32.0), DVec3::new(38.0, 9.0, -1.0));
    }
    let body = box_mesh(DVec3::new(-16.0, -22.0, -70.0), DVec3::new(16.0, 22.0, 40.0));
    let m = Model::new(fine(solid::combine(&body, &add, &[]).unwrap(), 1.6));
    for x in [-1.0, 1.0] {
        let hand = DVec3::new(x * 30.0, 0.0, -32.0);
        for p in [DVec3::new(x * 30.0, -15.0, 16.0), DVec3::new(x * 22.0, -10.0, 16.0), DVec3::new(x * 38.0, 0.0, 16.0), DVec3::new(x * 29.0, 10.0, 16.0)] {
            m.takes(p, &[hand, DVec3::new(x * 28.0, 10.0, 20.0)], &[DVec3::new(-hand.x, 0.0, -32.0), DVec3::new(0.0, -22.0, 0.0)]);
        }
    }
}

/// An arm bent close to the shoulder has two narrow places right beside each other that face
/// different ways, with the shoulder block between them. Both are joints, so a click on the block
/// takes the whole arm from the neck beside the chest, and nothing of the chest.
#[test]
fn a_shoulder_between_two_joints_keeps_both() {
    let block = |a: [f64; 3], b: [f64; 3]| box_mesh(a.into(), b.into());
    let body = block([-20.0, -14.0, -40.0], [20.0, 14.0, 40.0]);
    let add = [
        // The ledge on the chest, the neck, the shoulder, the upper arm and the forearm.
        block([19.0, -8.0, 18.0], [22.0, 8.0, 34.0]),
        block([21.0, -4.0, 21.0], [24.0, 4.0, 29.0]),
        block([23.5, -8.0, 17.8], [39.0, 8.0, 34.0]),
        block([23.7, -4.0, 8.0], [31.7, 4.0, 19.0]),
        block([23.0, -9.0, -28.0], [41.0, 9.0, 9.0]),
    ];
    let m = Model::new(fine(solid::combine(&body, &add, &[]).unwrap(), 1.6));
    let (hand, ledge) = (DVec3::new(32.0, 0.0, -28.0), DVec3::new(20.5, 8.0, 26.0));
    m.takes(DVec3::new(32.0, 8.0, 26.0), &[hand, DVec3::new(39.0, 0.0, 26.0)], &[ledge, DVec3::new(0.0, -14.0, 0.0)]);
    m.takes(DVec3::new(41.0, 0.0, -10.0), &[hand], &[ledge, DVec3::new(39.0, 0.0, 30.0)]);
}

/// A thigh that is narrowest halfway down still belongs to its leg: the fold is at the hip.
#[test]
fn a_leg_comes_off_at_the_hip() {
    let block = |a: [f64; 3], b: [f64; 3]| box_mesh(a.into(), b.into());
    let hips = block([-24.0, -12.0, 0.0], [24.0, 12.0, 40.0]);
    let mut add = vec![];
    for x in [-1.0, 1.0] {
        let mut leg = |a: [f64; 3], b: [f64; 3]| add.push(block([(a[0] * x).min(b[0] * x), a[1], a[2]], [(a[0] * x).max(b[0] * x), b[1], b[2]]));
        leg([9.0, -4.0, -4.0], [17.0, 4.0, 1.0]);
        leg([6.0, -7.0, -14.0], [20.0, 7.0, -2.0]);
        leg([7.0, -6.0, -26.0], [19.0, 6.0, -13.0]);
        leg([4.0, -8.5, -80.0], [22.0, 8.5, -25.0]);
    }
    let m = Model::new(fine(solid::combine(&hips, &add, &[]).unwrap(), 1.6));
    for x in [-1.0, 1.0] {
        m.takes(DVec3::new(x * 13.0, -8.5, -50.0), &[DVec3::new(x * 20.0, 0.0, -5.0), DVec3::new(x * 13.0, 0.0, -80.0)], &[DVec3::new(-x * 13.0, 0.0, -80.0), DVec3::new(0.0, -12.0, 20.0)]);
    }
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

/// Two ears on a head that sits on a body. After one is cut off, a click on the other still takes
/// that ear and nothing else, and what the rest divides into for Fill hasn't changed either.
#[test]
fn cutting_one_ear_off_leaves_the_other_a_part() {
    let body = box_mesh(DVec3::new(-20.0, -12.0, -50.0), DVec3::new(20.0, 12.0, -8.0));
    let neck = tube(&[(DVec3::Z * -10.0, 5.0), (DVec3::Z * 2.0, 5.0)], 32);
    let head = tube(&[(DVec3::Z * 0.0, 12.0), (DVec3::Z * 8.0, 15.0), (DVec3::Z * 20.0, 13.0), (DVec3::Z * 27.0, 7.0)], 40);
    let mut add = vec![neck, head];
    for x in [-1.0, 1.0] {
        add.push(tube(&[(DVec3::new(x * 11.0, 0.0, 12.0), 5.0), (DVec3::new(x * 18.0, 0.0, 12.0), 5.0)], 28));
        add.push(box_mesh(DVec3::new(x * 16.0 - 1.5, -1.5, 13.0), DVec3::new(x * 16.0 + 1.5, 1.5, 38.0)));
    }
    let whole = Model::new(fine(solid::combine(&body, &add, &[]).unwrap(), 1.3));
    let ear = |x: f64| [DVec3::new(x * 18.0, 0.0, 10.0), DVec3::new(x * 16.0, 0.0, 38.0), DVec3::new(x * 16.0, -5.0, 12.0)];
    let rest = [DVec3::new(0.0, -14.0, 14.0), DVec3::Z * 27.0, DVec3::new(20.0, 0.0, -30.0)];
    for x in [-1.0, 1.0] {
        // The post on it is a part of its own.
        [0, 2].iter().for_each(|&i| whole.takes(ear(x)[i], &ear(x), &[&rest[..], &ear(-x)].concat()));
    }
    let (list, first) = whole.at(ear(1.0)[0]).unwrap();
    let (cut, _) = cut_painted(&whole.s, &whole.s.seam_field(&whole.mask(list[first]), 14)).unwrap();
    assert_eq!(cut.parts.len(), 2);
    let left = cut.parts.iter().max_by(|a, b| a.volume().total_cmp(&b.volume())).unwrap();
    let s = Surface::new(left.clone());
    s.came_from(&whole.s);
    assert!(s.areas_known(), "nothing has to be read again");
    let mut places = whole.picks.natural.places();
    places.extend(cut.faces.iter().map(Place::of_cut));
    let n = Arc::new(Natural::of_piece(&s, &places));
    let joints = n.triangles(&s);
    let picks = Picks::new(&s, n, &joints);
    let left = Model { s, joints, picks };
    [0, 2].iter().for_each(|&i| left.takes(ear(-1.0)[i], &ear(-1.0), &rest));
    all_come_off(&left);
    // What was one area for Fill still is.
    for level in [0.1, 0.5, 0.9] {
        let same = |m: &Model| {
            let d = m.s.areas().divide(level);
            let of = |p: DVec3| d[m.s.areas().patch[m.s.tree.nearest(&m.s.m, p).unwrap().tri] as usize];
            let spots: Vec<DVec3> = ear(-1.0).into_iter().chain(rest).collect();
            spots.iter().flat_map(|a| spots.iter().map(|b| of(*a) == of(*b)).collect::<Vec<_>>()).collect::<Vec<_>>()
        };
        assert_eq!(same(&whole), same(&left), "at {level}");
    }
}

/// Between two posts that stand close together, the face below them is nothing but slivers. It
/// still is that face, and no area that goes up a post has some of it.
#[test]
fn a_level_face_stays_whole_between_two_posts() {
    let base = box_mesh(DVec3::new(-30.0, -15.0, 0.0), DVec3::new(30.0, 15.0, 12.0));
    let post = |x: f64| tube(&[(DVec3::new(x, 0.0, 6.0), 9.0), (DVec3::new(x, 0.0, 45.0), 9.0)], 150);
    let s = Surface::new(solid::combine(&base, &[post(-9.4), post(9.4)], &[]).unwrap());
    // As fine as a sculpt everywhere but there.
    let slivers = |p: DVec3| p.x.abs() < 3.0 && p.y.abs() < 9.0 && (p.z - 12.0).abs() < 1e-6;
    let s = Surface::new(s.refine(|m, t| if slivers(m.centroid(t)) { f64::INFINITY } else { 0.8 }, &mut vec![false; s.m.t.len()]).unwrap());
    let level = |t: usize| s.m.tri(t).iter().all(|p| (p.z - 12.0).abs() < 1e-6);
    assert!(s.m.t.len() > 150_000 && (0..s.m.t.len()).any(level));
    for by in [0.15, 0.55, 1.0] {
        let of = s.areas().divide(by);
        let area = |t: usize| of[s.areas().patch[t] as usize];
        let up: HashSet<u32> = (0..s.m.t.len()).filter(|&t| s.m.centroid(t).z > 13.0).map(area).collect();
        let took: f64 = (0..s.m.t.len()).filter(|&t| level(t) && up.contains(&area(t))).map(|t| s.m.cross(t).length() / 2.0).sum();
        assert!(took < 1e-3, "at {by} the posts take {took:.2} mm2 of the face below them");
    }
}

/// Going bigger spreads from what was clicked, and going smaller stays in it. The first guess is
/// never half of the model when the arm that was clicked has a joint of its own.
#[test]
fn bigger_and_smaller_stay_round_the_click() {
    for (name, m) in [("robot", robot()), ("trooper", trooper()), ("figure", figure())] {
        let m = Model::new(Surface::new(repair(m).0));
        let area = |on: &dyn Fn(usize) -> bool| (0..m.s.m.t.len()).filter(|&t| on(t)).map(|t| m.s.m.cross(t).length()).sum::<f64>();
        let masks: Vec<Vec<bool>> = (0..m.picks.all().len()).map(|i| m.mask(i)).collect();
        let mut steps = 0;
        for t in (0..m.s.m.t.len()).step_by(m.s.m.t.len() / 150 + 1) {
            let Some((list, first)) = m.picks.at(&m.s, m.s.m.centroid(t), m.s.m.normal(t), t) else { continue };
            for (k, w) in list.windows(2).enumerate() {
                let (a, b) = (&masks[w[0]], &masks[w[1]]);
                let within = area(&|t| a[t] && b[t]) / area(&|t| a[t]);
                assert!(within > if k >= first { 0.85 } else { 0.45 }, "{name}: step {k} of {list:?} keeps {within:.2} at {}", m.s.m.centroid(t));
                steps += 1;
            }
            let share = |i: usize| m.picks.all()[i].share;
            let joint = list.iter().any(|&i| m.picks.all()[i].neck.is_some() && share(i) < 0.5 && share(i) > 0.02);
            assert!(!joint || share(list[first]) <= 0.5, "{name}: half of it at {}", m.s.m.centroid(t));
        }
        assert!(steps > 20, "{name}: {steps}");
    }
}

/// A figure of blocks, standing in a pose: a chest with a head and arms, hips that hang over the
/// legs, and legs held by a post between two rails.
fn figure() -> TriMesh {
    let b = |x: [f64; 2], y: [f64; 2], z: [f64; 2]| box_mesh(DVec3::new(x[0], y[0], z[0]), DVec3::new(x[1], y[1], z[1]));
    let mut add = vec![
        b([-7.0, 7.0], [-5.0, 5.0], [38.0, 44.0]),
        b([-12.0, 12.0], [-10.0, 8.0], [18.0, 39.0]),
        b([-4.0, 4.0], [-4.0, 4.0], [38.0, 74.0]),
        b([-9.0, 9.0], [-9.0, 9.0], [72.0, 92.0]),
        b([-10.0, 10.0], [-12.0, -8.0], [78.0, 84.0]),
    ];
    for (x, y) in [(-1.0, 3.0), (1.0, -3.0)] {
        let side = |a: f64, c: f64| if x > 0.0 { [a, c] } else { [-c, -a] };
        // Arms.
        add.push(b(side(12.0, 22.0), [-3.0, 3.0], [58.0, 64.0]));
        add.push(b(side(19.0, 29.0), [-5.0, 5.0], [32.0 + y, 68.0]));
        // Legs, one a step ahead of the other.
        add.push(b(side(5.0, 11.0), [y - 3.0, y + 3.0], [6.0, 22.0]));
        add.push(b(side(2.0, 14.0), [y - 7.0, y + 7.0], [-34.0, 10.0]));
        for o in [-7.0, 5.0] {
            add.push(b(side(2.5, 13.5), [y + o, y + o + 2.0], [6.0, 18.4]));
        }
        add.push(b(side(1.0, 15.0), [y - 13.0, y + 8.0], [-44.0, -32.0]));
    }
    solid::combine(&b([-15.0, 15.0], [-9.0, 9.0], [43.0, 72.0]), &add, &[]).unwrap()
}

/// However much of the figure is off already, a click takes what it took on the whole of it. Its
/// pieces by themselves say something else: with both arms and a leg gone, the head brought the
/// chest along, and the leg the underside of the hips.
#[test]
fn what_is_cut_off_changes_nothing_about_the_rest() {
    let whole = Model::new(fine(figure(), 2.5));
    let (s, joints) = (Arc::new(Surface::new(whole.s.m.clone())), Arc::new(whole.joints.clone()));
    let origin = Origin::new(Arc::new(Root { s, picks: Arc::new(Picks::new(&whole.s, whole.picks.natural.clone(), &joints)), joints }));
    let parts = [DVec3::new(-29.0, 0.0, 45.0), DVec3::new(29.0, 0.0, 45.0), DVec3::new(-14.0, 3.0, -10.0), DVec3::new(14.0, -3.0, -10.0), DVec3::new(0.0, 9.0, 86.0)];
    let first = |m: &Model, p: DVec3| {
        let (l, f) = m.at(p).unwrap_or_else(|| panic!("nothing at {p}"));
        m.mask(l[f])
    };
    let was: Vec<Vec<bool>> = parts.iter().map(|p| first(&whole, *p)).collect();
    let mut left = Model::new(Surface::new(whole.s.m.clone()));
    let mut places = whole.picks.natural.places();
    for i in 0..3 {
        let (cut, _) = cut_painted(&left.s, &left.s.seam_field(&first(&left, parts[i]), 1)).unwrap();
        places.extend(cut.faces.iter().map(Place::of_cut));
        let chest = DVec3::new(0.0, 9.0, 60.0);
        let body = cut.parts.iter().min_by_key(|m| (Surface::new((*m).clone()).tree.nearest(m, chest).unwrap().p.distance(chest) * 1e6) as u64).unwrap();
        // Turned and moved on the way, as on the floor of a printer.
        let (m, from) = if i == 2 {
            let by = DAffine3::from_translation(DVec3::new(40.0, 5.0, -3.0)) * DAffine3::from_rotation_x(0.7);
            places = places.iter().map(|p| p.transformed(&by)).collect();
            (body.transformed(&by), origin.transformed(&by))
        } else {
            (body.clone(), origin.clone())
        };
        let s = Surface::new(m);
        if i < 2 {
            s.came_from(&left.s);
        }
        let n = Arc::new(Natural::of_piece(&s, &places));
        let mut joints = n.triangles(&s);
        let picks = Picks::of_piece(&s, n, &mut joints, &from);
        places = picks.natural.places();
        let to_piece = from.to.inverse();
        left = Model { s, joints, picks };
        for (p, was) in parts.iter().zip(&was).skip(i + 1) {
            let on = first(&left, to_piece.transform_point3(*p));
            let (mut both, mut any) = (0.0, 0.0);
            for t in 0..on.len() {
                let Some((_, _, o)) = from.spot(left.s.m.centroid(t), left.s.m.normal(t)) else { continue };
                let area = left.s.m.cross(t).length();
                both += if on[t] && was[o] { area } else { 0.0 };
                any += if on[t] || was[o] { area } else { 0.0 };
            }
            assert!(both > any * 0.97, "after {} cuts a click at {p} takes something else: {:.2} alike", i + 1, both / any);
        }
    }
}

/// What lies close beside a joint can look joined to the part on a piece. The belly beside a horn
/// came along that way, as two loose flaps. What belongs to the part was settled on the whole model.
#[test]
fn a_joint_takes_along_on_a_piece_what_it_took_on_the_whole() {
    let whole = Model::new(fine(figure(), 2.5));
    let (s, joints) = (Arc::new(Surface::new(whole.s.m.clone())), Arc::new(whole.joints.clone()));
    let n = whole.picks.natural.clone();
    let from = Origin::new(Arc::new(Root { s, picks: Arc::new(Picks::new(&whole.s, n.clone(), &joints)), joints: joints.clone() }));
    assert!(!joints.is_empty());
    for j in 0..joints.len() {
        let mut more = whole.joints.clone();
        let other: Vec<u32> = (0..whole.s.m.t.len() as u32).filter(|t| !more[j].contains(t)).take(more[j].len() / 4).collect();
        more[j].extend(other);
        Picks::of_piece(&whole.s, n.clone(), &mut more, &from);
        more[j].sort_unstable();
        let mut was = joints[j].clone();
        was.sort_unstable();
        assert_eq!(more[j].len(), was.len(), "joint {j} at {}", n.all()[j].at());
        assert!(more[j] == was);
    }
}
