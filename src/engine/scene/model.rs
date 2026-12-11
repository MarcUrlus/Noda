//! The interchange type every model importer produces.
//!
//! `gltf`, `obj` and `fbx_model` all end up here: a [`Model`] is a flat list of
//! drawable [`ModelPart`]s, each carrying a mesh, a material and the world
//! transform it sits at when the file is at rest. Keeping one type means the
//! rasteriser, the viewport and the 3D Material override never need to know
//! which format a model came from.
//!
//! Animation is optional and deliberately simple. A file that animates is a
//! hierarchy of nodes, so [`Animation`] keeps that hierarchy as a flat list
//! with parent indices, and evaluates it per frame. Formats that animate nodes
//! (FBX, glTF, Alembic) fill it in; formats that do not leave it `None` and
//! the renderer uses each part's baked `world` matrix.
//!
//! Tracks are **sampled**: keys are stored as authored, and a lookup
//! interpolates linearly between them and holds the first/last value outside
//! the key range. That is what a compositor wants — a scrub to frame 200 of a
//! two-second animation shows the final pose rather than wrapping to zero.
//!
//! A track **replaces** the channels it carries; it is not layered on top of
//! the rest pose. Every format that animates a node stores absolute local
//! values (FBX `Lcl Translation` curves, glTF `translation` samplers, Alembic
//! `.vals` matrices), so a channel that is absent keeps the rest value and a
//! channel that is present overrides it. Composing instead would double-apply
//! the rest transform of any node that was authored away from the origin.

use super::math::{Mat4, Vec3};
use super::material::PbrMaterial;
use super::mesh::Mesh;

/// One triangle mesh and its material, already placed in model space.
#[derive(Clone, Debug)]
pub struct ModelPart {
    pub mesh: Mesh,
    pub material: PbrMaterial,
    /// World transform at rest, i.e. at animation time zero.
    pub world: Mat4,
}

/// A loaded model, flattened into drawable parts.
#[derive(Clone, Debug, Default)]
pub struct Model {
    pub name: String,
    pub parts: Vec<ModelPart>,
    /// Present only for files that carry node animation.
    pub animation: Option<Animation>,
}

impl Model {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Length of the animation in seconds, or zero for a static model.
    pub fn duration(&self) -> f32 {
        self.animation.as_ref().map_or(0.0, |a| a.duration)
    }

    pub fn is_animated(&self) -> bool {
        self.animation.is_some()
    }

    /// Model-local time for a project frame.
    ///
    /// The animation starts at project frame zero. Frames before it hold the
    /// first key, and frames past the last key hold the last one, because the
    /// tracks clamp at their ends.
    pub fn time_for_frame(&self, frame: i32, fps: f32) -> f32 {
        let fps = if fps.is_finite() && fps > 0.0 { fps } else { 24.0 };
        (frame as f32 / fps).max(0.0)
    }

    /// World transform for one part at model-local `time`.
    ///
    /// Falls back to the baked rest matrix when the part is not animated, so
    /// callers can use this unconditionally.
    pub fn part_world(&self, index: usize, time: f32) -> Mat4 {
        if let Some(anim) = &self.animation {
            if let Some(world) = anim.part_world(index, time) {
                return world;
            }
        }
        self.parts
            .get(index)
            .map(|p| p.world)
            .unwrap_or(Mat4::IDENTITY)
    }
}

/// A node of the animated hierarchy.
///
/// `rest` is the node's **local** transform at time zero. Which part it moves
/// is recorded by [`Animation::part_node`], not here, because one node can
/// carry several primitives and therefore several drawable parts.
#[derive(Clone, Debug)]
pub struct AnimNode {
    pub rest: Mat4,
    pub parent: Option<usize>,
    pub track: Option<PartAnim>,
}

/// The evaluated hierarchy of an animated model.
#[derive(Clone, Debug, Default)]
pub struct Animation {
    /// Longest key time across every track, in seconds.
    pub duration: f32,
    pub nodes: Vec<AnimNode>,
    /// Node that owns each entry in [`Model::parts`], in the same order.
    ///
    /// `None` for a part that no node drives, which cannot happen with the
    /// current importers but keeps the lookup total.
    pub part_node: Vec<Option<usize>>,
}

