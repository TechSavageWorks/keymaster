//! Where parts stand when the view is spread: clear of the model and of each other. The parts
//! themselves never change.

use crate::mesh::TriMesh;
use glam::DVec3;
use std::collections::HashSet;

/// Cells along the longest side of a part.
const CELLS: f64 = 32.0;
/// Cells along the longest side of the model where parts are kept apart. One stays free between them.
const ROOM: f64 = 24.0;
/// Every part that comes off moves at least this far, as a share of the model.
const LEAST: f64 = 0.1;
/// How far the view can be spread, and spots on the way, as multiples of a part's place. The
/// parts stay clear of each other at all of them.
const REACH: [f64; 5] = [1.0, 1.3, 1.7, 2.2, 1.0 / USUAL];
/// Where the slider stands after a cut.
pub const USUAL: f64 = 0.35;

/// The room a part takes up, in small cells.
#[derive(Clone, Debug, Default)]
pub struct Body {
    min: DVec3,
    step: f64,
    cells: Vec<[u16; 3]>,
}

impl Body {
    pub fn new(m: &TriMesh) -> Body {
        let b = m.bounds();
        let step = b.size().max_element() / CELLS;
        if m.t.is_empty() || step.is_nan() || step <= 0.0 {
            return Body::default();
        }
        // With an empty cell all round, so that everything outside hangs together.
        let min = b.min - step;
        let n = (b.size() / step).to_array().map(|x| x.ceil() as usize + 3);
        let at = |c: [usize; 3]| (c[2] * n[1] + c[1]) * n[0] + c[0];
        let cell = |p: DVec3| ((p - min) / step).to_array().map(|x| x as usize);
        const SURFACE: u8 = 1;
        const OUTSIDE: u8 = 2;
        let mut grid = vec![0u8; n[0] * n[1] * n[2]];
        for t in &m.t {
            let [a, b, c] = t.map(|k| m.v[k as usize]);
            let long = a.distance(b).max(b.distance(c)).max(c.distance(a));
            let k = (long / step).ceil().max(1.0) as usize;
            for i in 0..=k {
                for j in 0..=k - i {
                    let p = a + (b - a) * (i as f64 / k as f64) + (c - a) * (j as f64 / k as f64);
                    grid[at(cell(p))] = SURFACE;
                }
            }
        }
        let mut todo = vec![[0usize; 3]];
        while let Some(c) = todo.pop() {
            if std::mem::replace(&mut grid[at(c)], OUTSIDE) == OUTSIDE {
                continue;
            }
            for k in 0..3 {
                for up in [true, false] {
                    let mut o = c;
                    o[k] = if up { c[k] + 1 } else { c[k].wrapping_sub(1) };
                    if o[k] < n[k] && grid[at(o)] == 0 {
                        todo.push(o);
                    }
                }
            }
        }
        let mut cells = Vec::new();
        for z in 0..n[2] {
            for y in 0..n[1] {
                cells.extend((0..n[0]).filter(|&x| grid[at([x, y, z])] != OUTSIDE).map(|x| [x, y, z].map(|c| c as u16)));
            }
        }
        Body { min, step, cells }
    }

    fn middles(&self) -> impl Iterator<Item = DVec3> + '_ {
        self.cells.iter().map(|c| self.min + (DVec3::from(c.map(|x| x as f64)) + 0.5) * self.step)
    }
}

/// Parts that stand somewhere already.
pub struct Layout {
    size: f64,
    cell: f64,
    /// Cells taken at each spread, with one more all round.
    taken: [HashSet<[i32; 3]>; REACH.len()],
}

impl Layout {
    /// For a model whose longest side is `size`.
    pub fn new(size: f64) -> Layout {
        let size = size.max(1e-6);
        Layout { size, cell: size / ROOM, taken: Default::default() }
    }

