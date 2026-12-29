//! Orbiting camera with Z up.

use eframe::egui::{Pos2, Rect, Vec2};
use keymaster_core::glam::{DMat4, DVec3, DVec4};
use keymaster_core::mesh::Aabb;

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub target: DVec3,
    pub yaw: f64,
    pub pitch: f64,
    pub dist: f64,
    /// Where an animated move is heading.
    pub goal: Option<(DVec3, f64, f64, f64)>,
}

const FOV: f64 = 0.55;

impl Default for Camera {
    fn default() -> Self {
        Camera { target: DVec3::new(0.0, 0.0, 30.0), yaw: -0.6, pitch: 0.35, dist: 300.0, goal: None }
    }
}

impl Camera {
    /// From the target toward the eye.
    pub fn back(&self) -> DVec3 {
        let (sp, cp) = self.pitch.sin_cos();
        // Yaw 0 looks along +Y, at the model's front.
        DVec3::new(self.yaw.sin() * cp, -self.yaw.cos() * cp, sp)
    }
    pub fn eye(&self) -> DVec3 {
        self.target + self.back() * self.dist
    }
    pub fn right(&self) -> DVec3 {
        DVec3::new(self.yaw.cos(), self.yaw.sin(), 0.0)
    }
    pub fn up(&self) -> DVec3 {
        self.back().cross(self.right())
    }

    pub fn matrix(&self, aspect: f64, scene: f64) -> DMat4 {
        let near = (self.dist * 0.02).max(0.05);
        let far = self.dist + scene * 4.0 + 100.0;
        DMat4::perspective_rh(FOV, aspect, near, far) * DMat4::look_to_rh(self.eye(), -self.back(), self.up())
    }

    pub fn orbit(&mut self, d: Vec2) {
        self.goal = None;
        self.yaw -= d.x as f64 * 0.008;
        self.pitch = (self.pitch + d.y as f64 * 0.008).clamp(-1.55, 1.55);
    }

    /// Turns round a point, which stays where it is on the screen.
    pub fn orbit_round(&mut self, pivot: DVec3, d: Vec2) {
        let off = self.eye() - pivot;
        let own = [self.right(), self.up(), self.back()].map(|a| off.dot(a));
        self.orbit(d);
        let eye = pivot + self.right() * own[0] + self.up() * own[1] + self.back() * own[2];
        self.target = eye - self.back() * self.dist;
    }

    /// Looks at what is as far away as `p`, from the same place in the same direction. Zooming and
    /// panning then go by that distance.
    pub fn attend(&mut self, p: DVec3) {
        let depth = (self.eye() - p).dot(self.back());
        if depth > 0.5 {
            self.target += self.back() * (self.dist - depth);
            self.dist = depth;
            self.goal = None;
        }
    }

    pub fn pan(&mut self, d: Vec2, rect: Rect) {
        self.goal = None;
        let s = self.pixel(rect, self.target);
        self.target += (self.up() * d.y as f64 - self.right() * d.x as f64) * s;
    }

    /// Zooms toward what is under the pointer.
    pub fn zoom(&mut self, factor: f64, at: Option<Pos2>, rect: Rect) {
        self.goal = None;
        let new = (self.dist / factor).clamp(0.5, 20_000.0);
        if let Some(p) = at {
            let d = p - rect.center();
            let s = self.pixel(rect, self.target) * (1.0 - new / self.dist);
            self.target += (self.right() * d.x as f64 - self.up() * d.y as f64) * s;
        }
        self.dist = new;
    }

    /// Millimeters per pixel at a point.
    pub fn pixel(&self, rect: Rect, p: DVec3) -> f64 {
        let depth = (self.eye() - p).dot(self.back()).max(0.01);
        2.0 * depth * (FOV / 2.0).tan() / rect.height().max(1.0) as f64
    }

    pub fn frame(&mut self, b: Aabb, now: bool) {
        if b.is_empty() {
            return;
        }
        let r = b.size().length() * 0.5;
        let d = (r / (FOV / 2.0).sin() * 1.02).max(1.0);
        if now {
            self.target = b.center();
            self.dist = d;
            self.goal = None;
        } else {
            self.goal = Some((b.center(), d, self.yaw, self.pitch));
        }
    }

    pub fn look(&mut self, yaw: f64, pitch: f64) {
        let (t, d) = self.goal.map_or((self.target, self.dist), |g| (g.0, g.1));
        // Take the short way round.
        let turn = std::f64::consts::TAU;
        let yaw = self.yaw + (yaw - self.yaw + turn / 2.0).rem_euclid(turn) - turn / 2.0;
        self.goal = Some((t, d, yaw, pitch));
    }

    /// Moves toward the goal. Returns true while still moving.
    pub fn step(&mut self, dt: f64) -> bool {
        let Some((t, d, y, p)) = self.goal else { return false };
        let k = 1.0 - (-dt * 14.0).exp();
        self.target = self.target.lerp(t, k);
        self.dist += (d - self.dist) * k;
        self.yaw += (y - self.yaw) * k;
        self.pitch += (p - self.pitch) * k;
        if self.target.distance(t) < d * 1e-3 && (self.yaw - y).abs() < 1e-3 && (self.pitch - p).abs() < 1e-3 && (self.dist - d).abs() < d * 1e-3 {
            (self.target, self.dist, self.yaw, self.pitch) = (t, d, y, p);
            self.goal = None;
        }
        self.goal.is_some()
    }

    pub fn project(&self, rect: Rect, p: DVec3) -> Option<Pos2> {
        let m = self.matrix(rect.aspect_ratio() as f64, 1e4);
        let c = m * DVec4::new(p.x, p.y, p.z, 1.0);
        (c.w > 1e-6).then(|| {
            Pos2::new(
                rect.center().x + (c.x / c.w) as f32 * rect.width() * 0.5,
                rect.center().y - (c.y / c.w) as f32 * rect.height() * 0.5,
            )
        })
    }

    /// Eye and direction through a screen point.
    pub fn ray(&self, rect: Rect, p: Pos2) -> (DVec3, DVec3) {
        let t = (FOV / 2.0).tan();
        let x = ((p.x - rect.center().x) / (rect.height() * 0.5)) as f64 * t;
        let y = ((rect.center().y - p.y) / (rect.height() * 0.5)) as f64 * t;
        (self.eye(), (self.right() * x + self.up() * y - self.back()).normalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    /// Turning round a point keeps it under the pointer, and starting to turn moves nothing.
    #[test]
    fn the_pivot_stays_put() {
        let rect = Rect::from_min_size(pos2(200.0, 50.0), vec2(900.0, 700.0));
        let mut c = Camera::default();
        let (pivot, other) = (DVec3::new(31.0, -12.0, 58.0), DVec3::new(-20.0, 9.0, 4.0));
        let [a, b] = [pivot, other].map(|p| c.project(rect, p).unwrap());
        c.attend(pivot);
        assert!(c.project(rect, pivot).unwrap().distance(a) < 1e-2 && c.project(rect, other).unwrap().distance(b) < 1e-2);
        for _ in 0..40 {
            c.orbit_round(pivot, vec2(13.0, -7.0));
            assert!(c.project(rect, pivot).unwrap().distance(a) < 1e-2);
        }
        assert!(c.project(rect, other).unwrap().distance(b) > 20.0);
    }
}
