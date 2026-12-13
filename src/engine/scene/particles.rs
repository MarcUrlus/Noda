//! Shared billboard geometry helpers for `Particle3D`.
//!
//! Simulation now lives in `particle_system.rs` (CPU) and `particle_gpu.rs`
//! (compute). The older Fyrox/Legacy emitters were removed from Master and
//! preserved on their own branches; nothing in this module replays a scene.

use super::math::{Mat4, Vec3};
use crate::engine::Image;

/// Build a camera-facing quad matrix without spin.
pub fn billboard_world(right: Vec3, up: Vec3, position: Vec3, size: f32) -> Mat4 {
    billboard_world_rotated(right, up, position, size, 0.0)
}

/// Build a camera-facing quad matrix with an in-plane billboard rotation.
pub fn billboard_world_rotated(
    right: Vec3,
    up: Vec3,
    position: Vec3,
    size: f32,
    rotation: f32,
) -> Mat4 {
    let (c, s) = (rotation.cos(), rotation.sin());
    // Rotate from the original axes; deriving `up` from the already rotated
    // `right` would apply the spin twice and shear the billboard.
    let rotated_right = right * c + up * s;
    let rotated_up = up * c - right * s;
    let right = rotated_right;
    let up = rotated_up;
    let normal = Vec3::new(
        right.y * up.z - right.z * up.y,
        right.z * up.x - right.x * up.z,
        right.x * up.y - right.y * up.x,
    );
    Mat4::from_rows([
        [right.x * size, right.y * size, right.z * size, position.x],
        [up.x * size, up.y * size, up.z * size, position.y],
        [normal.x * size, normal.y * size, normal.z * size, position.z],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// Build a camera-facing quad stretched along the particle's screen-space
/// velocity. `blur` is the fraction of a second of travel added to the sprite;
/// zero falls back to an ordinary billboard. The long axis maps to U so an
/// image sprite streaks in the direction of motion.
pub fn motion_blur_world(
    right: Vec3,
    up: Vec3,
    forward: Vec3,
    position: Vec3,
    size: f32,
    rotation: f32,
    velocity: Vec3,
    blur: f32,
) -> Mat4 {
    if blur <= 0.0 || velocity.length_squared() <= 1.0e-8 {
        return billboard_world_rotated(right, up, position, size, rotation);
    }
    let projected = velocity - forward * velocity.dot(forward);
    let along = if projected.length_squared() > 1.0e-8 {
        projected.normalized()
    } else {
        right
    };
    // Perpendicular inside the screen plane: rotate `along` by 90 degrees.
    let across = right * -along.dot(up) + up * along.dot(right);
    let streak = (velocity.length() * blur).clamp(0.0, size * 8.0);
    let mut long_axis = along * (size + streak);
    let mut short_axis = across * size;
    let (c, s) = (rotation.cos(), rotation.sin());
    let spun_long = long_axis * c + short_axis * s;
    let spun_short = short_axis * c - long_axis * s;
    long_axis = spun_long;
    short_axis = spun_short;
    let normal = long_axis.cross(short_axis).normalized();
    Mat4::from_rows([
        [long_axis.x, long_axis.y, long_axis.z, position.x],
        [short_axis.x, short_axis.y, short_axis.z, position.y],
        [normal.x, normal.y, normal.z, position.z],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

/// Build a sprite matrix in the emitter's own plane instead of facing the
/// camera. Kept for shot-specific flat particle sheets.
pub fn sprite_world_emitter(parent: Mat4, position: Vec3, size: f32, rotation: f32) -> Mat4 {
    let right = parent.transform_vector(Vec3::X).normalized();
    let up = parent.transform_vector(Vec3::Y).normalized();
    billboard_world_rotated(right, up, position, size, rotation)
}

/// A small premultiplied-white sprite used by every particle of one shape.
/// Shape indexes match `SHAPE_POINT`, `SHAPE_SPHERE` and `SHAPE_BOX`.
pub fn sprite_image(shape: usize) -> Image {
    const N: usize = 32;
    let mut img = Image::new(N, N);
    for y in 0..N {
        for x in 0..N {
            let u = (x as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / N as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            let a = match shape {
                1 => (0.92 - r).clamp(0.0, 1.0) * 12.0, // hard disc
                2 => {
                    if u.abs() < 0.8 && v.abs() < 0.8 {
                        1.0
                    } else {
                        0.0
                    }
                }
                _ => (-r * r * 4.0).exp(), // soft falloff
            }
            .clamp(0.0, 1.0);
            img.px[y * N + x] = [a, a, a, a];
        }
    }
    img
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn billboard_keeps_quad_size_in_world_units() {
        let world = billboard_world(Vec3::X, Vec3::Y, Vec3::new(1.0, 2.0, 3.0), 2.0);
        let corner = world.transform_point(Vec3::new(0.5, 0.5, 0.0));
        assert!((corner.x - 2.0).abs() < 1e-5);
        assert!((corner.y - 3.0).abs() < 1e-5);
    }

    #[test]
    fn billboard_spin_keeps_the_axes_orthonormal() {
        let world = billboard_world_rotated(
            Vec3::X,
            Vec3::Y,
            Vec3::ZERO,
            1.0,
            std::f32::consts::FRAC_PI_2,
        );
        // A quarter turn maps local X onto world -Y and local Y onto world +X.
        let x = world.transform_vector(Vec3::X);
        let y = world.transform_vector(Vec3::Y);
        assert!((x.x).abs() < 1e-5 && (x.y + 1.0).abs() < 1e-5, "{x:?}");
        assert!((y.x - 1.0).abs() < 1e-5 && (y.y).abs() < 1e-5, "{y:?}");
        assert!((x.length() - 1.0).abs() < 1e-5);
        assert!((y.length() - 1.0).abs() < 1e-5);
        assert!(x.dot(y).abs() < 1e-5, "spin must not shear the billboard");
    }

    #[test]
    fn motion_blur_stretches_only_along_the_velocity() {
        let plain = billboard_world(Vec3::X, Vec3::Y, Vec3::ZERO, 1.0);
        let streak = motion_blur_world(
            Vec3::X,
            Vec3::Y,
            -Vec3::Z,
            Vec3::ZERO,
            1.0,
            0.0,
            Vec3::X * 2.0,
            0.5,
        );
        let plain_u = plain.transform_vector(Vec3::X).length();
        let u = streak.transform_vector(Vec3::X).length();
        let v = streak.transform_vector(Vec3::Y).length();
        assert!((plain_u - 1.0).abs() < 1e-5);
        assert!((u - 2.0).abs() < 1e-5, "U should grow by speed * blur");
        assert!((v - 1.0).abs() < 1e-5, "V must keep the sprite size");
        assert!(streak.transform_vector(Vec3::X).dot(streak.transform_vector(Vec3::Y)).abs() < 1e-5);
    }

    #[test]
    fn sprite_shapes_are_distinct() {
        let point = sprite_image(0);
        let sphere = sprite_image(1);
        assert_ne!(point.px[0], sphere.px[0]);
        assert_eq!(sprite_image(2).px[0][3], 0.0);
    }
}