impl Animation {
    /// Local transform of node `index` at `time`.
    pub fn local(&self, index: usize, time: f32) -> Mat4 {
        let Some(node) = self.nodes.get(index) else {
            return Mat4::IDENTITY;
        };
        match &node.track {
            Some(track) if !track.is_empty() => track.local(time, node.rest),
            _ => node.rest,
        }
    }

    /// World transform of node `index` at `time`, walking up the parents.
    ///
    /// Depth is capped so a malformed parent chain cannot hang a render.
    pub fn world(&self, index: usize, time: f32) -> Mat4 {
        let mut world = self.local(index, time);
        let mut at = self.nodes.get(index).and_then(|n| n.parent);
        let mut guard = 0;
        while let Some(parent) = at {
            if guard > 256 {
                break;
            }
            guard += 1;
            world = self.local(parent, time) * world;
            at = self.nodes.get(parent).and_then(|n| n.parent);
        }
        world
    }

    /// World transform for the part drawn from `part_index`.
    ///
    /// `None` when no node drives that part, which makes [`Model::part_world`]
    /// fall back to the baked rest matrix.
    pub fn part_world(&self, part_index: usize, time: f32) -> Option<Mat4> {
        let node = (*self.part_node.get(part_index)?)?;
        Some(self.world(node, time))
    }
}

/// A scalar-over-time curve with linear interpolation between keys.
///
/// Keys are expected to be authored in ascending time order; `sample` walks
/// forward and stops at the first key at or past `t`, so an unsorted file
/// degrades to "hold the previous key" rather than panicking.
#[derive(Clone, Debug, Default)]
pub struct Vec3Track {
    pub times: Vec<f32>,
    pub values: Vec<[f32; 3]>,
}

impl Vec3Track {
    pub fn is_empty(&self) -> bool {
        self.times.is_empty() || self.values.is_empty()
    }

    pub fn sample(&self, t: f32) -> [f32; 3] {
        if self.is_empty() {
            return [0.0, 0.0, 0.0];
        }
        if t <= self.times[0] {
            return self.values[0];
        }
        let last = self.times.len().min(self.values.len()) - 1;
        if t >= self.times[last] {
            return self.values[last];
        }
        for i in 1..=last {
            if t <= self.times[i] {
                let span = self.times[i] - self.times[i - 1];
                if span.abs() < 1.0e-9 {
                    return self.values[i];
                }
                let mix = (t - self.times[i - 1]) / span;
                let (a, b) = (self.values[i - 1], self.values[i]);
                return [
                    a[0] + (b[0] - a[0]) * mix,
                    a[1] + (b[1] - a[1]) * mix,
                    a[2] + (b[2] - a[2]) * mix,
                ];
            }
        }
        self.values[last]
    }
}

/// A rotation curve, in whichever representation its source file uses.
///
/// FBX authors Euler degrees and glTF authors quaternions. Interpolating
/// Euler angles keeps a 360° spin spinning, while quaternion slerp takes the
/// shortest arc and would silently stop at 180°; keeping both avoids picking
/// one wrong answer for the other format.
#[derive(Clone, Debug)]
pub enum RotateTrack {
    /// Euler degrees, composed X then Y then Z.
    Euler(Vec3Track),
    /// `[x, y, z, w]` quaternions, slerped.
    Quat { times: Vec<f32>, values: Vec<[f32; 4]> },
}

impl RotateTrack {
    pub fn is_empty(&self) -> bool {
        match self {
            RotateTrack::Euler(track) => track.is_empty(),
            RotateTrack::Quat { times, values } => times.is_empty() || values.is_empty(),
        }
    }

    /// Rotation matrix at `t`.
    pub fn matrix(&self, t: f32) -> Mat4 {
        match self {
            RotateTrack::Euler(track) => euler_xyz_matrix(track.sample(t)),
            RotateTrack::Quat { times, values } => {
                let q = sample_quat(times, values, t);
                quat_matrix(q)
            }
        }
    }
}

