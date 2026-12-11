//! Graph-facing camera solver for the `3D Camera Tracker` node.
//!
//! The pure maths lives in [`super::tracking3d`] and the tracker sampling in
//! [`super::tracking3d_adapter`]. This module is the thin orchestration layer:
//! it finds the upstream 2D tracks and target camera, builds solver settings
//! from authored node parameters, runs the solve, and writes the result back
//! as ordinary linear camera keys.
//!
//! Solving is deliberately an explicit user action rather than part of graph
//! evaluation. A solve mutates another node, so running it while rendering a
//! frame would make evaluation order visible in the result and would fight the
//! undo system.

use std::collections::HashSet;
use std::sync::Arc;

use crate::engine::scene::math::Vec3;
use crate::engine::tracking3d::{
    estimate_focal_length, solve_camera_tracks, CameraPose, CameraTrackSolution, RobustOptions,
    SurveyObservation, TrackObservation, TrackSolverSettings, MIN_PNP_POINTS,
};
use crate::engine::tracking3d_adapter::{
    adapt_solver_own_tracks, adapt_tracker_graph, intrinsics_from_camera_node, AdaptedTracks,
    TrackSource,
};
use crate::engine::tracking3d_export::{
    build_export_data, encode_solve_data, SolveExportData,
};
use crate::model::{Format, Graph, Interp, Node, NodeId, NodeKind, Value};
use crate::script::eval_node;

/// Tracks data socket of the solver.
pub const TRACKS_SLOT: usize = 0;
/// Camera data socket of the solver.
pub const CAMERA_SLOT: usize = 1;

const TRANSLATION_KEYS: [&str; 3] = ["translate_x", "translate_y", "translate_z"];
const ROTATION_KEYS: [&str; 3] = ["rotate_x", "rotate_y", "rotate_z"];

/// One stored reprojection sample for the Viewer overlay.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SolveOverlayEntry {
    pub frame: i32,
    pub track: usize,
    pub x: f32,
    pub y: f32,
    pub px: f32,
    pub py: f32,
    pub error_px: f32,
    pub inlier: bool,
}

pub type SolveOverlay = Vec<SolveOverlayEntry>;

/// Decode the overlay stored on a solver node. A corrupt or older project
/// simply has no overlay; it must never prevent a new solve from running.
pub fn decode_solve_overlay(json: &str) -> SolveOverlay {
    if json.trim().is_empty() {
        return Vec::new();
    }
    serde_json::from_str(json).unwrap_or_default()
}

/// One authored survey measurement. `frame` is a project frame, `world` is in
/// the metric coordinate system of the shot, and `x`/`y` are normalised image
/// coordinates using the same convention as 2D tracker keys: `(0,0)` is the
/// top-left corner and `+Y` points down.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct SurveyEntry {
    frame: i32,
    world: [f32; 3],
    x: f32,
    y: f32,
    #[serde(default = "neutral_survey_weight")]
    weight: f32,
}

fn neutral_survey_weight() -> f32 {
    1.0
}

/// Decode the JSON survey table stored on the solver node.
///
/// A malformed table is an error rather than an empty solve: silently falling
/// back to a monocular result would make the artist believe the shot is
/// metric when it is not.
pub fn decode_survey_entries(json: &str) -> Result<Vec<SurveyObservation>, String> {
    if json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let entries: Vec<SurveyEntry> = serde_json::from_str(json)
        .map_err(|e| format!("Survey Points is not valid JSON: {e}"))?;
    let mut survey = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let world = entry.world;
        if world.iter().any(|v| !v.is_finite())
            || !entry.x.is_finite()
            || !entry.y.is_finite()
        {
            return Err(format!("survey entry {} has a non-finite coordinate", index + 1));
        }
        if entry.frame < 0 {
            return Err(format!("survey entry {} has a negative frame", index + 1));
        }
        let weight = if entry.weight.is_finite() {
            entry.weight.clamp(0.0, 4.0)
        } else {
            1.0
        };
        survey.push(SurveyObservation::with_weight(
            entry.frame.max(0) as usize,
            Vec3::new(world[0], world[1], world[2]),
            entry.x,
            entry.y,
            weight,
        ));
    }
    Ok(survey)
}

/// Decode a JSON list of solver track ids, as stored by the per-track table.
pub fn decode_track_indices(json: &str) -> Result<Vec<usize>, String> {
    if json.trim().is_empty() {
        return Ok(Vec::new());
    }
    let mut ids: Vec<usize> = serde_json::from_str(json)
        .map_err(|e| format!("track list is not valid JSON: {e}"))?;
    ids.retain(|id| *id <= 1_000_000);
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// Encode a sorted, unique track-id list for node storage.
pub fn encode_track_indices(ids: &[usize]) -> String {
    let mut ids = ids.to_vec();
    ids.retain(|id| *id <= 1_000_000);
    ids.sort_unstable();
    ids.dedup();
    serde_json::to_string(&ids).unwrap_or_else(|_| "[]".to_string())
}

/// Why a track cannot be trusted, as decided by the stored solve.
///
/// The solver keeps a track even when it could not place it, because the
/// artist may still want to fix it by hand. Classifying afterwards lets the
/// inspector offer a one-click clean-up without silently dropping data during
/// the solve itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackRejection {
    /// The solver never triangulated a 3D point for this track.
    NoPoint,
    /// A 3D point exists, but no observation of it fell inside the inlier gate.
    NoInlier,
    /// The track's own RMS is at or above the solve's inlier threshold, so the
    /// solve already discards every observation it contributes.
    AboveThreshold,
}

impl TrackRejection {
    pub fn label(self) -> &'static str {
        match self {
            Self::NoPoint => "no 3D point",
            Self::NoInlier => "no inlier",
            Self::AboveThreshold => "above threshold",
        }
    }
}

/// Classify every track of a stored solve, indexed by solver track id.
///
/// `None` means the track is usable. A track that produced no export point at
/// all is [`TrackRejection::NoPoint`]; one whose point carries no inlier
/// observation is [`TrackRejection::NoInlier`]; one whose RMS is at or above
/// `threshold_px` is [`TrackRejection::AboveThreshold`].
pub fn classify_tracks(
    data: &SolveExportData,
    track_count: usize,
    threshold_px: f32,
) -> Vec<Option<TrackRejection>> {
    let mut verdicts = vec![None; track_count];
    let mut seen = vec![false; track_count];
    for point in &data.points {
        if point.track >= track_count {
            continue;
        }
        seen[point.track] = true;
        let inliers = point.observations.iter().filter(|o| o.inlier).count();
        verdicts[point.track] = if inliers == 0 {
            Some(TrackRejection::NoInlier)
        } else {
            match point.rms_px {
                Some(rms) if rms.is_finite() && rms >= threshold_px => {
                    Some(TrackRejection::AboveThreshold)
                }
                Some(rms) if rms.is_finite() => None,
                // A finite RMS is required to trust the track; the exporter
                // writes `None` when no observation survived.
                _ => Some(TrackRejection::NoInlier),
            }
        };
    }
    for (track, verdict) in verdicts.iter_mut().enumerate() {
        if !seen[track] {
            *verdict = Some(TrackRejection::NoPoint);
        }
    }
    verdicts
}

/// Track ids the solve rejected, in ascending order.
pub fn rejected_track_ids(
    data: &SolveExportData,
    track_count: usize,
    threshold_px: f32,
) -> Vec<usize> {
    classify_tracks(data, track_count, threshold_px)
        .iter()
        .enumerate()
        .filter_map(|(track, verdict)| verdict.is_some().then_some(track))
        .collect()
}

/// Outcome of [`prune_rejected_tracks`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PruneReport {
    /// Points deleted from the solver's own curve.
    pub removed: usize,
    /// Rejected tracks that live on an upstream `Tracking 2D` node and were
    /// therefore left untouched, because that curve may feed other branches.
    pub skipped_upstream: usize,
}

/// Delete the tracks the stored solve rejected from the solver's own point
/// curve, then repair every index that referred to the old numbering.
///
/// A track id is an index into the point list of one frame, so removing a
/// track means removing the same slot from *every* keyframe. The exclusion and
/// ground lists are remapped onto the surviving numbering, and the stored solve
/// snapshot is cleared because its track ids no longer mean what they did: the
/// caller must re-solve to rebuild the table.
pub fn prune_rejected_tracks(node: &mut Node) -> Result<PruneReport, String> {
    let Some(data) = crate::engine::tracking3d_export::decode_solve_data(&node.t("solve_data"))
    else {
        return Err("solve the camera before pruning rejected tracks".into());
    };
    let track_count = node.i("track_count").max(0) as usize;
    let threshold = node.f("threshold_px").max(0.1);
    // A stale `track_count` must never hide a point, so widen it to cover every
    // id the snapshot actually mentions.
    let width = data
        .points
        .iter()
        .map(|p| p.track + 1)
        .max()
        .unwrap_or(0)
        .max(track_count);
    let verdicts = classify_tracks(&data, width, threshold);

    // Which authored point slot inside which node each solver track came from.
    // `point` is the index into the tracker's own curve, which is what has to
    // be deleted; the solver track id may have been compacted by filtering and
    // must not be used directly. Tracks from an upstream tracker are left
    // alone: that curve is shared, so dropping slots would corrupt every other
    // consumer.
    let by_track: std::collections::BTreeMap<usize, &crate::engine::tracking3d_export::ExportPoint> =
        data.points.iter().map(|p| (p.track, p)).collect();
    let mut own = Vec::new();
    let mut skipped_upstream = 0usize;
    for (track, verdict) in verdicts.iter().enumerate() {
        if verdict.is_none() {
            continue;
        }
        let point = by_track.get(&track).and_then(|p| p.point).unwrap_or(track);
        let node_id = by_track
            .get(&track)
            .and_then(|p| p.node)
            .or_else(|| {
                data.sources
                    .iter()
                    .find_map(|entry| entry.point_index(track).map(|_| entry.node))
            });
        match node_id {
            Some(id) if id == node.id => own.push(point),
            // No recorded source means the curve belongs to this node.
            None => own.push(point),
            Some(_) => skipped_upstream += 1,
        }
    }
    own.sort_unstable();
    own.dedup();
    if own.is_empty() {
        return Ok(PruneReport { removed: 0, skipped_upstream });
    }

    // Keep-mask over the original point numbering. Size it from the longest
    // point list actually stored, not from the removed indices: the remap below
    // has to resolve every surviving index, including ones no verdict touched.
    let mut keep = vec![true; longest_point_list(node).max(width)];
    for index in &own {
        if let Some(slot) = keep.get_mut(*index) {
            *slot = false;
        }
    }
    if let Some(param) = node.param_mut("points") {
        retain_points(&mut param.value, &keep);
        for key in &mut param.keys {
            retain_points(&mut key.value, &keep);
        }
    } else {
        return Err("this node has no point curve to prune".into());
    }

    // Remap old point index -> new point index for the surviving slots.
    let mut remap = vec![usize::MAX; keep.len()];
    let mut next = 0usize;
    for (old, kept) in keep.iter().enumerate() {
        if *kept {
            remap[old] = next;
            next += 1;
        }
    }
    let survivors = next;

    let reindex = |encoded: String| -> String {
        let ids = decode_track_indices(&encoded).unwrap_or_default();
        let mapped: Vec<usize> = ids
            .into_iter()
            .filter_map(|id| remap.get(id).copied().filter(|m| *m != usize::MAX))
            .collect();
        encode_track_indices(&mapped)
    };
    let exclusions = reindex(node.t("track_exclusions"));
    let ground = reindex(node.t("ground_tracks"));
    node.set_text("track_exclusions", &exclusions);
    node.set_text("ground_tracks", &ground);

    // The snapshot's ids are stale now, and so are the counters that describe
    // it. Clearing them forces an honest re-solve instead of a table that
    // silently points at the wrong tracks.
    node.set_text("solve_data", "");
    node.set_text("solve_overlay", "");
    node.set_text(
        "solve_status",
        &format!(
            "removed {} rejected track(s) · {} track(s) left · re-solve to rebuild the table",
            own.len(),
            survivors
        ),
    );
    if let Some(param) = node.param_mut("track_count") {
        param.value = Value::Int(survivors as i32);
    }
    if let Some(param) = node.param_mut("filtered_tracks") {
        param.value = Value::Int(0);
    }
    if let Some(param) = node.param_mut("solved_frames") {
        param.value = Value::Int(0);
    }
    if let Some(param) = node.param_mut("inliers") {
        param.value = Value::Int(0);
    }
    if let Some(param) = node.param_mut("rejected") {
        param.value = Value::Int(0);
    }
    if let Some(param) = node.param_mut("rms_error_px") {
        param.value = Value::Float(0.0);
    }

    Ok(PruneReport { removed: own.len(), skipped_upstream })
}

