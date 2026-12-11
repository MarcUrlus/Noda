//! Bridge from Noda's authored 2D tracker curves to the native 3D solver.
//!
//! A `Tracking2D` node stores its measured features in one animated
//! `Value::Points` parameter under the `points` key. Every key holds a list of
//! `MaskPoint`s whose `pos` is normalised to the image with `+Y` **down**.
//! [`TrackObservation`](super::tracking3d::TrackObservation) uses exactly that
//! convention — `CameraIntrinsics::ray` and `CameraPose::project` both work in
//! the same frame — so the adapter only has to sample each curve at the
//! solver's frames and give each feature a stable integer id. No coordinate
//! flip is needed, and adding one would break the solver's reprojection error.
//!
//! Project frames are `i32` and may start anywhere; solver frames are zero
//! based. The adapter performs that shift once and reports it back through
//! [`AdaptedTracks::frame_start`], so the caller can write solved poses onto
//! the correct project frames later.
//!
//! This module is deliberately separate from the maths in
//! [`super::tracking3d`]: it knows about the graph, the project format and the
//! expression evaluator, while the solver stays a self-contained library.

use crate::engine::scene::camera::{Camera, Projection};
use crate::engine::scene::compile::camera_from_node;
use crate::engine::tracking::clamp_track_position;
use crate::engine::tracking3d::{CameraIntrinsics, TrackObservation};
use crate::model::graph::{Graph, Node, NodeId};
use crate::model::node::NodeKind;
use crate::model::param::{Param, Value};
use crate::model::project::Format;
use crate::script::eval_node;

/// Key holding the measured features of a 2D tracker.
pub const TRACKER_POINTS_KEY: &str = "points";

/// One authored tracker and the contiguous solver track ids it contributed.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TrackSource {
    pub node: NodeId,
    pub first_track: usize,
    pub count: usize,
}

impl TrackSource {
    /// Resolve a solver track id to the point index inside its source tracker.
    pub fn point_index(&self, track: usize) -> Option<usize> {
        track
            .checked_sub(self.first_track)
            .filter(|index| *index < self.count)
    }
}

/// Observations prepared for `solve_camera_tracks`, with their frame mapping.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AdaptedTracks {
    /// One observation per tracked feature and sampled frame.
    pub observations: Vec<TrackObservation>,
    /// Project frame represented by solver frame zero.
    pub frame_start: i32,
    /// Number of contiguous solver frames in the sampled range.
    pub frame_count: usize,
    /// Highest track id plus one, including ids reserved by earlier trackers.
    pub track_count: usize,
    /// Authored tracker behind each contiguous block of track ids.
    pub sources: Vec<TrackSource>,
    /// Authored point index behind each solver track id.
    ///
    /// Track ids are compacted whenever the solver filters or excludes tracks,
    /// so `sources` alone cannot answer "which authored point is this?". That
    /// mapping is what the inspector and the rejected-track clean-up need in
    /// order to edit the curve the artist actually sees. Empty means the ids
    /// still line up with `sources`, which is the unfiltered case.
    pub authored_points: Vec<usize>,
}

impl AdaptedTracks {
    /// Project frame corresponding to a solver frame, if it is in range.
    pub fn project_frame(&self, solver_frame: usize) -> Option<i32> {
        if solver_frame < self.frame_count {
            self.frame_start.checked_add(solver_frame as i32)
        } else {
            None
        }
    }

    pub fn is_empty(&self) -> bool {
        self.observations.is_empty()
    }
}

fn ordered_range(start: i32, end: i32) -> (i32, i32) {
    if end < start {
        (start, start.saturating_sub(1))
    } else {
        (start, end)
    }
}

fn format_range(fmt: &Format, start: i32, end: i32) -> (i32, i32) {
    ordered_range(start.max(fmt.start), end.min(fmt.end))
}

