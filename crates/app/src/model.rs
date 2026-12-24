//! What is open: parts, their history, and the work done off the interface thread.

use keymaster_core::cut::{self, Pieces};
use keymaster_core::glam::{DAffine3, DVec3};
use keymaster_core::joints::{self, Joint, Settings};
use keymaster_core::mesh::{Aabb, TriMesh};
use keymaster_core::repair;
use keymaster_core::select::Surface;
use keymaster_core::{io, solid};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

#[derive(Clone)]
pub struct Part {
    pub id: u64,
    pub name: String,
    pub color: usize,
    pub surf: Arc<Surface>,
    pub bounds: Aabb,
    /// Direction this part moves when the view is spread.
    pub spread: DVec3,
    pub visible: bool,
    /// A loose dowel rather than a piece of the model.
    pub pin: bool,
    /// The keys at this part's faces, to show when looking inside. Already part of the mesh.
    pub keys: Vec<Arc<TriMesh>>,
}

impl Part {
    pub fn new(name: String, color: usize, m: TriMesh) -> Part {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let bounds = m.bounds();
        Part {
            id: NEXT.fetch_add(1, Ordering::Relaxed),
            name,
            color,
            surf: Arc::new(Surface::new(m)),
            bounds,
            spread: DVec3::ZERO,
            visible: true,
            pin: false,
            keys: vec![],
        }
    }
    pub fn mesh(&self) -> &TriMesh {
        &self.surf.m
    }
}

pub fn bounds<'a>(parts: impl IntoIterator<Item = &'a Part>) -> Aabb {
    parts.into_iter().fold(Aabb::EMPTY, |b, p| b.union(p.bounds))
}

/// Hands each key to the part it sits in or nearest to.
fn share_keys(keys: &[Arc<TriMesh>], parts: &mut [Part]) {
    for k in keys {
        let c = k.bounds().center();
        let far = |p: &Part| match p.surf.tree.winding(p.mesh(), c) {
            0 => p.surf.tree.nearest(p.mesh(), c).map_or(f64::INFINITY, |h| h.p.distance(c)),
            _ => 0.0,
        };
        if let Some(p) = parts.iter_mut().filter(|p| !p.pin).min_by(|a, b| far(a).total_cmp(&far(b))) {
            p.keys.push(k.clone());
        }
    }
}

/// What to cut, ready for the preview.
#[derive(Clone)]
pub enum Spec {
    Plane {
        o: DVec3,
        n: DVec3,
        /// Only the ring nearest this point.
        only: Option<DVec3>,
    },
    Painted {
        mask: Arc<Vec<bool>>,
        smooth: usize,
        flat: bool,
    },
}

/// A checked cut, waiting for the person to press Cut.
pub struct Plan {
    pub surf: Arc<Surface>,
    pub pieces: Pieces,
    pub joints: Vec<Joint>,
    pub settings: Settings,
    pub rings: Vec<Vec<DVec3>>,
}

pub fn plan(s: &Arc<Surface>, spec: &Spec, k: &Settings) -> Result<Plan, String> {
    let nearest = |rings: &[cut::Ring], p: DVec3| {
        (0..rings.len()).min_by(|&a, &b| {
            let d = |i: usize| rings[i].p.iter().map(|q| q.distance_squared(p)).fold(f64::INFINITY, f64::min);
            d(a).total_cmp(&d(b))
        })
    };
    let (field, only, flat) = match spec {
        Spec::Plane { o, n, only } => (cut::plane_field(&s.m, *o, *n), *only, true),
        Spec::Painted { mask, smooth, flat } => {
            let f = s.seam_field(mask, *smooth);
            if *flat {
                // Lay a plane through the longest seam.
                let r = cut::rings(&s.m, &s.nb, &f);
                let r = r.first().ok_or("Paint the area you want to cut off.")?;
                let c = r.p.iter().sum::<DVec3>() / r.p.len() as f64;
                let n = -keymaster_core::cap::loop_normal(&r.p).normalize_or(DVec3::Z);
                (cut::plane_field(&s.m, c, n), Some(r.p[0]), true)
            } else {
                (f, None, false)
            }
        }
    };
    let rings = cut::rings(&s.m, &s.nb, &field);
    let chosen: Option<Vec<usize>> = match only {
        Some(p) => Some(nearest(&rings, p).into_iter().collect()),
        // Crumbs where the brush just missed a triangle aren't seams.
        None if !flat => {
            let long = rings.first().map_or(0.0, |r| r.length);
            Some((0..rings.len()).filter(|&i| rings[i].length > long * 0.04).collect())
        }
        None => None,
    };
    if rings.is_empty() {
        return Err(match spec {
            Spec::Plane { .. } => "The cut doesn't touch this part.".into(),
            _ => "Paint the area you want to cut off.".into(),
        });
    }
    let shown = match &chosen {
        Some(c) => c.iter().map(|&i| rings[i].p.clone()).collect(),
        None => rings.iter().map(|r| r.p.clone()).collect(),
    };
    let pieces = cut::cut(&s.m, &s.nb, &field, chosen.as_deref(), flat).map_err(|e| e.to_string())?;
    let total: f64 = s.m.volume();
    if pieces.parts.iter().any(|p| p.volume() < total * 1e-7) {
        return Err("The painted area is flat, so there is nothing to cut off. Paint around the whole part, or use a flat cut.".into());
    }
    let joints = joints::place(&s.m, &s.tree, &pieces.faces, k);
    Ok(Plan { surf: s.clone(), pieces, joints, settings: k.clone(), rings: shown })
}

