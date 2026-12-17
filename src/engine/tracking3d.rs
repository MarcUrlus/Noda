//! Native 3D tracking and matchmoving maths.
//!
//! This module is clean-room: every routine is written from first principles
//! against the *observable behaviour* published by Blender's motion tracker,
//! Voodoo's CAHV camera files, 3DEqualizer's survey/triangulation scripts,
//! PFTrack's stage order and COLMAP's interchange format. No source code from
//! any of those tools is copied, linked or required.
//!
//! Conventions match [`crate::engine::scene`] so a solved camera can be pushed
//! straight into a `Camera3D` node:
//!
//! * right-handed world, `+X` right, `+Y` up, `+Z` toward the viewer;
//! * a camera looks down its local `-Z`, so a visible point has negative
//!   camera-space `z`;
//! * Euler rotations are degrees in ZXY order;
//! * tracker coordinates are Noda's normalised 2D convention: `(0,0)` is the
//!   top-left of the frame and `(1,1)` the bottom-right, with `+Y` **down**.
//!
//! The module deliberately has no dependency on the UI, the scene graph or an
//! image. It can therefore be validated with synthetic cameras and points.

use crate::engine::scene::camera::{Camera, DEFAULT_FAR, DEFAULT_NEAR};
use crate::engine::scene::math::{Mat4, Vec3};
use rayon::prelude::*;

/// Minimum number of 3D/2D correspondences for a pose fit.
pub const MIN_PNP_POINTS: usize = 6;
/// Minimum number of views needed to triangulate one point.
pub const MIN_TRIANGULATION_VIEWS: usize = 2;

type Mat3 = [[f32; 3]; 3];

fn mat3_det(m: &Mat3) -> f32 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