/// Drop the slots whose `keep` entry is `false` from a point-list value.
/// Indices past the end of `keep` are kept, so a short keyframe is never
/// truncated by a mask built from a longer one.
fn retain_points(value: &mut Value, keep: &[bool]) {
    let Value::Points(points) = value else {
        return;
    };
    let mut index = 0usize;
    points.retain(|_| {
        let kept = keep.get(index).copied().unwrap_or(true);
        index += 1;
        kept
    });
}

/// Longest point list across the static value and every keyframe.
fn longest_point_list(node: &Node) -> usize {
    let Some(param) = node.param("points") else {
        return 0;
    };
    let len_of = |value: &Value| match value {
        Value::Points(points) => points.len(),
        _ => 0,
    };
    let mut longest = len_of(&param.value);
    for key in &param.keys {
        longest = longest.max(len_of(&key.value));
    }
    longest
}


/// Fit a ground plane to selected solved tracks and author survey rows on it.
///
/// The artist marks tracks that sit on the floor, then chooses the real width
/// and depth of the rectangle those tracks span. The solver's point cloud is
/// scale-ambiguous, so the fitted plane only supplies shape; the authored
/// rectangle supplies scale and the world `Y = 0` orientation. Each observation
/// of a selected track becomes a survey row at that frame, which is the same
/// measurement format as a manually surveyed shot.
pub fn build_ground_survey(
    data: &SolveExportData,
    selected: &[usize],
    width: f32,
    depth: f32,
) -> Result<(String, String), String> {
    if selected.is_empty() {
        return Err("select at least three ground trackers first".into());
    }
    if !width.is_finite() || width <= 0.0 || !depth.is_finite() || depth <= 0.0 {
        return Err("ground width and depth must be positive numbers".into());
    }
    let wanted: std::collections::BTreeSet<usize> = selected.iter().copied().collect();
    let points: Vec<&crate::engine::tracking3d_export::ExportPoint> = data
        .points
        .iter()
        .filter(|point| wanted.contains(&point.track) && point.world.iter().all(|v| v.is_finite()))
        .collect();
    if points.len() < 3 {
        return Err(format!(
            "only {} of the selected trackers have solved 3D points; select at least three",
            points.len()
        ));
    }

    let mut sum = Vec3::ZERO;
    for point in &points {
        sum += Vec3::new(point.world[0], point.world[1], point.world[2]);
    }
    let centroid = sum / points.len() as f32;
    let vectors: Vec<Vec3> = points
        .iter()
        .map(|point| {
            Vec3::new(point.world[0], point.world[1], point.world[2]) - centroid
        })
        .collect();
    let mut normal = Vec3::ZERO;
    let mut best_area = 0.0f32;
    for (i, first) in vectors.iter().enumerate() {
        for second in vectors.iter().skip(i + 1) {
            let candidate = first.cross(*second);
            let area = candidate.length_squared();
            if area > best_area {
                best_area = area;
                normal = candidate;
            }
        }
    }
    if best_area <= 1e-12 {
        return Err("selected ground trackers are collinear; choose a wider spread".into());
    }
    let normal = normal.normalized();
    let e1 = vectors
        .iter()
        .max_by(|a, b| {
            a.length_squared()
                .partial_cmp(&b.length_squared())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .copied()
        .unwrap_or(Vec3::X)
        .normalized();
    let e2 = normal.cross(e1).normalized();
    if e2.length_squared() <= 1e-12 {
        return Err("selected ground trackers do not define a usable plane".into());
    }

    let mut coords: Vec<(f32, f32)> = vectors
        .iter()
        .map(|v| (v.dot(e1), v.dot(e2)))
        .collect();
    let min_u = coords.iter().map(|c| c.0).fold(f32::INFINITY, f32::min);
    let max_u = coords.iter().map(|c| c.0).fold(f32::NEG_INFINITY, f32::max);
    let min_v = coords.iter().map(|c| c.1).fold(f32::INFINITY, f32::min);
    let max_v = coords.iter().map(|c| c.1).fold(f32::NEG_INFINITY, f32::max);
    let span_u = max_u - min_u;
    let span_v = max_v - min_v;
    if span_u <= 1e-6 || span_v <= 1e-6 {
        return Err("selected ground trackers do not span a 2D area".into());
    }
    let mid_u = (min_u + max_u) * 0.5;
    let mid_v = (min_v + max_v) * 0.5;
    let scale_u = width / span_u;
    let scale_v = depth / span_v;
    for coord in &mut coords {
        coord.0 = (coord.0 - mid_u) * scale_u;
        coord.1 = (coord.1 - mid_v) * scale_v;
    }

    let mut entries = Vec::new();
    let mut counts = vec![0usize; data.frame_count.max(1)];
    for (point, (u, v)) in points.iter().zip(coords.iter()) {
        for observation in &point.observations {
            if observation.x.is_finite()
                && observation.y.is_finite()
                && observation.frame >= data.frame_start
            {
                let relative = (observation.frame - data.frame_start) as usize;
                if relative < counts.len() {
                    counts[relative] += 1;
                }
                entries.push(SurveyEntry {
                    frame: observation.frame,
                    world: [*u, 0.0, *v],
                    x: observation.x,
                    y: observation.y,
                    weight: 1.0,
                });
            }
        }
    }
    entries.sort_by_key(|entry| (entry.frame, (entry.world[0] * 1000.0) as i64));
    let json = serde_json::to_string(&entries)
        .map_err(|e| format!("could not encode ground survey: {e}"))?;
    let sparse = counts
        .iter()
        .enumerate()
        .filter(|(_, count)| **count < MIN_PNP_POINTS)
        .map(|(index, _)| data.frame_start + index as i32)
        .collect::<Vec<_>>();
    let status = format!(
        "{} ground point(s) → {} survey row(s) on {} × {} world units. Minimum {} measured point(s) per frame{}.",
        points.len(),
        entries.len(),
        width,
        depth,
        MIN_PNP_POINTS,
        if sparse.is_empty() {
            String::new()
        } else {
            format!(
                "; too few on frames {}",
                sparse
                    .iter()
                    .map(|frame| frame.to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        }
    );
    Ok((json, status))
}

/// Convert authored project frames into solver-relative frames and reject a
/// table that cannot anchor every frame of the requested solve range.
fn survey_for_solve(
    node: &Node,
    frame_start: i32,
    frame_count: usize,
) -> Result<Vec<SurveyObservation>, String> {
    let mut survey = decode_survey_entries(&node.t("survey_points"))?;
    if survey.is_empty() {
        return Ok(survey);
    }
    let mut counts = vec![0usize; frame_count];
    for observation in &mut survey {
        let relative = observation.frame as i32 - frame_start;
        if relative < 0 || relative >= frame_count as i32 {
            return Err(format!(
                "survey frame {} is outside the solve range {}-{}",
                observation.frame,
                frame_start,
                frame_start + frame_count as i32 - 1
            ));
        }
        observation.frame = relative as usize;
        counts[relative as usize] += 1;
    }
    for (index, count) in counts.iter().enumerate() {
        if *count < MIN_PNP_POINTS {
            return Err(format!(
                "survey needs at least {} measured points on frame {} (found {})",
                MIN_PNP_POINTS,
                frame_start + index as i32,
                count
            ));
        }
    }
    Ok(survey)
}

fn build_solve_overlay(
    tracks: &AdaptedTracks,
    solution: &CameraTrackSolution,
    intrinsics: &crate::engine::tracking3d::CameraIntrinsics,
) -> String {
    let entries: SolveOverlay = tracks
        .observations
        .iter()
        .enumerate()
        .filter_map(|(index, observation)| {
            let frame = tracks.project_frame(observation.frame)?;
            let inlier = solution.inliers.get(index).copied().unwrap_or(false);
            // `observation.x/y` are measured in the distorted source plate.
            // The solver works in rectified space, so redistort the projected
            // point before drawing it or measuring the residual in the Viewer.
            let (px, py, error_px) =
                match (solution.poses[observation.frame], solution.points[observation.track]) {
                    (Some(pose), Some(world)) => match pose.project_distorted(intrinsics, world) {
                        Some([u, v]) => {
                            let dx = (u - observation.x) * intrinsics.width;
                            let dy = (v - observation.y) * intrinsics.height;
                            (u, v, dx.hypot(dy))
                        }
                        None => (observation.x, observation.y, f32::MAX),
                    },
                    _ => (observation.x, observation.y, f32::MAX),
                };
            Some(SolveOverlayEntry {
                frame,
                track: observation.track,
                x: observation.x,
                y: observation.y,
                px,
                py,
                error_px,
                inlier,
            })
        })
        .collect();
    serde_json::to_string(&entries).unwrap_or_default()
}

/// What the solve wrote and how well it fitted the tracks.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraSolveReport {
    pub frame_start: i32,
    pub frame_count: usize,
    pub track_count: usize,
    pub filtered_tracks: usize,
    pub observation_count: usize,
    pub solved_frames: usize,
    pub inliers: usize,
    pub rejected: usize,
    pub rms_error_px: f32,
    /// Focal length actually used by the solve, in millimetres.
    pub focal_mm: f32,
    /// `authored` when Camera Info supplied the lens, `estimated` otherwise.
    pub focal_source: String,
    pub status: String,
    pub per_frame_rms_px: Vec<Option<f32>>,
    pub per_track_rms_px: Vec<Option<f32>>,
    pub unsolved_frames: Vec<usize>,
    pub degenerate: Option<String>,
    pub overlay_json: String,
    /// True when measured survey points anchored the solve in metric space.
    pub survey_anchored: bool,
    pub keys_written: usize,
    pub key_frames: usize,
    pub gaps_filled: usize,
    pub jumps_clamped: usize,
    pub key_every: usize,
    pub export_json: String,
}

impl CameraSolveReport {
    fn from_solution(
        tracks: &AdaptedTracks,
        solution: &CameraTrackSolution,
        settings: &CameraSolveSettings,
    ) -> Self {
        let solved_frames = solution.poses.iter().filter(|p| p.is_some()).count();
        let inliers = solution.inliers.iter().filter(|inlier| **inlier).count();
        let rejected = solution.inliers.len().saturating_sub(inliers);
        let scale_note = if solution.diagnostics.survey_anchored {
            " · survey anchored".to_string()
        } else if solution.diagnostics.scale_note.is_empty() {
            String::new()
        } else {
            format!(" · {}", solution.diagnostics.scale_note)
        };
        let status = format!(
            "solved {} frame(s), {} track(s), {}/{} inliers, RMS {:.2} px{}",
            solved_frames,
            tracks.track_count,
            inliers,
            solution.inliers.len(),
            solution.rms_error_px,
            scale_note
        );
        Self {
            frame_start: tracks.frame_start,
            frame_count: tracks.frame_count,
            track_count: tracks.track_count,
            filtered_tracks: 0,
            observation_count: solution.inliers.len(),
            solved_frames,
            inliers,
            rejected,
            rms_error_px: solution.rms_error_px,
            focal_mm: settings.focal_mm,
            focal_source: if settings.focal_known {
                "authored".into()
            } else {
                "estimated".into()
            },
            status,
            per_frame_rms_px: solution.diagnostics.per_frame_rms_px.clone(),
            per_track_rms_px: solution.diagnostics.per_track_rms_px.clone(),
            unsolved_frames: solution.diagnostics.unsolved_frames.clone(),
            degenerate: solution.diagnostics.degenerate.clone(),
            overlay_json: String::new(),
            survey_anchored: solution.diagnostics.survey_anchored,
            keys_written: 0,
            key_frames: 0,
            gaps_filled: 0,
            jumps_clamped: 0,
            key_every: settings.key_every,
            export_json: String::new(),
        }
    }
}

/// Settings read from the solver node at solve time.
#[derive(Clone, Debug, PartialEq)]
pub struct CameraSolveSettings {
    pub frame_start: i32,
    pub frame_end: i32,
    pub threshold_px: f32,
    pub iterations: usize,
    pub refinement_iterations: usize,
    pub min_shared_tracks: usize,
    pub clear_keys: bool,
    pub write_translation: bool,
    pub write_rotation: bool,
    pub smooth_keys: bool,
    pub key_every: usize,
    pub fill_gaps: bool,
    pub max_jump: f32,
    /// Camera Info tab: when true the authored lens is used verbatim.
    pub focal_known: bool,
    pub focal_mm: f32,
    pub aperture_mm: f32,
    pub radial: [f32; 3],
    pub tangential: [f32; 2],
    pub principal: [f32; 2],
    /// Reject weak tracks after a first solve, then solve again.
    pub filter_enabled: bool,
    pub filter_min_length: usize,
    pub filter_max_error: f32,
    pub filter_max_solve_error: f32,
    /// Tracks the artist explicitly excluded in the per-track table.
    pub excluded_tracks: Vec<usize>,
}

impl CameraSolveSettings {
    /// Read the authored controls, clamped to ranges the solver can use.
    pub fn from_node(node: &Node, fmt: &Format) -> Self {
        let (frame_start, frame_end) = if node.b("use_project_range") {
            (fmt.start, fmt.end)
        } else {
            let start = node.i("range_start");
            let end = node.i("range_end");
            if end < start {
                (start, start)
            } else {
                (start, end)
            }
        };
        Self {
            frame_start,
            frame_end,
            threshold_px: node.f("threshold_px").max(0.1),
            iterations: (node.i("iterations").max(1) as usize).min(512),
            refinement_iterations: (node.i("refinement").max(1) as usize).min(50),
            min_shared_tracks: (node.i("min_tracks").max(4) as usize)
                .min(crate::engine::tracking::MAX_AUTO_TRACKS),
            clear_keys: node.b("clear_keys"),
            write_translation: node.b("write_translation"),
            write_rotation: node.b("write_rotation"),
            smooth_keys: node.b("smooth_keys"),
            key_every: (node.i("key_every").max(1) as usize).min(60),
            fill_gaps: node.b("fill_gaps"),
            max_jump: node.f("max_jump").max(0.0).min(20.0),
            focal_known: node.b("focal_known"),
            focal_mm: node.f("focal").max(1.0).min(1000.0),
            aperture_mm: node.f("aperture").max(1.0).min(100.0),
            radial: [node.f("k1"), node.f("k2"), node.f("k3")],
            tangential: [node.f("p1"), node.f("p2")],
            principal: [node.f("cx"), node.f("cy")],
            filter_enabled: node.b("filter_enabled"),
            filter_min_length: (node.i("filter_min_length").max(2) as usize).min(1000),
            filter_max_error: node.f("filter_max_error").max(0.0),
            filter_max_solve_error: node.f("filter_max_solve_error").max(0.0),
            excluded_tracks: decode_track_indices(&node.t("track_exclusions"))
                .unwrap_or_default(),
        }
    }
}

/// Every `Tracking2D` node reachable from the Tracks socket.
///
/// Walking the whole upstream branch means a solver can sit behind a Null or a
/// Transform without losing its measurements. Only tracker nodes are sampled;
/// other nodes are traversed purely as routing.
pub fn collect_upstream_trackers(graph: &Graph, solver_id: NodeId) -> Vec<NodeId> {
    let Some(solver) = graph.node(solver_id) else {
        return Vec::new();
    };
    let Some(start) = solver.inputs.get(TRACKS_SLOT).copied().flatten() else {
        return Vec::new();
    };
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(node) = graph.node(id) else {
            continue;
        };
        if node.kind == NodeKind::Tracking2D {
            found.push(id);
        }
        for link in node.inputs.iter().rev().flatten() {
            stack.push(*link);
        }
    }
    found
}

/// First `Camera3D` reachable from the CAM socket.
///
/// A Transform 3D parent is traversed so an already rigged camera still
/// resolves. Keys are always written to the camera's own local channels; its
/// parent transform remains as authored.
pub fn resolve_camera_id(graph: &Graph, solver_id: NodeId) -> Option<NodeId> {
    let solver = graph.node(solver_id)?;
    let start = solver.inputs.get(CAMERA_SLOT).copied().flatten()?;
    let mut seen = HashSet::new();
    let mut stack = vec![start];
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let node = graph.node(id)?;
        if node.kind == NodeKind::Camera3D {
            return Some(id);
        }
        for link in node.inputs.iter().rev().flatten() {
            stack.push(*link);
        }
    }
    None
}

/// Channels this solve will write on the camera.
fn output_keys(settings: &CameraSolveSettings) -> Vec<&'static str> {
    let mut keys = Vec::with_capacity(6);
    if settings.write_translation {
        keys.extend_from_slice(&TRANSLATION_KEYS);
    }
    if settings.write_rotation {
        keys.extend_from_slice(&ROTATION_KEYS);
    }
    keys
}