/// Point count of a sampled curve. Non-point values contribute no tracks.
fn point_count(value: &Value) -> usize {
    match value {
        Value::Points(points) => points.len(),
        _ => 0,
    }
}

/// Append one frame of a point-list value, keeping every point's index as its
/// track id. Returns the id at which the next tracker may start.
fn push_frame(
    out: &mut AdaptedTracks,
    value: &Value,
    solver_frame: usize,
    track_offset: usize,
) -> usize {
    let Value::Points(points) = value else {
        return track_offset;
    };
    if out.authored_points.len() < track_offset + points.len() {
        out.authored_points.resize(track_offset + points.len(), 0);
    }
    for (index, point) in points.iter().enumerate() {
        // A hand-edited or corrupted project may contain NaN coordinates.
        // Reuse the 2D tracker's own guard rather than poisoning the solve.
        let [x, y] = clamp_track_position(point.pos);
        let weight = if point.track_confidence.is_finite() {
            point.track_confidence.clamp(0.0, 1.0)
        } else {
            1.0
        };
        // The authored point index inside this tracker's own curve, kept so a
        // later filter can still find the curve slot behind a compacted id.
        out.authored_points[track_offset + index] = index;
        out.observations.push(TrackObservation::with_weight(
            solver_frame,
            track_offset + index,
            x,
            y,
            weight,
        ));
    }
    track_offset + points.len()
}

/// Sample a point-list parameter over an inclusive project-frame range.
///
/// The parameter's own keys (and its static value between keys) are baked by
/// `Param::value_at`; expressions are not evaluated here because no graph is
/// supplied. Use [`adapt_tracker_graph`] when a tracker curve may be driven by
/// another node. `track_offset` reserves the first ids, so several trackers
/// can be concatenated without their features colliding.
pub fn adapt_points_param(
    param: &Param,
    frame_start: i32,
    frame_end: i32,
    track_offset: usize,
) -> AdaptedTracks {
    let (start, end) = ordered_range(frame_start, frame_end);
    let frame_count = (end as i64 - start as i64 + 1).max(0) as usize;
    let mut out = AdaptedTracks {
        frame_start: start,
        frame_count,
        track_count: track_offset,
        ..AdaptedTracks::default()
    };
    if frame_count == 0 {
        return out;
    }

    // Sample first so the point id is stable even when a key adds or removes
    // features mid-shot. `Value::lerp` carries unshared points, but the width
    // of each frame can still differ outside the keyed range.
    let values: Vec<Value> = (start..=end).map(|f| param.value_at(f as f32)).collect();
    let width = values.iter().map(point_count).max().unwrap_or(0);
    out.track_count = track_offset.saturating_add(width);
    for (solver_frame, value) in values.iter().enumerate() {
        push_frame(&mut out, value, solver_frame, track_offset);
    }
    out
}

/// Adapt one `Tracking2D` node's `points` curve.
///
/// Non-tracker nodes and nodes without a point list return empty tracks rather
/// than failing, so a solve node can safely accept an arbitrary upstream input.
pub fn adapt_tracker_node(
    node: &Node,
    frame_start: i32,
    frame_end: i32,
    track_offset: usize,
) -> AdaptedTracks {
    let (start, end) = ordered_range(frame_start, frame_end);
    let empty = AdaptedTracks {
        frame_start: start,
        frame_count: (end as i64 - start as i64 + 1).max(0) as usize,
        track_count: track_offset,
        ..AdaptedTracks::default()
    };
    // The unified 3D Camera Tracker stores its own 2D curve, so it can be
    // adapted exactly like a standalone Tracking 2D node.
    if !matches!(node.kind, NodeKind::Tracking2D | NodeKind::CameraTracker3D) {
        return empty;
    }
    match node.param(TRACKER_POINTS_KEY) {
        Some(param) => adapt_points_param(param, frame_start, frame_end, track_offset),
        None => empty,
    }
}

