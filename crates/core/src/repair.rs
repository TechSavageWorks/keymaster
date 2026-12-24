//! Makes a loaded file into sound solids.

use crate::bvh::Bvh;
use crate::cap::{self, Frame};
use crate::mesh::{flood, TriMesh, NONE};
use glam::DVec3;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub holes_filled: usize,
    pub flipped: usize,
    pub duplicates: usize,
    pub shells: usize,
    /// Specks too small to print.
    pub specks: usize,
}

impl Report {
    pub fn changed(&self) -> bool {
        self.holes_filled + self.flipped + self.duplicates + self.specks > 0
    }
    /// One sentence on what was done, or nothing.
    pub fn summary(&self) -> Option<String> {
        let mut s = Vec::new();
        let mut say = |n: usize, one: &str, many: &str| {
            if n > 0 {
                s.push(format!("{n} {}", if n == 1 { one } else { many }));
            }
        };
        say(self.holes_filled, "hole filled", "holes filled");
        say(self.flipped, "inside-out triangle turned", "inside-out triangles turned");
        say(self.duplicates, "duplicate triangle removed", "duplicate triangles removed");
        say(self.specks, "loose speck removed", "loose specks removed");
        (!s.is_empty()).then(|| format!("Repaired: {}.", s.join(", ")))
    }
}

pub fn repair(mut m: TriMesh) -> (TriMesh, Report) {
    let mut r = Report::default();
    m.v.iter_mut().for_each(|p| if !p.is_finite() { *p = DVec3::NAN });
    m.t.retain(|t| t.iter().all(|&k| m.v[k as usize].is_finite()));
    m.weld();
    r.duplicates = drop_duplicates(&mut m);
    r.flipped = agree(&mut m);
    // Filling one hole can close off or expose another where the surface pinches.
    for _ in 0..4 {
        separate(&mut m);
        let n = fill_holes(&mut m);
        r.holes_filled += n;
        if n == 0 {
            break;
        }
    }
    separate(&mut m);
    let (specks, shells, flipped) = settle_shells(&mut m);
    r.specks = specks;
    r.shells = shells;
    r.flipped += flipped;
    m.compact();
    (m, r)
}

/// Removes repeated triangles; a triangle lying back to back with itself goes entirely.
fn drop_duplicates(m: &mut TriMesh) -> usize {
    let mut seen: HashMap<[u32; 3], (usize, usize)> = HashMap::with_capacity(m.t.len());
    let odd = |t: &[u32; 3]| {
        let mut s = *t;
        s.sort_unstable();
        let i = t.iter().position(|&k| k == s[0]).unwrap();
        (s, t[(i + 1) % 3] != s[1])
    };
    for t in &m.t {
        let (k, o) = odd(t);
        let e = seen.entry(k).or_default();
        if o { e.1 += 1 } else { e.0 += 1 }
    }
    let before = m.t.len();
    let mut done: std::collections::HashSet<[u32; 3]> = Default::default();
    m.t.retain(|t| {
        let (k, o) = odd(t);
        let (f, b) = seen[&k];
        if f + b == 1 {
            return true;
        }
        f != b && (o == (b > f)) && done.insert(k)
    });
    before - m.t.len()
}

/// Turns triangles so neighbors agree about which side is out.
fn agree(m: &mut TriMesh) -> usize {
    let mut edges: HashMap<(u32, u32), Vec<u32>> = HashMap::with_capacity(m.t.len() * 3 / 2);
    for (i, t) in m.t.iter().enumerate() {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            edges.entry((a.min(b), a.max(b))).or_default().push(i as u32);
        }
    }
    let wrong = edges.iter().any(|(&(a, b), l)| {
        l.len() == 2 && runs(&m.t[l[0] as usize], a, b) == runs(&m.t[l[1] as usize], a, b)
    });
    if !wrong {
        return 0;
    }
    let mut state = vec![0u8; m.t.len()];
    let mut flips = 0;
    for s in 0..m.t.len() {
        if state[s] != 0 {
            continue;
        }
        state[s] = 1;
        let mut group = vec![s];
        let mut i = 0;
        while i < group.len() {
            let t = m.t[group[i]];
            i += 1;
            for k in 0..3 {
                let (a, b) = (t[k], t[(k + 1) % 3]);
                let l = &edges[&(a.min(b), a.max(b))];
                if l.len() != 2 {
                    continue;
                }
                let o = if l[0] as usize == group[i - 1] { l[1] } else { l[0] } as usize;
                if state[o] == 0 {
                    state[o] = 1;
                    if runs(&m.t[o], a, b) {
                        m.t[o].swap(1, 2);
                        state[o] = 2;
                    }
                    group.push(o);
                }
            }
        }
        // Whichever way fewer triangles had to turn is the way the file meant.
        let turned = group.iter().filter(|&&g| state[g] == 2).count();
        if turned * 2 > group.len() {
            group.iter().for_each(|&g| m.t[g].swap(1, 2));
            flips += group.len() - turned;
        } else {
            flips += turned;
        }
    }
    flips
}

fn runs(t: &[u32; 3], a: u32, b: u32) -> bool {
    (0..3).any(|k| t[k] == a && t[(k + 1) % 3] == b)
}

