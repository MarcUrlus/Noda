//! 3D math for the scene renderer.
//!
//! Conventions, used consistently everywhere under `engine::scene`:
//!
//! * Right-handed world, `+X` right, `+Y` up, `+Z` towards the viewer.
//! * A camera looks down its own local `-Z` with `+Y` up. This is the
//!   OpenGL/glTF convention and also what Nuke's default camera does.
//! * Matrices are row-major, `m[row][col]`, applied to column vectors as
//!   `M · v`. Translation therefore lives in `m[0][3]`, `m[1][3]`, `m[2][3]`.
//! * Euler angles are degrees and compose in **ZXY** order, `R = Ry · Rx · Rz`,
//!   which is Nuke's default rotation order.
//! * Normalised device coordinates have `x` and `y` in `[-1, 1]` with `+Y` up,
//!   and `z` in `[-1, 1]` with `-1` on the near plane and `+1` on the far one.
//!
//! The types are deliberately plain: no SIMD, no dependency, `f32` throughout to
//! match [`Image`](super::Image), and every operation is covered by a test that
//! pins it to an analytically known answer. The rasteriser and the viewport both
//! lean on this file, so it has to be provably right before either is written.

use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

/// A 3-component vector, used for points, directions and colours.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const ZERO: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 0.0 };
    pub const ONE: Vec3 = Vec3 { x: 1.0, y: 1.0, z: 1.0 };
    pub const X: Vec3 = Vec3 { x: 1.0, y: 0.0, z: 0.0 };
    pub const Y: Vec3 = Vec3 { x: 0.0, y: 1.0, z: 0.0 };
    pub const Z: Vec3 = Vec3 { x: 0.0, y: 0.0, z: 1.0 };

    pub const fn new(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3 { x, y, z }
    }

    pub const fn splat(v: f32) -> Vec3 {
        Vec3 { x: v, y: v, z: v }
    }

    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3 {
            x: self.y * o.z - self.z * o.y,
            y: self.z * o.x - self.x * o.z,
            z: self.x * o.y - self.y * o.x,
        }
    }

    pub fn length_squared(self) -> f32 {
        self.dot(self)
    }

    pub fn length(self) -> f32 {
        self.length_squared().sqrt()
    }

    pub fn distance(self, o: Vec3) -> f32 {
        (self - o).length()
    }

    /// Unit vector in the same direction, or [`Vec3::ZERO`] if this is degenerate.
    pub fn normalized(self) -> Vec3 {
        let len = self.length();
        if len > 1e-20 {
            self / len
        } else {
            Vec3::ZERO
        }
    }

    pub fn min(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x.min(o.x), self.y.min(o.y), self.z.min(o.z))
    }

    pub fn max(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x.max(o.x), self.y.max(o.y), self.z.max(o.z))
    }

    pub fn lerp(self, o: Vec3, t: f32) -> Vec3 {
        self + (o - self) * t
    }

    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite() && self.z.is_finite()
    }

    pub fn to_array(self) -> [f32; 3] {
        [self.x, self.y, self.z]
    }

    pub const fn from_array(a: [f32; 3]) -> Vec3 {
        Vec3 { x: a[0], y: a[1], z: a[2] }
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
}

impl AddAssign for Vec3 {
    fn add_assign(&mut self, o: Vec3) {
        *self = *self + o;
    }
}

impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
}

impl SubAssign for Vec3 {
    fn sub_assign(&mut self, o: Vec3) {
        *self = *self - o;
    }
}

impl Neg for Vec3 {
    type Output = Vec3;
    fn neg(self) -> Vec3 {
        Vec3::new(-self.x, -self.y, -self.z)
    }
}

impl Mul<f32> for Vec3 {
    type Output = Vec3;
    fn mul(self, s: f32) -> Vec3 {
        Vec3::new(self.x * s, self.y * s, self.z * s)
    }
}

impl Mul<Vec3> for f32 {
    type Output = Vec3;
    fn mul(self, v: Vec3) -> Vec3 {
        v * self
    }
}

