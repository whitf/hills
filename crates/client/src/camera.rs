//! RTS camera: a ground focus point seen from a fixed pitch and yaw.

use glam::{Mat4, Vec2, Vec3, Vec4Swizzles};
use hills_sim::Terrain;

/// Camera tuning.
#[derive(Clone, Debug)]
pub struct CameraParams {
    /// Downward tilt from horizontal, in degrees.
    pub pitch_deg: f32,
    /// Vertical field of view, in degrees.
    pub fov_y_deg: f32,
    pub min_distance: f32,
    pub max_distance: f32,
    /// Pan speed in meters per second per meter of camera distance, so the
    /// screen moves at the same rate at any zoom.
    pub pan_speed: f32,
    /// Distance factor per scroll-wheel notch.
    pub zoom_step: f32,
    /// Rate (1/s) at which the focus height follows the terrain. Lower is
    /// smoother.
    pub height_follow_rate: f32,
    /// Screen-edge pan zone, in physical pixels.
    pub edge_pan_px: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for CameraParams {
    fn default() -> Self {
        Self {
            pitch_deg: 55.0,
            fov_y_deg: 40.0,
            min_distance: 15.0,
            max_distance: 260.0,
            pan_speed: 1.0,
            zoom_step: 1.15,
            height_follow_rate: 3.0,
            edge_pan_px: 6.0,
            near: 0.5,
            far: 2000.0,
        }
    }
}

/// Yaw is fixed: the camera sits south (+z) of its focus and looks north.
#[derive(Clone, Debug)]
pub struct RtsCamera {
    pub params: CameraParams,
    /// Ground-plane focus point `(x, z)`.
    pub focus: Vec2,
    /// Low-pass-filtered terrain height under the focus.
    pub focus_height: f32,
    pub distance: f32,
}

impl RtsCamera {
    pub fn new(params: CameraParams, focus: Vec2, distance: f32, terrain: &Terrain) -> Self {
        let distance = distance.clamp(params.min_distance, params.max_distance);
        Self {
            focus,
            focus_height: terrain.height_at(focus),
            distance,
            params,
        }
    }

    /// Moves the focus by `pan` (a direction in screen terms: `x` right,
    /// `y` up, each in -1..=1) for `dt` seconds, clamps it to the map, and
    /// eases the focus height toward the terrain.
    pub fn update(&mut self, dt: f32, pan: Vec2, terrain: &Terrain) {
        // Screen right is +x, screen up is -z (the camera looks north).
        let world = Vec2::new(pan.x, -pan.y);
        self.focus += world * self.params.pan_speed * self.distance * dt;
        self.focus = terrain.clamp(self.focus, 0.0);
        let target = terrain.height_at(self.focus);
        let k = 1.0 - (-self.params.height_follow_rate * dt).exp();
        self.focus_height += (target - self.focus_height) * k;
    }

    /// Zooms by scroll notches; positive zooms in.
    pub fn zoom(&mut self, notches: f32) {
        self.distance = (self.distance * self.params.zoom_step.powf(-notches))
            .clamp(self.params.min_distance, self.params.max_distance);
    }

    pub fn target(&self) -> Vec3 {
        Vec3::new(self.focus.x, self.focus_height, self.focus.y)
    }

    pub fn eye(&self) -> Vec3 {
        let pitch = self.params.pitch_deg.to_radians();
        self.target() + Vec3::new(0.0, pitch.sin(), pitch.cos()) * self.distance
    }

    pub fn view(&self) -> Mat4 {
        glam::camera::rh::view::look_at_mat4(self.eye(), self.target(), Vec3::Y)
    }

    pub fn proj(&self, aspect: f32) -> Mat4 {
        // wgpu NDC: y up, z in 0..1 (the DirectX convention).
        glam::camera::rh::proj::directx::perspective(
            self.params.fov_y_deg.to_radians(),
            aspect,
            self.params.near,
            self.params.far,
        )
    }