/// Gives every fan of triangles its own vertex, so solids that only touch at a point or an
/// edge don't count as joined.
pub fn separate(m: &mut TriMesh) {
    let nb = m.neighbors();
    // Corners joined across shared edges belong to one fan.
    let (fan, count) = flood(m.t.len() * 3, |c, f| {
        let (t, k) = (c / 3, c % 3);
        for e in [k, (k + 2) % 3] {
            let n = nb[t][e];
            if n != NONE {
                if let Some(j) = m.t[n as usize].iter().position(|&x| x == m.t[t][k]) {
                    f(n as usize * 3 + j);
                }
            }
        }
    });
    let mut v = vec![DVec3::ZERO; count];
    for (i, t) in m.t.iter_mut().enumerate() {
        for k in 0..3 {
            let f = fan[i * 3 + k];
            v[f as usize] = m.v[t[k] as usize];
            t[k] = f;
        }
    }
    m.v = v;
}

fn fill_holes(m: &mut TriMesh) -> usize {
    let nb = m.neighbors();
    // Open edges, run backward, are the edges a patch needs.
    let mut next: HashMap<u32, u32> = HashMap::new();
    for (i, n) in nb.iter().enumerate() {
        for k in 0..3 {
            if n[k] == NONE {
                next.insert(m.t[i][(k + 1) % 3], m.t[i][k]);
            }
        }
    }
    let mut starts: Vec<u32> = next.keys().copied().collect();
    starts.sort_unstable();
    let mut filled = 0;
    for s in starts {
        let mut l = Vec::new();
        let mut v = s;
        while let Some(n) = next.remove(&v) {
            l.push(v);
            v = n;
        }
        if l.len() < 3 || v != s {
            continue;
        }
        let p: Vec<DVec3> = l.iter().map(|&k| m.v[k as usize]).collect();
        let c = p.iter().sum::<DVec3>() / p.len() as f64;
        let patch = cap::fill(&[p], &Frame::new(c, cap::loop_normal(&l.iter().map(|&k| m.v[k as usize]).collect::<Vec<_>>())), l.len() > 24);
        let base = m.v.len() as u32;
        m.v.extend(&patch.extra);
        m.t.extend(patch.t.iter().map(|t| {
            t.map(|k| l.get(k as usize).copied().unwrap_or_else(|| base + k - l.len() as u32))
        }));
        filled += 1;
    }
    filled
}

/// Drops specks and turns inside-out shells, leaving real hollows alone.
fn settle_shells(m: &mut TriMesh) -> (usize, usize, usize) {
    let nb = m.neighbors();
    let (label, n) = m.shells(&nb);
    if n == 0 {
        return (0, 0, 0);
    }
    let mut vol = vec![0.0; n];
    let mut boxes = vec![crate::mesh::Aabb::EMPTY; n];
    let mut count = vec![0usize; n];
    let mut first = vec![0usize; n];
    let o = m.bounds().center();
    for i in 0..m.t.len() {
        let l = label[i] as usize;
        let [a, b, c] = m.tri(i);
        vol[l] += (a - o).dot((b - o).cross(c - o)) / 6.0;
        [a, b, c].into_iter().for_each(|p| boxes[l].add(p));
        count[l] += 1;
        first[l] = i;
    }
    let speck: Vec<bool> = (0..n)
        .map(|l| n > 1 && vol[l].abs() < 1e-3 && boxes[l].size().max_element() < 0.5)
        .collect();
    let mut turn = vec![false; n];
    if vol.iter().zip(&speck).any(|(v, s)| *v < 0.0 && !s) {
        let positive = m.subset((0..m.t.len()).filter(|&i| vol[label[i] as usize] > 0.0));
        let tree = Bvh::new(&positive);
        for l in 0..n {
            turn[l] = vol[l] < 0.0 && tree.winding(&positive, m.tri(first[l])[0]) < 1;
        }
    }
    let mut flipped = 0;
    let mut i = 0;
    m.t.retain_mut(|t| {
        let l = label[i] as usize;
        i += 1;
        if turn[l] {
            t.swap(1, 2);
            flipped += 1;
        }
        !speck[l]
    });
    let specks = speck.iter().filter(|s| **s).count();
    (specks, n - specks, flipped)
}

/// Splits a mesh into its loose pieces, keeping hollows with the solid around them.
pub fn loose_pieces(m: &TriMesh) -> Vec<TriMesh> {
    let nb = m.neighbors();
    let (label, n) = m.shells(&nb);
    let mut tris: Vec<Vec<[u32; 3]>> = vec![Vec::new(); n];
    for (t, &l) in m.t.iter().zip(&label) {
        tris[l as usize].push(*t);
    }
    let shells: Vec<TriMesh> = tris.into_iter().map(|t| TriMesh::from_shared(&m.v, t)).collect();
    let (hollow, mut solid): (Vec<_>, Vec<_>) = shells.into_iter().partition(|s| s.volume() < 0.0);
    let trees: Vec<Bvh> = solid.iter().map(Bvh::new).collect();
    let homes: Vec<Option<usize>> = hollow
        .iter()
        .map(|h| (0..solid.len()).find(|&i| trees[i].winding(&solid[i], h.v[0]) > 0))
        .collect();
    for (h, home) in hollow.iter().zip(homes) {
        if let Some(i) = home {
            solid[i].append(h);
        }
    }
    solid.sort_by(|a, b| b.volume().total_cmp(&a.volume()));
    solid
}