fn mat3_to_mat4(m: &Mat3) -> Mat4 {
    Mat4::from_rows([
        [m[0][0], m[0][1], m[0][2], 0.0],
        [m[1][0], m[1][1], m[1][2], 0.0],
        [m[2][0], m[2][1], m[2][2], 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

fn mat4_to_mat3(m: &Mat4) -> Mat3 {
    [
        [m.0[0][0], m.0[0][1], m.0[0][2]],
        [m.0[1][0], m.0[1][1], m.0[1][2]],
        [m.0[2][0], m.0[2][1], m.0[2][2]],
    ]
}

/// Nearest proper rotation to `h`, via polar iteration
/// `R <- (R + R^-T) / 2`. Used to turn Kabsch's covariance into an
/// orthonormal rotation without importing a linear-algebra crate.
fn nearest_rotation(h: &Mat3) -> Option<Mat3> {
    let mut r = mat3_to_mat4(h);
    // A reflected covariance would converge to a reflection, which is not a
    // camera rotation. Flip one column first so the polar factor is proper.
    if mat3_det(h) < 0.0 {
        r.0[0][0] = -r.0[0][0];
        r.0[1][0] = -r.0[1][0];
        r.0[2][0] = -r.0[2][0];
    }
    for _ in 0..40 {
        let inv_t = r.transpose().try_inverse()?;
        let mut next = Mat4::IDENTITY;
        let mut delta = 0.0f32;
        for row in 0..3 {
            for col in 0..3 {
                let v = 0.5 * (r.0[row][col] + inv_t.0[row][col]);
                delta = delta.max((v - r.0[row][col]).abs());
                next.0[row][col] = v;
            }
        }
        r = next;
        if delta < 1e-7 {
            break;
        }
    }
    Some(mat4_to_mat3(&r))
}

/// Matrix (camera-to-world) to Noda's ZXY Euler angles in degrees.
///
/// For `R = Ry · Rx · Rz`: `sin(x) = -R[1][2]`, `z = atan2(R[1][0], R[1][1])`,
/// `y = atan2(R[0][2], R[2][2])`. Near gimbal lock `z` is set to zero and the
/// remaining angle is read from the still-usable row.
fn rotation_to_euler_zxy(r: &Mat3) -> Vec3 {
    let sin_x = -r[1][2];
    let cos_x = (r[1][0] * r[1][0] + r[1][1] * r[1][1]).sqrt();
    if cos_x > 1e-5 {
        Vec3::new(
            sin_x.atan2(cos_x).to_degrees(),
            r[0][2].atan2(r[2][2]).to_degrees(),
            r[1][0].atan2(r[1][1]).to_degrees(),
        )
    } else if sin_x >= 0.0 {
        Vec3::new(90.0, r[0][1].atan2(r[0][0]).to_degrees(), 0.0)
    } else {
        Vec3::new(-90.0, (-r[0][1]).atan2(r[0][0]).to_degrees(), 0.0)
    }
}

#[cfg(test)]
fn euler_zxy_to_rotation(deg: Vec3) -> Mat3 {
    mat4_to_mat3(&Mat4::from_euler_zxy(deg))
}

/// Lens and sensor of one camera, using Noda's millimetre units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraIntrinsics {
    pub width: f32,
    pub height: f32,
    pub focal_mm: f32,
    pub aperture_mm: f32,
    /// Radial distortion `k1, k2, k3` in the normalised sensor plane.
    pub radial: [f32; 3],
    /// Tangential distortion `p1, p2` in the normalised sensor plane.
    pub tangential: [f32; 2],
    /// Principal point in normalised image coordinates, `(0.5, 0.5)` at centre.
    pub principal: [f32; 2],
}

impl Default for CameraIntrinsics {
    fn default() -> Self {
        Self {
            width: 1920.0,
            height: 1080.0,
            focal_mm: 50.0,
            aperture_mm: 36.0,
            radial: [0.0; 3],
            tangential: [0.0; 2],
            principal: [0.5, 0.5],
        }
    }
}

impl CameraIntrinsics {
    pub fn new(width: f32, height: f32, focal_mm: f32, aperture_mm: f32) -> Self {
        Self {
            width,
            height,
            focal_mm,
            aperture_mm,
            ..Self::default()
        }
    }

    /// Attach a lens distortion model without disturbing the pinhole fields.
    pub fn with_distortion(
        mut self,
        radial: [f32; 3],
        tangential: [f32; 2],
        principal: [f32; 2],
    ) -> Self {
        self.radial = radial;
        self.tangential = tangential;
        self.principal = principal;
        self
    }

    fn sane(&self) -> Self {
        let mut c = *self;
        if !c.width.is_finite() || c.width <= 1.0 {
            c.width = 1920.0;
        }
        if !c.height.is_finite() || c.height <= 1.0 {
            c.height = 1080.0;
        }
        if !c.focal_mm.is_finite() || c.focal_mm <= 1e-3 {
            c.focal_mm = 50.0;
        }
        if !c.aperture_mm.is_finite() || c.aperture_mm <= 1e-3 {
            c.aperture_mm = 36.0;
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

    /// A finite, bounded copy safe to serialise to interchange formats.
    pub fn sanitised(&self) -> Self {
        self.sane()
    }

    /// True when the lens is exactly the legacy pinhole model. Every distortion
    /// call returns its input untouched in this case, so older projects and
    /// reference renders stay bit-for-bit identical.
    pub fn is_pinhole(&self) -> bool {
        let c = self.sane();
        c.radial == [0.0; 3] && c.tangential == [0.0; 2] && c.principal == [0.5, 0.5]
    }

    pub fn aspect(&self) -> f32 {
        let c = self.sane();
        c.width / c.height
    }

    /// NDC scale factors. These are exactly the `sx`/`sy` in
    /// `scene::camera::Camera::projection`, so a ray built here projects back
    /// onto the same tracker coordinate through [`CameraPose::project`].
    fn scales(&self) -> (f32, f32) {
        let c = self.sane();
        let sx = 2.0 * c.focal_mm / c.aperture_mm;
        (sx, sx * c.aspect())
    }

    /// Normalised tracker coordinate to a unit ray in camera space. The ray
    /// points forward, so its `z` is negative, matching Noda's camera.
    pub fn ray(&self, x: f32, y: f32) -> Vec3 {
        let (sx, sy) = self.scales();
        Vec3::new((2.0 * x - 1.0) / sx, (1.0 - 2.0 * y) / sy, -1.0).normalized()
    }

    /// Normalised tracker coordinate to pixels, for reprojection error in a
    /// unit an artist can judge.
    pub fn to_pixels(&self, x: f32, y: f32) -> [f32; 2] {
        let c = self.sane();
        [x * c.width, y * c.height]
    }

    /// Forward Brown-Conrady distortion: ideal rectilinear coordinate to the
    /// coordinate an artist measures in the source plate.
    ///
    /// The model works in the same normalised sensor plane as [`Self::ray`]:
    /// `nx = 2 * (x - cx) / sx`, `ny = -2 * (y - cy) / sy`. That keeps the
    /// sign of `+Y` down in image space while preserving the right-handed
    /// camera convention used by the solver.
    pub fn distort(&self, x: f32, y: f32) -> [f32; 2] {
        let c = self.sane();
        if c.is_pinhole() {
            return [x, y];
        }
        c.distort_sane(x, y)
    }

    /// Inverse of [`Self::distort`] for measured tracker coordinates.
    ///
    /// The solved camera model is rectilinear, so observations must be
    /// undistorted before they enter PnP and triangulation. A fixed-point
    /// inversion is enough for the moderate coefficients a matchmove lens
    /// uses, and it returns the original coordinate if the model diverges.
    pub fn undistort(&self, x: f32, y: f32) -> [f32; 2] {
        let c = self.sane();
        if c.is_pinhole() {
            return [x, y];
        }
        let mut ideal_x = x;
        let mut ideal_y = y;
        for _ in 0..12 {
            let [px, py] = c.distort_sane(ideal_x, ideal_y);
            let dx = x - px;
            let dy = y - py;
            ideal_x += dx;
            ideal_y += dy;
            if !ideal_x.is_finite() || !ideal_y.is_finite() {
                return [x, y];
            }
            let pixel_error = (dx * c.width).hypot(dy * c.height);
            if pixel_error < 1e-4 {
                break;
            }
        }
        [ideal_x, ideal_y]
    }

    fn distort_sane(&self, x: f32, y: f32) -> [f32; 2] {
        let (sx, sy) = self.scales();
        let nx = 2.0 * (x - self.principal[0]) / sx;
        let ny = -2.0 * (y - self.principal[1]) / sy;
        let r2 = nx * nx + ny * ny;
        let r4 = r2 * r2;
        let r6 = r4 * r2;
        let radial = 1.0 + self.radial[0] * r2 + self.radial[1] * r4 + self.radial[2] * r6;
        let (p1, p2) = (self.tangential[0], self.tangential[1]);
        let dx = 2.0 * p1 * nx * ny + p2 * (r2 + 2.0 * nx * nx);
        let dy = p1 * (r2 + 2.0 * ny * ny) + 2.0 * p2 * nx * ny;
        let distorted_x = nx * radial + dx;
        let distorted_y = ny * radial + dy;
        let out_x = self.principal[0] + distorted_x * sx * 0.5;
        let out_y = self.principal[1] - distorted_y * sy * 0.5;
        if out_x.is_finite() && out_y.is_finite() {
            [out_x, out_y]
        } else {
            [x, y]
        }
    }
}

/// Camera-to-world pose of one solved frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPose {
    pub translation: Vec3,
    /// Euler ZXY rotation in degrees. `0` looks down `-Z`.
    pub rotation: Vec3,
}

impl Default for CameraPose {
    fn default() -> Self {
        Self::identity()
    }
}

impl CameraPose {
    pub fn identity() -> Self {
        Self { translation: Vec3::ZERO, rotation: Vec3::ZERO }
    }

    pub fn new(translation: Vec3, rotation: Vec3) -> Self {
        Self { translation, rotation }
    }

    pub fn world_matrix(&self) -> Mat4 {
        Mat4::from_trs(self.translation, self.rotation, Vec3::ONE)
    }

    pub fn view_matrix(&self) -> Mat4 {
        self.world_matrix().inverse()
    }

    pub fn from_world_matrix(m: &Mat4) -> Self {
        Self {
            translation: Vec3::new(m.0[0][3], m.0[1][3], m.0[2][3]),
            rotation: rotation_to_euler_zxy(&mat4_to_mat3(m)),
        }
    }

    /// Project a world point into normalised tracker coordinates.
    pub fn project(&self, intrinsics: &CameraIntrinsics, world: Vec3) -> Option<[f32; 2]> {
        let q = self.view_matrix().transform_point(world);
        if !q.is_finite() || q.z >= -1e-6 {
            return None;
        }
        let (sx, sy) = intrinsics.scales();
        let ndc_x = sx * q.x / -q.z;
        let ndc_y = sy * q.y / -q.z;
        Some([(ndc_x + 1.0) * 0.5, (1.0 - ndc_y) * 0.5])
    }

    /// Project into the distorted image coordinates of the source plate.
    /// The Viewer overlay uses this so its reprojection marks land on the
    /// features the artist actually sees, while the solver stays rectilinear.
    pub fn project_distorted(
        &self,
        intrinsics: &CameraIntrinsics,
        world: Vec3,
    ) -> Option<[f32; 2]> {
        let ideal = self.project(intrinsics, world)?;
        Some(intrinsics.distort(ideal[0], ideal[1]))
    }

    /// Convert the solved pose into the camera model used by the 3D scene.
    /// Parent, clipping and projection mode stay at their node defaults.
    pub fn to_noda_camera(&self, intrinsics: &CameraIntrinsics) -> Camera {
        Camera {
            translate: self.translation,
            rotate: self.rotation,
            focal: intrinsics.sane().focal_mm,
            aperture: intrinsics.sane().aperture_mm,
            near: DEFAULT_NEAR,
            far: DEFAULT_FAR,
            radial: intrinsics.sane().radial,
            tangential: intrinsics.sane().tangential,
            principal: intrinsics.sane().principal,
            ..Camera::default()
        }
    }
}

/// One known 3D point and where it was observed in a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorldPointObservation {
    pub world: Vec3,
    pub x: f32,
    pub y: f32,
    pub weight: f32,
}

impl WorldPointObservation {
    pub fn new(world: Vec3, x: f32, y: f32) -> Self {
        Self { world, x, y, weight: 1.0 }
    }
}

/// A 2D track observation at one frame. `track` is stable across frames.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TrackObservation {
    pub frame: usize,
    pub track: usize,
    pub x: f32,
    pub y: f32,
    /// Relevance of the source 2D track. `1.0` is neutral and preserves the
    /// behaviour of projects and call sites created before scoring existed.
    pub weight: f32,
}

impl TrackObservation {
    pub fn new(frame: usize, track: usize, x: f32, y: f32) -> Self {
        Self { frame, track, x, y, weight: 1.0 }
    }

    pub fn with_weight(frame: usize, track: usize, x: f32, y: f32, weight: f32) -> Self {
        let weight = if weight.is_finite() { weight.clamp(0.0, 1.0) } else { 1.0 };
        Self { frame, track, x, y, weight }
    }
}

/// Weighted Kabsch fit: find the proper rotation and translation taking
/// `camera_points` into `world_points`.
fn kabsch(a: &[Vec3], b: &[Vec3], weights: &[f32]) -> Option<(Mat3, Vec3)> {
    if a.len() != b.len() || a.len() != weights.len() || a.len() < 3 {
        return None;
    }
    let total: f32 = weights.iter().map(|w| w.max(0.0)).sum();
    if !total.is_finite() || total <= 1e-8 {
        return None;
    }
    let mut ac = Vec3::ZERO;
    let mut bc = Vec3::ZERO;
    for i in 0..a.len() {
        ac = ac + a[i] * weights[i];
        bc = bc + b[i] * weights[i];
    }
    let ac = ac / total;
    let bc = bc / total;
    let mut cov = [[0.0f32; 3]; 3];
    for i in 0..a.len() {
        let da = (a[i] - ac).to_array();
        let db = (b[i] - bc).to_array();
        for r in 0..3 {
            for c in 0..3 {
                cov[r][c] += weights[i] * da[r] * db[c];
            }
        }
    }
    // A planar point cloud gives a rank-deficient covariance, which would
    // make the polar iteration singular. A relative diagonal ridge smaller
    // than any useful measurement keeps the fit defined without measurably
    // moving the answer for non-degenerate clouds.
    let trace = cov[0][0] + cov[1][1] + cov[2][2];
    let ridge = (trace.abs() * 1e-8).max(1e-9);
    for i in 0..3 {
        cov[i][i] += ridge;
    }
    // Procrustes: with `cov = Σ a·bᵀ = U·S·Vᵀ`, the rotation taking a into b
    // is `V·Uᵀ`, i.e. the *transpose* of the closest orthogonal factor of cov.
    let factor = nearest_rotation(&cov)?;
    let rotation = [
        [factor[0][0], factor[1][0], factor[2][0]],
        [factor[0][1], factor[1][1], factor[2][1]],
        [factor[0][2], factor[1][2], factor[2][2]],
    ];
    let rotated_ac = Vec3::new(
        rotation[0][0] * ac.x + rotation[0][1] * ac.y + rotation[0][2] * ac.z,
        rotation[1][0] * ac.x + rotation[1][1] * ac.y + rotation[1][2] * ac.z,
        rotation[2][0] * ac.x + rotation[2][1] * ac.y + rotation[2][2] * ac.z,
    );
    Some((rotation, bc - rotated_ac))
}

/// Seed a pose by putting the camera center on the mean viewing axis at a
/// chosen multiple of the cloud's spread. One fixed distance is not enough:
/// a camera inside the cloud and one far outside it both produce locally
/// stable but wrong Kabsch fits, so the unseeded path tries several.
fn initial_pose_at(
    rays: &[Vec3],
    points: &[WorldPointObservation],
    distance_factor: f32,
) -> Option<CameraPose> {
    if rays.len() != points.len() || rays.len() < 3 {
        return None;
    }
    let mut centroid = Vec3::ZERO;
    for p in points {
        centroid = centroid + p.world;
    }
    centroid = centroid / points.len() as f32;
    let mut spread = 0.0f32;
    for p in points {
        spread = spread.max((p.world - centroid).length());
    }
    if !spread.is_finite() || spread <= 1e-6 {
        return None;
    }
    let mut mean_ray = Vec3::ZERO;
    for r in rays {
        mean_ray = mean_ray + *r;
    }
    mean_ray = mean_ray.normalized();
    if mean_ray.length_squared() < 0.5 {
        return None;
    }
    let center = centroid - mean_ray * (spread * distance_factor);
    let mut a = Vec::with_capacity(points.len());
    let mut b = Vec::with_capacity(points.len());
    let mut w = Vec::with_capacity(points.len());
    for (p, r) in points.iter().zip(rays) {
        let depth = ((p.world - center).dot(*r)).max(spread * 0.1);
        a.push(*r * depth);
        b.push(p.world);
        w.push(p.weight.max(0.0));
    }
    let (rot, translation) = kabsch(&a, &b, &w)?;
    Some(CameraPose::new(translation, rotation_to_euler_zxy(&rot)))
}

/// Total reprojection error used to choose between local Kabsch minima.
fn pose_error(pose: &CameraPose, intrinsics: &CameraIntrinsics, points: &[WorldPointObservation]) -> f64 {
    points
        .iter()
        .map(|p| {
            let e = reprojection_error_px(pose, intrinsics, p);
            if e.is_finite() { e as f64 } else { 1e12 }
        })
        .sum()
}

/// Refine a pose from a given seed with alternating depth and Kabsch steps.
fn refine_pose(
    intrinsics: &CameraIntrinsics,
    points: &[WorldPointObservation],
    seed: CameraPose,
    iterations: usize,
) -> Option<CameraPose> {
    if points.len() < 3 {
        return None;
    }
    let rays: Vec<Vec3> = points.iter().map(|p| intrinsics.ray(p.x, p.y)).collect();
    let mut pose = seed;
    for _ in 0..iterations.max(1) {
        let view = pose.view_matrix();
        let mut a = Vec::with_capacity(points.len());
        let mut b = Vec::with_capacity(points.len());
        let mut w = Vec::with_capacity(points.len());
        for (p, r) in points.iter().zip(&rays) {
            let camera_point = view.transform_point(p.world);
            if camera_point.z >= -1e-5 || !camera_point.is_finite() {
                continue;
            }
            // `ray` is a *unit* direction, so the multiplier is the distance
            // along the ray, not the z depth. Using z here would squash every
            // off-axis point toward the lens and bias the rotation.
            let depth = camera_point.length();
            a.push(*r * depth);
            b.push(p.world);
            w.push(p.weight.max(0.0));
        }
        if a.len() < 3 {
            // A Kabsch step can briefly put the whole cloud behind the lens.
            // Keep the previous pose instead of discarding the fit; the
            // caller scores the result against all observations.
            break;
        }
        let (rot, translation) = kabsch(&a, &b, &w)?;
        let next = CameraPose::new(translation, rotation_to_euler_zxy(&rot));
        let moved = (next.translation - pose.translation).length()
            + (next.rotation - pose.rotation).length().abs();
        pose = next;
        if moved < 1e-6 {
            break;
        }
    }
    if pose.translation.is_finite() && pose.rotation.is_finite() {
        Some(pose)
    } else {
        None
    }
}

/// Fit a pose without prior knowledge: try several plausible camera distances
/// and keep the fit with the smallest reprojection error.
fn solve_pose_unseeded(
    intrinsics: &CameraIntrinsics,
    points: &[WorldPointObservation],
    iterations: usize,
) -> Option<CameraPose> {
    let rays: Vec<Vec3> = points.iter().map(|p| intrinsics.ray(p.x, p.y)).collect();
    let mut best: Option<(CameraPose, f64)> = None;
    for factor in [0.25_f32, 0.5, 1.0, 2.0, 4.0, 8.0, 16.0, 32.0] {
        let Some(seed) = initial_pose_at(&rays, points, factor) else {
            continue;
        };
        let Some(pose) = refine_pose(intrinsics, points, seed, iterations) else {
            continue;
        };
        let error = pose_error(&pose, intrinsics, points);
        if best.as_ref().map_or(true, |(_, e)| error < *e) {
            best = Some((pose, error));
        }
    }
    best.map(|(pose, _)| pose)
}

/// Fit a pose, refining locally when a seed is available and searching
/// several starting points when it is not.
fn solve_pose(
    intrinsics: &CameraIntrinsics,
    points: &[WorldPointObservation],
    seed: Option<CameraPose>,
    iterations: usize,
) -> Option<CameraPose> {
    match seed {
        Some(seed) => refine_pose(intrinsics, points, seed, iterations),
        None => solve_pose_unseeded(intrinsics, points, iterations),
    }
}

/// Reprojection error of one 3D/2D correspondence, in pixels.
fn reprojection_error_px(
    pose: &CameraPose,
    intrinsics: &CameraIntrinsics,
    p: &WorldPointObservation,
) -> f32 {
    match pose.project(intrinsics, p.world) {
        Some([u, v]) => {
            let d = intrinsics.to_pixels(u - p.x, v - p.y);
            d[0].hypot(d[1])
        }
        None => f32::MAX,
    }
}

/// RANSAC settings for a pose fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RobustOptions {
    /// Inlier threshold in pixels, measured on the source frame.
    pub threshold_px: f32,
    /// Number of minimal samples to try.
    pub iterations: usize,
    /// Refuse a fit with fewer inliers than this.
    pub min_inliers: usize,
    /// Kabsch iterations used inside each sample.
    pub sample_iterations: usize,
}

impl Default for RobustOptions {
    fn default() -> Self {
        Self { threshold_px: 3.0, iterations: 64, min_inliers: MIN_PNP_POINTS, sample_iterations: 80 }
    }
}

/// Result of a robust pose fit.
#[derive(Clone, Debug, PartialEq)]
pub struct PoseEstimate {
    pub pose: CameraPose,
    /// One flag per input correspondence.
    pub inliers: Vec<bool>,
    pub rms_error_px: f32,
    /// RMS using `weight` as the statistical weight. A low-confidence track
    /// can still be geometrically consistent, but it must not dominate the
    /// score that selects between hypotheses.
    pub weighted_rms_error_px: f32,
    /// Sum of inlier weights, for reporting and tie-breaking.
    pub weighted_inliers: f32,
}

/// Deterministic small PRNG so a solve is reproducible without a random
/// dependency and without varying between machines.
fn next_sample(state: &mut u64, n: usize) -> usize {
    *state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    ((*state >> 33) as usize) % n.max(1)
}

/// Fit a camera pose from known 3D points and their 2D observations, rejecting
/// outliers with RANSAC. `seed`, when present, is used only for the final
/// refinement so successive frames stay on the same pose branch.
pub fn solve_pose_robust(
    intrinsics: &CameraIntrinsics,
    points: &[WorldPointObservation],
    options: &RobustOptions,
    seed: Option<CameraPose>,
) -> Option<PoseEstimate> {
    if points.len() < MIN_PNP_POINTS {
        return None;
    }
    let rng = 0x9E37_79B9_0124_4795u64;
    let sample_size = MIN_PNP_POINTS;
    // (pose, flags, raw inlier count, inlier weight, weighted RMS)
    let mut best: Option<(CameraPose, Vec<bool>, usize, f32, f64)> = None;

    // Score by raw inlier count first so a few high-confidence points cannot
    // outvote a genuinely better consensus, then by accumulated confidence
    // and finally by weighted reprojection error.
    let consider = |pose: CameraPose,
                    best: &mut Option<(CameraPose, Vec<bool>, usize, f32, f64)>| {
        let mut flags = vec![false; points.len()];
        let mut count = 0usize;
        let mut weight_sum = 0.0f32;
        let mut squared = 0.0f64;
        for (i, p) in points.iter().enumerate() {
            let e = reprojection_error_px(&pose, intrinsics, p);
            if e.is_finite() && e <= options.threshold_px {
                flags[i] = true;
                count += 1;
                let w = if p.weight.is_finite() { p.weight.max(0.0) } else { 1.0 };
                weight_sum += w;
                squared += w as f64 * (e as f64) * (e as f64);
            }
        }
        let weighted_error = if weight_sum > 1e-8 {
            (squared / weight_sum as f64).sqrt()
        } else {
            f64::MAX
        };
        let better = match best.as_ref() {
            None => true,
            Some((_, _, best_count, best_weight, best_error)) => {
                count > *best_count
                    || (count == *best_count
                        && (weight_sum > *best_weight
                            || (weight_sum == *best_weight && weighted_error < *best_error)))
            }
        };
        if better {
            *best = Some((pose, flags, count, weight_sum, weighted_error));
        }
    };

    // A caller-supplied seed is often the strongest hypothesis: it is the
    // previous frame's pose in a sequence, or the pinned first camera in a
    // bootstrap. Score it as well as the unseeded fits.
    if let Some(seed) = seed {
        if let Some(pose) = solve_pose(intrinsics, points, Some(seed), options.sample_iterations * 3) {
            consider(pose, &mut best);
        }
    }
    // A multistart fit over all observations is a strong hypothesis when the
    // outlier ratio is moderate. Try it before spending samples, especially
    // for planar point sets where minimal samples are often degenerate.
    if let Some(pose) = solve_pose(intrinsics, points, None, options.sample_iterations * 3) {
        consider(pose, &mut best);
    }

    // RANSAC samples are independent hypotheses. Each sample derives its own
    // deterministic generator state from the fixed base seed, so the samples
    // can be fitted on the pool and considered in sample order afterwards.
    let hypotheses: Vec<Option<CameraPose>> = (0..options.iterations.max(1))
        .into_par_iter()
        .map(|k| {
            let mut local_rng = rng
                .wrapping_add((k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
            let mut chosen: Vec<usize> = Vec::with_capacity(sample_size);
            if points.len() <= sample_size {
                chosen.extend(0..points.len());
            } else {
                while chosen.len() < sample_size {
                    let idx = next_sample(&mut local_rng, points.len());
                    if !chosen.contains(&idx) {
                        chosen.push(idx);
                    }
                }
            }
            let sample: Vec<WorldPointObservation> = chosen.iter().map(|i| points[*i]).collect();
            solve_pose(intrinsics, &sample, None, options.sample_iterations)
        })
        .collect();
    for pose in hypotheses.into_iter().flatten() {
        consider(pose, &mut best);
    }

    let (pose, _, count, _, _) = best?;
    if count < options.min_inliers.max(MIN_PNP_POINTS) {
        return None;
    }
    let inlier_points: Vec<WorldPointObservation> = points
        .iter()
        .copied()
        .filter(|p| {
            if p.weight <= 0.0 {
                return false;
            }
            let e = reprojection_error_px(&pose, intrinsics, p);
            e.is_finite() && e <= options.threshold_px
        })
        .collect();
    if inlier_points.len() < options.min_inliers.max(MIN_PNP_POINTS) {
        return None;
    }
    let refined = solve_pose(
        intrinsics,
        &inlier_points,
        Some(seed.unwrap_or(pose)),
        options.sample_iterations * 3,
    )
    .unwrap_or(pose);

    let mut inliers = Vec::with_capacity(points.len());
    let mut squared = 0.0f64;
    let mut weighted_squared = 0.0f64;
    let mut weight_sum = 0.0f32;
    let mut kept = 0usize;
    for p in points {
        let e = reprojection_error_px(&refined, intrinsics, p);
        let ok = e.is_finite() && e <= options.threshold_px;
        if ok {
            let w = if p.weight.is_finite() { p.weight.max(0.0) } else { 1.0 };
            squared += (e as f64) * (e as f64);
            weighted_squared += w as f64 * (e as f64) * (e as f64);
            weight_sum += w;
            kept += 1;
        }
        inliers.push(ok);
    }
    if kept < options.min_inliers.max(MIN_PNP_POINTS) {
        return None;
    }
    let rms = (squared / kept as f64).sqrt() as f32;
    let weighted_rms = if weight_sum > 1e-8 {
        (weighted_squared / weight_sum as f64).sqrt() as f32
    } else {
        rms
    };
    Some(PoseEstimate {
        pose: refined,
        inliers,
        rms_error_px: rms,
        weighted_rms_error_px: weighted_rms,
        weighted_inliers: weight_sum,
    })
}

/// Fit a pose from known object/model points. This is the native equivalent of
/// Blender's object solve and 3DEqualizer's survey-constrained solve.
pub fn solve_object_pose(
    intrinsics: &CameraIntrinsics,
    points: &[WorldPointObservation],
    options: &RobustOptions,
    seed: Option<CameraPose>,
) -> Option<PoseEstimate> {
    solve_pose_robust(intrinsics, points, options, seed)
}

/// Weighted least-squares intersection of camera rays. Each view contributes
/// `w · (I - u·uᵀ)`, where `u` is the world-space unit ray, so the solved point
/// minimises the weighted squared distance to every observed ray.
///
/// A rank-deficient normal matrix means the views do not constrain depth —
/// the classic planar / low-parallax failure. Returning `None` here lets the
/// caller report degeneracy instead of inventing a point on a plane.
pub fn triangulate_weighted(
    views: &[(CameraPose, [f32; 2], f32)],
    intrinsics: &CameraIntrinsics,
) -> Option<Vec3> {
    if views.len() < MIN_TRIANGULATION_VIEWS {
        return None;
    }
    let mut ata = [[0.0f32; 3]; 3];
    let mut atb = Vec3::ZERO;
    let mut total_weight = 0.0f32;
    for (pose, uv, weight) in views {
        let w = if weight.is_finite() { weight.max(0.0) } else { 0.0 };
        if w <= 0.0 {
            continue;
        }
        let ray = intrinsics.ray(uv[0], uv[1]);
        let u = pose.world_matrix().transform_vector(ray).normalized();
        if u.length_squared() < 0.5 {
            continue;
        }
        let ua = u.to_array();
        let ca = pose.translation.to_array();
        total_weight += w;
        for r in 0..3 {
            for c in 0..3 {
                let m = (if r == c { 1.0 } else { 0.0 }) - ua[r] * ua[c];
                ata[r][c] += w * m;
            }
        }
        let mut row = [0.0f32; 3];
        for r in 0..3 {
            let mut v = 0.0;
            for c in 0..3 {
                let m = (if r == c { 1.0 } else { 0.0 }) - ua[r] * ua[c];
                v += m * ca[c];
            }
            row[r] = v;
        }
        atb = atb + Vec3::new(row[0], row[1], row[2]) * w;
    }
    if total_weight <= 1e-8 {
        return None;
    }
    let trace = ata[0][0] + ata[1][1] + ata[2][2];
    let determinant = mat3_det(&ata).abs();
    // For a well-conditioned two-view intersection det/trace³ is far above
    // this. A planar cloud collapses the determinant to numerical noise.
    if determinant <= (trace.max(1e-12)).powi(3) * 1e-8 {
        return None;
    }
    let system = mat3_to_mat4(&ata);
    let inverse = system.try_inverse()?;
    let point = inverse.transform_point(atb);
    if point.is_finite() {
        Some(point)
    } else {
        None
    }
}

/// Neutral-weight convenience wrapper around [`triangulate_weighted`].
pub fn triangulate(
    views: &[(CameraPose, [f32; 2])],
    intrinsics: &CameraIntrinsics,
) -> Option<Vec3> {
    let weighted: Vec<(CameraPose, [f32; 2], f32)> = views
        .iter()
        .map(|(pose, uv)| (*pose, *uv, 1.0))
        .collect();
    triangulate_weighted(&weighted, intrinsics)
}

/// A known 3D point observed at one frame. Survey points fix the arbitrary
/// scale of a monocular solve, the same way a measured distance or a known
/// set of world coordinates does in Blender and 3DEqualizer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SurveyObservation {
    pub frame: usize,
    pub world: Vec3,
    pub x: f32,
    pub y: f32,
    /// Relative confidence of a measured point. `1.0` is neutral; a number
    /// below one is useful when one surveyed feature is noisier than the rest.
    pub weight: f32,
}

impl SurveyObservation {
    pub fn new(frame: usize, world: Vec3, x: f32, y: f32) -> Self {
        Self { frame, world, x, y, weight: 1.0 }
    }

    pub fn with_weight(frame: usize, world: Vec3, x: f32, y: f32, weight: f32) -> Self {
        let weight = if weight.is_finite() { weight.clamp(0.0, 4.0) } else { 1.0 };
        Self { frame, world, x, y, weight }
    }
}

/// Settings for a camera-track solve.
#[derive(Clone, Debug, PartialEq)]
pub struct TrackSolverSettings {
    pub intrinsics: CameraIntrinsics,
    pub robust: RobustOptions,
    /// Alternating camera/point refinement passes.
    pub refinement_iterations: usize,
    /// Shared tracks required to bootstrap the second camera.
    pub min_shared_tracks: usize,
    /// Measured world points. Empty means a scale-ambiguous monocular solve.
    pub survey: Vec<SurveyObservation>,
}

impl Default for TrackSolverSettings {
    fn default() -> Self {
        Self {
            intrinsics: CameraIntrinsics::default(),
            robust: RobustOptions::default(),
            refinement_iterations: 6,
            min_shared_tracks: 8,
            survey: Vec::new(),
        }
    }
}

/// Per-frame and per-track quality of a camera solve.
///
/// The aggregate RMS is useful for a one-line report, but it hides exactly
/// where an artist needs to work: which frames have no usable camera, and
/// which tracks are dragging the average up. These arrays are indexed by
/// solver frame and track id, so the UI can show a compact residual overlay
/// without recomputing the solve.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SolveDiagnostics {
    pub per_frame_rms_px: Vec<Option<f32>>,
    pub per_track_rms_px: Vec<Option<f32>>,
    pub unsolved_frames: Vec<usize>,
    pub survey_anchored: bool,
    pub scale_note: String,
    /// Set when the geometry cannot support a trustworthy camera solve.
    /// The graph-facing solver turns this into an explicit error instead of
    /// writing a plausible but wrong camera.
    pub degenerate: Option<String>,
}

/// A solved camera move and its reconstructed tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraTrackSolution {
    /// One pose per frame. A frame with too few correspondences stays `None`.
    pub poses: Vec<Option<CameraPose>>,
    /// One 3D point per track, in the arbitrary scale of the first camera.
    pub points: Vec<Option<Vec3>>,
    /// One flag per input observation.
    pub inliers: Vec<bool>,
    pub rms_error_px: f32,
    pub iterations: usize,
    pub diagnostics: SolveDiagnostics,
}