/// A whole-transform curve: one local matrix per key.
///
/// Alembic stores Xform animation as sampled 4×4 matrices rather than as
/// separate translation/rotation/scale curves, and a matrix can carry shear
/// that no TRS triple reproduces, so this track keeps the matrix intact.
#[derive(Clone, Debug, Default)]
pub struct MatrixTrack {
    pub times: Vec<f32>,
    pub values: Vec<Mat4>,
}

impl MatrixTrack {
    pub fn is_empty(&self) -> bool {
        self.times.is_empty() || self.values.is_empty()
    }

    pub fn sample(&self, t: f32) -> Mat4 {
        if self.is_empty() {
            return Mat4::IDENTITY;
        }
        if t <= self.times[0] {
            return self.values[0];
        }
        let last = self.times.len().min(self.values.len()) - 1;
        if t >= self.times[last] {
            return self.values[last];
        }
        for i in 1..=last {
            if t <= self.times[i] {
                let span = self.times[i] - self.times[i - 1];
                if span.abs() < 1.0e-9 {
                    return self.values[i];
                }
                let mix = (t - self.times[i - 1]) / span;
                return lerp_matrix(&self.values[i - 1], &self.values[i], mix);
            }
        }
        self.values[last]
    }
}

/// Component-wise blend of two matrices.
///
/// Linear blending of rotation matrices is not a rotation, so the result is
/// re-orthonormalised. Alembic xform samples are dense (250 keys over ten
/// seconds in the reference file), which keeps the distortion between two
/// neighbouring keys far below a pixel.
fn lerp_matrix(a: &Mat4, b: &Mat4, t: f32) -> Mat4 {
    let mut out = [[0.0f32; 4]; 4];
    for r in 0..4 {
        for c in 0..4 {
            out[r][c] = a.0[r][c] + (b.0[r][c] - a.0[r][c]) * t;
        }
    }
    let m = Mat4::from_rows(out);
    let (translate, rotate, scale) = split_trs(&m);
    Mat4::translation(translate) * rotate * Mat4::scaling(scale)
}