/// Adapt the point curve stored inside the unified `CameraTracker3D` node.
///
/// Used when no separate `Tracking 2D` is connected: the solver and its 2D
/// analysis then live in one node, but the observation format is identical.
pub fn adapt_solver_own_tracks(
    graph: &Graph,
    solver_id: NodeId,
    fmt: &Format,
    frame_start: i32,
    frame_end: i32,
) -> AdaptedTracks {
    let (start, end) = format_range(fmt, frame_start, frame_end);
    // A fresh unified node ships with one neutral point at frame centre so
    // the artist has something to drag. That placeholder is not a measurement:
    // ignore it until Auto Track or a manual edit changes it.
    let authored = graph.node(solver_id).is_some_and(|node| {
        node.param(TRACKER_POINTS_KEY).is_some_and(|param| {
            if !param.keys.is_empty() {
                return true;
            }
            match &param.value {
                Value::Points(points) => {
                    !(points.len() == 1
                        && (points[0].pos[0] - 0.5).abs() < 1e-6
                        && (points[0].pos[1] - 0.5).abs() < 1e-6)
                }
                _ => false,
            }
        })
    });
    if !authored {
        return AdaptedTracks {
            frame_count: (end as i64 - start as i64 + 1).max(0) as usize,
            ..AdaptedTracks::default()
        };
    }
    let mut tracks = graph
        .node(solver_id)
        .map(|node| adapt_tracker_node(node, start, end, 0))
        .unwrap_or_default();
    if tracks.track_count > 0 {
        tracks.sources.push(TrackSource {
            node: solver_id,
            first_track: 0,
            count: tracks.track_count,
        });
    }
    tracks
}

/// Adapt several trackers into one solver input, clamped to the project range.
///
/// Every node is evaluated at each frame through the normal script path, so
/// expressions on `points` are honoured exactly as they are in the renderer.
/// Each tracker gets a disjoint block of track ids in the order given.
pub fn adapt_tracker_graph(
    graph: &Graph,
    ids: &[NodeId],
    fmt: &Format,
    frame_start: i32,
    frame_end: i32,
) -> AdaptedTracks {
    let (start, end) = format_range(fmt, frame_start, frame_end);
    let frame_count = (end as i64 - start as i64 + 1).max(0) as usize;
    let mut out = AdaptedTracks {
        frame_start: start,
        frame_count,
        ..AdaptedTracks::default()
    };
    if frame_count == 0 {
        return out;
    }

    let mut offset = 0usize;
    for id in ids {
        let Some(node) = graph.node(*id) else {
            continue;
        };
        if node.kind != NodeKind::Tracking2D || node.param(TRACKER_POINTS_KEY).is_none() {
            continue;
        }
        let values: Vec<Value> = (start..=end)
            .map(|f| {
                let baked = eval_node(node, graph, fmt, f as f32);
                baked
                    .param(TRACKER_POINTS_KEY)
                    .map(|p| p.value.clone())
                    .unwrap_or(Value::Points(Vec::new()))
            })
            .collect();
        let width = values.iter().map(point_count).max().unwrap_or(0);
        if width == 0 {
            continue;
        }
        for (solver_frame, value) in values.iter().enumerate() {
            push_frame(&mut out, value, solver_frame, offset);
        }
        out.sources.push(TrackSource {
            node: *id,
            first_track: offset,
            count: width,
        });
        offset = offset.saturating_add(width);
    }
    out.track_count = offset;
    out
}

/// Lens intrinsics of a `Camera3D` at the project format, including any
/// authored radial, tangential and principal-point distortion.
///
/// Only a perspective camera has a lens the solver can calibrate. An
/// orthographic camera, a zero-sized format or a non-positive lens returns
/// `None` so the caller can report the setup instead of solving a false model.
pub fn intrinsics_from_camera(camera: &Camera, fmt: &Format) -> Option<CameraIntrinsics> {
    if camera.projection != Projection::Perspective {
        return None;
    }
    let (width, height) = (fmt.width as f32, fmt.height as f32);
    if !width.is_finite() || width <= 1.0 || !height.is_finite() || height <= 1.0 {
        return None;
    }
    if !camera.focal.is_finite() || camera.focal <= 1e-3 {
        return None;
    }
    if !camera.aperture.is_finite() || camera.aperture <= 1e-3 {
        return None;
    }
    Some(
        CameraIntrinsics::new(width, height, camera.focal, camera.aperture).with_distortion(
            camera.radial,
            camera.tangential,
            camera.principal,
        ),
    )
}