/// Solve a camera move from 2D tracks, optionally anchored by survey points.
///
/// With survey points the solve is metric and correctly oriented: every
/// frame's pose is fitted against the measured world coordinates first, then
/// the tracks are triangulated and refined. Without them, the first camera is
/// pinned at the origin and the reconstruction is scale-ambiguous; the
/// bootstrap searches a coarse set of seed plane depths and keeps the one
/// whose triangulation best reproduces both frames.
pub fn solve_camera_tracks(
    observations: &[TrackObservation],
    frame_count: usize,
    settings: &TrackSolverSettings,
) -> Option<CameraTrackSolution> {
    solve_camera_tracks_verbose(observations, frame_count, settings).ok()
}

/// The same solve, keeping the reason when it fails.
///
/// [`solve_camera_tracks`] answers `None` for six different causes, so the
/// caller used to invent its own explanation. On a real project that produced
/// the actively misleading "need at least 8 shared tracks across two frames"
/// while 109 tracks were shared by every frame; the failure that actually
/// happened — a bootstrap that could not constrain depth — was diagnosed here
/// and then discarded by a `?`. Callers that report to the artist use this
/// entry point; callers that only need "did it work" keep the `Option`
/// wrapper.
pub fn solve_camera_tracks_verbose(
    observations: &[TrackObservation],
    frame_count: usize,
    settings: &TrackSolverSettings,
) -> Result<CameraTrackSolution, String> {
    if frame_count == 0 {
        return Err("the solve range is empty".into());
    }
    if observations.is_empty() {
        return Err("no track observations in the solve range".into());
    }
    // The camera model is rectilinear, so measured coordinates are undistorted
    // once at the boundary. Keeping the original `observations` untouched means
    // the caller's inlier flags still line up with its authored key list.
    let observations: Vec<TrackObservation> = observations
        .par_iter()
        .map(|o| {
            let [x, y] = settings.intrinsics.undistort(o.x, o.y);
            TrackObservation::with_weight(o.frame, o.track, x, y, o.weight)
        })
        .collect();
    let survey: Vec<SurveyObservation> = settings
        .survey
        .par_iter()
        .map(|s| {
            let [x, y] = settings.intrinsics.undistort(s.x, s.y);
            SurveyObservation::with_weight(s.frame, s.world, x, y, s.weight)
        })
        .collect();
    let track_count = observations.iter().map(|o| o.track + 1).max().unwrap_or(0);
    if track_count == 0 {
        return Err("no track ids in the solve range".into());
    }
    let mut by_frame: Vec<Vec<(usize, f32, f32, f32)>> = vec![Vec::new(); frame_count];
    let mut by_track: Vec<Vec<(usize, f32, f32, f32)>> = vec![Vec::new(); track_count];
    for o in &observations {
        if o.frame >= frame_count || o.track >= track_count {
            continue;
        }
        let weight = if o.weight.is_finite() { o.weight.clamp(0.0, 1.0) } else { 1.0 };
        by_frame[o.frame].push((o.track, o.x, o.y, weight));
        by_track[o.track].push((o.frame, o.x, o.y, weight));
    }

    let mut poses: Vec<Option<CameraPose>> = vec![None; frame_count];
    let mut points: Vec<Option<Vec3>> = vec![None; track_count];
    let mut surveyed = false;
    if !survey.is_empty() {
        let mut previous = CameraPose::identity();
        let mut complete = true;
        for f in 0..frame_count {
            let measured: Vec<WorldPointObservation> = survey
                .iter()
                .filter(|s| s.frame == f)
                .map(|s| WorldPointObservation {
                    world: s.world,
                    x: s.x,
                    y: s.y,
                    weight: 4.0 * s.weight.max(0.0),
                })
                .collect();
            if measured.len() < MIN_PNP_POINTS {
                complete = false;
                break;
            }
            match solve_object_pose(
                &settings.intrinsics,
                &measured,
                &settings.robust,
                Some(previous),
            ) {
                Some(estimate) => {
                    poses[f] = Some(estimate.pose);
                    previous = estimate.pose;
                }
                None => {
                    complete = false;
                    break;
                }
            }
        }
        if complete && poses.iter().all(|p| p.is_some()) {
            surveyed = true;
            // Surveyed poses are already fixed, so every track can be
            // triangulated independently while the remaining frames solve.
            let triangulated: Vec<Option<Vec3>> = (0..track_count)
                .into_par_iter()
                .map(|track| {
                    let views: Vec<(CameraPose, [f32; 2], f32)> = by_track[track]
                        .iter()
                        .filter_map(|(f, u, v, w)| {
                            poses[*f].map(|pose| (pose, [*u, *v], *w))
                        })
                        .collect();
                    if views.len() >= MIN_TRIANGULATION_VIEWS {
                        triangulate_weighted(&views, &settings.intrinsics)
                    } else {
                        None
                    }
                })
                .collect();
            points = triangulated;
        } else {
            poses = vec![None; frame_count];
        }
    }

    // Pick the second frame with the most tracks in common with frame zero.
    let mut second = None;
    let mut best_shared = 0usize;
    for f in 1..frame_count {
        let shared = by_frame[f]
            .iter()
            .filter(|(t, _, _, _)| {
                by_frame[0].iter().any(|(t0, _, _, _)| t0 == t)
                    && by_track[*t].len() >= MIN_TRIANGULATION_VIEWS
            })
            .count();
        if shared > best_shared {
            best_shared = shared;
            second = Some(f);
        }
    }
    let second = second.ok_or_else(|| {
        format!(
            "no frame shares a track with frame 0; {track_count} track(s) were seen but none of them reach the {} views a triangulation needs",
            MIN_TRIANGULATION_VIEWS
        )
    })?;
    let needed = settings.min_shared_tracks.max(MIN_PNP_POINTS);
    if best_shared < needed {
        return Err(format!(
            "only {best_shared} track(s) are shared between frame 0 and frame {second}; {needed} are needed to bootstrap"
        ));
    }

    // Shared tracks between the two bootstrap frames.
    let mut shared: Vec<(usize, f32, f32, f32, f32, f32)> = Vec::new();
    for (track, xf, yf, wf) in &by_frame[second] {
        if let Some((_, x0, y0, w0)) = by_frame[0].iter().find(|(t, _, _, _)| t == track) {
            shared.push((*track, *x0, *y0, *xf, *yf, wf.min(*w0)));
        }
    }
    if shared.len() < needed {
        return Err(format!(
            "{} track(s) resolved between frame 0 and frame {second}; {needed} are needed to bootstrap",
            shared.len()
        ));
    }

    // A monocular solve has no ruler, but a seed cloud at the wrong depth
    // gives inconsistent parallax between the two frames. Search a coarse
    // geometric set of depths and score each candidate after triangulation,
    // rather than trusting one arbitrary plane distance.
    let mut bootstrap: Option<(CameraPose, f64)> = None;
    let mut degenerate: Option<String> = None;
    if !surveyed {
        // Each seed depth is an independent PnP + triangulation search. The
        // candidates are solved on the pool but picked in depth order, so a
        // tie still resolves to the same pose on every machine.
        let candidates: Vec<Option<(CameraPose, f64)>> = [
            1.0_f32, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0,
        ]
        .into_par_iter()
        .map(|depth| {
            let mut correspondences = Vec::with_capacity(shared.len());
            for (_, x0, y0, x1, y1, weight) in &shared {
                let ray = settings.intrinsics.ray(*x0, *y0);
                if ray.z >= -1e-6 {
                    continue;
                }
                let world = ray * (depth / -ray.z);
                let mut obs = WorldPointObservation::new(world, *x1, *y1);
                obs.weight = *weight;
                correspondences.push(obs);
            }
            if correspondences.len() < MIN_PNP_POINTS {
                return None;
            }
            // Frame zero is pinned at identity. Refit from that one prior
            // rather than scoring arbitrary PnP branches: a planar seed cloud
            // has a mirror solution that reprojects almost as well but puts
            // the camera on the wrong side of the scene.
            let pose = solve_pose(
                &settings.intrinsics,
                &correspondences,
                Some(CameraPose::identity()),
                settings.robust.sample_iterations * 3,
            )?;
            let first = CameraPose::identity();
            let mut error = 0.0f64;
            let mut samples = 0usize;
            let mut constrained = 0usize;
            for (_, x0, y0, x1, y1, weight) in &shared {
                let Some(point) = triangulate_weighted(
                    &[
                        (first, [*x0, *y0], *weight),
                        (pose, [*x1, *y1], *weight),
                    ],
                    &settings.intrinsics,
                ) else {
                    continue;
                };
                constrained += 1;
                for (view_pose, uv) in [(first, [*x0, *y0]), (pose, [*x1, *y1])] {
                    let probe = WorldPointObservation::new(point, uv[0], uv[1]);
                    let e = reprojection_error_px(&view_pose, &settings.intrinsics, &probe);
                    if e.is_finite() {
                        error += e as f64;
                        samples += 1;
                    }
                }
            }
            if samples == 0 || constrained < MIN_TRIANGULATION_VIEWS {
                return None;
            }
            let score = error / samples as f64;
            score.is_finite().then_some((pose, score))
        })
        .collect();
        for candidate in candidates.into_iter().flatten() {
            if bootstrap.as_ref().map_or(true, |(_, best)| candidate.1 < *best) {
                bootstrap = Some(candidate);
            }
        }
        if bootstrap.is_none() {
            degenerate = Some(format!(
                "the bootstrap frames (0 and {second}) cannot constrain depth: no seed depth \
                 produced a camera pose that reprojects the {} shared track(s). The track count \
                 is not the problem — a planar or near-zero-parallax pair of frames cannot give \
                 the first two cameras a baseline",
                shared.len()
            ));
        }
    }

    if !surveyed {
        let Some((second_pose, _)) = bootstrap else {
            return Err(degenerate.unwrap_or_else(|| {
                "the bootstrap could not place the second camera".to_string()
            }));
        };
        let seeded: Vec<(usize, Option<Vec3>)> = shared
            .par_iter()
            .map(|(track, x0, y0, x1, y1, weight)| {
                (
                    *track,
                    triangulate_weighted(
                        &[
                            (CameraPose::identity(), [*x0, *y0], *weight),
                            (second_pose, [*x1, *y1], *weight),
                        ],
                        &settings.intrinsics,
                    ),
                )
            })
            .collect();
        for (track, point) in seeded {
            if track < points.len() {
                points[track] = point;
            }
        }
        poses[0] = Some(CameraPose::identity());
        poses[second] = Some(second_pose);
    }

    if surveyed && points.iter().all(|p| p.is_none()) {
        degenerate = Some("survey frames did not triangulate any track".into());
    }

    let mut iterations = 0usize;
    for _ in 0..settings.refinement_iterations.max(1) {
        iterations += 1;
        // Camera pass: each frame refits its pose against the current cloud.
        // Frames are independent once the cloud is fixed, so they are solved
        // in parallel and written back in frame order.
        let first_frame = if surveyed { 0 } else { 1 };
        let refined_poses: Vec<Option<(usize, CameraPose)>> = (first_frame..frame_count)
            .into_par_iter()
            .map(|f| {
                let mut correspondences = Vec::new();
                for (track, u, v, weight) in &by_frame[f] {
                    if let Some(world) = points[*track] {
                        let mut obs = WorldPointObservation::new(world, *u, *v);
                        obs.weight = *weight;
                        correspondences.push(obs);
                    }
                }
                if surveyed {
                    for s in survey.iter().filter(|s| s.frame == f) {
                        let mut measured = WorldPointObservation::new(s.world, s.x, s.y);
                        measured.weight = 4.0 * s.weight.max(0.0);
                        correspondences.push(measured);
                    }
                }
                if correspondences.len() < MIN_PNP_POINTS {
                    return None;
                }
                solve_pose_robust(
                    &settings.intrinsics,
                    &correspondences,
                    &settings.robust,
                    poses[f],
                )
                .map(|estimate| (f, estimate.pose))
            })
            .collect();
        for entry in refined_poses.into_iter().flatten() {
            poses[entry.0] = Some(entry.1);
        }
        // Point pass: retriangulate every track from all solved views.
        let refined_points: Vec<Option<Vec3>> = (0..track_count)
            .into_par_iter()
            .map(|track| {
                let mut views = Vec::new();
                for (f, u, v, w) in &by_track[track] {
                    if let Some(pose) = poses[*f] {
                        views.push((pose, [*u, *v], *w));
                    }
                }
                if views.len() >= MIN_TRIANGULATION_VIEWS {
                    triangulate_weighted(&views, &settings.intrinsics)
                } else {
                    None
                }
            })
            .collect();
        points = refined_points;
    }

    let solved_points: Vec<Vec3> = points.iter().filter_map(|p| *p).collect();
    if solved_points.len() < MIN_PNP_POINTS {
        degenerate = Some("no track could be triangulated from the solved cameras".into());
    } else {
        let mut centroid = Vec3::ZERO;
        for p in &solved_points {
            centroid = centroid + *p;
        }
        centroid = centroid / solved_points.len() as f32;
        let spread = solved_points
            .iter()
            .map(|p| (*p - centroid).length())
            .fold(0.0f32, f32::max);
        if spread <= 1e-4 {
            degenerate = Some("triangulated point cloud collapsed; views lack depth parallax".into());
        }
    }

    let mut inliers = vec![true; observations.len()];
    let mut squared = 0.0f64;
    let mut weighted_squared = 0.0f64;
    let mut weight_sum = 0.0f32;
    let mut kept = 0usize;
    let mut frame_squared = vec![0.0f64; frame_count];
    let mut frame_kept = vec![0usize; frame_count];
    let mut track_squared = vec![0.0f64; track_count];
    let mut track_kept = vec![0usize; track_count];
    // Reprojection is a pure projection per observation. Measure in parallel,
    // then fold the results in observation order so the reported RMS stays
    // bit-for-bit deterministic even with hundreds of tracks.
    let measured: Vec<(bool, Option<(f64, f32, usize, usize)>)> = observations
        .par_iter()
        .map(|o| {
            let (Some(pose), Some(world)) = (poses[o.frame], points[o.track]) else {
                return (false, None);
            };
            let error = match pose.project(&settings.intrinsics, world) {
                Some([u, v]) => {
                    let d = settings.intrinsics.to_pixels(u - o.x, v - o.y);
                    d[0].hypot(d[1])
                }
                None => f32::MAX,
            };
            let inlier = error.is_finite() && error <= settings.robust.threshold_px;
            let payload = if inlier {
                let e2 = (error as f64) * (error as f64);
                let w = if o.weight.is_finite() {
                    o.weight.max(0.0)
                } else {
                    1.0
                };
                Some((e2, w, o.frame, o.track))
            } else {
                None
            };
            (inlier, payload)
        })
        .collect();
    for (i, (inlier, payload)) in measured.into_iter().enumerate() {
        inliers[i] = inlier;
        if let Some((e2, w, frame, track)) = payload {
            squared += e2;
            weighted_squared += w as f64 * e2;
            weight_sum += w;
            kept += 1;
            if frame < frame_count && track < track_count {
                frame_squared[frame] += e2;
                frame_kept[frame] += 1;
                track_squared[track] += e2;
                track_kept[track] += 1;
            }
        }
    }
    let rms_error_px = if weight_sum > 1e-8 {
        (weighted_squared / weight_sum as f64).sqrt() as f32
    } else if kept > 0 {
        (squared / kept as f64).sqrt() as f32
    } else {
        f32::MAX
    };
    let rms_of = |sum: f64, count: usize| -> Option<f32> {
        if count > 0 { Some((sum / count as f64).sqrt() as f32) } else { None }
    };
    let diagnostics = SolveDiagnostics {
        per_frame_rms_px: frame_squared
            .iter()
            .zip(frame_kept)
            .map(|(sum, count)| rms_of(*sum, count))
            .collect(),
        per_track_rms_px: track_squared
            .iter()
            .zip(track_kept)
            .map(|(sum, count)| rms_of(*sum, count))
            .collect(),
        unsolved_frames: poses
            .iter()
            .enumerate()
            .filter_map(|(f, pose)| pose.is_none().then_some(f))
            .collect(),
        survey_anchored: surveyed,
        scale_note: if surveyed {
            String::new()
        } else {
            "monocular scale is arbitrary".into()
        },
        degenerate,
    };
    Ok(CameraTrackSolution {
        poses,
        points,
        inliers,
        rms_error_px,
        iterations,
        diagnostics,
    })
}