/// Split a TRS matrix into translation, rotation and scale.
///
/// The scale is the length of each of the three basis columns and the rotation
/// is what is left once they are divided out. A degenerate column falls back to
/// a scale of one so a malformed matrix cannot produce NaNs downstream.
fn split_trs(m: &Mat4) -> (Vec3, Mat4, Vec3) {
    let r = &m.0;
    let translate = Vec3::new(r[0][3], r[1][3], r[2][3]);
    let column = |c: usize| (r[0][c] * r[0][c] + r[1][c] * r[1][c] + r[2][c] * r[2][c]).sqrt();
    let mut scale = Vec3::new(column(0), column(1), column(2));
    for axis in [&mut scale.x, &mut scale.y, &mut scale.z] {
        if !axis.is_finite() || *axis < 1.0e-12 {
            *axis = 1.0;
        }
    }
    let rotate = Mat4::from_rows([
        [r[0][0] / scale.x, r[0][1] / scale.y, r[0][2] / scale.z, 0.0],
        [r[1][0] / scale.x, r[1][1] / scale.y, r[1][2] / scale.z, 0.0],
        [r[2][0] / scale.x, r[2][1] / scale.y, r[2][2] / scale.z, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]);
    (translate, rotate, scale)
}

/// Animated translation, rotation and scale for one node.
///
/// A channel that is present replaces the node's rest value; a channel that is
/// absent keeps it. That is how glTF and FBX both describe node animation, and
/// it means a rotation-only track leaves the node where it was placed instead
/// of collapsing it onto the origin.
#[derive(Clone, Debug, Default)]
pub struct PartAnim {
    pub translate: Option<Vec3Track>,
    pub rotate: Option<RotateTrack>,
    pub scale: Option<Vec3Track>,
    /// A full local matrix per key, used when the source animates the whole
    /// transform at once. Takes precedence over the three channels above.
    pub full: Option<MatrixTrack>,
}

impl PartAnim {
    pub fn is_empty(&self) -> bool {
        self.full.as_ref().map_or(true, MatrixTrack::is_empty)
            && self.translate.as_ref().map_or(true, Vec3Track::is_empty)
            && self.rotate.as_ref().map_or(true, RotateTrack::is_empty)
            && self.scale.as_ref().map_or(true, Vec3Track::is_empty)
    }

    /// The node's local transform at `t`, given the transform it rests at.
    pub fn local(&self, t: f32, rest: Mat4) -> Mat4 {
        if let Some(track) = self.full.as_ref().filter(|track| !track.is_empty()) {
            return track.sample(t);
        }
        let (rest_translate, rest_rotate, rest_scale) = split_trs(&rest);
        let translate = self
            .translate
            .as_ref()
            .filter(|track| !track.is_empty())
            .map(|track| Vec3::from_array(track.sample(t)))
            .unwrap_or(rest_translate);
        let rotate = self
            .rotate
            .as_ref()
            .filter(|track| !track.is_empty())
            .map(|track| track.matrix(t))
            .unwrap_or(rest_rotate);
        let scale = self
            .scale
            .as_ref()
            .filter(|track| !track.is_empty())
            .map(|track| Vec3::from_array(track.sample(t)))
            .unwrap_or(rest_scale);
        Mat4::translation(translate) * rotate * Mat4::scaling(scale)
    }

    /// The animated transform with no rest pose, i.e. `local(t, IDENTITY)`.
    pub fn matrix(&self, t: f32) -> Mat4 {
        self.local(t, Mat4::IDENTITY)
    }

    /// Latest key time across every channel.
    pub fn end(&self) -> f32 {
        let mut end = 0.0f32;
        if let Some(track) = &self.full {
            end = track.times.iter().copied().fold(end, f32::max);
        }
        if let Some(track) = &self.translate {
            end = track.times.iter().copied().fold(end, f32::max);
        }
        if let Some(track) = &self.scale {
            end = track.times.iter().copied().fold(end, f32::max);
        }
        match &self.rotate {
            Some(RotateTrack::Euler(track)) => {
                end = track.times.iter().copied().fold(end, f32::max);
            }
            Some(RotateTrack::Quat { times, .. }) => {
                end = times.iter().copied().fold(end, f32::max);
            }
            None => {}
        }
        end
    }
}

/// Rotation matrix from Euler degrees, composed X then Y then Z.
///
/// This is FBX's default `eEulerXYZ` order. It differs from
/// [`Mat4::from_euler_zxy`], which is Noda's knob order; imported files keep
/// their own convention so a rest pose and its animation agree.
pub fn euler_xyz_matrix(deg: [f32; 3]) -> Mat4 {
    Mat4::rotation_z(deg[2]) * Mat4::rotation_y(deg[1]) * Mat4::rotation_x(deg[0])
}

fn quat_matrix(q: [f32; 4]) -> Mat4 {
    let len = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if !len.is_finite() || len < 1.0e-9 {
        return Mat4::IDENTITY;
    }
    let (x, y, z, w) = (q[0] / len, q[1] / len, q[2] / len, q[3] / len);
    Mat4::from_rows([
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - z * w),
            2.0 * (x * z + y * w),
            0.0,
        ],
        [
            2.0 * (x * y + z * w),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - x * w),
            0.0,
        ],
        [
            2.0 * (x * z - y * w),
            2.0 * (y * z + x * w),
            1.0 - 2.0 * (x * x + y * y),
            0.0,
        ],
        [0.0, 0.0, 0.0, 1.0],
    ])
}

fn sample_quat(times: &[f32], values: &[[f32; 4]], t: f32) -> [f32; 4] {
    if times.is_empty() || values.is_empty() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    if t <= times[0] {
        return values[0];
    }
    let last = times.len().min(values.len()) - 1;
    if t >= times[last] {
        return values[last];
    }
    for i in 1..=last {
        if t <= times[i] {
            let span = times[i] - times[i - 1];
            if span.abs() < 1.0e-9 {
                return values[i];
            }
            let mix = (t - times[i - 1]) / span;
            return slerp(values[i - 1], values[i], mix);
        }
    }
    values[last]
}

fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];
    // Negating one quaternion picks the shorter arc, which is what glTF's
    // LINEAR interpolation on rotations specifies.
    let b = if dot < 0.0 {
        [-b[0], -b[1], -b[2], -b[3]]
    } else {
        b
    };
    let dot = dot.abs().clamp(-1.0, 1.0);
    if dot > 0.9995 {
        let out = [
            a[0] + (b[0] - a[0]) * t,
            a[1] + (b[1] - a[1]) * t,
            a[2] + (b[2] - a[2]) * t,
            a[3] + (b[3] - a[3]) * t,
        ];
        let len = (out[0] * out[0] + out[1] * out[1] + out[2] * out[2] + out[3] * out[3]).sqrt();
        if len < 1.0e-9 {
            return a;
        }
        return [out[0] / len, out[1] / len, out[2] / len, out[3] / len];
    }
    let theta = dot.acos();
    let sin = theta.sin();
    let wa = ((1.0 - t) * theta).sin() / sin;
    let wb = (t * theta).sin() / sin;
    [
        a[0] * wa + b[0] * wb,
        a[1] * wa + b[1] * wb,
        a[2] * wa + b[2] * wb,
        a[3] * wa + b[3] * wb,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part() -> ModelPart {
        ModelPart {
            mesh: Mesh::default(),
            material: PbrMaterial::default(),
            world: Mat4::translation(Vec3::new(5.0, 0.0, 0.0)),
        }
    }

    #[test]
    fn tracks_interpolate_between_keys_and_hold_at_the_ends() {
        let track = Vec3Track {
            times: vec![0.0, 1.0, 2.0],
            values: vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [10.0, 20.0, 0.0]],
        };
        assert_eq!(track.sample(-1.0), [0.0, 0.0, 0.0]);
        assert_eq!(track.sample(0.5), [5.0, 0.0, 0.0]);
        assert_eq!(track.sample(1.5), [10.0, 10.0, 0.0]);
        // Past the last key the final pose is held, not wrapped.
        assert_eq!(track.sample(99.0), [10.0, 20.0, 0.0]);
    }

    #[test]
    fn a_lone_translation_track_does_not_reset_scale_or_rotation() {
        let anim = PartAnim {
            translate: Some(Vec3Track {
                times: vec![0.0, 1.0],
                values: vec![[0.0; 3], [1.0, 0.0, 0.0]],
            }),
            rotate: None,
            scale: None,
            full: None,
        };
        let m = anim.matrix(1.0);
        assert_eq!(m.0[0][3], 1.0);
        // Scale stays 1, so the diagonal is untouched.
        assert_eq!(m.0[0][0], 1.0);
        assert_eq!(m.0[1][1], 1.0);
    }

    #[test]
    fn a_rotation_only_track_keeps_the_rest_translation_and_scale() {
        // glTF's Suzanne action rotates the node but never touches its
        // translation; a delta-style compose would drag the head to the origin.
        let rest = Mat4::translation(Vec3::new(0.0, 0.712, -4.76)) * Mat4::scaling(Vec3::splat(2.0));
        let anim = PartAnim {
            rotate: Some(RotateTrack::Quat {
                times: vec![0.0, 1.0],
                values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 0.707_106_8, 0.707_106_8]],
            }),
            ..Default::default()
        };
        let m = anim.local(0.0, rest);
        assert!((m.0[1][3] - 0.712).abs() < 1.0e-5, "{:?}", m.0);
        assert!((m.0[2][3] + 4.76).abs() < 1.0e-5, "{:?}", m.0);
        assert!((m.0[0][0] - 2.0).abs() < 1.0e-5, "{:?}", m.0);
    }

    #[test]
    fn a_whole_matrix_track_replaces_every_channel() {
        let anim = PartAnim {
            full: Some(MatrixTrack {
                times: vec![0.0, 1.0],
                values: vec![Mat4::IDENTITY, Mat4::translation(Vec3::new(3.0, 0.0, 0.0))],
            }),
            // Ignored: a whole-matrix track wins over the split channels.
            translate: Some(Vec3Track {
                times: vec![0.0, 1.0],
                values: vec![[0.0; 3], [9.0, 0.0, 0.0]],
            }),
            ..Default::default()
        };
        let rest = Mat4::translation(Vec3::new(0.0, 5.0, 0.0));
        let m = anim.local(1.0, rest);
        assert_eq!(m.0[0][3], 3.0);
        assert_eq!(m.0[1][3], 0.0);
        assert!((anim.end() - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn euler_xyz_applies_x_first() {
        // +X is unchanged by the 90° turn about X, then the 90° turn about Y
        // takes it to -Z. Composing the other way round (Z·Y·X applied as
        // X·Y·Z) would leave +Y instead, so this pins the order down.
        let m = euler_xyz_matrix([90.0, 90.0, 0.0]);
        let out = m.transform_vector(Vec3::X);
        assert!(out.x.abs() < 1.0e-5, "{out:?}");
        assert!(out.y.abs() < 1.0e-5, "{out:?}");
        assert!((out.z + 1.0).abs() < 1.0e-5, "{out:?}");
        // A lone X rotation sends +Z to -Y, which is the right-handed turn
        // every DCC calls "90° on X".
        let single = euler_xyz_matrix([90.0, 0.0, 0.0]).transform_vector(Vec3::Z);
        assert!((single.y + 1.0).abs() < 1.0e-5, "{single:?}");
    }

    #[test]
    fn a_parent_animation_moves_its_children() {
        let animation = Animation {
            duration: 1.0,
            nodes: vec![
                AnimNode {
                    rest: Mat4::IDENTITY,
                    parent: None,
                    track: Some(PartAnim {
                        translate: Some(Vec3Track {
                            times: vec![0.0, 1.0],
                            values: vec![[0.0; 3], [4.0, 0.0, 0.0]],
                        }),
                        ..Default::default()
                    }),
                },
                AnimNode {
                    rest: Mat4::translation(Vec3::new(1.0, 0.0, 0.0)),
                    parent: Some(0),
                    track: None,
                },
            ],
            part_node: vec![Some(1)],
        };
        let model = Model {
            name: "rig".into(),
            parts: vec![part()],
            animation: Some(animation),
        };
        let at_zero = model.part_world(0, 0.0);
        assert_eq!(at_zero.0[0][3], 1.0);
        let at_one = model.part_world(0, 1.0);
        assert_eq!(at_one.0[0][3], 5.0);
    }

    #[test]
    fn a_static_model_falls_back_to_the_baked_world() {
        let model = Model {
            name: "cube".into(),
            parts: vec![part()],
            animation: None,
        };
        assert_eq!(model.part_world(0, 12.5).0[0][3], 5.0);
        assert_eq!(model.duration(), 0.0);
    }

    #[test]
    fn frames_convert_to_seconds_and_never_go_negative() {
        let model = Model::default();
        assert!((model.time_for_frame(48, 24.0) - 2.0).abs() < 1.0e-6);
        assert_eq!(model.time_for_frame(-10, 24.0), 0.0);
        // A nonsense fps must not produce an infinite time.
        assert!(model.time_for_frame(10, 0.0).is_finite());
    }

    #[test]
    fn quaternion_slerp_walks_the_short_arc() {
        // 0° -> 180° about Z.
        let track = RotateTrack::Quat {
            times: vec![0.0, 1.0],
            values: vec![[0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0, 0.0]],
        };
        let mid = track.matrix(0.5).transform_vector(Vec3::X);
        // Halfway is a 90° rotation: +X becomes +Y.
        assert!(mid.x.abs() < 1.0e-5, "{mid:?}");
        assert!((mid.y - 1.0).abs() < 1.0e-5, "{mid:?}");
    }
}