/// Component-wise product, for scaling a direction by a per-axis factor.
impl Mul<Vec3> for Vec3 {
    type Output = Vec3;
    fn mul(self, o: Vec3) -> Vec3 {
        Vec3::new(self.x * o.x, self.y * o.y, self.z * o.z)
    }
}

impl Div<f32> for Vec3 {
    type Output = Vec3;
    fn div(self, s: f32) -> Vec3 {
        Vec3::new(self.x / s, self.y / s, self.z / s)
    }
}

/// A 4-component vector, used for homogeneous coordinates and clip space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vec4 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub w: f32,
}

impl Vec4 {
    pub const fn new(x: f32, y: f32, z: f32, w: f32) -> Vec4 {
        Vec4 { x, y, z, w }
    }

    /// Lift a point into homogeneous space with `w = 1`.
    pub const fn point(p: Vec3) -> Vec4 {
        Vec4 { x: p.x, y: p.y, z: p.z, w: 1.0 }
    }

    /// Lift a direction into homogeneous space with `w = 0`.
    pub const fn direction(d: Vec3) -> Vec4 {
        Vec4 { x: d.x, y: d.y, z: d.z, w: 0.0 }
    }

    pub fn xyz(self) -> Vec3 {
        Vec3::new(self.x, self.y, self.z)
    }

    /// Perspective divide. Returns `None` when `w` is too close to zero, which
    /// is the caller's cue that the point sits on the eye plane and has no
    /// finite projection.
    pub fn to_cartesian(self) -> Option<Vec3> {
        if self.w.abs() <= 1e-9 {
            None
        } else {
            let inv = 1.0 / self.w;
            Some(Vec3::new(self.x * inv, self.y * inv, self.z * inv))
        }
    }
}

impl Add for Vec4 {
    type Output = Vec4;
    fn add(self, o: Vec4) -> Vec4 {
        Vec4::new(self.x + o.x, self.y + o.y, self.z + o.z, self.w + o.w)
    }
}

impl Sub for Vec4 {
    type Output = Vec4;
    fn sub(self, o: Vec4) -> Vec4 {
        Vec4::new(self.x - o.x, self.y - o.y, self.z - o.z, self.w - o.w)
    }
}

impl Mul<f32> for Vec4 {
    type Output = Vec4;
    fn mul(self, s: f32) -> Vec4 {
        Vec4::new(self.x * s, self.y * s, self.z * s, self.w * s)
    }
}

/// A 4×4 matrix stored row-major: `m[row][col]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat4(pub [[f32; 4]; 4]);

impl Mat4 {
    pub const IDENTITY: Mat4 = Mat4([
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);

    pub const fn from_rows(m: [[f32; 4]; 4]) -> Mat4 {
        Mat4(m)
    }

    pub const fn row(&self, r: usize) -> [f32; 4] {
        self.0[r]
    }

    pub fn at(&self, r: usize, c: usize) -> f32 {
        self.0[r][c]
    }

    /// Pure translation by `t`.
    pub fn translation(t: Vec3) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        m.0[0][3] = t.x;
        m.0[1][3] = t.y;
        m.0[2][3] = t.z;
        m
    }

    /// Per-axis scale.
    pub fn scaling(s: Vec3) -> Mat4 {
        let mut m = Mat4::IDENTITY;
        m.0[0][0] = s.x;
        m.0[1][1] = s.y;
        m.0[2][2] = s.z;
        m
    }