/// One channel-ready camera pose in project frames.
#[derive(Clone, Copy, Debug, PartialEq)]
struct CameraSample {
    frame: i32,
    values: [f32; 6],
}

fn pose_sample(frame: i32, pose: &CameraPose) -> Option<CameraSample> {
    let values = [
        pose.translation.x,
        pose.translation.y,
        pose.translation.z,
        pose.rotation.x,
        pose.rotation.y,
        pose.rotation.z,
    ];
    values
        .iter()
        .all(|value| value.is_finite())
        .then_some(CameraSample { frame, values })
}

/// Lower quartile of absolute per-frame steps. The lower quartile is a more
/// robust "typical step" than the median when a short solve contains one very
/// large outlier: with four steps, a median would split the difference between
/// the outlier and the normal motion and let the bad pose through.
fn typical_abs_step(values: &mut [f32]) -> f32 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    values[values.len() / 4]
}

/// Clamp isolated pose outliers relative to the solve's own typical step.
///
/// `max_jump` is a multiplier of the typical per-frame change, so it works for
/// translation in world units and rotation in degrees without two unrelated
/// thresholds. `0` disables the guard. A small fraction of the total channel
/// range is used as a floor, which keeps a nearly static channel stable
/// without suppressing a genuine slow move.
fn clamp_jumps(samples: &mut [Option<CameraSample>], max_jump: f32) -> usize {
    if !max_jump.is_finite() || max_jump <= 0.0 {
        return 0;
    }
    let mut steps: [Vec<f32>; 6] = [
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
        Vec::new(),
    ];
    let mut first: Option<CameraSample> = None;
    let mut last: Option<CameraSample> = None;
    let mut previous: Option<CameraSample> = None;
    for sample in samples.iter().flatten().copied() {
        if let Some(previous) = previous {
            let gap = (sample.frame - previous.frame).max(1) as f32;
            for channel in 0..6 {
                let step = (sample.values[channel] - previous.values[channel]) / gap;
                if step.is_finite() {
                    steps[channel].push(step.abs());
                }
            }
        }
        if first.is_none() {
            first = Some(sample);
        }
        last = Some(sample);
        previous = Some(sample);
    }
    let (Some(first), Some(last)) = (first, last) else {
        return 0;
    };
    let mut limits = [0.0; 6];
    for channel in 0..6 {
        if steps[channel].is_empty() {
            continue;
        }
        let typical = typical_abs_step(&mut steps[channel]);
        let range = (last.values[channel] - first.values[channel]).abs();
        let scale = typical.max(0.01 * range).max(1e-6);
        limits[channel] = max_jump * scale;
    }

    let mut clamped = 0usize;
    let mut previous: Option<CameraSample> = None;
    for sample in samples.iter_mut().flatten() {
        if let Some(previous) = previous {
            let gap = (sample.frame - previous.frame).max(1) as f32;
            for channel in 0..6 {
                let delta = sample.values[channel] - previous.values[channel];
                let limit = limits[channel] * gap;
                if limit > 0.0 && delta.is_finite() && delta.abs() > limit {
                    sample.values[channel] = previous.values[channel] + delta.signum() * limit;
                    clamped += 1;
                }
            }
        }
        previous = Some(*sample);
    }
    clamped
}

