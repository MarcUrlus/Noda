//! A 3D camera: placement, film back and projection.
//!
//! A camera is described the way a compositor describes one, not the way a game
//! engine does: a position, a rotation, a **focal length in millimetres** and a
//! **film back width in millimetres**. Everything else — field of view, the
//! projection matrix — is derived. That means a value typed into a Noda camera
//! means the same thing as the same value in Nuke, and the derived field of view
//! changes when the output format changes, which is what a compositor expects.
//!
//! The horizontal field of view is fixed by `focal` and `aperture`; the vertical
//! one follows from the output aspect ratio. A 50 mm lens on a 36 mm back is
//! therefore always `39.6°` horizontally, and `22.9°` vertically at 16:9.

use super::math::{Mat4, Vec3, Vec4};

/// Default focal length, in millimetres. The classic normal lens for 35 mm.
pub const DEFAULT_FOCAL_MM: f32 = 50.0;

/// Default horizontal film back, in millimetres. Full-frame 35 mm.
pub const DEFAULT_APERTURE_MM: f32 = 36.0;

/// Default near clip, in world units.
pub const DEFAULT_NEAR: f32 = 0.1;

/// Default far clip, in world units.
pub const DEFAULT_FAR: f32 = 10_000.0;

/// Default orthographic frame height, in world units.
///
/// An orthographic camera has no lens, so it cannot derive a framing from a
/// focal length: a 42 mm lens would frame 0.86 world units, which is useless
/// for a scene laid out in tens of units. The height is therefore an explicit
/// number, the way a DCC exposes an orthographic width. Ten units is a
/// reasonable stage for card layouts, and it is a visible, editable knob.
pub const DEFAULT_ORTHO_HEIGHT: f32 = 10.0;

/// How a camera maps view space onto the image plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Projection {
    /// A real lens: parallel lines converge and distant cards get smaller.
    Perspective,
    /// A flat mapping: cards keep their size regardless of distance, which is
    /// what a compositor uses to lay out a 2D-style card stack in 3D.
    Orthographic,
}

impl Projection {
    pub fn label(self) -> &'static str {
        match self {
            Projection::Perspective => "Perspective",
            Projection::Orthographic => "Orthographic",
        }
    }

    pub const ALL: [Projection; 2] = [Projection::Perspective, Projection::Orthographic];

    pub fn index(self) -> usize {
        match self {
            Projection::Perspective => 0,
            Projection::Orthographic => 1,
        }
    }

    pub fn from_index(i: usize) -> Projection {
        match i {
            1 => Projection::Orthographic,
            _ => Projection::Perspective,
        }
    }
}

/// Menu options for the camera's projection mode, in [`Projection::ALL`] order.
pub const PROJECTION_OPTIONS: &[&str] = &["Perspective", "Orthographic"];

/// A placed camera with a lens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Accumulated `Transform3D` matrix above the Camera 3D node. The node's
    /// own translate/rotate/scale still live in the fields below; `world()`
    /// composes them with this matrix. Keeping the parent separate means the
    /// inspector keeps showing the artist's own numbers while a rig moves the
    /// whole camera.
    pub parent: Mat4,
    /// World-space position of the lens.
    pub translate: Vec3,
    /// XYZ Euler rotation in degrees, composed ZXY. `0` looks down `-Z`.
    pub rotate: Vec3,
    /// Uniform scale. Almost always `1`; scaling a camera scales its clipping.
    pub scale: f32,
    /// Focal length in millimetres.
    pub focal: f32,
    /// Horizontal film back width in millimetres.
    pub aperture: f32,
    /// Near clip distance in world units, measured along the view direction.
    pub near: f32,
    /// Far clip distance in world units.
    pub far: f32,
    /// Perspective or orthographic.
    pub projection: Projection,
    /// Height of the frame in world units, used only by the orthographic
    /// projection. The width follows from the output aspect ratio.
    pub ortho_height: f32,
    /// Radial distortion `k1, k2, k3` in the camera tracker's normalised
    /// sensor plane. The scene rasteriser stays rectilinear; the camera solve
    /// reads these coefficients to undistort measured 2D features.
    pub radial: [f32; 3],
    /// Tangential distortion `p1, p2`, in the same normalised sensor plane.
    pub tangential: [f32; 2],
    /// Principal point in normalised image coordinates. `[0.5, 0.5]` is the
    /// unskewed centre and keeps a pinhole camera byte-identical to older
    /// projects.
    pub principal: [f32; 2],
}