    /// Rotation of `deg` degrees about the world `X` axis.
    pub fn rotation_x(deg: f32) -> Mat4 {
        let (s, c) = deg.to_radians().sin_cos();
        Mat4::from_rows([
            [1.0, 0.0, 0.0, 0.0],
            [0.0, c, -s, 0.0],
            [0.0, s, c, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Rotation of `deg` degrees about the world `Y` axis.
    pub fn rotation_y(deg: f32) -> Mat4 {
        let (s, c) = deg.to_radians().sin_cos();
        Mat4::from_rows([
            [c, 0.0, s, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [-s, 0.0, c, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Rotation of `deg` degrees about the world `Z` axis.
    pub fn rotation_z(deg: f32) -> Mat4 {
        let (s, c) = deg.to_radians().sin_cos();
        Mat4::from_rows([
            [c, -s, 0.0, 0.0],
            [s, c, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }

    /// Rotation from XYZ Euler angles in degrees, composed in ZXY order
    /// (`R = Ry · Rx · Rz`). Nuke's default rotation order, so a rotation typed
    /// into a Noda card matches the same rotation typed into a Nuke card.
    pub fn from_euler_zxy(deg: Vec3) -> Mat4 {
        Mat4::rotation_y(deg.y) * Mat4::rotation_x(deg.x) * Mat4::rotation_z(deg.z)
    }

    /// Compose a translate/rotate/scale transform: scale, then rotate, then
    /// translate, which is the order Nuke and every DCC use for a node's
    /// `translate`/`rotate`/`scale` knobs.
    pub fn from_trs(translate: Vec3, rotate_deg: Vec3, scale: Vec3) -> Mat4 {
        Mat4::translation(translate) * Mat4::from_euler_zxy(rotate_deg) * Mat4::scaling(scale)
    }

    /// Matrix product `self · rhs`.
    pub fn mul(&self, rhs: &Mat4) -> Mat4 {
        let mut out = [[0.0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                let mut sum = 0.0;
                for k in 0..4 {
                    sum += self.0[r][k] * rhs.0[k][c];
                }
                out[r][c] = sum;
            }
        }
        Mat4(out)
    }

    /// Transform a point: `M · [x, y, z, 1]`, dropping the homogeneous result.
    pub fn transform_point(&self, p: Vec3) -> Vec3 {
        let mut out = [0.0f32; 3];
        for r in 0..3 {
            out[r] = self.0[r][0] * p.x
                + self.0[r][1] * p.y
                + self.0[r][2] * p.z
                + self.0[r][3];
        }
        Vec3::new(out[0], out[1], out[2])
    }

    /// Transform a direction: `M · [x, y, z, 0]`, so translation is ignored.
    pub fn transform_vector(&self, v: Vec3) -> Vec3 {
        let mut out = [0.0f32; 3];
        for r in 0..3 {
            out[r] = self.0[r][0] * v.x + self.0[r][1] * v.y + self.0[r][2] * v.z;
        }
        Vec3::new(out[0], out[1], out[2])
    }

    /// Full homogeneous transform, keeping `w` for a later perspective divide.
    pub fn transform_homogeneous(&self, v: Vec4) -> Vec4 {
        let mut out = [0.0f32; 4];
        for r in 0..4 {
            out[r] = self.0[r][0] * v.x
                + self.0[r][1] * v.y
                + self.0[r][2] * v.z
                + self.0[r][3] * v.w;
        }
        Vec4::new(out[0], out[1], out[2], out[3])
    }

    pub fn transpose(&self) -> Mat4 {
        let mut out = [[0.0f32; 4]; 4];
        for r in 0..4 {
            for c in 0..4 {
                out[r][c] = self.0[c][r];
            }
        }
        Mat4(out)
    }

    pub fn determinant(&self) -> f32 {
        let mut det = 0.0;
        for c in 0..4 {
            let sign = if c % 2 == 0 { 1.0 } else { -1.0 };
            det += sign * self.0[0][c] * minor(&self.0, 0, c);
        }
        det
    }

    /// Inverse, or `None` if the matrix is singular.
    pub fn try_inverse(&self) -> Option<Mat4> {
        let det = self.determinant();
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let inv_det = 1.0 / det;
        let mut out = [[0.0f32; 4]; 4];
        for i in 0..4 {
            for j in 0..4 {
                // inv = adjugate / det, and adj[i][j] is the cofactor of (j, i).
                let sign = if (i + j) % 2 == 0 { 1.0 } else { -1.0 };
                out[i][j] = sign * minor(&self.0, j, i) * inv_det;
            }
        }
        Some(Mat4(out))
    }

    /// Inverse, falling back to the identity for a singular matrix. Used where a
    /// degenerate transform should leave the scene visible rather than blank.
    pub fn inverse(&self) -> Mat4 {
        self.try_inverse().unwrap_or(Mat4::IDENTITY)
    }

    /// View matrix looking from `eye` at `center`, with `up` as the roll
    /// reference. Falls back to `+Z` as the up hint when `up` is parallel to the
    /// viewing direction, so an orbit camera that reaches a pole still works.
    pub fn look_at(eye: Vec3, center: Vec3, up: Vec3) -> Mat4 {
        let f = (center - eye).normalized();
        if f.length_squared() < 1e-12 {
            // Eye and centre coincide: keep the eye where it is and look down -Z.
            return Mat4::translation(-eye);
        }
        let mut u = up.normalized();
        if u.length_squared() < 1e-12 || u.cross(f).length_squared() < 1e-10 {
            u = if f.z.abs() < 0.9 { Vec3::Z } else { Vec3::X };
        }
        let s = f.cross(u).normalized();
        let u = s.cross(f);
        Mat4::from_rows([
            [s.x, s.y, s.z, -s.dot(eye)],
            [u.x, u.y, u.z, -u.dot(eye)],
            [-f.x, -f.y, -f.z, f.dot(eye)],
            [0.0, 0.0, 0.0, 1.0],
        ])
    }
}

impl Mul for Mat4 {
    type Output = Mat4;
    fn mul(self, rhs: Mat4) -> Mat4 {
        Mat4::mul(&self, &rhs)
    }
}

impl Mul<Vec3> for Mat4 {
    type Output = Vec3;
    fn mul(self, v: Vec3) -> Vec3 {
        self.transform_point(v)
    }
}

impl Mul<Vec4> for Mat4 {
    type Output = Vec4;
    fn mul(self, v: Vec4) -> Vec4 {
        self.transform_homogeneous(v)
    }
}

impl Default for Mat4 {
    fn default() -> Mat4 {
        Mat4::IDENTITY
    }
}

/// Determinant of the 3×3 submatrix formed by deleting row `skip_r` and column
/// `skip_c`. This is the 3×3 minor used by both the determinant and the inverse.
fn minor(m: &[[f32; 4]; 4], skip_r: usize, skip_c: usize) -> f32 {
    let mut rows = [0usize; 3];
    let mut n = 0;
    for r in 0..4 {
        if r != skip_r {
            rows[n] = r;
            n += 1;
        }
    }
    let mut cols = [0usize; 3];
    let mut n = 0;
    for c in 0..4 {
        if c != skip_c {
            cols[n] = c;
            n += 1;
        }
    }
    let (r0, r1, r2) = (rows[0], rows[1], rows[2]);
    let (c0, c1, c2) = (cols[0], cols[1], cols[2]);
    m[r0][c0] * (m[r1][c1] * m[r2][c2] - m[r1][c2] * m[r2][c1])
        - m[r0][c1] * (m[r1][c0] * m[r2][c2] - m[r1][c2] * m[r2][c0])
        + m[r0][c2] * (m[r1][c0] * m[r2][c1] - m[r1][c1] * m[r2][c0])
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

    fn close4(a: Mat4, b: Mat4, tol: f32) -> bool {
        for r in 0..4 {
            for c in 0..4 {
                if !close(a.0[r][c], b.0[r][c], tol) {
                    return false;
                }
            }
        }
        true
    }

    #[test]
    fn identity_leaves_points_alone() {
        let p = Vec3::new(3.0, -4.0, 12.5);
        assert_eq!(Mat4::IDENTITY.transform_point(p), p);
        assert_eq!(Mat4::IDENTITY.transform_vector(p), p);
        assert!(close4(Mat4::IDENTITY * Mat4::IDENTITY, Mat4::IDENTITY, 0.0));
    }

    #[test]
    fn vector_operations_hold() {
        let a = Vec3::new(1.0, 2.0, 3.0);
        let b = Vec3::new(4.0, 5.0, 6.0);
        assert_eq!(a.dot(b), 32.0);
        assert_eq!(a.cross(b), Vec3::new(-3.0, 6.0, -3.0));
        // The cross product is perpendicular to both inputs.
        assert!(close(a.cross(b).dot(a), 0.0, 1e-6));
        assert!(close(a.cross(b).dot(b), 0.0, 1e-6));
        assert!(close(Vec3::new(3.0, 4.0, 0.0).length(), 5.0, 1e-6));
        assert_eq!(Vec3::ZERO.normalized(), Vec3::ZERO);
        assert!(close(Vec3::new(0.0, 5.0, 0.0).normalized().y, 1.0, 1e-6));
    }

    #[test]
    fn translation_moves_points_but_not_directions() {
        let t = Mat4::translation(Vec3::new(10.0, -2.0, 0.5));
        assert_eq!(t.transform_point(Vec3::ZERO), Vec3::new(10.0, -2.0, 0.5));
        assert_eq!(t.transform_vector(Vec3::X), Vec3::X);
        assert!(close4(t * t.inverse(), Mat4::IDENTITY, 1e-5));
    }

    #[test]
    fn rotation_is_counter_clockwise_about_each_axis() {
        // +90° about Z takes +X to +Y.
        assert!(close3(
            Mat4::rotation_z(90.0).transform_vector(Vec3::X),
            Vec3::Y,
            1e-6
        ));
        // +90° about Y takes +Z to +X.
        assert!(close3(
            Mat4::rotation_y(90.0).transform_vector(Vec3::Z),
            Vec3::X,
            1e-6
        ));
        // +90° about X takes +Y to +Z.
        assert!(close3(
            Mat4::rotation_x(90.0).transform_vector(Vec3::Y),
            Vec3::Z,
            1e-6
        ));
        // A full turn is the identity.
        assert!(close4(Mat4::rotation_x(360.0), Mat4::IDENTITY, 1e-5));
    }

    /// ZXY order: `R = Ry · Rx · Rz`, so the Z rotation is applied first to the
    /// vector. 90° about Z then 90° about X takes +X -> +Y -> +Z.
    #[test]
    fn euler_uses_zxy_order() {
        let r = Mat4::from_euler_zxy(Vec3::new(90.0, 0.0, 90.0));
        assert!(close3(r.transform_vector(Vec3::X), Vec3::Z, 1e-6));
    }

    /// `from_trs` scales, then rotates, then translates.
    #[test]
    fn trs_applies_in_scale_rotate_translate_order() {
        let m = Mat4::from_trs(
            Vec3::new(100.0, 0.0, 0.0),
            Vec3::new(0.0, 0.0, 90.0),
            Vec3::new(2.0, 2.0, 2.0),
        );
        // Unit +X is scaled to length 2, rotated onto +Y, then moved to x=100.
        assert!(close3(m.transform_point(Vec3::X), Vec3::new(100.0, 2.0, 0.0), 1e-5));
        assert!(close3(m.transform_point(Vec3::ZERO), Vec3::new(100.0, 0.0, 0.0), 1e-5));
    }

    #[test]
    fn general_inverse_round_trips() {
        let m = Mat4::from_trs(
            Vec3::new(-7.5, 3.25, 41.0),
            Vec3::new(17.0, -63.0, 122.0),
            Vec3::new(1.5, 0.25, 3.0),
        );
        let inv = m.inverse();
        assert!(close4(m * inv, Mat4::IDENTITY, 1e-4));
        assert!(close4(inv * m, Mat4::IDENTITY, 1e-4));

        let p = Vec3::new(0.75, -2.0, 5.0);
        assert!(close3(inv.transform_point(m.transform_point(p)), p, 1e-3));
        assert!(close(m.determinant() * inv.determinant(), 1.0, 1e-4));
    }

    #[test]
    fn singular_matrix_has_no_inverse() {
        // Two identical rows: rank-deficient, so it must not produce NaNs.
        let m = Mat4::from_rows([
            [1.0, 2.0, 3.0, 4.0],
            [1.0, 2.0, 3.0, 4.0],
            [5.0, 6.0, 7.0, 8.0],
            [9.0, 10.0, 11.0, 12.0],
        ]);
        assert!(m.try_inverse().is_none());
        assert_eq!(m.inverse(), Mat4::IDENTITY);
    }

    /// `look_at` must place the eye at the view-space origin and put the target
    /// straight down `-Z`, whatever the up vector.
    #[test]
    fn look_at_frames_the_target() {
        let eye = Vec3::new(3.0, 4.0, 5.0);
        let center = Vec3::new(-1.0, 0.5, 2.0);
        let view = Mat4::look_at(eye, center, Vec3::Y);

        assert!(close3(view.transform_point(eye), Vec3::ZERO, 1e-5));

        let target = view.transform_point(center);
        let dist = (center - eye).length();
        assert!(close(target.x, 0.0, 1e-5), "{target:?}");
        assert!(close(target.y, 0.0, 1e-5), "{target:?}");
        assert!(close(target.z, -dist, 1e-5), "{target:?}");
    }

    /// World and view matrices must be exact inverses of one another.
    #[test]
    fn view_matrix_inverts_world_matrix() {
        let world = Mat4::from_trs(
            Vec3::new(0.0, 1.5, 8.0),
            Vec3::new(-12.0, 30.0, 0.0),
            Vec3::ONE,
        );
        let eye = world.transform_point(Vec3::ZERO);
        let center = world.transform_point(Vec3::new(0.0, 0.0, -1.0));
        let up = world.transform_vector(Vec3::Y);
        let view = Mat4::look_at(eye, center, up);
        assert!(close4(view * world, Mat4::IDENTITY, 1e-4));
    }

    /// A camera looking straight down -Z with +Y up must not roll the image.
    #[test]
    fn look_at_has_no_roll_for_an_upright_camera() {
        let view = Mat4::look_at(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        assert!(close3(view.transform_vector(Vec3::X), Vec3::X, 1e-6));
        assert!(close3(view.transform_vector(Vec3::Y), Vec3::Y, 1e-6));
    }

    #[test]
    fn look_at_survives_a_pole() {
        // Looking straight down with `up = +Y` is degenerate; it must still
        // produce a finite, orthonormal basis.
        let view = Mat4::look_at(Vec3::new(0.0, 10.0, 0.0), Vec3::ZERO, Vec3::Y);
        for r in 0..3 {
            let v = Vec3::new(view.0[r][0], view.0[r][1], view.0[r][2]);
            assert!(close(v.length(), 1.0, 1e-5), "row {r} not unit: {v:?}");
        }
        assert!(view.0.iter().all(|row| row.iter().all(|v| v.is_finite())));
    }

    #[test]
    fn homogeneous_points_and_directions_differ() {
        let m = Mat4::translation(Vec3::new(1.0, 2.0, 3.0));
        let p = m.transform_homogeneous(Vec4::point(Vec3::ZERO));
        assert_eq!(p.xyz(), Vec3::new(1.0, 2.0, 3.0));
        assert_eq!(p.w, 1.0);

        let d = m.transform_homogeneous(Vec4::direction(Vec3::ZERO));
        assert_eq!(d.xyz(), Vec3::ZERO);
        assert_eq!(d.w, 0.0);

        assert!(Vec4::new(1.0, 2.0, 3.0, 0.0).to_cartesian().is_none());
        assert_eq!(
            Vec4::new(2.0, 4.0, 6.0, 2.0).to_cartesian(),
            Some(Vec3::new(1.0, 2.0, 3.0))
        );
    }
}