/// Estimate a focal length from measured world points.
///
/// A pose fitted with a wrong seed lens absorbs part of the error into depth,
/// so a single least-squares fit on those poses would just return the seed
/// back. Instead, each candidate focal length re-solves the survey poses and
/// is scored by the survey reprojection error; the true lens is the one that
/// makes the known 3D points land on their measured pixels. A coarse
/// log-spaced scan brackets the minimum and a golden-section search refines it.
///
/// A monocular solve has no ruler: focal length trades against scene scale, so
/// callers must keep the seed lens and say so rather than pretending to
/// calibrate it. Returns the focal length in millimetres and the solution RMS
/// in pixels.
pub fn estimate_focal_length(
    solution: &CameraTrackSolution,
    settings: &TrackSolverSettings,
) -> Option<(f32, f32)> {
    if settings.survey.is_empty() || solution.diagnostics.degenerate.is_some() {
        return None;
    }
    let base = settings.intrinsics.sanitised();
    let mut frames: Vec<usize> = settings
        .survey
        .iter()
        .map(|s| s.frame)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .filter(|frame| {
            settings
                .survey
                .iter()
                .filter(|s| s.frame == *frame)
                .count()
                >= MIN_PNP_POINTS
        })
        .collect();
    if frames.is_empty() {
        return None;
    }
    // Bound the cost on long shots: a handful of evenly spaced surveyed
    // frames carries the same focal information as every frame.
    const MAX_FOCAL_FRAMES: usize = 12;
    if frames.len() > MAX_FOCAL_FRAMES {
        let last = frames.len() - 1;
        frames = (0..MAX_FOCAL_FRAMES)
            .map(|i| frames[i * last / (MAX_FOCAL_FRAMES - 1)])
            .collect();
    }
    let survey: Vec<SurveyObservation> = settings
        .survey
        .iter()
        .copied()
        .filter(|s| frames.contains(&s.frame))
        .collect();

    let score = |focal_mm: f32| -> f64 {
        survey_focal_error(&base, focal_mm, &survey).unwrap_or(f64::INFINITY)
    };

    const MIN_FOCAL: f32 = 8.0;
    const MAX_FOCAL: f32 = 300.0;
    const SAMPLES: usize = 28;
    let mut grid = Vec::with_capacity(SAMPLES);
    let mut best_index = 0usize;
    let mut best_score = f64::INFINITY;
    for i in 0..SAMPLES {
        let t = i as f32 / (SAMPLES - 1) as f32;
        let focal = MIN_FOCAL * (MAX_FOCAL / MIN_FOCAL).powf(t);
        let error = score(focal);
        if error < best_score {
            best_score = error;
            best_index = i;
        }
        grid.push((focal, error));
    }
    if !best_score.is_finite() {
        return None;
    }

    let mut a = if best_index > 0 {
        grid[best_index - 1].0
    } else {
        grid[best_index].0
    };
    let mut b = if best_index + 1 < SAMPLES {
        grid[best_index + 1].0
    } else {
        grid[best_index].0
    };
    const GOLDEN: f32 = 0.618_034;
    let mut c = b - (b - a) * GOLDEN;
    let mut d = a + (b - a) * GOLDEN;
    let mut fc = score(c);
    let mut fd = score(d);
    for _ in 0..20 {
        if fc <= fd {
            b = d;
            d = c;
            fd = fc;
            c = b - (b - a) * GOLDEN;
            fc = score(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + (b - a) * GOLDEN;
            fd = score(d);
        }
    }
    let refined = (a + b) * 0.5;
    let focal = if score(refined) <= best_score {
        refined
    } else {
        grid[best_index].0
    };
    if !focal.is_finite() || focal < MIN_FOCAL || focal > MAX_FOCAL {
        return None;
    }
    Some((focal, solution.rms_error_px))
}

/// Mean squared survey reprojection error at a candidate focal length.
fn survey_focal_error(
    base: &CameraIntrinsics,
    focal_mm: f32,
    survey: &[SurveyObservation],
) -> Option<f64> {
    let intrinsics = CameraIntrinsics {
        focal_mm,
        ..*base
    }
    .sanitised();
    let mut frames: Vec<usize> = survey.iter().map(|s| s.frame).collect();
    frames.sort_unstable();
    frames.dedup();
    let mut previous: Option<CameraPose> = None;
    let mut squared = 0.0f64;
    let mut weight_sum = 0.0f64;
    let mut solved_any = false;
    for frame in frames {
        let measured: Vec<WorldPointObservation> = survey
            .iter()
            .filter(|s| s.frame == frame)
            .filter_map(|s| {
                let weight = if s.weight.is_finite() {
                    s.weight.max(0.0)
                } else {
                    1.0
                };
                if weight <= 0.0 {
                    return None;
                }
                let [x, y] = intrinsics.undistort(s.x, s.y);
                let mut obs = WorldPointObservation::new(s.world, x, y);
                obs.weight = weight;
                Some(obs)
            })
            .collect();
        if measured.len() < MIN_PNP_POINTS {
            continue;
        }
        let mut pose = solve_pose(&intrinsics, &measured, None, 300)?;
        if let Some(seed) = previous {
            if let Some(candidate) = solve_pose(&intrinsics, &measured, Some(seed), 300) {
                if pose_error(&candidate, &intrinsics, &measured)
                    < pose_error(&pose, &intrinsics, &measured)
                {
                    pose = candidate;
                }
            }
        }
        previous = Some(pose);
        solved_any = true;
        for p in &measured {
            let error = reprojection_error_px(&pose, &intrinsics, p);
            if !error.is_finite() {
                return None;
            }
            let weight = p.weight as f64;
            squared += weight * (error as f64) * (error as f64);
            weight_sum += weight;
        }
    }
    if !solved_any || weight_sum <= 1e-12 {
        return None;
    }
    Some(squared / weight_sum)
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

    fn synthetic_camera() -> (CameraIntrinsics, CameraPose, Vec<Vec3>) {
        let intrinsics = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        let pose = CameraPose::new(Vec3::new(0.6, 0.4, 2.0), Vec3::new(3.0, -6.0, 2.0));
        let mut points = Vec::new();
        for i in 0..14 {
            let a = i as f32 * 0.83;
            points.push(Vec3::new(
                (i % 5) as f32 * 1.7 - 3.4 + a.sin() * 0.3,
                (i / 5) as f32 * 1.9 - 1.9 + a.cos() * 0.2,
                -14.0 - (i % 3) as f32 * 1.6,
            ));
        }
        (intrinsics, pose, points)
    }

    #[test]
    fn ray_is_collinear_with_the_camera_space_point() {
        let (intrinsics, pose, points) = synthetic_camera();
        let view = pose.view_matrix();
        for world in points {
            let uv = pose.project(&intrinsics, world).unwrap();
            let ray = intrinsics.ray(uv[0], uv[1]);
            let q = view.transform_point(world);
            assert!(q.z < 0.0);
            let cross = ray.cross(q).length();
            assert!(cross < 1e-4, "ray {ray:?} vs point {q:?}: cross {cross}");
        }
    }

    #[test]
    fn euler_zxy_round_trips_through_a_matrix() {
        for deg in [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(12.0, -33.0, 47.0),
            Vec3::new(90.0, 20.0, 0.0),
            Vec3::new(-90.0, -41.0, 0.0),
            Vec3::new(35.0, 170.0, -12.0),
        ] {
            let pose = CameraPose::new(Vec3::new(1.0, -2.0, 3.0), deg);
            let back = CameraPose::from_world_matrix(&pose.world_matrix());
            assert!(
                close3(back.translation, pose.translation, 1e-4),
                "{deg:?} -> {:?}",
                back.translation
            );
            let a = euler_zxy_to_rotation(pose.rotation);
            let b = euler_zxy_to_rotation(back.rotation);
            for r in 0..3 {
                for c in 0..3 {
                    assert!(close(a[r][c], b[r][c], 1e-4), "{deg:?} [{r}][{c}]");
                }
            }
        }
    }

    #[test]
    fn pnp_recovers_a_known_camera_pose() {
        let (intrinsics, truth, points) = synthetic_camera();
        let observations: Vec<WorldPointObservation> = points
            .iter()
            .map(|p| {
                let uv = truth.project(&intrinsics, *p).unwrap();
                WorldPointObservation::new(*p, uv[0], uv[1])
            })
            .collect();
        let estimate = solve_pose_robust(
            &intrinsics,
            &observations,
            &RobustOptions::default(),
            None,
        )
        .expect("pose");
        assert!(
            close3(estimate.pose.translation, truth.translation, 0.02),
            "{:?} vs {:?}",
            estimate.pose.translation,
            truth.translation
        );
        assert!(
            close3(estimate.pose.rotation, truth.rotation, 0.05),
            "{:?} vs {:?}",
            estimate.pose.rotation,
            truth.rotation
        );
        assert!(estimate.rms_error_px < 0.5, "rms {}", estimate.rms_error_px);
    }

    #[test]
    fn ransac_rejects_corrupted_correspondences() {
        let (intrinsics, truth, points) = synthetic_camera();
        let mut observations: Vec<WorldPointObservation> = points
            .iter()
            .map(|p| {
                let uv = truth.project(&intrinsics, *p).unwrap();
                WorldPointObservation::new(*p, uv[0], uv[1])
            })
            .collect();
        for i in 0..4 {
            observations[i].x += 0.18;
            observations[i].y -= 0.11;
        }
        let estimate = solve_pose_robust(
            &intrinsics,
            &observations,
            &RobustOptions::default(),
            None,
        )
        .expect("pose");
        let rejected = estimate.inliers.iter().filter(|v| !**v).count();
        assert!(rejected >= 3, "only {rejected} outliers rejected");
        assert!(close3(estimate.pose.translation, truth.translation, 0.05));
        assert!(estimate.rms_error_px < 1.0, "rms {}", estimate.rms_error_px);
    }

    #[test]
    fn triangulation_recovers_a_known_world_point() {
        let (intrinsics, _, points) = synthetic_camera();
        let a = CameraPose::identity();
        let b = CameraPose::new(Vec3::new(1.2, 0.4, -1.5), Vec3::new(0.0, 7.0, 0.0));
        for truth in points {
            let ua = a.project(&intrinsics, truth).unwrap();
            let ub = b.project(&intrinsics, truth).unwrap();
            let solved = triangulate(&[(a, ua), (b, ub)], &intrinsics).expect("point");
            assert!(
                close3(solved, truth, 0.02),
                "solved {solved:?} vs truth {truth:?}"
            );
        }
    }

    #[test]
    fn camera_track_solve_recovers_a_synthetic_move() {
        let intrinsics = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        let mut world = Vec::new();
        for i in 0..12 {
            world.push(Vec3::new(
                (i % 4) as f32 * 1.4 - 2.1,
                (i / 4) as f32 * 1.6 - 1.6,
                -14.0 - (i % 3) as f32 * 2.0,
            ));
        }
        let frames = 4;
        let truths: Vec<CameraPose> = (0..frames)
            .map(|f| {
                CameraPose::new(
                    Vec3::new(f as f32 * 1.2, 0.2 * f as f32, -0.4 * f as f32),
                    Vec3::new(0.0, f as f32 * 4.0, 0.0),
                )
            })
            .collect();
        let mut observations = Vec::new();
        for (f, pose) in truths.iter().enumerate() {
            for (t, p) in world.iter().enumerate() {
                let uv = pose.project(&intrinsics, *p).unwrap();
                observations.push(TrackObservation::new(f, t, uv[0], uv[1]));
            }
        }
        // Eight measured world points per frame anchor the metric scale and
        // the orientation of the reconstruction.
        let mut survey = Vec::new();
        for (f, pose) in truths.iter().enumerate() {
            for p in world.iter().take(8) {
                let uv = pose.project(&intrinsics, *p).unwrap();
                survey.push(SurveyObservation::new(f, *p, uv[0], uv[1]));
            }
        }
        let settings = TrackSolverSettings {
            intrinsics,
            refinement_iterations: 8,
            min_shared_tracks: 10,
            survey,
            ..TrackSolverSettings::default()
        };
        let solved = solve_camera_tracks(&observations, frames, &settings).expect("solve");
        assert!(solved.poses.iter().all(|p| p.is_some()));

        for f in 0..frames {
            let got = solved.poses[f].unwrap();
            let truth = truths[f];
            assert!(
                close3(got.translation, truth.translation, 0.05),
                "frame {f}: {:?} vs {:?}",
                got.translation,
                truth.translation
            );
            let a = euler_zxy_to_rotation(got.rotation);
            let b = euler_zxy_to_rotation(truth.rotation);
            for r in 0..3 {
                for c in 0..3 {
                    assert!(close(a[r][c], b[r][c], 0.01), "frame {f} rot [{r}][{c}]");
                }
            }
        }
        assert!(solved.rms_error_px < 1.0, "rms {}", solved.rms_error_px);
        assert!(solved.inliers.iter().all(|v| *v));
        assert_eq!(solved.diagnostics.per_frame_rms_px.len(), frames);
        assert!(solved.diagnostics.per_frame_rms_px.iter().all(|v| v.is_some()));
        assert_eq!(solved.diagnostics.per_track_rms_px.len(), world.len());
        assert!(solved.diagnostics.unsolved_frames.is_empty());
        assert!(solved.diagnostics.survey_anchored);
        assert!(solved.diagnostics.scale_note.is_empty());
        assert!(solved.diagnostics.degenerate.is_none());
    }

    #[test]
    fn camera_track_solve_handles_300_tracks() {
        let intrinsics = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        // 20 x 15 grid = 300 tracked features, like a dense real shot.
        let world: Vec<Vec3> = (0..15)
            .flat_map(|row| {
                (0..20).map(move |col| {
                    Vec3::new(
                        col as f32 * 0.32 - 3.04,
                        row as f32 * 0.28 - 1.96,
                        -14.0 - ((col + row) % 3) as f32,
                    )
                })
            })
            .collect();
        assert_eq!(world.len(), 300);
        let frames = 5;
        let truths: Vec<CameraPose> = (0..frames)
            .map(|f| {
                CameraPose::new(
                    Vec3::new(f as f32 * 1.1, 0.15 * f as f32, -0.3 * f as f32),
                    Vec3::new(0.0, f as f32 * 3.5, 0.0),
                )
            })
            .collect();
        let mut observations = Vec::with_capacity(world.len() * frames);
        let mut survey = Vec::new();
        for (f, pose) in truths.iter().enumerate() {
            for (t, p) in world.iter().enumerate() {
                let uv = pose.project(&intrinsics, *p).unwrap();
                observations.push(TrackObservation::new(f, t, uv[0], uv[1]));
            }
            for p in world.iter().take(12) {
                let uv = pose.project(&intrinsics, *p).unwrap();
                survey.push(SurveyObservation::new(f, *p, uv[0], uv[1]));
            }
        }
        let started = std::time::Instant::now();
        let settings = TrackSolverSettings {
            intrinsics,
            refinement_iterations: 6,
            min_shared_tracks: 100,
            survey,
            ..TrackSolverSettings::default()
        };
        let solved = solve_camera_tracks(&observations, frames, &settings).expect("300-track solve");
        assert!(solved.poses.iter().all(|p| p.is_some()));
        assert_eq!(solved.points.iter().filter(|p| p.is_some()).count(), 300);
        assert!(solved.rms_error_px < 1.0, "rms {}", solved.rms_error_px);
        assert_eq!(solved.diagnostics.per_track_rms_px.len(), 300);
        println!("300-track solve: {:.1} ms", started.elapsed().as_secs_f64() * 1000.0);
    }

    #[test]
    fn track_observation_weight_defaults_neutral_and_clamps() {
        let neutral = TrackObservation::new(0, 1, 0.2, 0.3);
        assert_eq!(neutral.weight, 1.0);
        assert_eq!(TrackObservation::with_weight(0, 1, 0.2, 0.3, -2.0).weight, 0.0);
        assert_eq!(TrackObservation::with_weight(0, 1, 0.2, 0.3, 4.0).weight, 1.0);
        assert_eq!(TrackObservation::with_weight(0, 1, 0.2, 0.3, f32::NAN).weight, 1.0);
    }

    #[test]
    fn low_weight_corruption_has_less_influence_on_pose() {
        let (intrinsics, truth, points) = synthetic_camera();
        let clean: Vec<WorldPointObservation> = points
            .iter()
            .take(7)
            .map(|p| {
                let uv = truth.project(&intrinsics, *p).unwrap();
                WorldPointObservation::new(*p, uv[0], uv[1])
            })
            .collect();
        let mut heavy = clean.clone();
        heavy[0].x += 0.35;
        heavy[0].weight = 1.0;
        let mut light = clean;
        light[0].x += 0.35;
        light[0].weight = 0.001;

        let options = RobustOptions {
            threshold_px: 1000.0,
            iterations: 1,
            min_inliers: 6,
            sample_iterations: 40,
        };
        let heavy_pose = solve_object_pose(&intrinsics, &heavy, &options, None)
            .expect("weighted pose")
            .pose;
        let light_pose = solve_object_pose(&intrinsics, &light, &options, None)
            .expect("lightly weighted pose")
            .pose;
        let heavy_error = (heavy_pose.translation - truth.translation).length();
        let light_error = (light_pose.translation - truth.translation).length();
        assert!(
            light_error < heavy_error,
            "low weight should protect the pose: {light_error} vs {heavy_error}"
        );
    }

    #[test]
    fn zero_weight_corruption_does_not_enter_refinement() {
        let (intrinsics, truth, points) = synthetic_camera();
        let clean: Vec<WorldPointObservation> = points
            .iter()
            .take(8)
            .map(|p| {
                let uv = truth.project(&intrinsics, *p).unwrap();
                WorldPointObservation::new(*p, uv[0], uv[1])
            })
            .collect();
        let mut heavy = clean.clone();
        heavy[0].x += 0.45;
        heavy[0].weight = 0.0;
        let mut ignored = clean;
        ignored[0].x += 0.45;
        ignored[0].weight = 1.0;

        let options = RobustOptions {
            threshold_px: 1000.0,
            iterations: 1,
            min_inliers: 6,
            sample_iterations: 40,
        };
        let heavy_pose = solve_object_pose(&intrinsics, &heavy, &options, None)
            .expect("zero-weight pose")
            .pose;
        let full_pose = solve_object_pose(&intrinsics, &ignored, &options, None)
            .expect("full-weight pose")
            .pose;
        let heavy_error = (heavy_pose.translation - truth.translation).length();
        let full_error = (full_pose.translation - truth.translation).length();
        assert!(
            heavy_error + 1e-6 < full_error,
            "zero weight should exclude corruption: {heavy_error} vs {full_error}"
        );
    }

    #[test]
    fn weighted_triangulation_favours_high_confidence_views() {
        let (intrinsics, _, points) = synthetic_camera();
        let truth = points[0];
        let a = CameraPose::identity();
        let b = CameraPose::new(Vec3::new(1.0, 0.2, -1.2), Vec3::new(0.0, 6.0, 0.0));
        let c = CameraPose::new(Vec3::new(-0.8, 0.1, -1.0), Vec3::new(0.0, -5.0, 0.0));
        let ua = a.project(&intrinsics, truth).unwrap();
        let ub = b.project(&intrinsics, truth).unwrap();
        let mut bad = c.project(&intrinsics, truth).unwrap();
        bad[0] += 0.06;
        bad[1] -= 0.04;

        let weighted = triangulate_weighted(
            &[(a, ua, 1.0), (b, ub, 1.0), (c, bad, 0.001)],
            &intrinsics,
        )
        .expect("weighted point");
        let neutral = triangulate_weighted(
            &[(a, ua, 1.0), (b, ub, 1.0), (c, bad, 1.0)],
            &intrinsics,
        )
        .expect("neutral point");
        let weighted_error = (weighted - truth).length();
        let neutral_error = (neutral - truth).length();
        assert!(
            weighted_error + 1e-4 < neutral_error,
            "low-weight bad view should matter less: {weighted_error} vs {neutral_error}"
        );
        assert!(weighted_error < 0.05, "weighted point {weighted:?} vs truth {truth:?}");
    }

    #[test]
    fn focal_length_is_estimated_from_surveyed_tracks() {
        let truth = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        let world: Vec<Vec3> = (0..12)
            .map(|i| {
                Vec3::new(
                    (i % 4) as f32 * 1.4 - 2.1,
                    (i / 4) as f32 * 1.6 - 1.6,
                    -14.0 - (i % 3) as f32 * 2.0,
                )
            })
            .collect();
        let poses: Vec<CameraPose> = (0..5)
            .map(|f| {
                CameraPose::new(
                    Vec3::new(f as f32 * 1.2, 0.2 * f as f32, -0.4 * f as f32),
                    Vec3::new(0.0, f as f32 * 4.0, 0.0),
                )
            })
            .collect();
        let mut observations = Vec::new();
        let mut survey = Vec::new();
        for (frame, pose) in poses.iter().enumerate() {
            for (track, point) in world.iter().enumerate() {
                let uv = pose.project(&truth, *point).unwrap();
                observations.push(TrackObservation::new(frame, track, uv[0], uv[1]));
                if track < 8 {
                    survey.push(SurveyObservation::new(frame, *point, uv[0], uv[1]));
                }
            }
        }
        // The Camera Info seed is wrong on purpose: the solver must find the
        // lens from the surveyed geometry, not from the starting value.
        let settings = TrackSolverSettings {
            intrinsics: CameraIntrinsics::new(1920.0, 1080.0, 35.0, 36.0),
            refinement_iterations: 8,
            min_shared_tracks: 10,
            survey,
            ..TrackSolverSettings::default()
        };
        let seed = solve_camera_tracks(&observations, poses.len(), &settings).expect("seed solve");
        let (focal, _) = estimate_focal_length(&seed, &settings).expect("focal estimate");
        assert!((focal - 50.0).abs() < 6.0, "focal {focal}");
        let mut refined = settings.clone();
        refined.intrinsics.focal_mm = focal;
        let final_solution =
            solve_camera_tracks(&observations, poses.len(), &refined).expect("refined solve");
        assert!(final_solution.rms_error_px < 1.0, "rms {}", final_solution.rms_error_px);
        assert!(final_solution.poses.iter().all(|p| p.is_some()));
    }

    #[test]
    fn pure_rotation_reports_degenerate_geometry() {
        let intrinsics = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        let mut observations = Vec::new();
        let poses = [
            CameraPose::identity(),
            CameraPose::new(Vec3::ZERO, Vec3::new(0.0, 0.0, 12.0)),
        ];
        for (frame, pose) in poses.iter().enumerate() {
            for i in 0..12 {
                let world = Vec3::new(
                    (i % 4) as f32 * 1.4 - 2.1,
                    (i / 4) as f32 * 1.6 - 1.6,
                    -14.0 - (i % 3) as f32 * 1.2,
                );
                let uv = pose.project(&intrinsics, world).unwrap();
                observations.push(TrackObservation::new(frame, i, uv[0], uv[1]));
            }
        }
        let settings = TrackSolverSettings {
            intrinsics,
            min_shared_tracks: 8,
            ..TrackSolverSettings::default()
        };
        let solved = solve_camera_tracks(&observations, 2, &settings)
            .expect("the pure solver still returns its diagnostics");
        assert!(
            solved.diagnostics.degenerate.is_some(),
            "same-centre rotation has no triangulable depth"
        );
    }

    #[test]
    fn solve_rejects_too_few_tracks() {
        let observations = vec![
            TrackObservation::new(0, 0, 0.4, 0.4),
            TrackObservation::new(1, 0, 0.5, 0.5),
        ];
        assert!(solve_camera_tracks(&observations, 2, &TrackSolverSettings::default()).is_none());
    }

    #[test]
    fn pinhole_lens_is_an_exact_identity_transform() {
        let intrinsics = CameraIntrinsics::default();
        assert!(intrinsics.is_pinhole());
        for [x, y] in [[0.0, 0.0], [0.123, 0.456], [0.999, 0.001]] {
            assert_eq!(intrinsics.distort(x, y), [x, y]);
            assert_eq!(intrinsics.undistort(x, y), [x, y]);
        }
    }

    #[test]
    fn radial_and_tangential_distortion_round_trip() {
        let intrinsics = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0).with_distortion(
            [-0.12, 0.03, 0.0],
            [0.002, -0.001],
            [0.5, 0.5],
        );
        assert!(!intrinsics.is_pinhole());
        for [x, y] in [[0.08, 0.12], [0.92, 0.18], [0.82, 0.88]] {
            let [dx, dy] = intrinsics.distort(x, y);
            assert!((dx - x).abs() > 1e-4 || (dy - y).abs() > 1e-4, "no distortion at {x},{y}");
            let [back_x, back_y] = intrinsics.undistort(dx, dy);
            assert!((back_x - x) * 1920.0 < 0.05, "x {x} -> {dx} -> {back_x}");
            assert!((back_y - y) * 1080.0 < 0.05, "y {y} -> {dy} -> {back_y}");
        }
    }

    #[test]
    fn distorted_tracks_and_survey_recover_the_same_pose() {
        let pinhole = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        let lens = pinhole.with_distortion(
            [-0.12, 0.03, 0.0],
            [0.002, -0.001],
            [0.5, 0.5],
        );
        let mut points = Vec::new();
        for i in 0..14 {
            let a = i as f32 * 0.83;
            points.push(Vec3::new(
                (i % 5) as f32 * 1.7 - 3.4 + a.sin() * 0.3,
                (i / 5) as f32 * 1.9 - 1.9 + a.cos() * 0.2,
                -14.0 - (i % 3) as f32 * 1.6,
            ));
        }
        let truths = [
            CameraPose::new(Vec3::new(0.6, 0.4, 2.0), Vec3::new(3.0, -6.0, 2.0)),
            CameraPose::new(Vec3::new(1.0, 0.2, 1.7), Vec3::new(3.0, -3.0, 2.0)),
        ];
        let mut observations = Vec::new();
        let mut survey = Vec::new();
        for (frame, pose) in truths.iter().enumerate() {
            for (track, world) in points.iter().enumerate() {
                let ideal = pose.project(&pinhole, *world).unwrap();
                let [x, y] = lens.distort(ideal[0], ideal[1]);
                observations.push(TrackObservation::new(frame, track, x, y));
                if track < 8 {
                    survey.push(SurveyObservation::new(frame, *world, x, y));
                }
            }
        }
        let settings = TrackSolverSettings {
            intrinsics: lens,
            refinement_iterations: 8,
            min_shared_tracks: 10,
            survey,
            ..TrackSolverSettings::default()
        };
        let solved = solve_camera_tracks(&observations, truths.len(), &settings)
            .expect("distorted observations must solve with the lens model");
        assert!(solved.diagnostics.survey_anchored);
        assert!(solved.diagnostics.degenerate.is_none());
        for (frame, truth) in truths.iter().enumerate() {
            let got = solved.poses[frame].expect("every surveyed frame must solve");
            assert!(close3(got.translation, truth.translation, 0.08), "frame {frame}");
            let a = euler_zxy_to_rotation(got.rotation);
            let b = euler_zxy_to_rotation(truth.rotation);
            for r in 0..3 {
                for c in 0..3 {
                    assert!(close(a[r][c], b[r][c], 0.02), "frame {frame} rotation");
                }
            }
        }
        assert!(solved.rms_error_px < 1.5, "rms {}", solved.rms_error_px);
    }
}
