//! Outlines with points to take hold of: of a key, or of the wall of a pocket.
//!
//! The outline itself stays as fine as it is. A few of its corners are the points a person can
//! drag, and what lies between two of them goes along: a straight side stays straight, a curve
//! stays a curve.

use crate::cap;
use glam::DVec2;

/// Most points to offer at first. A person can add more.
const MOST: usize = 12;
/// How far the line through the points may be from the outline, against its size.
const NEAR: f64 = 0.05;
/// A stretch this much off its chord is a curve, against its length.
const CURVED: f64 = 0.06;
/// Sharpest corner that can be made. A sharper one breaks off, or doesn't print.
const SHARPEST: f64 = 0.7;
/// About how many corners a stretch between two points is made of.
const FINE: f64 = 100.0;

/// What a person takes hold of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Hold {
    /// One of the points.
    Point(usize),
    /// The middle between a point and the next one, which becomes a point of its own.
    After(usize),
}

/// A closed outline and which of its corners are points to drag.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Line {
    pub at: Vec<DVec2>,
    pub grips: Vec<usize>,
}

impl Line {
    /// Finds good points to offer on an outline.
    pub fn new(l: &[DVec2]) -> Line {
        let (lo, hi) = l.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |a, p| (a.0.min(*p), a.1.max(*p)));
        let size = (hi - lo).max_element();
        let round: f64 = (0..l.len()).map(|i| l[i].distance(l[(i + 1) % l.len()])).sum();
        let mut near = NEAR * size;
        loop {
            let grips = simple(l, near);
            if grips.len() <= MOST {
                return Line { at: l.to_vec(), grips }.finer(round / FINE);
            }
            near *= 1.25;
        }
    }

    /// The same with corners no further apart than `step`.
    fn finer(&self, step: f64) -> Line {
        let mut at = Vec::new();
        let mut is = vec![0; self.at.len()];
        for i in 0..self.at.len() {
            is[i] = at.len();
            let (a, b) = (self.at[i], self.at[(i + 1) % self.at.len()]);
            let n = (a.distance(b) / step.max(1e-6)).ceil().max(1.0) as usize;
            at.extend((0..n).map(|k| a.lerp(b, k as f64 / n as f64)));
        }
        Line { at, grips: self.grips.iter().map(|g| is[*g]).collect() }
    }

    /// The corners from one point to the next, both with them.
    fn stretch(&self, k: usize) -> Vec<usize> {
        let n = self.at.len();
        let (a, b) = (self.grips[k], self.grips[(k + 1) % self.grips.len()]);
        let long = (b + n - a - 1) % n + 1;
        (0..=long).map(|i| (a + i) % n).collect()
    }

    /// Halfway along a stretch, as a corner of the outline. None where it has none.
    fn middle(&self, k: usize) -> Option<usize> {
        let s = self.stretch(k);
        let along = self.along(&s);
        let half = along[along.len() - 1] / 2.0;
        (1..s.len() - 1).min_by(|a, b| (along[*a] - half).abs().total_cmp(&(along[*b] - half).abs())).map(|i| s[i])
    }

    fn along(&self, s: &[usize]) -> Vec<f64> {
        let mut sum = 0.0;
        let mut out = vec![0.0];
        for w in s.windows(2) {
            sum += self.at[w[0]].distance(self.at[w[1]]);
            out.push(sum);
        }
        out
    }

    /// Everything there is to take hold of, and where.
    pub fn holds(&self) -> Vec<(Hold, DVec2)> {
        let points = self.grips.iter().enumerate().map(|(k, g)| (Hold::Point(k), self.at[*g]));
        let middles = (0..self.grips.len()).filter_map(|k| Some((Hold::After(k), self.at[self.middle(k)?])));
        points.chain(middles).collect()
    }

    /// The outline with one point moved by this much.
    pub fn pulled(&self, hold: Hold, by: DVec2) -> Line {
        let mut out = self.clone();
        let k = match hold {
            Hold::Point(k) => k,
            Hold::After(k) => {
                let Some(m) = self.middle(k) else { return out };
                out.grips.insert(k + 1, m);
                k + 1
            }
        };
        let n = out.grips.len();
        let from = out.clone();
        out.at[from.grips[k]] += by;
        for (s, up) in [(from.stretch((k + n - 1) % n), true), (from.stretch(k), false)] {
            let along = from.along(&s);
            let whole = along[along.len() - 1].max(1e-12);
            let (a, b) = (from.at[s[0]], from.at[s[s.len() - 1]]);
            let curved = s.iter().map(|i| cap::seg_dist(from.at[*i], a, b)).fold(0.0, f64::max) > a.distance(b) * CURVED;
            for i in 1..s.len() - 1 {
                let w = if up { along[i] / whole } else { 1.0 - along[i] / whole };
                out.at[s[i]] += by * if curved { w * w * (3.0 - 2.0 * w) } else { w };
            }
        }
        out
    }

    /// The outline without one of its points: straight from the one before to the one after.
    pub fn without(&self, k: usize) -> Option<Line> {
        let n = self.grips.len();
        if n < 4 {
            return None;
        }
        let mut out = self.clone();
        out.grips.remove(k);
        let s = out.stretch(if k == 0 { n - 2 } else { k - 1 });
        let along = self.along(&s);
        let (a, b) = (self.at[s[0]], self.at[s[s.len() - 1]]);
        (1..s.len() - 1).for_each(|i| out.at[s[i]] = a.lerp(b, along[i] / along[along.len() - 1].max(1e-12)));
        Some(out)
    }

    /// Whether it is an outline that can be made: it doesn't cross itself, nowhere is it
    /// narrower than `least`, and no corner is too sharp.
    pub fn good(&self, least: f64) -> bool {
        let n = self.at.len();
        let g = self.grips.len();
        let sharp = (0..g).any(|k| {
            let (a, p, b) = (self.at[self.grips[(k + g - 1) % g]], self.at[self.grips[k]], self.at[self.grips[(k + 1) % g]]);
            (a - p).angle_to(b - p).abs() < SHARPEST
        });
        if sharp {
            return false;
        }
        let along = self.along(&(0..=n).map(|i| i % n).collect::<Vec<_>>());
        let round = along[n];
        for i in 0..n {
            for k in i + 2..n {
                let way = along[k] - along[i + 1];
                let way = way.min(round - (along[k + 1] - along[i]));
                let (a, b, c, d) = (self.at[i], self.at[(i + 1) % n], self.at[k], self.at[(k + 1) % n]);
                if way > least * 3.0 && cap::seg_dist(a, c, d).min(cap::seg_dist(c, a, b)) < least {
                    return false;
                }
                let over = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
                if (i + n - k) % n != 1 && over(a, b, c) * over(a, b, d) < 0.0 && over(c, d, a) * over(c, d, b) < 0.0 {
                    return false;
                }
            }
        }
        true
    }

    pub fn moved(&self, by: DVec2) -> Line {
        Line { at: self.at.iter().map(|p| *p + by).collect(), grips: self.grips.clone() }
    }

    pub fn scaled(&self, by: f64) -> Line {
        Line { at: self.at.iter().map(|p| *p * by).collect(), grips: self.grips.clone() }
    }
}