/// Turns finished meshes into parts named after the one they came from.
pub fn finish(from: &Part, plan: &Plan) -> (Vec<Part>, Vec<String>) {
    let b = joints::build(&plan.pieces, &plan.joints, &plan.settings);
    let n = b.parts.len();
    let mut out: Vec<Part> = b
        .parts
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let mut p = Part::new(format!("{} {}", from.name, i + 1), if i == 0 { from.color } else { from.color + i }, m);
            p.spread = from.spread + plan_spread(&plan.pieces, i);
            p
        })
        .collect();
    debug_assert_eq!(out.len(), n);
    share_keys(&from.keys, &mut out);
    if b.keyed {
        for j in plan.joints.iter().filter(|j| j.problem.is_none()) {
            let f = &plan.pieces.faces[j.face];
            let own = if plan.settings.swap { f.b } else { f.a };
            out[own].keys.push(Arc::new(joints::preview(f, j, &plan.settings)));
        }
    }
    // Dowels stand in a row beside the model.
    let mut x = from.bounds.max.x + 10.0;
    for (i, mut m) in b.pins.into_iter().enumerate() {
        let w = m.bounds().size().x;
        let to = DVec3::new(x + w / 2.0, from.bounds.center().y, from.bounds.min.z);
        m = m.transformed(&DAffine3::from_translation(to));
        x += w + 4.0;
        let mut p = Part::new(format!("{} dowel {}", from.name, i + 1), 5, m);
        p.pin = true;
        out.push(p);
    }
    (out, b.warnings)
}

/// Which way a planned piece moves when spread.
pub fn plan_spread(p: &Pieces, i: usize) -> DVec3 {
    p.faces
        .iter()
        .map(|f| if f.a == i { -f.frame.n } else if f.b == i { f.frame.n } else { DVec3::ZERO })
        .sum::<DVec3>()
        .clamp_length_max(1.0)
}

/// Cuts along several planes in turn, with keys on every face. Tiny tips stay on their
/// neighbor where they reach no further than `spare`, the room left on each axis.
pub fn many(from: &Part, planes: &[(DVec3, DVec3)], spare: DVec3, k: &Settings) -> (Vec<Part>, Vec<String>) {
    let mut parts = vec![from.clone()];
    let mut warnings = Vec::new();
    let tiny = from.mesh().volume() * 0.005;
    for &(o, n) in planes {
        let mut next = Vec::new();
        for p in parts {
            if p.pin {
                next.push(p);
                continue;
            }
            let s = &p.surf;
            match cut::cut_but_tips(&s.m, &s.nb, o, n, tiny, spare.dot(n.abs())) {
                Ok(Some(pieces)) => {
                    let joints = joints::place(&s.m, &s.tree, &pieces.faces, k);
                    let pl = Plan { surf: s.clone(), pieces, joints, settings: k.clone(), rings: vec![] };
                    let (got, w) = finish(&p, &pl);
                    warnings.extend(w);
                    next.extend(got);
                }
                Ok(None) | Err(cut::CutError::Misses) => next.push(p),
                Err(e) => {
                    warnings.push(e.to_string());
                    next.push(p);
                }
            }
        }
        parts = next;
    }
    let mid = from.bounds.center();
    let size = from.bounds.size().max(DVec3::splat(1.0));
    let (mut a, mut b) = (0, 0);
    let mut x = from.bounds.max.x + 10.0;
    for p in &mut parts {
        if p.pin {
            b += 1;
            p.name = format!("{} dowel {b}", from.name);
            let w = p.bounds.size().x;
            let to = DVec3::new(x + w / 2.0, mid.y, from.bounds.min.z);
            let at = DVec3::new(p.bounds.center().x, p.bounds.center().y, p.bounds.min.z);
            let mut q = Part::new(p.name.clone(), 5, p.mesh().transformed(&DAffine3::from_translation(to - at)));
            q.pin = true;
            *p = q;
            x += w + 4.0;
        } else {
            p.color = from.color + a;
            a += 1;
            p.name = format!("{} {a}", from.name);
            p.spread = (p.bounds.center() - mid) / size * 2.0;
        }
    }
    warnings.dedup();
    (parts, warnings)
}

