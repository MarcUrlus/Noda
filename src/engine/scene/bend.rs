//! Blender-style Bend for plane cards.
//!
//! A `Card3D` already carries a subdivided control mesh. Bend rotates each
//! vertex around a cylinder whose axis lies in the card plane: X bends the
//! vertical direction into Z, Y bends the horizontal direction into Z. The
//! cylinder radius comes from the card's world-space size along the bent
//! direction and the signed angle, which is the same relationship Blender's
//! Simple Deform uses: `radius = size / angle`.
//!
//! deformation happens in card-local space, before the node's translate,
//! rotate and size matrix. That keeps the knobs intuitive: moving or rotating
//! a bent card still moves or rotates the whole bent surface, and a parent
//! `Transform3D` still wraps it like any other object.

use super::math::Vec3;

/// The in-plane axis around which the card is bent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BendAxis {
    /// Bend around local X: the card's Y direction curves into Z.
    X,
    /// Bend around local Y: the card's X direction curves into Z.
    Y,
}

impl BendAxis {
    pub const OPTIONS: &'static [&'static str] = &["X", "Y"];

    pub fn from_index(index: usize) -> Self {
        if index == 1 { BendAxis::Y } else { BendAxis::X }
    }

    pub fn index(self) -> usize {
        match self {
            BendAxis::X => 0,
            BendAxis::Y => 1,
        }
    }

    pub fn label(self) -> &'static str {
        Self::OPTIONS[self.index()]
    }
}

/// The signed Bend settings of one card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    /// Signed angle in degrees. Zero leaves the mesh flat.
    pub angle: f32,
    pub axis: BendAxis,
    /// Cylinder origin along the bent direction, in Blender-style `-1..1`
    /// coordinates where 0 is the card centre and +/-1 are its edges.
    pub origin: f32,
    /// World-space size of the card along the bent axis. This is what turns a
    /// local unit offset into a real cylinder arc length.
    pub span: f32,
}

impl Bend {
    /// A flat card. This is the default for every card, including 3D Text.
    pub const OFF: Bend = Bend {
        angle: 0.0,
        axis: BendAxis::X,
        origin: 0.0,
        span: 1.0,
    };

    /// Build Bend settings from the node knobs and the card's local size.
    pub fn new(angle: f32, axis: BendAxis, origin: f32, span: f32) -> Bend {
        Bend {
            angle,
            axis,
            origin: origin.clamp(-1.0, 1.0),
            span: span.max(1e-6),
        }
    }

    pub fn is_active(self) -> bool {
        self.angle.abs() > 1e-4 && self.span.is_finite() && self.span > 0.0
    }

    /// Deform one point on the unit card. UVs are never touched, so the image
    /// follows the surface as it bends.
    pub fn deform(self, p: Vec3) -> Vec3 {
        if !self.is_active() {
            return p;
        }
        let theta = self.angle.to_radians();
        if theta.abs() < 1e-6 {
            return p;
        }
        let radius = self.span / theta;
        let centre = self.origin.clamp(-1.0, 1.0) * 0.5;
        match self.axis {
            BendAxis::X => {
                let d = p.y - centre;
                let a = d * theta;
                Vec3::new(p.x, centre + a.sin() / theta, radius * (1.0 - a.cos()))
            }
            BendAxis::Y => {
                let d = p.x - centre;
                let a = d * theta;
                Vec3::new(centre + a.sin() / theta, p.y, radius * (1.0 - a.cos()))
            }
        }
    }

    /// The deformed control mesh, row-major: index `j * (nx + 1) + i`.
    /// This is the single source of truth for the raster fill, the viewport
    /// wireframe and viewport picking.
    pub fn grid(self, subdiv_x: usize, subdiv_y: usize) -> Vec<Vec3> {
        let nx = subdiv_x.clamp(1, 128);
        let ny = subdiv_y.clamp(1, 128);
        let mut out = Vec::with_capacity((nx + 1) * (ny + 1));
        for j in 0..=ny {
            let v = j as f32 / ny as f32 - 0.5;
            for i in 0..=nx {
                let u = i as f32 / nx as f32 - 0.5;
                out.push(self.deform(Vec3::new(u, v, 0.0)));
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

    #[test]
    fn zero_angle_leaves_the_card_flat() {
        let bend = Bend::new(0.0, BendAxis::X, 0.0, 2.0);
        let p = Vec3::new(0.25, 0.5, 0.0);
        assert_eq!(bend.deform(p), p);
        assert!(!bend.is_active());
    }

    #[test]
    fn bending_x_curves_y_into_z() {
        let bend = Bend::new(90.0, BendAxis::X, 0.0, 2.0);
        let centre = bend.deform(Vec3::new(0.2, 0.0, 0.0));
        assert!(close(centre.z, 0.0, 1e-5));
        let edge = bend.deform(Vec3::new(0.2, 0.5, 0.0));
        assert!(edge.z > 0.0, "positive angle should push the top edge forward");
        assert!(edge.y < 0.5, "the arc's chord should be shorter than the flat edge");
        let bottom = bend.deform(Vec3::new(0.2, -0.5, 0.0));
        assert!(close(bottom.z, edge.z, 1e-5), "bend should be symmetric about the centre");
    }

    #[test]
    fn negative_angle_bends_the_other_way() {
        let positive = Bend::new(60.0, BendAxis::Y, 0.0, 3.0);
        let negative = Bend::new(-60.0, BendAxis::Y, 0.0, 3.0);
        let a = positive.deform(Vec3::new(0.5, 0.0, 0.0));
        let b = negative.deform(Vec3::new(0.5, 0.0, 0.0));
        assert!(a.z > 0.0 && b.z < 0.0, "{a:?} {b:?}");
        assert!(close(a.x, b.x, 1e-5));
    }

    #[test]
    fn origin_moves_the_fulcrum() {
        let bend = Bend::new(90.0, BendAxis::X, 1.0, 2.0);
        let fulcrum = bend.deform(Vec3::new(0.0, 0.5, 0.0));
        assert!(close(fulcrum.y, 0.5, 1e-5), "{fulcrum:?}");
        assert!(close(fulcrum.z, 0.0, 1e-5), "{fulcrum:?}");
    }

    #[test]
    fn grid_has_the_requested_control_vertices() {
        let bend = Bend::new(45.0, BendAxis::X, 0.0, 2.0);
        let grid = bend.grid(10, 10);
        assert_eq!(grid.len(), 11 * 11);
        assert!(grid.iter().all(|p| p.is_finite()));
        assert!(grid.iter().any(|p| p.z.abs() > 1e-4));
    }
}