impl Default for Camera {
    fn default() -> Camera {
        Camera {
            parent: Mat4::IDENTITY,
            translate: Vec3::new(0.0, 0.0, 0.0),
            rotate: Vec3::ZERO,
            scale: 1.0,
            focal: DEFAULT_FOCAL_MM,
            aperture: DEFAULT_APERTURE_MM,
            near: DEFAULT_NEAR,
            far: DEFAULT_FAR,
            projection: Projection::Perspective,
            ortho_height: DEFAULT_ORTHO_HEIGHT,
            radial: [0.0; 3],
            tangential: [0.0; 2],
            principal: [0.5, 0.5],
        }
    }
}

impl Camera {
    /// A camera at `translate`, otherwise default.
    pub fn at(translate: Vec3) -> Camera {
        Camera { translate, ..Camera::default() }
    }

    /// Focal length, aperture and clipping forced into a usable range. Node
    /// parameters are user-editable, so every derived value goes through this
    /// rather than trusting the stored numbers.
    fn sanitised(&self) -> Camera {
        let mut c = *self;
        c.focal = if c.focal.is_finite() && c.focal > 1e-3 { c.focal } else { DEFAULT_FOCAL_MM };
        c.aperture =
            if c.aperture.is_finite() && c.aperture > 1e-3 { c.aperture } else { DEFAULT_APERTURE_MM };
        c.scale = if c.scale.is_finite() && c.scale.abs() > 1e-6 { c.scale } else { 1.0 };
        c.near = if c.near.is_finite() && c.near > 1e-5 { c.near } else { DEFAULT_NEAR };
        c.far = if c.far.is_finite() && c.far > c.near * 1.0001 { c.far } else { c.near * 10_000.0 };
        c.ortho_height = if c.ortho_height.is_finite() && c.ortho_height > 1e-4 {
            c.ortho_height
        } else {
            DEFAULT_ORTHO_HEIGHT
        };
        if !c.translate.is_finite() {
            c.translate = Vec3::ZERO;
        }
        if !c.rotate.is_finite() {
            c.rotate = Vec3::ZERO;
        }
        for value in &mut c.radial {
            *value = if value.is_finite() { value.clamp(-10.0, 10.0) } else { 0.0 };
        }
        for value in &mut c.tangential {
            *value = if value.is_finite() { value.clamp(-10.0, 10.0) } else { 0.0 };
        }
        for value in &mut c.principal {
            *value = if value.is_finite() { value.clamp(-2.0, 3.0) } else { 0.5 };
        }
        c
    }

    /// The camera's object-to-world matrix, including every `Transform3D`
    /// above it in the scene graph.
    pub fn world(&self) -> Mat4 {
        let c = self.sanitised();
        c.parent * Mat4::from_trs(c.translate, c.rotate, Vec3::splat(c.scale))
    }

    /// The world-to-view matrix: the inverse of [`Camera::world`].
    pub fn view(&self) -> Mat4 {
        self.world().inverse()
    }