/// Pinhole intrinsics of a `Camera3D` node, including its authored parameters.
pub fn intrinsics_from_camera_node(node: &Node, fmt: &Format) -> Option<CameraIntrinsics> {
    if node.kind != NodeKind::Camera3D {
        return None;
    }
    intrinsics_from_camera(&camera_from_node(node), fmt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tracking3d::{CameraPose, SurveyObservation, TrackSolverSettings, solve_camera_tracks};
    use crate::model::Interp;
    use crate::model::param::MaskPoint;

    fn near(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    fn keyed_param(points: &[[f32; 2]], frame: f32) -> Param {
        let value = Value::Points(
            points
                .iter()
                .map(|p| MaskPoint::new(*p, 0.0))
                .collect(),
        );
        let mut param = Param::points(TRACKER_POINTS_KEY, "Points", Vec::new());
        param.set_key(frame, value.clone(), Interp::Linear);
        param.value = value;
        param
    }

    #[test]
    fn tracker_keys_sample_at_project_frames_without_flipping_y() {
        let mut param = keyed_param(&[[0.2, 0.8]], 10.0);
        let moved = Value::Points(vec![MaskPoint::new([0.4, 0.6], 0.0)]);
        param.set_key(12.0, moved, Interp::Linear);

        let tracks = adapt_points_param(&param, 10, 12, 0);
        assert_eq!(tracks.frame_start, 10);
        assert_eq!(tracks.frame_count, 3);
        assert_eq!(tracks.track_count, 1);
        assert_eq!(tracks.project_frame(2), Some(12));
        assert_eq!(tracks.project_frame(3), None);
        assert_eq!(tracks.observations.len(), 3);

        let first = tracks.observations[0];
        let middle = tracks.observations[1];
        let last = tracks.observations[2];
        assert_eq!((first.frame, first.track), (0, 0));
        assert!(near(first.y, 0.8, 1e-5), "Y stays down: {}", first.y);
        assert!(near(middle.x, 0.3, 1e-5), "{}", middle.x);
        assert!(near(middle.y, 0.7, 1e-5), "{}", middle.y);
        assert!(near(last.x, 0.4, 1e-5));
        assert!(near(last.y, 0.6, 1e-5));
    }

    #[test]
    fn solver_rays_and_tracker_coordinates_use_the_same_origin() {
        let intrinsics = CameraIntrinsics::new(1920.0, 1080.0, 50.0, 36.0);
        let uv = [0.25_f32, 0.75];
        let ray = intrinsics.ray(uv[0], uv[1]);
        assert!(ray.z < 0.0 && ray.y < 0.0, "{ray:?}");
        let back = CameraPose::identity().project(&intrinsics, ray * 10.0).unwrap();
        assert!(near(back[0], uv[0], 1e-5), "u {} vs {}", back[0], uv[0]);
        assert!(near(back[1], uv[1], 1e-5), "v {} vs {}", back[1], uv[1]);
        assert_eq!(intrinsics.to_pixels(uv[0], uv[1]), [480.0, 810.0]);
    }

    #[test]
    fn several_trackers_get_disjoint_track_ids() {
        let fmt = Format { width: 1920, height: 1080, fps: 24.0, start: 4, end: 6 };
        let mut graph = Graph::new();
        let a = graph.add_node_named(NodeKind::Tracking2D, "Track A", [0.0, 0.0]);
        let b = graph.add_node_named(NodeKind::Tracking2D, "Track B", [0.0, 0.0]);
        let not_a_tracker = graph.add_node_named(NodeKind::Transform, "Move", [0.0, 0.0]);
        for (id, xs) in [(a, [0.2, 0.3]), (b, [0.6, 0.7])] {
            let node = graph.node_mut(id).unwrap();
            let points = vec![
                MaskPoint::new([xs[0], 0.4], 0.0),
                MaskPoint::new([xs[1], 0.5], 0.0),
            ];
            let param = node.param_mut(TRACKER_POINTS_KEY).unwrap();
            param.value = Value::Points(points.clone());
            param.set_key(4.0, Value::Points(points), Interp::Linear);
        }

        let tracks = adapt_tracker_graph(
            &graph,
            &[a, not_a_tracker, b],
            &fmt,
            fmt.start - 20,
            fmt.end + 20,
        );
        assert_eq!(tracks.frame_start, 4);
        assert_eq!(tracks.frame_count, 3);
        assert_eq!(tracks.track_count, 4);
        assert_eq!(tracks.observations.len(), 3 * 4);
        for frame in 0..3 {
            let frame_obs: Vec<_> = tracks
                .observations
                .iter()
                .filter(|o| o.frame == frame)
                .collect();
            let ids: Vec<_> = frame_obs.iter().map(|o| o.track).collect();
            assert_eq!(ids, vec![0, 1, 2, 3]);
            assert!(near(frame_obs[0].x, 0.2, 1e-5));
            assert!(near(frame_obs[2].x, 0.6, 1e-5));
        }
        assert_eq!(tracks.sources.len(), 2);
        assert_eq!(tracks.sources[0].node, a);
        assert_eq!(tracks.sources[0].point_index(0), Some(0));
        assert_eq!(tracks.sources[0].point_index(1), Some(1));
        assert_eq!(tracks.sources[0].point_index(2), None);
        assert_eq!(tracks.sources[1].node, b);
        assert_eq!(tracks.sources[1].point_index(2), Some(0));
        assert_eq!(tracks.sources[1].point_index(3), Some(1));
    }

    #[test]
    fn point_ids_stay_stable_when_a_key_adds_a_feature() {
        let mut param = keyed_param(&[[0.1, 0.2], [0.3, 0.4]], 0.0);
        let three = Value::Points(vec![
            MaskPoint::new([0.1, 0.2], 0.0),
            MaskPoint::new([0.3, 0.4], 0.0),
            MaskPoint::new([0.5, 0.6], 0.0),
        ]);
        param.set_key(2.0, three, Interp::Linear);

        let tracks = adapt_points_param(&param, 0, 2, 0);
        assert_eq!(tracks.track_count, 3);
        let last = tracks.observations.iter().filter(|o| o.frame == 2).count();
        assert_eq!(last, 3);
        let second_frame = tracks.observations.iter().find(|o| o.frame == 1 && o.track == 1).unwrap();
        assert!(near(second_frame.x, 0.3, 1e-5));
    }

    #[test]
    fn corrupted_coordinates_are_clamped_like_the_2d_tracker() {
        let mut param = keyed_param(&[[f32::NAN, 50.0]], 0.0);
        param.value = Value::Points(vec![MaskPoint::new([f32::NAN, 50.0], 0.0)]);
        let tracks = adapt_points_param(&param, 0, 0, 0);
        let obs = tracks.observations[0];
        assert!(obs.x.is_finite() && obs.y.is_finite());
        assert_eq!(obs.x, 0.5, "NaN becomes the frame centre");
        assert_eq!(obs.y, 2.0, "off-frame tracks are kept but bounded");
    }

    #[test]
    fn track_confidence_becomes_observation_weight() {
        let mut param = keyed_param(&[[0.2, 0.4]], 0.0);
        if let Value::Points(points) = &mut param.value {
            points[0].track_confidence = 0.25;
        }
        if let Some(key) = param.key_at_mut(0.0) {
            if let Value::Points(points) = &mut key.value {
                points[0].track_confidence = 0.25;
            }
        }
        let tracks = adapt_points_param(&param, 0, 0, 0);
        assert_eq!(tracks.observations[0].weight, 0.25);

        let mut corrupt = keyed_param(&[[0.2, 0.4]], 0.0);
        if let Value::Points(points) = &mut corrupt.value {
            points[0].track_confidence = f32::NAN;
        }
        let tracks = adapt_points_param(&corrupt, 0, 0, 0);
        assert_eq!(tracks.observations[0].weight, 1.0, "bad scores stay neutral");
    }

    #[test]
    fn intrinsics_follow_the_camera_node_and_the_project_format() {
        let fmt = Format { width: 1280, height: 720, fps: 25.0, start: 0, end: 10 };
        let node = Node::new(1, NodeKind::Camera3D, "Cam".into(), [0.0, 0.0]);
        let intrinsics = intrinsics_from_camera_node(&node, &fmt).unwrap();
        assert_eq!(intrinsics.width, 1280.0);
        assert_eq!(intrinsics.height, 720.0);
        assert_eq!(intrinsics.focal_mm, node.f("focal"));
        assert_eq!(intrinsics.aperture_mm, node.f("aperture"));
        assert!(near(intrinsics.aspect(), 16.0 / 9.0, 1e-6));

        let moved = CameraPose::new(
            crate::engine::scene::math::Vec3::new(0.5, -0.25, 1.0),
            crate::engine::scene::math::Vec3::new(2.0, -4.0, 1.0),
        );
        let camera = moved.to_noda_camera(&intrinsics);
        assert_eq!(camera.focal, intrinsics.focal_mm);
        assert_eq!(camera.aperture, intrinsics.aperture_mm);
        assert_eq!(camera.projection, Projection::Perspective);
    }

    #[test]
    fn orthographic_camera_and_empty_format_are_rejected() {
        let fmt = Format { width: 1920, height: 1080, fps: 24.0, start: 0, end: 1 };
        let mut node = Node::new(1, NodeKind::Camera3D, "Cam".into(), [0.0, 0.0]);
        node.param_mut("projection").unwrap().value = Value::Enum(1);
        assert!(intrinsics_from_camera_node(&node, &fmt).is_none());
        assert!(intrinsics_from_camera_node(
            &Node::new(2, NodeKind::Transform, "Move".into(), [0.0, 0.0]),
            &fmt
        )
        .is_none());

        let perspective = Node::new(3, NodeKind::Camera3D, "Cam".into(), [0.0, 0.0]);
        let empty = Format { width: 0, height: 1080, ..fmt };
        assert!(intrinsics_from_camera_node(&perspective, &empty).is_none());
    }

    #[test]
    fn adapted_tracker_keys_solve_a_synthetic_camera_move() {
        use crate::engine::scene::math::Vec3;

        let fmt = Format { width: 1280, height: 720, fps: 24.0, start: 6, end: 8 };
        let intrinsics = CameraIntrinsics::new(1280.0, 720.0, 35.0, 24.0);
        let world: Vec<Vec3> = (0..10)
            .map(|i| {
                Vec3::new(
                    (i % 5) as f32 * 1.3 - 2.6,
                    (i / 5) as f32 * 1.8 - 0.9,
                    -12.0 - (i % 3) as f32 * 1.4,
                )
            })
            .collect();
        let truths: Vec<CameraPose> = (0..3)
            .map(|f| {
                CameraPose::new(
                    Vec3::new(f as f32 * 0.9, 0.15 * f as f32, 0.0),
                    Vec3::new(0.0, f as f32 * 3.0, 0.0),
                )
            })
            .collect();

        let mut graph = Graph::new();
        let id = graph.add_node_named(NodeKind::Tracking2D, "Track", [0.0, 0.0]);
        let mut survey = Vec::new();
        for (f, pose) in truths.iter().enumerate() {
            let uv: Vec<[f32; 2]> = world
                .iter()
                .map(|p| pose.project(&intrinsics, *p).unwrap())
                .collect();
            let node = graph.node_mut(id).unwrap();
            let param = node.param_mut(TRACKER_POINTS_KEY).unwrap();
            let value = Value::Points(
                uv.iter()
                    .map(|p| MaskPoint::new(*p, 0.0))
                    .collect(),
            );
            if f == 0 {
                param.value = value.clone();
            }
            param.set_key((fmt.start + f as i32) as f32, value, Interp::Linear);
            for (point, point_uv) in world.iter().zip(uv.iter()) {
                survey.push(SurveyObservation::new(f, *point, point_uv[0], point_uv[1]));
            }
        }

        let tracks = adapt_tracker_graph(&graph, &[id], &fmt, fmt.start, fmt.end);
        assert_eq!(tracks.frame_count, 3);
        assert_eq!(tracks.track_count, 10);
        assert_eq!(tracks.observations.len(), 30);

        let settings = TrackSolverSettings {
            intrinsics,
            survey,
            min_shared_tracks: 8,
            refinement_iterations: 6,
            ..TrackSolverSettings::default()
        };
        let solved = solve_camera_tracks(&tracks.observations, tracks.frame_count, &settings)
            .expect("adapted tracks must solve");
        assert!(solved.poses.iter().all(|p| p.is_some()));
        for (f, truth) in truths.iter().enumerate() {
            let pose = solved.poses[f].unwrap();
            assert!(
                (pose.translation - truth.translation).length() < 0.05,
                "frame {f}: {:?} vs {:?}",
                pose.translation,
                truth.translation
            );
        }
        assert!(solved.rms_error_px < 1.0, "rms {}", solved.rms_error_px);
    }

    #[test]
    fn camera_node_distortion_reaches_solver_intrinsics() {
        let fmt = Format { width: 1920, height: 1080, ..Format::default() };
        let mut graph = Graph::new();
        let id = graph.add_node(NodeKind::Camera3D, [0.0, 0.0]);
        {
            let camera = graph.node_mut(id).unwrap();
            camera.set_f("k1", -0.12);
            camera.set_f("p2", 0.02);
            camera.set_f("cx", 0.48);
        }
        let intrinsics = intrinsics_from_camera_node(graph.node(id).unwrap(), &fmt).unwrap();
        assert_eq!(intrinsics.radial, [-0.12, 0.0, 0.0]);
        assert_eq!(intrinsics.tangential, [0.0, 0.02]);
        assert_eq!(intrinsics.principal, [0.48, 0.5]);
        assert!(!intrinsics.is_pinhole());
    }

    #[test]
    fn unified_camera_tracker_owns_adaptable_tracks() {
        let fmt = Format { width: 640, height: 360, start: 1, end: 2, ..Format::default() };
        let mut graph = Graph::new();
        let solver = graph.add_node(NodeKind::CameraTracker3D, [0.0, 0.0]);
        let param = graph.node_mut(solver).unwrap().param_mut(TRACKER_POINTS_KEY).unwrap();
        param.value = Value::Points(vec![MaskPoint::new([0.2, 0.3], 0.0)]);
        param.set_key(1.0, Value::Points(vec![MaskPoint::new([0.2, 0.3], 0.0)]), Interp::Linear);
        param.set_key(2.0, Value::Points(vec![MaskPoint::new([0.25, 0.32], 0.0)]), Interp::Linear);

        let tracks = adapt_solver_own_tracks(&graph, solver, &fmt, 1, 2);
        assert_eq!(tracks.frame_count, 2);
        assert_eq!(tracks.track_count, 1);
        assert!(!tracks.is_empty());
        assert_eq!(tracks.sources.len(), 1);
        assert_eq!(tracks.sources[0].node, solver);
    }
}