    fn cells<'a>(&self, s: &'a Body, by: DVec3) -> impl Iterator<Item = [i32; 3]> + 'a {
        let cell = self.cell;
        s.middles().map(move |p| ((p + by) / cell).floor().as_ivec3().to_array())
    }

    /// Puts a part where it is moved by `by`.
    pub fn stand(&mut self, s: &Body, by: DVec3) {
        let round = |own: HashSet<[i32; 3]>| {
            let near = |c: i32| [c - 1, c, c + 1];
            own.into_iter().flat_map(move |[x, y, z]| near(x).into_iter().flat_map(move |x| near(y).into_iter().flat_map(move |y| near(z).map(|z| [x, y, z]))))
        };
        if by == DVec3::ZERO {
            let own: HashSet<[i32; 3]> = round(self.cells(s, by).collect()).collect();
            self.taken.iter_mut().for_each(|t| t.extend(own.iter().copied()));
            return;
        }
        for (i, k) in REACH.into_iter().enumerate() {
            let own = self.cells(s, by * k).collect();
            self.taken[i].extend(round(own));
        }
    }

    /// Whether a part moved by `by` stays clear of all the others.
    pub fn clear(&self, s: &Body, by: DVec3) -> bool {
        REACH.into_iter().zip(&self.taken).all(|(k, t)| self.cells(s, by * k).all(|c| !t.contains(&c)))
    }

    /// Moves a part out from `from` until it is clear of the others, and puts it there. Straight along
    /// `out`, unless another way is much shorter. Down is the last choice, since the model stands
    /// on the floor.
    pub fn place(&mut self, s: &Body, from: DVec3, out: DVec3) -> DVec3 {
        let out = out.normalize_or_zero();
        let ways = [out, DVec3::X, DVec3::NEG_X, DVec3::Y, DVec3::NEG_Y, DVec3::Z, DVec3::NEG_Z];
        let mut best = (f64::INFINITY, from + out * self.size);
        for way in ways.into_iter().filter(|w| *w != DVec3::ZERO) {
            let weight = (2.0 - way.dot(out)) * (1.0 + 0.5 * (-way.z).max(0.0));
            let mut go = self.size * LEAST;
            while go * weight < best.0 && go < self.size * 3.0 {
                if self.clear(s, from + way * go) {
                    best = (go * weight, from + way * go);
                    break;
                }
                go += self.cell / 2.0;
            }
        }
        self.stand(s, best.1);
        best.1
    }

    /// Lays out the pieces of a part that stood at `from`, each with the way it comes off. The largest
    /// stays where the part was, the others move clear of it.
    pub fn split(&mut self, pieces: &[(&Body, f64, DVec3)], from: DVec3) -> Vec<DVec3> {
        let mut order: Vec<usize> = (0..pieces.len()).collect();
        order.sort_by(|&a, &b| pieces[b].1.total_cmp(&pieces[a].1));
        let mut out = vec![from; pieces.len()];
        for (n, i) in order.into_iter().enumerate() {
            let (s, _, way) = pieces[i];
            if n == 0 {
                self.stand(s, from);
            } else {
                out[i] = self.place(s, from, way);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::box_mesh;

    fn block(a: [f64; 3], b: [f64; 3]) -> (TriMesh, Body) {
        let m = box_mesh(a.into(), b.into());
        let s = Body::new(&m);
        (m, s)
    }

    /// Whether two boxes overlap when both are moved.
    fn meet(a: &TriMesh, by: DVec3, b: &TriMesh, bby: DVec3) -> bool {
        let (a, b) = (a.bounds(), b.bounds());
        (a.min + by).cmplt(b.max + bby).all() && (b.min + bby).cmplt(a.max + by).all()
    }

    #[test]
    fn a_shape_is_filled_inside() {
        let (_, s) = block([0.0; 3], [10.0, 20.0, 5.0]);
        let volume = s.cells.len() as f64 * s.step.powi(3);
        assert!((1000.0..1500.0).contains(&volume), "{volume}");
        assert!(Body::new(&TriMesh::default()).cells.is_empty());
    }

    /// One part after another comes off: the model stays, nothing meets at any spread, and what
    /// moved before stays where it is.
    #[test]
    fn parts_stand_clear_of_the_model_and_each_other() {
        let body = block([-20.0, -10.0, 0.0], [20.0, 10.0, 60.0]);
        let arms = [block([20.0, -5.0, 40.0], [30.0, 5.0, 50.0]), block([20.0, -5.0, 25.0], [30.0, 5.0, 40.0]), block([-32.0, -5.0, 25.0], [-20.0, 5.0, 50.0])];
        let head = block([-5.0, -5.0, 60.0], [5.0, 5.0, 70.0]);
        let ways = [DVec3::X, DVec3::X, DVec3::NEG_X, DVec3::Z];
        let mut stood: Vec<(&TriMesh, &Body, DVec3)> = vec![];
        for ((m, s), way) in arms.iter().chain([&head]).zip(ways) {
            let mut l = Layout::new(70.0);
            stood.iter().for_each(|(_, s, by)| l.stand(s, *by));
            let by = l.split(&[(s, m.volume(), way), (&body.1, body.0.volume(), -way)], DVec3::ZERO);
            assert_eq!(by[1], DVec3::ZERO, "the model stays");
            assert!(by[0].dot(way) > 0.0, "{by:?}");
            stood.push((m, s, by[0]));
            for spread in [1.0, 1.5, 2.0, 1.0 / USUAL] {
                for (i, a) in stood.iter().enumerate() {
                    assert!(!meet(a.0, a.2 * spread, &body.0, DVec3::ZERO), "part {i} meets the model at {spread}");
                    assert!(stood[..i].iter().all(|b| !meet(a.0, a.2 * spread, b.0, b.2 * spread)), "part {i} meets another at {spread}");
                }
            }
        }
    }

    /// A part in a socket comes out the way it was pushed in, not through the wall beside it.
    #[test]
    fn a_part_comes_out_of_its_pocket() {
        let mut cup = TriMesh::default();
        for (a, b) in [([0.0, 0.0, 0.0], [40.0, 40.0, 10.0]), ([0.0, 0.0, 10.0], [10.0, 40.0, 40.0]), ([30.0, 0.0, 10.0], [40.0, 40.0, 40.0])] {
            cup.append(&box_mesh(a.into(), b.into()));
        }
        let (m, s) = block([10.0, 0.0, 10.0], [30.0, 40.0, 40.0]);
        let mut l = Layout::new(40.0);
        let by = l.split(&[(&Body::new(&cup), cup.volume(), DVec3::NEG_Z), (&s, m.volume(), DVec3::Z)], DVec3::ZERO);
        assert!(by[1].z > 30.0 && by[1].x == 0.0 && by[1].y == 0.0, "{by:?}");
    }
}