    /// Orthonormal `(right, up, forward)` axes in world space. `forward` is the
    /// direction the lens points, so it is the camera's local `-Z`.
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let w = self.world();
        let right = w.transform_vector(Vec3::X).normalized();
        let up = w.transform_vector(Vec3::Y).normalized();
        let forward = w.transform_vector(-Vec3::Z).normalized();
        (right, up, forward)
    }

    /// World-space position of the lens.
    pub fn position(&self) -> Vec3 {
        self.world().transform_point(Vec3::ZERO)
    }

    /// Horizontal field of view in degrees. Depends only on the lens and the
    /// film back, never on the output format.
    pub fn fov_x_deg(&self) -> f32 {
        let c = self.sanitised();
        2.0 * (c.aperture / (2.0 * c.focal)).atan().to_degrees()
    }

    /// Vertical field of view in degrees, for an output `aspect` of
    /// `width / height`.
    pub fn fov_y_deg(&self, aspect: f32) -> f32 {
        let c = self.sanitised();
        let aspect = if aspect.is_finite() && aspect > 1e-4 { aspect } else { 1.0 };
        2.0 * (c.aperture / (2.0 * c.focal * aspect)).atan().to_degrees()
    }

    /// The focal length that would give `fov_x_deg` on this film back. The
    /// inverse of [`Camera::fov_x_deg`], used by the viewport when the user
    /// drags a frustum handle instead of typing millimetres.
    pub fn focal_for_fov_x(fov_x_deg: f32, aperture: f32) -> f32 {
        let half = (fov_x_deg.max(0.01) * 0.5).to_radians();
        aperture / (2.0 * half.tan())
    }

    /// View-to-clip matrix. Row-major, clip `z` in `[-1, 1]`.
    ///
    /// For a perspective camera, a view-space point at the edge of the frame —
    /// `x = tan(fov_x / 2) · d`, `z = -d` — lands exactly on `x_ndc = ±1`, and
    /// the near and far planes land on `z_ndc = -1` and `+1`.
    pub fn projection(&self, aspect: f32) -> Mat4 {
        let c = self.sanitised();
        let aspect = if aspect.is_finite() && aspect > 1e-4 { aspect } else { 1.0 };
        let sx = 2.0 * c.focal / c.aperture;
        let sy = sx * aspect;
        match c.projection {
            Projection::Perspective => {
                let mut m = Mat4::IDENTITY;
                m.0[0][0] = sx;
                m.0[1][1] = sy;
                m.0[2][2] = -(c.far + c.near) / (c.far - c.near);
                m.0[2][3] = -2.0 * c.far * c.near / (c.far - c.near);
                m.0[3][2] = -1.0;
                m.0[3][3] = 0.0;
                m
            }
            Projection::Orthographic => {
                // The frame is `ortho_height` world units tall and widens with
                // the output aspect. The lens is deliberately ignored here: a
                // focal length describes an angle, and an orthographic camera
                // has none.
                let half_h = c.ortho_height * 0.5;
                let mut m = Mat4::IDENTITY;
                m.0[0][0] = 1.0 / (half_h * aspect);
                m.0[1][1] = 1.0 / half_h;
                m.0[2][2] = -2.0 / (c.far - c.near);
                m.0[2][3] = -(c.far + c.near) / (c.far - c.near);
                m
            }
        }
    }

    /// World-to-clip matrix, `projection · view`.
    pub fn view_projection(&self, aspect: f32) -> Mat4 {
        self.projection(aspect) * self.view()
    }

    /// Project a world point to normalised device coordinates, or `None` if it
    /// sits on the eye plane where no finite projection exists.
    pub fn project_ndc(&self, world: Vec3, aspect: f32) -> Option<Vec3> {
        self.view_projection(aspect)
            .transform_homogeneous(Vec4::point(world))
            .to_cartesian()
    }

    /// The eight world-space corners of the view frustum: four on the near plane
    /// then four on the far plane, each ordered bottom-left, bottom-right,
    /// top-right, top-left as seen through the lens.
    pub fn frustum_corners(&self, aspect: f32) -> [Vec3; 8] {
        let inv = self.view_projection(aspect).inverse();
        const NDC: [[f32; 3]; 8] = [
            [-1.0, -1.0, -1.0],
            [1.0, -1.0, -1.0],
            [1.0, 1.0, -1.0],
            [-1.0, 1.0, -1.0],
            [-1.0, -1.0, 1.0],
            [1.0, -1.0, 1.0],
            [1.0, 1.0, 1.0],
            [-1.0, 1.0, 1.0],
        ];
        let mut out = [Vec3::ZERO; 8];
        for (i, c) in NDC.iter().enumerate() {
            let h = Vec4::new(c[0], c[1], c[2], 1.0);
            if let Some(p) = inv.transform_homogeneous(h).to_cartesian() {
                out[i] = p;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    fn close3(a: Vec3, b: Vec3, tol: f32) -> bool {
        close(a.x, b.x, tol) && close(a.y, b.y, tol) && close(a.z, b.z, tol)
    }

    /// A default camera sits at the origin looking down -Z, so a point in front
    /// of it lands in the middle of frame.
    #[test]
    fn default_camera_looks_down_negative_z() {
        let cam = Camera::default();
        let ndc = cam.project_ndc(Vec3::new(0.0, 0.0, -10.0), 16.0 / 9.0).unwrap();
        assert!(close(ndc.x, 0.0, 1e-6), "{ndc:?}");
        assert!(close(ndc.y, 0.0, 1e-6), "{ndc:?}");

        let (right, up, forward) = cam.basis();
        assert!(close3(right, Vec3::X, 1e-6));
        assert!(close3(up, Vec3::Y, 1e-6));
        assert!(close3(forward, -Vec3::Z, 1e-6));
    }

    /// 50 mm on a 36 mm back is the textbook 39.6° horizontal field of view.
    #[test]
    fn a_parent_transform_moves_the_camera_without_editing_its_knobs() {
        let cam = Camera {
            parent: Mat4::translation(Vec3::new(4.0, 0.0, -3.0)),
            translate: Vec3::new(1.0, 2.0, 0.0),
            ..Camera::default()
        };
        // The artist's own knobs are unchanged, but the lens is at 5,2,-3.
        assert_eq!(cam.translate, Vec3::new(1.0, 2.0, 0.0));
        assert!(close3(cam.position(), Vec3::new(5.0, 2.0, -3.0), 1e-6), "{:?}", cam.position());
    }

    #[test]
    fn field_of_view_matches_the_lens_formula() {
        let cam = Camera::default();
        assert!(close(cam.fov_x_deg(), 39.5978, 1e-3), "{}", cam.fov_x_deg());
        // At 16:9 the vertical angle is the horizontal one through the aspect.
        let expect = 2.0 * ((36.0f32 / (2.0 * 50.0 * (16.0 / 9.0))).atan()).to_degrees();
        assert!(close(cam.fov_y_deg(16.0 / 9.0), expect, 1e-4));
        // A square format has identical angles.
        assert!(close(cam.fov_y_deg(1.0), cam.fov_x_deg(), 1e-4));
    }

    #[test]
    fn focal_and_fov_round_trip() {
        for focal in [18.0f32, 24.0, 35.0, 50.0, 85.0, 135.0] {
            let cam = Camera { focal, ..Camera::default() };
            let fov = cam.fov_x_deg();
            let back = Camera::focal_for_fov_x(fov, DEFAULT_APERTURE_MM);
            assert!(close(back, focal, 1e-3), "focal {focal} -> {fov} -> {back}");
        }
    }

    /// The frame edge must land exactly on ±1 in NDC, and the near and far
    /// planes on -1 and +1 in depth. This is the ground truth the rasteriser
    /// depends on.
    #[test]
    fn projection_hits_the_frame_edges_and_clip_planes() {
        let cam = Camera { near: 0.5, far: 100.0, ..Camera::default() };
        let aspect = 16.0 / 9.0;
        let vp = cam.view_projection(aspect);

        let tan_x = (cam.fov_x_deg() * 0.5).to_radians().tan();
        let tan_y = (cam.fov_y_deg(aspect) * 0.5).to_radians().tan();
        let d = 7.0f32;

        let right_edge = Vec3::new(tan_x * d, 0.0, -d);
        let ndc = vp.transform_homogeneous(Vec4::point(right_edge)).to_cartesian().unwrap();
        assert!(close(ndc.x, 1.0, 1e-5), "{ndc:?}");

        let top_edge = Vec3::new(0.0, tan_y * d, -d);
        let ndc = vp.transform_homogeneous(Vec4::point(top_edge)).to_cartesian().unwrap();
        assert!(close(ndc.y, 1.0, 1e-5), "{ndc:?}");

        // Near and far planes, on the axis.
        let near = vp.transform_homogeneous(Vec4::point(Vec3::new(0.0, 0.0, -cam.near)));
        let near = near.to_cartesian().unwrap();
        assert!(close(near.z, -1.0, 1e-5), "{near:?}");
        let far = vp.transform_homogeneous(Vec4::point(Vec3::new(0.0, 0.0, -cam.far)));
        let far = far.to_cartesian().unwrap();
        assert!(close(far.z, 1.0, 1e-5), "{far:?}");

        // Behind the eye there is no finite projection.
        let behind = vp.transform_homogeneous(Vec4::point(Vec3::new(0.0, 0.0, 1.0)));
        assert!(behind.w < 0.0, "{behind:?}");
    }

    /// A wider output format widens the vertical angle, not the horizontal one.
    #[test]
    fn aspect_ratio_drives_the_vertical_angle_only() {
        let cam = Camera::default();
        let square = cam.fov_y_deg(1.0);
        let wide = cam.fov_y_deg(2.39);
        assert!(wide < square, "{wide} should be narrower than {square}");
        assert!(close(cam.fov_x_deg(), 39.5978, 1e-3));
    }

    /// Perspective divides by depth; orthographic does not.
    #[test]
    fn perspective_shrinks_with_distance_and_ortho_does_not() {
        let cam = Camera::default();
        let aspect = 1.0;
        let a = cam.project_ndc(Vec3::new(1.0, 0.0, -5.0), aspect).unwrap();
        let b = cam.project_ndc(Vec3::new(1.0, 0.0, -10.0), aspect).unwrap();
        assert!(b.x < a.x, "perspective should halve the offset: {a:?} {b:?}");
        assert!(close(b.x * 2.0, a.x, 1e-5));

        let ortho = Camera { projection: Projection::Orthographic, ..Camera::default() };
        let a = ortho.project_ndc(Vec3::new(1.0, 0.0, -5.0), aspect).unwrap();
        let b = ortho.project_ndc(Vec3::new(1.0, 0.0, -10.0), aspect).unwrap();
        assert!(close(a.x, b.x, 1e-6), "ortho must not shrink: {a:?} {b:?}");
    }

    #[test]
    fn orthographic_depth_spans_the_clip_range() {
        let cam = Camera {
            projection: Projection::Orthographic,
            near: 1.0,
            far: 11.0,
            ..Camera::default()
        };
        let vp = cam.view_projection(1.0);
        let near = vp
            .transform_homogeneous(Vec4::point(Vec3::new(0.0, 0.0, -1.0)))
            .to_cartesian()
            .unwrap();
        assert!(close(near.z, -1.0, 1e-5), "{near:?}");
        let far = vp
            .transform_homogeneous(Vec4::point(Vec3::new(0.0, 0.0, -11.0)))
            .to_cartesian()
            .unwrap();
        assert!(close(far.z, 1.0, 1e-5), "{far:?}");
    }

    /// An orthographic camera frames exactly `ortho_height` world units
    /// vertically, and widens with the output aspect. The lens plays no part,
    /// so two very different focal lengths frame the same region.
    #[test]
    fn orthographic_frames_the_requested_height() {
        let cam = Camera {
            projection: Projection::Orthographic,
            ortho_height: 10.0,
            ..Camera::default()
        };
        let aspect = 16.0 / 9.0;
        // The top edge is half the height above the axis, at any depth.
        for depth in [1.0f32, 5.0, 40.0] {
            let top = cam.project_ndc(Vec3::new(0.0, 5.0, -depth), aspect).unwrap();
            assert!(close(top.y, 1.0, 1e-5), "depth {depth}: {top:?}");
            let right = cam.project_ndc(Vec3::new(5.0 * aspect, 0.0, -depth), aspect).unwrap();
            assert!(close(right.x, 1.0, 1e-5), "depth {depth}: {right:?}");
        }
        // Outside the frame is outside.
        let outside = cam.project_ndc(Vec3::new(0.0, 5.5, -5.0), aspect).unwrap();
        assert!(outside.y > 1.0, "{outside:?}");

        // The lens cannot change an orthographic frame.
        let long = Camera { focal: 300.0, ..cam };
        let ndc = long.project_ndc(Vec3::new(0.0, 5.0, -5.0), aspect).unwrap();
        assert!(close(ndc.y, 1.0, 1e-5), "{ndc:?}");
    }

    /// Moving and turning the camera must move the image the other way.
    #[test]
    fn camera_motion_inverts_image_motion() {
        let base = Camera::default();
        let moved = Camera { translate: Vec3::new(2.0, 0.0, 0.0), ..Camera::default() };
        let p = Vec3::new(0.0, 0.0, -10.0);
        let a = base.project_ndc(p, 1.0).unwrap();
        let b = moved.project_ndc(p, 1.0).unwrap();
        assert!(b.x < a.x, "camera moved +X, image point must move -X");

        // Rotating the camera +Y (to the left) must move the image to the right.
        let turned = Camera { rotate: Vec3::new(0.0, 10.0, 0.0), ..Camera::default() };
        let c = turned.project_ndc(p, 1.0).unwrap();
        assert!(c.x > a.x, "camera turned +Y, image point must move +X: {a:?} {c:?}");
    }

    /// The view matrix built from a TRS world matrix must agree with `look_at`
    /// built from the same axes.
    #[test]
    fn view_agrees_with_look_at() {
        let cam = Camera {
            translate: Vec3::new(3.0, 1.5, 8.0),
            rotate: Vec3::new(-10.0, 25.0, 0.0),
            ..Camera::default()
        };
        let (_, up, forward) = cam.basis();
        let look = Mat4::look_at(cam.position(), cam.position() + forward, up);
        let view = cam.view();
        for r in 0..4 {
            for c in 0..4 {
                assert!(
                    close(view.0[r][c], look.0[r][c], 1e-4),
                    "row {r} col {c}: {} vs {}",
                    view.0[r][c],
                    look.0[r][c]
                );
            }
        }
    }

    /// The frustum corners must project back onto the edges of the frame.
    #[test]
    fn frustum_corners_project_to_the_frame_edges() {
        let cam = Camera {
            translate: Vec3::new(0.0, 2.0, 5.0),
            rotate: Vec3::new(5.0, -20.0, 0.0),
            ..Camera::default()
        };
        let aspect = 1.85;
        let corners = cam.frustum_corners(aspect);
        for (i, c) in corners.iter().enumerate() {
            let ndc = cam.project_ndc(*c, aspect).unwrap();
            assert!(close(ndc.x.abs(), 1.0, 1e-3), "corner {i}: {ndc:?}");
            assert!(close(ndc.y.abs(), 1.0, 1e-3), "corner {i}: {ndc:?}");
            assert!(
                close(ndc.z, if i < 4 { -1.0 } else { 1.0 }, 1e-3),
                "corner {i}: {ndc:?}"
            );
        }
    }

    /// Degenerate parameters must not produce NaNs; they fall back to defaults.
    #[test]
    fn degenerate_camera_parameters_are_sanitised() {
        let bad = Camera {
            focal: 0.0,
            aperture: f32::NAN,
            near: -4.0,
            far: 0.0,
            scale: 0.0,
            ..Camera::default()
        };
        let c = bad.sanitised();
        assert!(c.focal > 0.0);
        assert!(c.aperture > 0.0);
        assert!(c.near > 0.0);
        assert!(c.far > c.near);
        assert!(c.scale > 0.0);
        let vp = bad.view_projection(0.0);
        assert!(vp.0.iter().all(|row| row.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn projection_index_round_trips() {
        for p in Projection::ALL {
            assert_eq!(Projection::from_index(p.index()), p);
            assert!(!p.label().is_empty());
        }
    }

    /// The node parameter menu and the enum must stay in step, or a saved
    /// project would select the wrong projection after a reorder.
    #[test]
    fn projection_options_match_the_enum() {
        assert_eq!(PROJECTION_OPTIONS.len(), Projection::ALL.len());
        for (i, p) in Projection::ALL.iter().enumerate() {
            assert_eq!(PROJECTION_OPTIONS[i], p.label());
            assert_eq!(Projection::from_index(i), *p);
        }
    }
}