/// The spot from which the whole outline is seen best, and how far the closest side runs past it.
/// Less than 0 where no spot sees all of it.
pub(crate) fn seen_from(l: &[DVec2]) -> (DVec2, f64) {
    let n = l.len();
    let turn = cap::signed_area(l).signum();
    let sides: Vec<(DVec2, DVec2)> = (0..n).map(|i| (l[i], (l[(i + 1) % n] - l[i]).normalize_or_zero() * turn)).filter(|s| s.1 != DVec2::ZERO).collect();
    let room = |p: DVec2| sides.iter().map(|(a, d)| d.perp_dot(p - *a)).fold(f64::INFINITY, f64::min);
    // It only rises toward the best one, so looking around is enough.
    let size = l.iter().map(|p| p.distance(l[0])).fold(0.0, f64::max);
    let mut best = (DVec2::ZERO, room(DVec2::ZERO));
    let mut step = size / 4.0;
    while step > size * 1e-4 {
        let next = (0..12).map(|i| best.0 + DVec2::from_angle(i as f64 * 0.5236) * step).map(|p| (p, room(p))).max_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        // The old middle stays unless another is really better.
        if next.1 > best.1 + size * 1e-5 { best = next } else { step *= 0.6 }
    }
    best
}

/// Corners of an outline so that the line through them is nowhere further than `near` from it.
fn simple(l: &[DVec2], near: f64) -> Vec<usize> {
    fn run(l: &[DVec2], a: usize, b: usize, near: f64, out: &mut Vec<usize>) {
        let n = l.len();
        let far = (a + 1..b).map(|i| (cap::seg_dist(l[i % n], l[a % n], l[b % n]), i)).max_by(|x, y| x.0.total_cmp(&y.0));
        match far {
            Some((d, i)) if d > near => {
                run(l, a, i, near, out);
                run(l, i, b, near, out);
            }
            _ => out.push(a % n),
        }
    }
    let n = l.len();
    let c = l.iter().sum::<DVec2>() / n as f64;
    let far = |p: DVec2| (0..n).max_by(|&a, &b| l[a].distance_squared(p).total_cmp(&l[b].distance_squared(p))).unwrap();
    let a = far(c);
    let b = far(l[a]);
    let b = if b > a { b } else { b + n };
    let mut out = Vec::new();
    run(l, a, b, near, &mut out);
    run(l, b, a + n, near, &mut out);
    if out.len() < 3 {
        // Long and thin: the widest place between the two ends.
        let mid = (a + b) / 2;
        out = vec![a % n, mid % n, b % n];
    }
    out.sort_unstable();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::joints::{outline, Shape};

    #[test]
    fn every_key_gets_points_where_its_corners_are() {
        for (shape, n) in [(Shape::Square, 4), (Shape::Hex, 6), (Shape::Round, 8), (Shape::Cross, 12)] {
            let l = Line::new(&outline(shape, 5.0, 0.0));
            assert_eq!(l.grips.len(), n, "{shape:?}");
            assert_eq!(l.holds().len(), 2 * n);
            assert!(l.good(0.4), "{shape:?}");
        }
    }

    #[test]
    fn a_side_stays_straight_and_only_what_is_beside_a_point_moves() {
        let l = Line::new(&[DVec2::ZERO, DVec2::X * 10.0, DVec2::ONE * 10.0, DVec2::Y * 10.0]);
        let k = l.grips.iter().position(|g| l.at[*g] == DVec2::ONE * 10.0).unwrap();
        let p = l.pulled(Hold::Point(k), DVec2::splat(5.0));
        assert!(p.at.iter().any(|q| q.distance(DVec2::splat(15.0)) < 1e-9));
        assert!(p.at.iter().any(|q| q.distance(DVec2::new(12.5, 7.5)) < 0.4));
        assert!(p.at.iter().zip(&l.at).filter(|(_, q)| q.x < 1e-9 || q.y < 1e-9).all(|(a, b)| a == b));
        let more = l.pulled(Hold::After(k), DVec2::ONE);
        assert_eq!(more.grips.len(), 5);
        assert_eq!(more.without(k + 1).unwrap().grips.len(), 4);
        // Through the side across from it.
        assert!(!l.pulled(Hold::Point(k), DVec2::splat(-14.0)).good(0.4));
        assert!(seen_from(&p.at).1 > 3.0);
    }
}