/// Linearly reconstruct unsolved frames between two solved poses. Gaps at the
/// ends of the solve are left alone: there is no measured motion to extrapolate.
fn fill_pose_gaps(samples: &mut [Option<CameraSample>], frames: &[i32]) -> usize {
    let mut filled = 0usize;
    let mut index = 0usize;
    while index < samples.len() {
        if samples[index].is_some() {
            index += 1;
            continue;
        }
        let start = index;
        while index < samples.len() && samples[index].is_none() {
            index += 1;
        }
        if start == 0 || index >= samples.len() {
            continue;
        }
        let (Some(before), Some(after)) = (samples[start - 1], samples[index]) else {
            continue;
        };
        let span = (after.frame - before.frame) as f32;
        if span <= 0.0 {
            continue;
        }
        for slot in start..index {
            let frame = frames[slot];
            let t = ((frame - before.frame) as f32 / span).clamp(0.0, 1.0);
            let mut values = [0.0; 6];
            for channel in 0..6 {
                values[channel] = before.values[channel]
                    + (after.values[channel] - before.values[channel]) * t;
            }
            samples[slot] = Some(CameraSample { frame, values });
            filled += 1;
        }
    }
    filled
}

/// One light smoothing pass over available poses. Endpoints stay exact, and
/// wider time gaps get less weight so a long unsolved stretch is not averaged
/// into a neighbouring pose.
fn smooth_poses(samples: &mut [Option<CameraSample>]) {
    let available: Vec<usize> = samples
        .iter()
        .enumerate()
        .filter_map(|(index, sample)| sample.map(|_| index))
        .collect();
    if available.len() < 3 {
        return;
    }
    let original: Vec<CameraSample> = available.iter().map(|&i| samples[i].unwrap()).collect();
    for position in 1..available.len() - 1 {
        let index = available[position];
        let previous = original[position - 1];
        let current = original[position];
        let next = original[position + 1];
        let before = (current.frame - previous.frame).max(1) as f32;
        let after = (next.frame - current.frame).max(1) as f32;
        let weight_before = 1.0 / before;
        let weight_after = 1.0 / after;
        let weight_current = 1.0;
        let total = weight_before + weight_current + weight_after;
        if let Some(sample) = samples[index].as_mut() {
            for channel in 0..6 {
                let value = (weight_before * previous.values[channel]
                    + weight_current * current.values[channel]
                    + weight_after * next.values[channel])
                    / total;
                if value.is_finite() {
                    sample.values[channel] = value;
                }
            }
        }
    }
}

/// Frames that receive keys after thinning. Endpoints and gap boundaries are
/// always kept so linear interpolation still follows the solved motion.
fn key_indices(samples: &[Option<CameraSample>], every: usize) -> Vec<usize> {
    let available: Vec<usize> = samples
        .iter()
        .enumerate()
        .filter_map(|(index, sample)| sample.map(|_| index))
        .collect();
    let Some(&first) = available.first() else {
        return Vec::new();
    };
    let last = *available.last().unwrap();
    available
        .into_iter()
        .filter(|&index| {
            let boundary = (index > 0 && samples[index - 1].is_none())
                || (index + 1 < samples.len() && samples[index + 1].is_none());
            index == first || index == last || boundary || (index - first) % every.max(1) == 0
        })
        .collect()
}

/// Counters describing how the solver shaped the key stream.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct KeyWriteStats {
    pub keys_written: usize,
    pub frames_written: usize,
    pub gaps_filled: usize,
    pub jumps_clamped: usize,
    pub key_every: usize,
}

/// Write the solved camera as ordinary linear keys.
///
/// The solve first becomes a finite per-frame sample stream, then optional
/// jump clamping, gap filling and smoothing are applied before thinning.
/// Every written value is checked again so a non-finite pose can never poison
/// the camera's animation channels.
pub fn write_camera_keys(
    graph: &mut Graph,
    camera_id: NodeId,
    tracks: &AdaptedTracks,
    solution: &CameraTrackSolution,
    settings: &CameraSolveSettings,
) -> Result<KeyWriteStats, String> {
    let channels = output_keys(settings);
    if channels.is_empty() {
        return Err("enable Write Translation or Write Rotation".into());
    }
    let Some(camera) = graph.node_mut(camera_id) else {
        return Err("target camera no longer exists".into());
    };

    let mut frames = Vec::with_capacity(solution.poses.len());
    let mut samples = Vec::with_capacity(solution.poses.len());
    for (index, pose) in solution.poses.iter().enumerate() {
        let Some(frame) = tracks.project_frame(index) else {
            continue;
        };
        frames.push(frame);
        samples.push(pose.as_ref().and_then(|pose| pose_sample(frame, pose)));
    }

    let jumps_clamped = clamp_jumps(&mut samples, settings.max_jump);
    let gaps_filled = if settings.fill_gaps {
        fill_pose_gaps(&mut samples, &frames)
    } else {
        0
    };
    if settings.smooth_keys {
        smooth_poses(&mut samples);
    }

    if settings.clear_keys {
        for key in &channels {
            if let Some(param) = camera.param_mut(key) {
                param.clear_keys();
            }
        }
    }

    let mut stats = KeyWriteStats {
        key_every: settings.key_every,
        gaps_filled,
        jumps_clamped,
        ..KeyWriteStats::default()
    };
    let values = [
        "translate_x",
        "translate_y",
        "translate_z",
        "rotate_x",
        "rotate_y",
        "rotate_z",
    ];
    for index in key_indices(&samples, settings.key_every) {
        let Some(sample) = samples[index] else {
            continue;
        };
        stats.frames_written += 1;
        for (channel, key) in values.iter().enumerate() {
            let value = sample.values[channel];
            if !channels.contains(key) || !value.is_finite() {
                continue;
            }
            if let Some(param) = camera.param_mut(key) {
                param.set_key(sample.frame as f32, Value::Float(value), Interp::Linear);
                stats.keys_written += 1;
            }
        }
    }
    Ok(stats)
}

fn store_report(graph: &mut Graph, solver_id: NodeId, report: &CameraSolveReport) {
    let Some(solver) = graph.node_mut(solver_id) else {
        return;
    };
    solver.set_text("solve_status", &report.status);
    solver.set_text("solve_overlay", &report.overlay_json);
    solver.set_text("solve_data", &report.export_json);
    for (key, value) in [
        ("solved_frames", report.solved_frames as i32),
        ("inliers", report.inliers as i32),
        ("rejected", report.rejected as i32),
        ("track_count", report.track_count as i32),
        ("filtered_tracks", report.filtered_tracks as i32),
    ] {
        if let Some(param) = solver.param_mut(key) {
            param.value = Value::Int(value);
        }
    }
    if let Some(param) = solver.param_mut("rms_error_px") {
        param.value = Value::Float(report.rms_error_px.min(1e6).max(0.0));
    }
    if let Some(param) = solver.param_mut("focal_estimated") {
        param.value = Value::Float(report.focal_mm.min(1e6).max(0.0));
    }
    solver.set_text("focal_source", &report.focal_source);
    if let Some(param) = solver.param_mut("survey_anchored") {
        param.value = Value::Bool(report.survey_anchored);
    }
}

/// Drop weak tracks and reindex the survivors so the solver sees a compact
/// track table. Both the observations and their source-tracker mapping must be
/// rewritten together, otherwise the point cloud and exports point at the
/// wrong artist-created trackers.
fn apply_track_filters(
    tracks: &AdaptedTracks,
    settings: &CameraSolveSettings,
    evaluation: Option<&CameraTrackSolution>,
) -> (AdaptedTracks, usize) {
    let mut counts = vec![0usize; tracks.track_count];
    for observation in &tracks.observations {
        if observation.track < counts.len() {
            counts[observation.track] += 1;
        }
    }
    let excluded: std::collections::BTreeSet<usize> =
        settings.excluded_tracks.iter().copied().collect();
    let mut keep = vec![true; tracks.track_count];
    for track in 0..tracks.track_count {
        if excluded.contains(&track) {
            keep[track] = false;
            continue;
        }
        if !settings.filter_enabled {
            continue;
        }
        if counts[track] < settings.filter_min_length {
            keep[track] = false;
            continue;
        }
        if let Some(evaluation) = evaluation {
            if let Some(Some(rms)) = evaluation.diagnostics.per_track_rms_px.get(track) {
                if rms.is_finite()
                    && (*rms > settings.filter_max_error
                        || *rms > settings.filter_max_solve_error)
                {
                    keep[track] = false;
                }
            }
        }
    }
    let kept_count = keep.iter().filter(|value| **value).count();
    if kept_count == tracks.track_count {
        return (tracks.clone(), 0);
    }
    if kept_count == 0 {
        return (
            AdaptedTracks {
                observations: Vec::new(),
                frame_count: tracks.frame_count,
                track_count: 0,
                sources: Vec::new(),
                ..tracks.clone()
            },
            tracks.track_count,
        );
    }

    let mut mapping = vec![usize::MAX; tracks.track_count];
    let mut next = 0usize;
    for (old, kept) in keep.iter().enumerate() {
        if *kept {
            mapping[old] = next;
            next += 1;
        }
    }
    let observations: Vec<TrackObservation> = tracks
        .observations
        .iter()
        .filter_map(|observation| {
            let mapped = *mapping.get(observation.track)?;
            (mapped != usize::MAX).then(|| {
                TrackObservation::with_weight(
                    observation.frame,
                    mapped,
                    observation.x,
                    observation.y,
                    observation.weight,
                )
            })
        })
        .collect();

    let mut sources: Vec<TrackSource> = Vec::new();
    let mut offset = 0usize;
    for source in &tracks.sources {
        let end = source.first_track.saturating_add(source.count).min(mapping.len());
        let count = (source.first_track..end)
            .filter(|track| mapping.get(*track).copied().unwrap_or(usize::MAX) != usize::MAX)
            .count();
        if count > 0 {
            sources.push(TrackSource {
                node: source.node,
                first_track: offset,
                count,
            });
            offset += count;
        }
    }

    let mut filtered = tracks.clone();
    filtered.observations = observations;
    filtered.track_count = next;
    filtered.sources = sources;
    // Carry the authored point index through the compaction, otherwise the
    // inspector and the rejected-track clean-up would edit the wrong slots.
    filtered.authored_points = (0..next)
        .map(|new| {
            mapping
                .iter()
                .position(|mapped| *mapped == new)
                .and_then(|old| tracks.authored_points.get(old).copied())
                .unwrap_or(new)
        })
        .collect();
    (filtered, tracks.track_count - next)
}

/// Progress callback for a long camera solve: stage label, done and total.
pub type SolveProgress = Arc<dyn Fn(&str, usize, usize) + Send + Sync>;

/// Run the full solve and write its result to `camera_id`.
///
/// The caller owns camera creation and connection so the node graph stays the
/// single source of truth for which camera is being driven.
pub fn solve_camera_tracker(
    graph: &mut Graph,
    solver_id: NodeId,
    camera_id: NodeId,
    fmt: &Format,
) -> Result<CameraSolveReport, String> {
    solve_camera_tracker_with_progress(graph, solver_id, camera_id, fmt, None)
}