    pub fn view_proj(&self, viewport: Vec2) -> Mat4 {
        self.proj(viewport.x / viewport.y.max(1.0)) * self.view()
    }
}

/// Screen-space helpers for one view-projection and viewport (physical
/// pixels, origin top-left).
#[derive(Clone, Copy, Debug)]
pub struct Projector {
    pub view_proj: Mat4,
    pub inv_view_proj: Mat4,
    pub viewport: Vec2,
}

impl Projector {
    pub fn new(camera: &RtsCamera, viewport: Vec2) -> Self {
        let view_proj = camera.view_proj(viewport);
        Self {
            view_proj,
            inv_view_proj: view_proj.inverse(),
            viewport,
        }
    }

    /// World point to normalized device coordinates (`z` in 0..1).
    pub fn world_to_ndc(&self, p: Vec3) -> Option<Vec3> {
        let clip = self.view_proj * p.extend(1.0);
        (clip.w > 1e-6).then(|| clip.xyz() / clip.w)
    }

    pub fn ndc_to_world(&self, ndc: Vec3) -> Vec3 {
        let p = self.inv_view_proj * ndc.extend(1.0);
        p.xyz() / p.w
    }

    /// World point to pixels, or `None` if it's behind the camera.
    pub fn world_to_screen(&self, p: Vec3) -> Option<Vec2> {
        let ndc = self.world_to_ndc(p)?;
        Some(Vec2::new(
            (ndc.x + 1.0) * 0.5 * self.viewport.x,
            (1.0 - ndc.y) * 0.5 * self.viewport.y,
        ))
    }

    /// The ray through a pixel: `(origin on the near plane, unit direction)`.
    pub fn ray(&self, px: Vec2) -> (Vec3, Vec3) {
        let ndc = Vec2::new(
            px.x / self.viewport.x * 2.0 - 1.0,
            1.0 - px.y / self.viewport.y * 2.0,
        );
        let near = self.ndc_to_world(ndc.extend(0.0));
        let far = self.ndc_to_world(ndc.extend(1.0));
        (near, (far - near).normalize())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (Terrain, RtsCamera) {
        let terrain = Terrain::flat(64, 1.0, 2.0);
        let cam = RtsCamera::new(
            CameraParams::default(),
            Vec2::new(32.0, 32.0),
            40.0,
            &terrain,
        );
        (terrain, cam)
    }

    #[test]
    fn world_ndc_world_round_trip() {
        let (_, cam) = setup();
        let proj = Projector::new(&cam, Vec2::new(1920.0, 1080.0));
        for p in [
            Vec3::new(32.0, 2.0, 32.0),
            Vec3::new(10.0, 0.0, 50.0),
            Vec3::new(40.0, 15.0, 20.0),
        ] {
            let ndc = proj.world_to_ndc(p).unwrap();
            assert!((0.0..=1.0).contains(&ndc.z));
            assert!((proj.ndc_to_world(ndc) - p).length() < 1e-2, "{p}");
        }
        // The focus is at the screen center.
        let c = proj.world_to_screen(cam.target()).unwrap();
        assert!((c - Vec2::new(960.0, 540.0)).length() < 0.5, "{c}");
    }

    #[test]
    fn ray_passes_through_its_pixel() {
        let (_, cam) = setup();
        let proj = Projector::new(&cam, Vec2::new(1280.0, 720.0));
        let px = Vec2::new(300.0, 500.0);
        let (o, d) = proj.ray(px);
        let p = o + d * 30.0;
        assert!((proj.world_to_screen(p).unwrap() - px).length() < 0.1);
    }

    #[test]
    fn pan_is_clamped_and_height_is_smoothed() {
        let terrain = Terrain::from_fn(64, 1.0, |p| if p.x > 40.0 { 10.0 } else { 0.0 });
        let mut cam = RtsCamera::new(
            CameraParams::default(),
            Vec2::new(30.0, 32.0),
            40.0,
            &terrain,
        );
        assert_eq!(cam.focus_height, 0.0);
        cam.focus = Vec2::new(50.0, 32.0);
        cam.update(1.0 / 60.0, Vec2::ZERO, &terrain);
        // Moves toward 10 m, but not all at once.
        assert!(cam.focus_height > 0.0 && cam.focus_height < 2.0);
        for _ in 0..600 {
            cam.update(1.0 / 60.0, Vec2::new(1.0, 1.0), &terrain);
        }
        assert_eq!(cam.focus, Vec2::new(64.0, 0.0));
        cam.zoom(100.0);
        assert_eq!(cam.distance, cam.params.min_distance);
    }
}
