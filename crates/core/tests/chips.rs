//! Spikes and flecks that a cut leaves have to go, and what the model has of its own stays.

use keymaster_core::chips::{clear, Chip};
use keymaster_core::cut::{cut, plane_field, Pieces};
use keymaster_core::glam::DVec3;
use keymaster_core::joints::{build, place, Settings, RESIN};
use keymaster_core::mesh::box_mesh;
use keymaster_core::select::Surface;
use keymaster_core::solid::{combine, common, rejoin};
use keymaster_core::TriMesh;

fn block(a: [f64; 3], b: [f64; 3]) -> TriMesh {
    box_mesh(DVec3::from_array(a), DVec3::from_array(b))
}

/// The model cut level at z = 10, except that the lower part keeps some of the upper one.
fn halves(m: TriMesh, keeps: &[TriMesh]) -> (Surface, Pieces) {
    let s = Surface::new(m);
    let mut p = cut(&s.m, &s.nb, &plane_field(&s.m, DVec3::Z * 10.0, DVec3::Z), None, true).unwrap();
    let low = low(&p);
    p.parts[low] = combine(&p.parts[low], &keeps.iter().map(|k| common(k, &s.m).unwrap()).collect::<Vec<_>>(), &[]).unwrap();
    p.parts[1 - low] = combine(&p.parts[1 - low], &[], keeps).unwrap();
    (s, p)
}

fn low(p: &Pieces) -> usize {
    (0..2).min_by(|a, b| p.parts[*a].bounds().min.z.total_cmp(&p.parts[*b].bounds().min.z)).unwrap()
}

fn cleared(s: &Surface, p: &mut Pieces, least: f64) -> Vec<Chip> {
    let done = clear(p, &s.m, &s.tree, least);
    for q in &p.parts {
        assert!(q.health().closed() && q.volume() > 0.0, "every part is a closed solid");
    }
    done
}

#[test]
fn a_thin_wall_goes_to_the_part_beside_it() {
    for least in [RESIN.thinnest, 0.8] {
        // It stands on the lower part, on the outside of the upper one.
        let fin = block([-1.0, 8.0, 9.9], [least * 0.4, 12.0, 10.0 + least * 5.0]);
        let (s, mut p) = halves(block([0.0; 3], [20.0; 3]), &[fin]);
        let low = low(&p);
        assert!(p.parts[low].bounds().max.z > 10.0 + least * 4.0);
        let done = cleared(&s, &mut p, least);
        assert!(done.iter().any(|c| c.part == low && c.to == Some(1 - low)), "{done:?}");
        assert!(p.parts[low].bounds().max.z < 10.0 + least, "the wall is gone: {}", p.parts[low].bounds().max.z);
        let sum: f64 = p.parts.iter().map(|q| q.volume()).sum();
        assert!((sum - 8000.0).abs() < 0.02, "nothing is lost: {sum}");

        let k = Settings { thinnest: least, ..Settings::default() };
        let b = build(&p, &place(&s.m, &s.tree, &p.faces, &k), &k);
        let whole = rejoin(&b.parts.iter().collect::<Vec<_>>(), &b.seams.iter().collect::<Vec<_>>()).unwrap();
        assert!(whole.health().closed() && (whole.volume() - 8000.0).abs() < 0.05, "and it goes back together: {}", whole.volume());
    }
}

#[test]
fn what_is_thin_in_the_model_stays() {
    // A fin of the model's own, right across the cut.
    let own = block([19.0, 9.85, 4.0], [24.0, 10.15, 16.0]);
    let (s, mut p) = halves(combine(&block([0.0; 3], [20.0; 3]), &[own], &[]).unwrap(), &[]);
    let was: Vec<f64> = p.parts.iter().map(|q| q.volume()).collect();
    let done = cleared(&s, &mut p, 0.4);
    assert!(done.is_empty(), "{done:?}");
    assert_eq!(was, p.parts.iter().map(|q| q.volume()).collect::<Vec<_>>());
}

#[test]
fn a_clean_cut_stays_as_it_is() {
    // Also something that sticks out but is thick enough to print.
    let (s, mut p) = halves(block([0.0; 3], [20.0; 3]), &[block([-1.0, 8.0, 9.9], [1.5, 12.0, 13.0])]);
    assert!(cleared(&s, &mut p, 0.4).is_empty());
}

/// A thin ledge that runs on round a corner along the cut. Taken off bit by bit it would be ragged.
#[test]
fn an_even_ledge_is_not_bitten_into() {
    let base = combine(&block([0.0, 0.0, 0.0], [20.0, 20.0, 10.0]), &[block([-0.7, -0.7, 9.85], [20.0, 20.0, 10.0])], &[]).unwrap();
    let whole = combine(&base, &[block([-0.7, -0.7, 10.0], [20.0, 20.0, 20.0])], &[]).unwrap();
    let (s, mut p) = halves(whole, &[]);
    let was = p.parts[low(&p)].volume();
    let got = cleared(&s, &mut p, 0.4);
    assert!(got.is_empty(), "{got:?}");
    assert_eq!(p.parts[low(&p)].volume(), was);
}