pub enum Done {
    Loaded { parts: Vec<Part>, notes: Vec<String>, errors: Vec<String> },
    /// The listed part becomes these.
    Replaced { id: u64, parts: Vec<Part>, warnings: Vec<String>, what: &'static str, was_cut: bool },
    Saved(Result<PathBuf, String>),
    Failed(String),
    Update(Box<crate::update::State>),
}

pub fn load(paths: Vec<PathBuf>, first_color: usize) -> Done {
    let (mut parts, mut notes, mut errors) = (Vec::new(), Vec::new(), Vec::new());
    for p in paths {
        let file = p.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
        match io::load(&p) {
            Err(e) => errors.push(format!("{file}: {e}")),
            Ok(list) => {
                for l in list {
                    let (m, r) = repair::repair(l.mesh);
                    if m.t.is_empty() {
                        errors.push(format!("{file}: nothing solid in it."));
                        continue;
                    }
                    if !m.health().closed() {
                        errors.push(format!("{file}: the surface could not be fully closed, so some cuts may fail."));
                    }
                    if let Some(s) = r.summary() {
                        notes.push(format!("{}: {s}", l.name));
                    }
                    parts.push(Part::new(l.name, first_color + parts.len(), m));
                }
            }
        }
    }
    Done::Loaded { parts, notes, errors }
}

pub fn unite(p: &Part) -> Done {
    match solid::unite(p.mesh()) {
        Ok(m) => {
            let mut q = Part::new(p.name.clone(), p.color, m);
            q.spread = p.spread;
            q.keys = p.keys.clone();
            Done::Replaced { id: p.id, parts: vec![q], warnings: vec![], what: "Shells merged into one solid.", was_cut: false }
        }
        Err(e) => Done::Failed(e),
    }
}

pub fn separate(p: &Part) -> Done {
    let l = repair::loose_pieces(p.mesh());
    if l.len() < 2 {
        return Done::Failed("This part is all one piece.".into());
    }
    let mid = p.bounds.center();
    let size = p.bounds.size().length();
    let mut parts: Vec<Part> = l
        .into_iter()
        .enumerate()
        .map(|(i, m)| {
            let mut q = Part::new(format!("{} {}", p.name, i + 1), p.color + i, m);
            q.spread = p.spread + (q.bounds.center() - mid) / size;
            q
        })
        .collect();
    share_keys(&p.keys, &mut parts);
    Done::Replaced { id: p.id, parts, warnings: vec![], what: "Loose pieces separated.", was_cut: true }
}

pub fn transform(p: &Part, m: DAffine3) -> Done {
    let mut q = Part::new(p.name.clone(), p.color, p.mesh().transformed(&m));
    q.spread = m.transform_vector3(p.spread).normalize_or_zero() * p.spread.length();
    q.pin = p.pin;
    q.keys = p.keys.iter().map(|k| Arc::new(k.transformed(&m))).collect();
    Done::Replaced { id: p.id, parts: vec![q], warnings: vec![], what: "", was_cut: false }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Format {
    Stl,
    ThreeMf,
    Zip,
}

/// Saves next to the target first, so a failed save never harms an existing file.
pub fn save(parts: Vec<Part>, format: Format, to: PathBuf) -> Done {
    let list: Vec<(String, &TriMesh)> = parts.iter().map(|p| (p.name.clone(), p.mesh())).collect();
    let write = |to: &PathBuf, f: &dyn Fn(&mut std::fs::File) -> Result<(), String>| -> Result<(), String> {
        let mut tmp = to.clone().into_os_string();
        tmp.push(".part");
        let tmp = PathBuf::from(tmp);
        let r = std::fs::File::create(&tmp)
            .map_err(|e| e.to_string())
            .and_then(|mut h| f(&mut h).and_then(|_| h.sync_all().map_err(|e| e.to_string())))
            .and_then(|_| std::fs::rename(&tmp, to).map_err(|e| e.to_string()));
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        r
    };
    let r = match format {
        Format::ThreeMf => write(&to, &|f| io::write_3mf(f, &list)),
        Format::Zip => write(&to, &|f| io::write_zip(f, &list)),
        // One part goes to the named file, several into a folder.
        Format::Stl if list.len() == 1 => write(&to, &|f| {
            use std::io::Write;
            f.write_all(&io::stl_bytes(list[0].1)).map_err(|e| e.to_string())
        }),
        Format::Stl => io::unique_names(&list).into_iter().try_for_each(|(n, m)| {
            write(&to.join(format!("{n}.stl")), &|f| {
                use std::io::Write;
                f.write_all(&io::stl_bytes(m)).map_err(|e| e.to_string())
            })
        }),
    };
    Done::Saved(r.map(|_| to).map_err(|e| format!("The file could not be saved: {e}")))
}

pub struct Request {
    pub ticket: u64,
    pub surf: Arc<Surface>,
    pub spec: Spec,
    pub settings: Settings,
}

type Planned = (u64, Result<Plan, String>);

/// Works out previews one at a time, always the newest asked for.
pub struct Previewer {
    slot: Arc<(Mutex<Option<Request>>, Condvar)>,
    pub results: Receiver<Planned>,
}

impl Previewer {
    pub fn new(wake: impl Fn() + Send + 'static) -> Previewer {
        let slot: Arc<(Mutex<Option<Request>>, Condvar)> = Default::default();
        let (tx, results): (Sender<Planned>, _) = std::sync::mpsc::channel();
        let s = slot.clone();
        std::thread::spawn(move || loop {
            let r = {
                let mut g = s.0.lock().unwrap();
                while g.is_none() {
                    g = s.1.wait(g).unwrap();
                }
                g.take().unwrap()
            };
            let p = guarded(|| plan(&r.surf, &r.spec, &r.settings)).unwrap_or_else(Err);
            if tx.send((r.ticket, p)).is_err() {
                return;
            }
            wake();
        });
        Previewer { slot, results }
    }
    pub fn ask(&self, r: Request) {
        *self.slot.0.lock().unwrap() = Some(r);
        self.slot.1.notify_one();
    }
}

/// Runs geometry work so a bug in it becomes a message, never a lost session.
pub fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|_| "Something went wrong with this shape. Nothing was changed. Try moving the cut a little.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use keymaster_core::mesh::box_mesh;

    /// Keys stay with the part they are in through cuts, turns and later cuts.
    #[test]
    fn parts_remember_their_keys() {
        let from = Part::new("box".into(), 0, box_mesh(DVec3::ZERO, DVec3::new(30.0, 30.0, 80.0)));
        let cut = |p: &Part, z: f64| {
            let spec = Spec::Plane { o: DVec3::new(0.0, 0.0, z), n: DVec3::Z, only: None };
            finish(p, &plan(&p.surf, &spec, &Settings::default()).unwrap()).0
        };
        let parts = cut(&from, 40.0);
        let owner = parts.iter().find(|p| !p.keys.is_empty()).expect("a part with a key");
        assert_eq!(parts.iter().filter(|p| !p.keys.is_empty()).count(), 1);
        for k in &owner.keys {
            let (k, p) = (k.bounds(), owner.bounds);
            assert!(k.min.cmpge(p.min - 1e-3).all() && k.max.cmple(p.max + 1e-3).all(), "the key is part of its owner");
        }
        let n = owner.keys.len();
        let Done::Replaced { parts: turned, .. } = transform(owner, DAffine3::from_translation(DVec3::X * 5.0)) else { panic!() };
        assert!((turned[0].keys[0].bounds().center().x - owner.keys[0].bounds().center().x - 5.0).abs() < 1e-6);
        let z = owner.keys[0].bounds().center().z;
        let again = cut(owner, if z > 40.0 { 20.0 } else { 60.0 });
        assert!(again.iter().map(|p| p.keys.len()).sum::<usize>() > n, "old and new keys are all kept");
        assert!(again.iter().all(|p| p.mesh().health().closed() && p.mesh().volume() > 0.0));
    }
}