/// Same solve with stage progress reported to a caller, typically a UI worker.
pub fn solve_camera_tracker_with_progress(
    graph: &mut Graph,
    solver_id: NodeId,
    camera_id: NodeId,
    fmt: &Format,
    progress: Option<SolveProgress>,
) -> Result<CameraSolveReport, String> {
    let emit = |stage: &str, done: usize, total: usize| {
        if let Some(report) = &progress {
            report(stage, done, total);
        }
    };
    emit("reading tracks", 0, 4);
    let Some(solver) = graph.node(solver_id) else {
        return Err("solver node no longer exists".into());
    };
    if solver.kind != NodeKind::CameraTracker3D {
        return Err("selected node is not a 3D Camera Tracker".into());
    }
    let settings = CameraSolveSettings::from_node(solver, fmt);
    let tracker_ids = collect_upstream_trackers(graph, solver_id);
    emit("preparing lens", 1, 4);

    let mut intrinsics = {
        let Some(camera) = graph.node(camera_id) else {
            return Err("target camera no longer exists".into());
        };
        if camera.kind != NodeKind::Camera3D {
            return Err("CAM input is not a 3D Camera".into());
        }
        let baked = eval_node(camera, graph, fmt, settings.frame_start as f32);
        intrinsics_from_camera_node(&baked, fmt)
            .ok_or_else(|| "camera needs a perspective lens and a valid format".to_string())?
    };
    // Camera Info overrides the target camera's lens when the artist supplied
    // measured metadata. Otherwise the camera's lens is only a search seed.
    if settings.focal_known {
        intrinsics.focal_mm = settings.focal_mm;
        intrinsics.aperture_mm = settings.aperture_mm;
        intrinsics = intrinsics.with_distortion(
            settings.radial,
            settings.tangential,
            settings.principal,
        );
    }

    let mut tracks = if tracker_ids.is_empty() {
        adapt_solver_own_tracks(graph, solver_id, fmt, settings.frame_start, settings.frame_end)
    } else {
        adapt_tracker_graph(graph, &tracker_ids, fmt, settings.frame_start, settings.frame_end)
    };
    if tracks.frame_count < 2 {
        return Err("solve range needs at least two frames".into());
    }
    if tracks.is_empty() {
        return Err("the Tracks input has no keyed points in the solve range".into());
    }
    let survey = survey_for_solve(solver, tracks.frame_start, tracks.frame_count)?;

    let mut solver_settings = TrackSolverSettings {
        intrinsics,
        robust: RobustOptions {
            threshold_px: settings.threshold_px,
            iterations: settings.iterations,
            min_inliers: 4,
            sample_iterations: 80,
        },
        refinement_iterations: settings.refinement_iterations,
        min_shared_tracks: settings.min_shared_tracks,
        survey,
    };
    let mut filtered_tracks_count = 0usize;
    let mut filter_note: Option<String> = None;
    let has_exclusions = !settings.excluded_tracks.is_empty();
    let needs_evaluation = settings.filter_enabled
        || (!settings.focal_known && !solver_settings.survey.is_empty());
    let mut evaluation = None;
    if needs_evaluation {
        // One seed solve gives solved poses and per-track residuals. The lens
        // is then a cheap one-parameter least squares fit against the survey,
        // and weak tracks can be dropped before the final solve. Without
        // survey points the seed lens is kept: monocular scale is ambiguous.
        emit(
            if settings.filter_enabled || has_exclusions {
                "filtering tracks"
            } else {
                "estimating focal"
            },
            2,
            4,
        );
        evaluation =
            solve_camera_tracks(&tracks.observations, tracks.frame_count, &solver_settings);
        if let Some(candidate) = &evaluation {
            if candidate.diagnostics.degenerate.is_none()
                && !settings.focal_known
            {
                if let Some((focal, _)) =
                    estimate_focal_length(candidate, &solver_settings)
                {
                    solver_settings.intrinsics.focal_mm = focal;
                }
            }
        }
    }
    if settings.filter_enabled || has_exclusions {
        let needed = solver_settings.min_shared_tracks.max(MIN_PNP_POINTS);
        let available = tracks.track_count;
        let (kept, removed) = apply_track_filters(&tracks, &settings, evaluation.as_ref());
        if kept.track_count >= needed || !settings.filter_enabled {
            tracks = kept;
            filtered_tracks_count = removed;
        } else {
            // The quality filter is a heuristic layered on top of the
            // measurements, so it must not be able to turn a solvable project
            // into an unsolvable one. When honouring it would leave too few
            // tracks to bootstrap, keep the authored exclusions and drop only
            // the error gate, then say so. Returning an error here is what made
            // "Remove Rejected Tracks" look like it broke the solve: the real
            // cause was a 0.18 px maximum track error applied to footage that
            // solves at about 1 px, which left 1 of 109 tracks.
            let would_keep = kept.track_count;
            let mut exclusions_only = settings.clone();
            exclusions_only.filter_enabled = false;
            let (kept, removed) = apply_track_filters(&tracks, &exclusions_only, None);
            tracks = kept;
            filtered_tracks_count = removed;
            filter_note = Some(format!(
                "track filter skipped: a {:.2} px maximum track error would keep {would_keep} of {available} track(s), below the {needed} needed to bootstrap",
                settings.filter_max_error
            ));
        }
        if tracks.track_count == 0 {
            return Err(if has_exclusions {
                "every track is excluded".into()
            } else {
                "the track filter removed every track".into()
            });
        }
    }
    emit("solving cameras", 3, 4);
    let solution = crate::engine::tracking3d::solve_camera_tracks_verbose(
        &tracks.observations,
        tracks.frame_count,
        &solver_settings,
    )
    .map_err(|reason| format!("solve failed: {reason}"))?;
    if let Some(reason) = &solution.diagnostics.degenerate {
        return Err(format!("solve rejected: {reason}"));
    }
    let mut report = CameraSolveReport::from_solution(&tracks, &solution, &settings);
    report.filtered_tracks = filtered_tracks_count;
    report.focal_mm = solver_settings.intrinsics.focal_mm;
    report.focal_source = if settings.focal_known {
        "authored".into()
    } else if solver_settings.survey.is_empty() {
        "seed (monocular)".into()
    } else {
        "estimated".into()
    };
    report.status = format!(
        "{} · {} {:.1} mm",
        report.status, report.focal_source, report.focal_mm
    );
    if let Some(note) = filter_note {
        report.status = format!("{} · {note}", report.status);
    }
    report.overlay_json = build_solve_overlay(&tracks, &solution, &solver_settings.intrinsics);
    emit("writing keys", 4, 4);
    let key_stats = write_camera_keys(graph, camera_id, &tracks, &solution, &settings)?;
    report.keys_written = key_stats.keys_written;
    report.key_frames = key_stats.frames_written;
    report.gaps_filled = key_stats.gaps_filled;
    report.jumps_clamped = key_stats.jumps_clamped;
    report.key_every = key_stats.key_every;
    report.status = format!(
        "{} · {} key(s) on {} frame(s) · every {}",
        report.status,
        report.keys_written,
        report.key_frames,
        report.key_every
    );
    let export_data = build_export_data(
        &tracks,
        &solution,
        &solver_settings.intrinsics,
        fmt.fps,
        report.survey_anchored,
    );
    report.export_json = encode_solve_data(&export_data);
    store_report(graph, solver_id, &report);
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::scene::math::Vec3;
    use crate::engine::tracking3d::{CameraIntrinsics, CameraPose};
    use crate::engine::tracking3d_adapter::TRACKER_POINTS_KEY;
    use crate::engine::tracking3d_export::ExportPoint;
    use crate::model::param::MaskPoint;

    fn format() -> Format {
        Format { width: 1280, height: 720, fps: 24.0, start: 1, end: 4 }
    }

    fn add_solver(g: &mut Graph) -> NodeId {
        g.add_node_named(NodeKind::CameraTracker3D, "Tracker", [0.0, 0.0])
    }

    fn add_camera(g: &mut Graph) -> NodeId {
        let id = g.add_node_named(NodeKind::Camera3D, "SolvedCam", [0.0, 0.0]);
        {
            let cam = g.node_mut(id).unwrap();
            cam.set_f("focal", 35.0);
            cam.set_f("aperture", 24.0);
        }
        id
    }

    fn key_dense_tracks(g: &mut Graph, id: NodeId, fmt: &Format) {
        let intrinsics = CameraIntrinsics::new(fmt.width as f32, fmt.height as f32, 35.0, 24.0);
        let world: Vec<Vec3> = (0..15)
            .flat_map(|row| {
                (0..20).map(move |col| {
                    Vec3::new(
                        col as f32 * 0.14 - 1.33,
                        row as f32 * 0.12 - 0.84,
                        -14.0 - ((col + row) % 3) as f32 * 0.8,
                    )
                })
            })
            .collect();
        for f in 0..fmt.end - fmt.start + 1 {
            let pose = CameraPose::new(
                Vec3::new(f as f32 * 1.0, 0.1 * f as f32, 0.0),
                Vec3::new(0.0, f as f32 * 3.0, 0.0),
            );
            let points: Vec<MaskPoint> = world
                .iter()
                .map(|p| MaskPoint::new(pose.project(&intrinsics, *p).unwrap(), 0.0))
                .collect();
            let node = g.node_mut(id).unwrap();
            let param = node.param_mut(TRACKER_POINTS_KEY).unwrap();
            if f == 0 {
                param.value = Value::Points(points.clone());
            }
            param.set_key((fmt.start + f) as f32, Value::Points(points), Interp::Linear);
        }
    }

    #[test]
    fn solve_node_handles_300_tracks_without_panicking() {
        let mut g = Graph::new();
        let fmt = Format { start: 1, end: 5, ..format() };
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "DenseTracks", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        key_dense_tracks(&mut g, track, &fmt);
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let stages: std::sync::Arc<std::sync::Mutex<Vec<String>>> =
            std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = stages.clone();
        let progress: crate::engine::tracking3d_solve::SolveProgress =
            std::sync::Arc::new(move |stage, _, _| {
                recorder.lock().unwrap().push(stage.to_string());
            });
        let report = solve_camera_tracker_with_progress(&mut g, solver, camera, &fmt, Some(progress))
            .expect("300 tracked points must solve through the full node path");
        assert_eq!(report.track_count, 300);
        assert!(report.solved_frames >= 3, "solved {}", report.solved_frames);
        assert!(report.rms_error_px < 5.0, "rms {}", report.rms_error_px);
        assert!(stages.lock().unwrap().len() >= 4);
        assert_eq!(g.node(solver).unwrap().i("track_count") as usize, 300);
        let camera_node = g.node(camera).unwrap();
        assert!(camera_node.param("translate_x").unwrap().keys.len() >= 3);
    }

    fn key_tracks(g: &mut Graph, id: NodeId, fmt: &Format) {
        let intrinsics = CameraIntrinsics::new(fmt.width as f32, fmt.height as f32, 35.0, 24.0);
        let world: Vec<Vec3> = (0..12)
            .map(|i| {
                Vec3::new(
                    (i % 4) as f32 * 1.5 - 2.25,
                    (i / 4) as f32 * 1.6 - 0.8,
                    -14.0 - (i % 3) as f32 * 1.1,
                )
            })
            .collect();
        for f in 0..fmt.end - fmt.start + 1 {
            let pose = CameraPose::new(
                Vec3::new(f as f32 * 0.8, 0.0, 0.0),
                Vec3::new(0.0, f as f32 * 2.0, 0.0),
            );
            let points: Vec<MaskPoint> = world
                .iter()
                .map(|p| MaskPoint::new(pose.project(&intrinsics, *p).unwrap(), 0.0))
                .collect();
            let node = g.node_mut(id).unwrap();
            let param = node.param_mut(TRACKER_POINTS_KEY).unwrap();
            if f == 0 {
                param.value = Value::Points(points.clone());
            }
            param.set_key((fmt.start + f) as f32, Value::Points(points), Interp::Linear);
        }
    }

    #[test]
    fn upstream_helpers_find_tracks_and_camera_through_routing_nodes() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let null = g.add_node_named(NodeKind::Null, "Route", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        let axis = g.add_node_named(NodeKind::Transform3D, "Rig", [0.0, 0.0]);
        g.connect(track, null, 0).unwrap();
        g.connect(null, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, axis, 0).unwrap();
        g.connect(axis, solver, CAMERA_SLOT).unwrap();

        assert_eq!(collect_upstream_trackers(&g, solver), vec![track]);
        assert_eq!(resolve_camera_id(&g, solver), Some(camera));
        assert_eq!((fmt.end - fmt.start + 1) as usize, 4);
    }

    #[test]
    fn write_camera_keys_applies_pose_channels() {
        let mut g = Graph::new();
        let camera = add_camera(&mut g);
        let tracks = AdaptedTracks { frame_start: 1, frame_count: 2, track_count: 4, ..Default::default() };
        let solution = CameraTrackSolution {
            poses: vec![
                Some(CameraPose::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(4.0, 5.0, 6.0))),
                Some(CameraPose::new(Vec3::new(7.0, 8.0, 9.0), Vec3::new(10.0, 11.0, 12.0))),
            ],
            points: Vec::new(),
            inliers: Vec::new(),
            rms_error_px: 0.0,
            iterations: 1,
            diagnostics: Default::default(),
        };
        let settings = CameraSolveSettings {
            frame_start: 1,
            frame_end: 2,
            threshold_px: 3.0,
            iterations: 1,
            refinement_iterations: 1,
            min_shared_tracks: 4,
            clear_keys: false,
            write_translation: true,
            write_rotation: true,
            smooth_keys: false,
            key_every: 1,
            fill_gaps: false,
            max_jump: 0.0,
            focal_known: false,
            focal_mm: 35.0,
            aperture_mm: 24.0,
            radial: [0.0; 3],
            tangential: [0.0; 2],
            principal: [0.5, 0.5],
            filter_enabled: false,
            filter_min_length: 2,
            filter_max_error: 0.0,
            filter_max_solve_error: 0.0,
            excluded_tracks: Vec::new(),
        };
        let stats = write_camera_keys(&mut g, camera, &tracks, &solution, &settings).unwrap();
        assert_eq!(stats.keys_written, 12);
        let node = g.node(camera).unwrap();
        assert_eq!(node.param("translate_x").unwrap().keys.len(), 2);
        assert_eq!(node.param("rotate_z").unwrap().keys[1].frame, 2.0);
        assert_eq!(node.param("translate_y").unwrap().keys[1].value.as_f32(), 8.0);
    }

    fn key_settings(
        smooth_keys: bool,
        key_every: usize,
        fill_gaps: bool,
        max_jump: f32,
    ) -> CameraSolveSettings {
        CameraSolveSettings {
            frame_start: 1,
            frame_end: 5,
            threshold_px: 3.0,
            iterations: 1,
            refinement_iterations: 1,
            min_shared_tracks: 4,
            clear_keys: true,
            write_translation: true,
            write_rotation: true,
            smooth_keys,
            key_every,
            fill_gaps,
            max_jump,
            focal_known: false,
            focal_mm: 35.0,
            aperture_mm: 24.0,
            radial: [0.0; 3],
            tangential: [0.0; 2],
            principal: [0.5, 0.5],
            filter_enabled: false,
            filter_min_length: 2,
            filter_max_error: 0.0,
            filter_max_solve_error: 0.0,
            excluded_tracks: Vec::new(),
        }
    }

    fn pose_x(x: f32) -> CameraPose {
        CameraPose::new(Vec3::new(x, 0.0, 0.0), Vec3::new(0.0, 0.0, 0.0))
    }

    fn solution_from(values: &[Option<f32>]) -> CameraTrackSolution {
        CameraTrackSolution {
            poses: values
                .iter()
                .map(|value| value.map(pose_x))
                .collect(),
            points: Vec::new(),
            inliers: Vec::new(),
            rms_error_px: 0.0,
            iterations: 1,
            diagnostics: Default::default(),
        }
    }

    #[test]
    fn key_shaping_thins_and_keeps_endpoints() {
        let mut g = Graph::new();
        let camera = add_camera(&mut g);
        let tracks = AdaptedTracks { frame_start: 1, frame_count: 5, track_count: 4, ..Default::default() };
        let solution = solution_from(&[Some(0.0), Some(9.0), Some(0.0), Some(9.0), Some(0.0)]);
        let stats = write_camera_keys(
            &mut g,
            camera,
            &tracks,
            &solution,
            &key_settings(false, 2, false, 0.0),
        )
        .unwrap();
        assert_eq!(stats.frames_written, 3, "endpoints plus every second frame");
        let keys = &g.node(camera).unwrap().param("translate_x").unwrap().keys;
        assert_eq!(keys.len(), 3);
        assert_eq!(keys[0].frame, 1.0);
        assert_eq!(keys[1].frame, 3.0);
        assert_eq!(keys[2].frame, 5.0);
        assert!(keys.iter().all(|key| key.interp == Interp::Linear));
    }

    #[test]
    fn key_shaping_smooths_a_single_frame_spike() {
        let mut g = Graph::new();
        let camera = add_camera(&mut g);
        let tracks = AdaptedTracks { frame_start: 1, frame_count: 5, track_count: 4, ..Default::default() };
        let solution = solution_from(&[Some(0.0), Some(2.0), Some(12.0), Some(2.0), Some(4.0)]);
        write_camera_keys(
            &mut g,
            camera,
            &tracks,
            &solution,
            &key_settings(true, 1, false, 0.0),
        )
        .unwrap();
        let keys = &g.node(camera).unwrap().param("translate_x").unwrap().keys;
        assert_eq!(keys.len(), 5);
        assert_eq!(keys[0].value.as_f32(), 0.0, "first key stays exact");
        assert_eq!(keys[4].value.as_f32(), 4.0, "last key stays exact");
        assert!(keys[2].value.as_f32() < 7.0, "spike was smoothed: {:?}", keys[2].value);
    }

    #[test]
    fn key_shaping_fills_an_interior_solved_gap() {
        let mut g = Graph::new();
        let camera = add_camera(&mut g);
        let tracks = AdaptedTracks { frame_start: 1, frame_count: 3, track_count: 4, ..Default::default() };
        let solution = solution_from(&[Some(0.0), None, Some(10.0)]);
        let stats = write_camera_keys(
            &mut g,
            camera,
            &tracks,
            &solution,
            &key_settings(false, 1, true, 0.0),
        )
        .unwrap();
        assert_eq!(stats.gaps_filled, 1);
        assert_eq!(stats.frames_written, 3);
        let keys = &g.node(camera).unwrap().param("translate_x").unwrap().keys;
        assert!((keys[1].value.as_f32() - 5.0).abs() < 1e-4, "gap {:?}", keys[1].value);
    }

    #[test]
    fn key_shaping_clamps_an_isolated_pose_jump() {
        let mut g = Graph::new();
        let camera = add_camera(&mut g);
        let tracks = AdaptedTracks { frame_start: 1, frame_count: 5, track_count: 4, ..Default::default() };
        let solution = solution_from(&[Some(0.0), Some(0.1), Some(50.0), Some(0.2), Some(0.1)]);
        let stats = write_camera_keys(
            &mut g,
            camera,
            &tracks,
            &solution,
            &key_settings(false, 1, false, 3.0),
        )
        .unwrap();
        assert!(stats.jumps_clamped > 0);
        let keys = &g.node(camera).unwrap().param("translate_x").unwrap().keys;
        assert!(keys[2].value.as_f32() < 2.0, "jump {:?}", keys[2].value);
    }

    #[test]
    fn non_finite_pose_channels_are_never_written() {
        let mut g = Graph::new();
        let camera = add_camera(&mut g);
        let tracks = AdaptedTracks { frame_start: 1, frame_count: 3, track_count: 4, ..Default::default() };
        let solution = solution_from(&[Some(0.0), Some(f32::NAN), Some(2.0)]);
        let stats = write_camera_keys(
            &mut g,
            camera,
            &tracks,
            &solution,
            &key_settings(false, 1, false, 0.0),
        )
        .unwrap();
        assert_eq!(stats.frames_written, 2);
        let keys = &g.node(camera).unwrap().param("translate_x").unwrap().keys;
        assert_eq!(keys.len(), 2);
        assert!(keys.iter().all(|key| key.value.as_f32().is_finite()));
    }

    #[test]
    fn solve_node_reports_missing_tracks() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let camera = add_camera(&mut g);
        g.connect(camera, solver, CAMERA_SLOT).unwrap();
        let err = solve_camera_tracker(&mut g, solver, camera, &fmt).unwrap_err();
        assert!(err.contains("no keyed points"), "{err}");
    }

    #[test]
    fn solve_node_uses_tracker_keys_and_stores_its_report() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        key_tracks(&mut g, track, &fmt);
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let report = solve_camera_tracker(&mut g, solver, camera, &fmt)
            .expect("synthetic tracker keys must solve");
        assert_eq!(report.frame_count, 4);
        assert_eq!(report.track_count, 12);
        assert!(report.solved_frames >= 3, "solved {}", report.solved_frames);
        assert!(report.status.contains("monocular scale is arbitrary"));

        let solved = g.node(solver).unwrap();
        assert_eq!(solved.i("solved_frames") as usize, report.solved_frames);
        assert_eq!(solved.i("inliers") as usize, report.inliers);
        assert!(solved.t("solve_status").contains("solved"));
        let overlay = decode_solve_overlay(&solved.t("solve_overlay"));
        assert_eq!(overlay.len(), report.observation_count);
        assert!(overlay.iter().all(|e| e.frame >= fmt.start && e.frame <= fmt.end));
        let export = crate::engine::tracking3d_export::decode_solve_data(&solved.t("solve_data"))
            .expect("solved node must carry an export snapshot");
        assert_eq!(export.frame_count, 4);
        assert_eq!(export.frames.len(), 4);
        assert!(export.frames.iter().any(|frame| frame.solved));
        assert!(!export.points.is_empty());
        let camera = g.node(camera).unwrap();
        assert!(camera.param("translate_x").unwrap().keys.len() >= 3);
        assert!(camera.param("rotate_y").unwrap().keys.len() >= 3);
    }

    fn authored_survey(fmt: &Format) -> String {
        let intrinsics = CameraIntrinsics::new(fmt.width as f32, fmt.height as f32, 35.0, 24.0);
        let world: Vec<Vec3> = (0..12)
            .map(|i| {
                Vec3::new(
                    (i % 4) as f32 * 1.5 - 2.25,
                    (i / 4) as f32 * 1.6 - 0.8,
                    -14.0 - (i % 3) as f32 * 1.1,
                )
            })
            .collect();
        let mut entries = Vec::new();
        for f in 0..fmt.end - fmt.start + 1 {
            let pose = CameraPose::new(
                Vec3::new(f as f32 * 0.8, 0.0, 0.0),
                Vec3::new(0.0, f as f32 * 2.0, 0.0),
            );
            for point in world.iter().take(8) {
                let [x, y] = pose.project(&intrinsics, *point).unwrap();
                entries.push(serde_json::json!({
                    "frame": fmt.start + f,
                    "world": [point.x, point.y, point.z],
                    "x": x,
                    "y": y,
                    "weight": 1.0,
                }));
            }
        }
        serde_json::to_string(&entries).unwrap()
    }

    #[test]
    fn survey_entries_decode_weight_and_reject_non_finite_values() {
        let json = r#"[
            {"frame": 3, "world": [1.0, 2.0, 3.0], "x": 0.25, "y": 0.75},
            {"frame": 4, "world": [2.0, 3.0, 4.0], "x": 0.5, "y": 0.5, "weight": 9.0}
        ]"#;
        let decoded = decode_survey_entries(json).unwrap();
        assert_eq!(decoded.len(), 2);
        assert_eq!(decoded[0].frame, 3);
        assert_eq!(decoded[0].weight, 1.0);
        assert_eq!(decoded[0].world, Vec3::new(1.0, 2.0, 3.0));
        assert!((decoded[1].x - 0.5).abs() < 1e-6);
        assert_eq!(decoded[1].weight, 4.0);

        let bad = r#"[{"frame": 1, "world": [0.0, 0.0, 0.0], "x": 0.5, "y": null}]"#;
        assert!(decode_survey_entries(bad).is_err());
    }

    #[test]
    fn solve_node_uses_survey_constraints_and_reports_metric_scale() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        key_tracks(&mut g, track, &fmt);
        g.node_mut(solver).unwrap().set_text("survey_points", &authored_survey(&fmt));
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let report = solve_camera_tracker(&mut g, solver, camera, &fmt)
            .expect("survey-constrained synthetic tracks must solve");
        assert!(report.survey_anchored);
        assert!(report.status.contains("survey anchored"));
        assert!(!report.status.contains("arbitrary"), "{}", report.status);
        assert!(report.degenerate.is_none());

        let solved = g.node(solver).unwrap();
        assert!(solved.b("survey_anchored"));
        assert!(solved.t("solve_status").contains("survey anchored"));
        assert!(!solved.t("solve_status").contains("arbitrary"));

        let camera = g.node(camera).unwrap();
        let keys = &camera.param("translate_x").unwrap().keys;
        assert_eq!(keys.len(), 4, "survey solve should anchor every frame");
        let last = keys.last().unwrap();
        assert!((last.value.as_f32() - 2.4).abs() < 0.25, "last x {:?}", last.value);
    }

    #[test]
    fn track_filters_reindex_survivors_and_their_source_mapping() {
        let tracks = AdaptedTracks {
            observations: vec![
                TrackObservation::new(0, 0, 0.1, 0.2),
                TrackObservation::new(1, 0, 0.2, 0.2),
                TrackObservation::new(0, 1, 0.6, 0.7),
                TrackObservation::new(1, 1, 0.7, 0.7),
            ],
            frame_count: 2,
            track_count: 2,
            sources: vec![TrackSource { node: 4, first_track: 0, count: 2 }],
            ..AdaptedTracks::default()
        };
        let settings = CameraSolveSettings {
            filter_enabled: true,
            filter_min_length: 2,
            filter_max_error: 0.1,
            filter_max_solve_error: 2.0,
            ..CameraSolveSettings::from_node(
                &Node::new(1, NodeKind::CameraTracker3D, "Tracker".into(), [0.0, 0.0]),
                &format(),
            )
        };
        let evaluation = CameraTrackSolution {
            poses: Vec::new(),
            points: Vec::new(),
            inliers: Vec::new(),
            rms_error_px: 0.0,
            iterations: 0,
            diagnostics: crate::engine::tracking3d::SolveDiagnostics {
                per_track_rms_px: vec![Some(0.05), Some(1.5)],
                ..Default::default()
            },
        };

        let (filtered, removed) = apply_track_filters(&tracks, &settings, Some(&evaluation));
        assert_eq!(removed, 1);
        assert_eq!(filtered.track_count, 1);
        assert!(filtered.observations.iter().all(|o| o.track == 0));
        assert_eq!(filtered.observations.len(), 2);
        assert_eq!(filtered.sources.len(), 1);
        assert_eq!(filtered.sources[0].first_track, 0);
        assert_eq!(filtered.sources[0].count, 1);
    }

    #[test]
    fn track_filter_that_would_destroy_the_solve_is_skipped() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        key_tracks(&mut g, track, &fmt);
        {
            let node = g.node_mut(solver).unwrap();
            node.param_mut("filter_enabled").unwrap().value = Value::Bool(true);
            node.param_mut("filter_min_length").unwrap().value = Value::Int(2);
            // A zero-pixel gate rejects every track. Without the guard this
            // left one track (or none) to bootstrap from, and the solve failed
            // with a message about shared tracks — which pointed at the track
            // count instead of at the filter that had just deleted them.
            node.set_f("filter_max_error", 0.0);
            node.set_f("filter_max_solve_error", 0.0);
        }
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let report =
            solve_camera_tracker(&mut g, solver, camera, &fmt).expect("solve survives the filter");
        assert_eq!(
            report.filtered_tracks, 0,
            "the error gate must be skipped, not applied"
        );
        assert!(
            report.status.contains("track filter skipped"),
            "the status has to say why the filter did not run: {}",
            report.status
        );
        assert!(report.solved_frames > 0);
        assert!(
            !g.node(camera).unwrap().param("translate_x").unwrap().keys.is_empty(),
            "the camera still has to be solved"
        );
    }

    #[test]
    fn solver_names_the_geometry_reason_instead_of_the_track_count() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        // Twelve tracks that never move: every frame is identical, so the
        // solve has no baseline to work with. The failure is geometric, and
        // the message has to say so — the old code answered `None` and the
        // caller invented "need at least 8 shared tracks across two frames"
        // while all twelve were shared by every frame.
        {
            let intrinsics = CameraIntrinsics::new(fmt.width as f32, fmt.height as f32, 35.0, 24.0);
            let pose = CameraPose::new(Vec3::ZERO, Vec3::ZERO);
            let points: Vec<MaskPoint> = (0..12)
                .map(|i| {
                    let world = Vec3::new(
                        (i % 4) as f32 * 1.5 - 2.25,
                        (i / 4) as f32 * 1.6 - 0.8,
                        -14.0,
                    );
                    MaskPoint::new(pose.project(&intrinsics, world).unwrap(), 0.0)
                })
                .collect();
            let param = g
                .node_mut(track)
                .unwrap()
                .param_mut(TRACKER_POINTS_KEY)
                .unwrap();
            for f in fmt.start..=fmt.end {
                param.set_key(f as f32, Value::Points(points.clone()), Interp::Linear);
            }
        }
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let err = solve_camera_tracker(&mut g, solver, camera, &fmt).unwrap_err();
        assert!(
            err.contains("triangulated") || err.contains("cannot constrain depth"),
            "the message has to name the geometry: {err}"
        );
        assert!(
            !err.contains("shared tracks"),
            "the message must not blame the track count: {err}"
        );
    }

    #[test]
    fn track_index_lists_are_sorted_unique_and_validated() {
        assert_eq!(decode_track_indices("").unwrap(), Vec::<usize>::new());
        assert_eq!(
            decode_track_indices("[3, 1, 3, 2]").unwrap(),
            vec![1, 2, 3]
        );
        assert_eq!(encode_track_indices(&[3, 1, 3, 2]), "[1,2,3]");
        assert!(decode_track_indices("{ not json").is_err());
    }

    #[test]
    fn explicit_track_exclusions_apply_without_error_filtering() {
        let tracks = AdaptedTracks {
            observations: vec![
                TrackObservation::new(0, 0, 0.1, 0.2),
                TrackObservation::new(1, 0, 0.2, 0.2),
                TrackObservation::new(0, 1, 0.6, 0.7),
                TrackObservation::new(1, 1, 0.7, 0.7),
            ],
            frame_count: 2,
            track_count: 2,
            sources: vec![TrackSource { node: 4, first_track: 0, count: 2 }],
            ..AdaptedTracks::default()
        };
        let settings = CameraSolveSettings {
            filter_enabled: false,
            excluded_tracks: vec![1],
            ..CameraSolveSettings::from_node(
                &Node::new(1, NodeKind::CameraTracker3D, "Tracker".into(), [0.0, 0.0]),
                &format(),
            )
        };
        let (filtered, removed) = apply_track_filters(&tracks, &settings, None);
        assert_eq!(removed, 1);
        assert_eq!(filtered.track_count, 1);
        assert!(filtered.observations.iter().all(|o| o.track == 0));
    }

    #[test]
    fn ground_survey_flattens_selected_tracks_onto_a_scaled_plane() {
        use crate::engine::tracking3d_export::{ExportObservation, ExportPoint};

        let observation = |frame| ExportObservation {
            frame,
            x: 0.1 * frame as f32,
            y: 0.2 * frame as f32,
            inlier: true,
        };
        let point = |track, world: [f32; 3]| ExportPoint {
            track,
            node: None,
            point: Some(track),
            world,
            rms_px: Some(0.01),
            observations: vec![observation(1), observation(2)],
        };
        let data = SolveExportData {
            version: 1,
            width: 1920.0,
            height: 1080.0,
            focal_mm: 50.0,
            aperture_mm: 36.0,
            radial: [0.0; 3],
            tangential: [0.0; 2],
            principal: [0.5, 0.5],
            fps: 24.0,
            frame_start: 1,
            frame_count: 2,
            survey_anchored: false,
            frames: Vec::new(),
            points: vec![
                point(0, [0.0, 0.0, 0.0]),
                point(1, [2.0, 0.0, 0.0]),
                point(2, [0.0, 0.0, 2.0]),
                point(3, [2.0, 0.0, 2.0]),
            ],
            sources: Vec::new(),
        };
        let (json, status) = build_ground_survey(&data, &[0, 1, 2, 3], 20.0, 10.0).unwrap();
        let rows = decode_survey_entries(&json).unwrap();
        assert_eq!(rows.len(), 8);
        assert!(rows.iter().all(|row| row.world.y.abs() < 1e-4));
        let span_x = rows.iter().map(|r| r.world.x).fold(f32::INFINITY, f32::min)
            ..=rows.iter().map(|r| r.world.x).fold(f32::NEG_INFINITY, f32::max);
        let span_z = rows.iter().map(|r| r.world.z).fold(f32::INFINITY, f32::min)
            ..=rows.iter().map(|r| r.world.z).fold(f32::NEG_INFINITY, f32::max);
        let width = span_x.end() - span_x.start();
        let depth = span_z.end() - span_z.start();
        assert!((width - 20.0).abs() < 0.01 || (depth - 20.0).abs() < 0.01);
        assert!((width - 10.0).abs() < 0.01 || (depth - 10.0).abs() < 0.01);
        assert!(status.contains("4 ground point(s)"));
        assert!(build_ground_survey(&data, &[], 20.0, 10.0).is_err());
    }

    #[test]
    fn solve_reports_progress_stages_to_its_caller() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        key_tracks(&mut g, track, &fmt);
        // Survey points make the focal-estimation stage run as well.
        g.node_mut(solver)
            .unwrap()
            .set_text("survey_points", &authored_survey(&fmt));
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = seen.clone();
        let progress: SolveProgress = Arc::new(move |stage, done, total| {
            recorder
                .lock()
                .unwrap()
                .push((stage.to_string(), done, total));
        });
        solve_camera_tracker_with_progress(&mut g, solver, camera, &fmt, Some(progress))
            .expect("solve with progress");

        let stages: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(stage, _, _)| stage.clone())
            .collect();
        assert!(stages.contains(&"reading tracks".to_string()));
        assert!(stages.contains(&"estimating focal".to_string()));
        assert!(stages.contains(&"solving cameras".to_string()));
        assert!(stages.contains(&"writing keys".to_string()));
    }

    #[test]
    fn authored_camera_info_lens_is_used_without_estimation() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g); // 35 mm, 24 mm film back
        key_tracks(&mut g, track, &fmt);
        {
            let node = g.node_mut(solver).unwrap();
            node.param_mut("focal_known").unwrap().value = Value::Bool(true);
            node.set_f("focal", 35.0);
            node.set_f("aperture", 24.0);
        }
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let report = solve_camera_tracker(&mut g, solver, camera, &fmt).unwrap();
        assert_eq!(report.focal_source, "authored");
        assert!((report.focal_mm - 35.0).abs() < 1e-6);
        assert!((g.node(solver).unwrap().f("focal_estimated") - 35.0).abs() < 1e-6);
        assert!((g.node(camera).unwrap().f("focal") - 35.0).abs() < 1e-6);
    }

    #[test]
    fn solve_node_rejects_malformed_survey_before_writing_keys() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let track = g.add_node_named(NodeKind::Tracking2D, "Track1", [0.0, 0.0]);
        let camera = add_camera(&mut g);
        key_tracks(&mut g, track, &fmt);
        g.node_mut(solver).unwrap().set_text("survey_points", "{ not json");
        g.connect(track, solver, TRACKS_SLOT).unwrap();
        g.connect(camera, solver, CAMERA_SLOT).unwrap();

        let err = solve_camera_tracker(&mut g, solver, camera, &fmt).unwrap_err();
        assert!(err.contains("Survey Points"), "{err}");
        assert!(g.node(camera).unwrap().param("translate_x").unwrap().keys.is_empty());
    }

    #[test]
    fn unified_solver_solves_its_own_2d_points() {
        let mut g = Graph::new();
        let fmt = format();
        let solver = add_solver(&mut g);
        let camera = add_camera(&mut g);
        // No Tracking 2D node and no Tracks link: the curve lives in the
        // solver itself, as it does after Auto Track in the unified tool.
        key_tracks(&mut g, solver, &fmt);

        let report = solve_camera_tracker(&mut g, solver, camera, &fmt)
            .expect("the unified node's own points must solve");
        assert_eq!(report.solved_frames, (fmt.end - fmt.start + 1) as usize);
        assert!(report.track_count >= 4);
        assert_eq!(report.focal_source, "seed (monocular)");
        assert!(report.focal_mm > 0.0);
        assert!(
            g.node(camera).unwrap().param("translate_x").unwrap().keys.len() >= 2
        );
    }

    fn export_point(track: usize, rms: Option<f32>, inliers: usize, observations: usize) -> ExportPoint {
        ExportPoint {
            track,
            node: None,
            point: None,
            world: [track as f32, 0.0, -10.0],
            rms_px: rms,
            observations: (0..observations)
                .map(|frame| crate::engine::tracking3d_export::ExportObservation {
                    frame: frame as i32,
                    x: 0.5,
                    y: 0.5,
                    inlier: frame < inliers,
                })
                .collect(),
        }
    }

    fn export_data(points: Vec<ExportPoint>) -> SolveExportData {
        SolveExportData {
            version: 1,
            width: 1920.0,
            height: 1080.0,
            focal_mm: 50.0,
            aperture_mm: 36.0,
            radial: [0.0; 3],
            tangential: [0.0; 2],
            principal: [0.5, 0.5],
            fps: 24.0,
            frame_start: 1,
            frame_count: 4,
            survey_anchored: false,
            frames: Vec::new(),
            points,
            sources: Vec::new(),
        }
    }

    #[test]
    fn classify_tracks_separates_the_three_rejection_reasons() {
        let data = export_data(vec![
            // Usable: plenty of inliers and a small residual.
            export_point(0, Some(0.4), 4, 4),
            // No inlier survived, so the residual is absent.
            export_point(1, None, 0, 4),
            // Inliers exist but the track still sits at the gate.
            export_point(2, Some(3.0), 4, 4),
        ]);
        // Track 3 never produced a point at all.
        let verdicts = classify_tracks(&data, 4, 3.0);
        assert_eq!(verdicts.len(), 4);
        assert_eq!(verdicts[0], None);
        assert_eq!(verdicts[1], Some(TrackRejection::NoInlier));
        assert_eq!(verdicts[2], Some(TrackRejection::AboveThreshold));
        assert_eq!(verdicts[3], Some(TrackRejection::NoPoint));
        assert_eq!(rejected_track_ids(&data, 4, 3.0), vec![1, 2, 3]);
    }

    #[test]
    fn classify_tracks_keeps_a_track_just_under_the_gate() {
        let data = export_data(vec![export_point(0, Some(2.99), 3, 4)]);
        assert_eq!(classify_tracks(&data, 1, 3.0), vec![None]);
        assert!(rejected_track_ids(&data, 1, 3.0).is_empty());
    }

    /// Build a solver node whose point curve is keyed across `frames` and holds
    /// `count` tracks, so pruning has to rewrite every keyframe in step.
    fn solver_with_keyed_points(count: usize, frames: usize) -> Node {
        let mut g = Graph::new();
        let id = add_solver(&mut g);
        let node = g.node_mut(id).unwrap();
        let param = node.param_mut(TRACKER_POINTS_KEY).unwrap();
        let points: Vec<MaskPoint> = (0..count)
            .map(|i| MaskPoint::new([0.05 + i as f32 * 0.01, 0.5], 0.0))
            .collect();
        param.value = Value::Points(points.clone());
        for f in 0..frames {
            param.set_key((1 + f) as f32, Value::Points(points.clone()), Interp::Linear);
        }
        g.node(id).unwrap().clone()
    }

    fn point_count_at(node: &Node, frame: f32) -> usize {
        match node.param(TRACKER_POINTS_KEY).unwrap().value_at(frame) {
            Value::Points(points) => points.len(),
            _ => 0,
        }
    }

    #[test]
    fn prune_rejected_tracks_rewrites_every_keyframe_and_remaps_indices() {
        let mut node = solver_with_keyed_points(6, 3);
        // Tracks 0 and 1 usable, 2 has no inlier, 3 has no point, 4 sits at the
        // gate, 5 usable.
        let data = export_data(vec![
            export_point(0, Some(0.3), 3, 3),
            export_point(1, Some(0.2), 3, 3),
            export_point(2, None, 0, 3),
            export_point(4, Some(4.0), 3, 3),
            export_point(5, Some(0.25), 3, 3),
        ]);
        node.set_text("solve_data", &encode_solve_data(&data));
        node.set_text("track_count", "6");
        if let Some(p) = node.param_mut("track_count") {
            p.value = Value::Int(6);
        }
        if let Some(p) = node.param_mut("threshold_px") {
            p.value = Value::Float(3.0);
        }
        // Old 3 is removed and must drop out; old 5 is kept and must land on
        // its new index 2, because 2, 3 and 4 all disappeared.
        node.set_text("track_exclusions", "[3,5]");
        node.set_text("ground_tracks", "[5]");

        let report = prune_rejected_tracks(&mut node).expect("prune must succeed");
        assert_eq!(report.removed, 3, "tracks 2, 3 and 4 are rejected");
        assert_eq!(report.skipped_upstream, 0);

        // 6 tracks minus 3 removed, in the static value and in every key.
        assert_eq!(point_count_at(&node, 1.0), 3);
        assert_eq!(point_count_at(&node, 2.0), 3);
        assert_eq!(point_count_at(&node, 3.0), 3);

        // Old 5 -> new 2; old 3 was deleted, so only [2] remains in each list.
        assert_eq!(node.t("track_exclusions"), "[2]");
        assert_eq!(node.t("ground_tracks"), "[2]");
        assert_eq!(node.i("track_count"), 3);

        // The snapshot described the old numbering, so it must be cleared.
        assert!(node.t("solve_data").is_empty());
        assert!(node.t("solve_overlay").is_empty());
        assert!(node.t("solve_status").contains("removed 3"));
    }

    #[test]
    fn prune_rejected_tracks_is_a_no_op_when_everything_is_healthy() {
        let mut node = solver_with_keyed_points(3, 2);
        let data = export_data(vec![
            export_point(0, Some(0.2), 3, 3),
            export_point(1, Some(0.3), 3, 3),
            export_point(2, Some(0.1), 3, 3),
        ]);
        node.set_text("solve_data", &encode_solve_data(&data));
        if let Some(p) = node.param_mut("track_count") {
            p.value = Value::Int(3);
        }
        if let Some(p) = node.param_mut("threshold_px") {
            p.value = Value::Float(3.0);
        }
        let report = prune_rejected_tracks(&mut node).expect("prune must succeed");
        assert_eq!(report, PruneReport::default());
        assert_eq!(point_count_at(&node, 1.0), 3);
        // A healthy solve must keep its table so the artist can still inspect it.
        assert!(!node.t("solve_data").is_empty());
    }

    #[test]
    fn prune_rejected_tracks_refuses_without_a_solve() {
        let mut node = solver_with_keyed_points(3, 2);
        let err = prune_rejected_tracks(&mut node).unwrap_err();
        assert!(err.contains("solve the camera"), "{err}");
        assert_eq!(point_count_at(&node, 1.0), 3);
    }

}
