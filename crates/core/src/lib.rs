//! Keymaster's geometry engine: no interface code, no graphics.

pub mod areas;
pub mod bvh;
pub mod cap;
pub mod chips;
pub mod color;
pub mod cut;
mod dent;
pub mod fit;
pub mod flatten;
pub mod gaps;
mod gltf;
pub mod grips;
pub mod hinge;
pub mod inlay;
pub mod io;
pub mod joints;
pub mod laid;
pub mod layout;
pub mod mesh;
pub mod parts;
pub mod picks;
mod plug;
pub mod pocket;
mod rails;
pub mod recess;
pub mod repair;
pub mod seat;
pub mod select;
pub mod shape;
pub mod shells;
pub mod slide;
pub mod solid;
pub mod thin;
pub mod trial;

pub use glam;
pub use mesh::TriMesh;
