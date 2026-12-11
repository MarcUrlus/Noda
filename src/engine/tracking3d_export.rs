//! Interchange exports for a solved `3D Camera Tracker`.
//!
//! The solver stores a compact, serialisable snapshot of its own result on the
//! node. This module turns that snapshot into plain-text formats used by other
//! applications. It deliberately does not know about the UI or the file
//! dialog: every format is a pure `String` so it can be regression-tested.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use crate::engine::scene::math::Vec3;
use crate::engine::tracking3d::{
    CameraIntrinsics, CameraPose, CameraTrackSolution,
};
use crate::engine::tracking3d_adapter::{AdaptedTracks, TrackSource};
use crate::model::NodeId;

/// Which file set the artist asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraExportKind {
    Csv,
    PointsCsv,
    Blender,
    Colmap,
}

impl CameraExportKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Csv => "CSV",
            Self::PointsCsv => "Points CSV",
            Self::Blender => "Blender Python",
            Self::Colmap => "COLMAP",
        }
    }
}

/// One normalised image observation of a triangulated point.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportObservation {
    pub frame: i32,
    pub x: f32,
    pub y: f32,
    pub inlier: bool,
}

/// One solved 3D point and the tracks that observed it.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportPoint {
    pub track: usize,
    /// Authored `Tracking 2D` node that produced this point, when known.
    #[serde(default)]
    pub node: Option<NodeId>,
    /// Index of the point inside that tracker's point list.
    #[serde(default)]
    pub point: Option<usize>,
    pub world: [f32; 3],
    pub rms_px: Option<f32>,
    pub observations: Vec<ExportObservation>,
}

/// One camera pose in the solve range.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ExportFrame {
    pub frame: i32,
    pub solved: bool,
    /// `tx, ty, tz, rx, ry, rz` in Noda world units and ZXY degrees.
    pub pose: [f32; 6],
    pub rms_px: Option<f32>,
    pub inliers: usize,
}

/// Everything an interchange format needs, stored on the solver node as JSON.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SolveExportData {
    pub version: u32,
    pub width: f32,
    pub height: f32,
    pub focal_mm: f32,
    pub aperture_mm: f32,
    pub radial: [f32; 3],
    pub tangential: [f32; 2],
    pub principal: [f32; 2],
    pub fps: f32,
    pub frame_start: i32,
    pub frame_count: usize,
    pub survey_anchored: bool,
    pub frames: Vec<ExportFrame>,
    pub points: Vec<ExportPoint>,
    /// Mapping from solver track ids to authored tracker point indices.
    #[serde(default)]
    pub sources: Vec<TrackSource>,
}

pub fn encode_solve_data(data: &SolveExportData) -> String {
    serde_json::to_string(data).unwrap_or_default()
}

/// A corrupt or older project has no usable export snapshot; the artist can
/// still solve again. Decoding never panics on project data.
pub fn decode_solve_data(json: &str) -> Option<SolveExportData> {
    if json.trim().is_empty() {
        return None;
    }
    serde_json::from_str(json).ok()
}

/// Capture the solve before it is written to camera keys.
///
/// Exports work from this snapshot rather than re-reading animation curves,
/// because thinning and smoothing are key-writing choices: an export should
/// still describe the solver's measured result.
pub fn build_export_data(
    tracks: &AdaptedTracks,
    solution: &CameraTrackSolution,
    intrinsics: &CameraIntrinsics,
    fps: f32,
    survey_anchored: bool,
) -> SolveExportData {
    let lens = intrinsics.sanitised();
    let frame_count = solution.poses.len().min(tracks.frame_count);
    let mut inlier_counts = vec![0usize; frame_count];
    for (index, observation) in tracks.observations.iter().enumerate() {
        if solution.inliers.get(index).copied().unwrap_or(false)
            && observation.frame < frame_count
        {
            inlier_counts[observation.frame] += 1;
        }
    }

    let frames = (0..frame_count)
        .map(|index| {
            let frame = tracks
                .project_frame(index)
                .unwrap_or(tracks.frame_start + index as i32);
            let pose = solution.poses.get(index).copied().flatten();
            let pose = [
                pose.map(|p| p.translation.x).unwrap_or(0.0),
                pose.map(|p| p.translation.y).unwrap_or(0.0),
                pose.map(|p| p.translation.z).unwrap_or(0.0),
                pose.map(|p| p.rotation.x).unwrap_or(0.0),
                pose.map(|p| p.rotation.y).unwrap_or(0.0),
                pose.map(|p| p.rotation.z).unwrap_or(0.0),
            ];
            let solved = pose.iter().all(|value| value.is_finite())
                && solution.poses.get(index).copied().flatten().is_some();
            ExportFrame {
                frame,
                solved,
                pose,
                rms_px: solution.diagnostics.per_frame_rms_px.get(index).copied().flatten(),
                inliers: inlier_counts[index],
            }
        })
        .collect();

    let mut observations_by_track: BTreeMap<usize, Vec<ExportObservation>> = BTreeMap::new();
    for (index, observation) in tracks.observations.iter().enumerate() {
        let frame = tracks
            .project_frame(observation.frame)
            .unwrap_or(tracks.frame_start + observation.frame as i32);
        observations_by_track
            .entry(observation.track)
            .or_default()
            .push(ExportObservation {
                frame,
                x: observation.x,
                y: observation.y,
                inlier: solution.inliers.get(index).copied().unwrap_or(false),
            });
    }

    let points = solution
        .points
        .iter()
        .enumerate()
        .filter_map(|(track, point)| {
            let point = (*point)?;
            let world = [point.x, point.y, point.z];
            if !world.iter().all(|value| value.is_finite()) {
                return None;
            }
            let source = tracks
                .sources
                .iter()
                .find_map(|entry| entry.point_index(track).map(|point| (entry.node, point)));
            // `sources` only knows the compacted block, which stops matching
            // the authored curve once the solver filters or excludes tracks.
            // Prefer the explicit authored index when the adapter recorded it.
            let authored = tracks
                .authored_points
                .get(track)
                .copied()
                .or_else(|| source.map(|(_, point)| point));
            Some(ExportPoint {
                track,
                node: source.map(|(node, _)| node),
                point: authored,
                world,
                rms_px: solution.diagnostics.per_track_rms_px.get(track).copied().flatten(),
                observations: observations_by_track.remove(&track).unwrap_or_default(),
            })
        })
        .collect();

    SolveExportData {
        version: 1,
        width: lens.width,
        height: lens.height,
        focal_mm: lens.focal_mm,
        aperture_mm: lens.aperture_mm,
        radial: lens.radial,
        tangential: lens.tangential,
        principal: lens.principal,
        fps: if fps.is_finite() && fps > 0.0 { fps } else { 24.0 },
        frame_start: tracks.frame_start,
        frame_count,
        survey_anchored,
        frames,
        points,
        sources: tracks.sources.clone(),
    }
}

fn number(value: f32) -> String {
    if value.is_finite() {
        format!("{value:.6}")
    } else {
        "0.000000".to_string()
    }
}

fn pose_matrix(pose: &[f32; 6]) -> [[f32; 3]; 3] {
    let camera = CameraPose::new(
        Vec3::new(pose[0], pose[1], pose[2]),
        Vec3::new(pose[3], pose[4], pose[5]),
    );
    let m = camera.world_matrix().0;
    [
        [m[0][0], m[0][1], m[0][2]],
        [m[1][0], m[1][1], m[1][2]],
        [m[2][0], m[2][1], m[2][2]],
    ]
}

fn transpose(matrix: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    [
        [matrix[0][0], matrix[1][0], matrix[2][0]],
        [matrix[0][1], matrix[1][1], matrix[2][1]],
        [matrix[0][2], matrix[1][2], matrix[2][2]],
    ]
}

fn multiply(a: [[f32; 3]; 3], b: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            for inner in 0..3 {
                out[row][column] += a[row][inner] * b[inner][column];
            }
        }
    }
    out
}

fn transform(matrix: [[f32; 3]; 3], vector: [f32; 3]) -> [f32; 3] {
    [
        matrix[0][0] * vector[0] + matrix[0][1] * vector[1] + matrix[0][2] * vector[2],
        matrix[1][0] * vector[0] + matrix[1][1] * vector[1] + matrix[1][2] * vector[2],
        matrix[2][0] * vector[0] + matrix[2][1] * vector[1] + matrix[2][2] * vector[2],
    ]
}

/// Noda is +Y up; Blender is +Z up. `(x, y, z) -> (x, -z, y)`.
const NODA_TO_BLENDER: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]];

fn blender_rotation(noda: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    multiply(multiply(NODA_TO_BLENDER, noda), transpose(NODA_TO_BLENDER))
}

/// COLMAP looks down +Z while Noda looks down -Z, so flip the camera's local
/// Y/Z axes while keeping the world frame.
const NODA_TO_COLMAP_CAMERA: [[f32; 3]; 3] =
    [[1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]];

/// World-to-camera rotation used by COLMAP's `qw qx qy qz` convention.
fn colmap_rotation(noda: [[f32; 3]; 3]) -> [[f32; 3]; 3] {
    multiply(NODA_TO_COLMAP_CAMERA, transpose(noda))
}

fn quaternion(matrix: [[f32; 3]; 3]) -> [f32; 4] {
    let m = matrix;
    let trace = m[0][0] + m[1][1] + m[2][2];
    let mut q = if trace > 0.0 {
        let s = 0.5 / (trace + 1.0).sqrt();
        [
            0.25 / s,
            (m[2][1] - m[1][2]) * s,
            (m[0][2] - m[2][0]) * s,
            (m[1][0] - m[0][1]) * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = 2.0 * (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt();
        [
            (m[2][1] - m[1][2]) / s,
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = 2.0 * (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt();
        [
            (m[0][2] - m[2][0]) / s,
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
        ]
    } else {
        let s = 2.0 * (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt();
        [
            (m[1][0] - m[0][1]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
        ]
    };
    let length = (q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]).sqrt();
    if length.is_finite() && length > 1e-8 {
        for value in &mut q {
            *value /= length;
        }
    }
    if q[0] < 0.0 {
        for value in &mut q {
            *value = -*value;
        }
    }
    q
}

/// Generic frame-by-frame camera channel table.
pub fn export_csv(data: &SolveExportData) -> String {
    let mut out = String::from(
        "frame,time_seconds,solved,translate_x,translate_y,translate_z,rotate_x,rotate_y,rotate_z,rms_px,inliers\n",
    );
    for frame in &data.frames {
        let seconds = (frame.frame - data.frame_start) as f32 / data.fps;
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{},{},{}",
            frame.frame,
            number(seconds),
            frame.solved,
            number(frame.pose[0]),
            number(frame.pose[1]),
            number(frame.pose[2]),
            number(frame.pose[3]),
            number(frame.pose[4]),
            number(frame.pose[5]),
            frame.rms_px.map(number).unwrap_or_default(),
            frame.inliers,
        );
    }
    out
}

/// Triangulated point cloud with a link back to the authored 2D tracker point.
pub fn export_points_csv(data: &SolveExportData) -> String {
    let mut out = String::from(
        "point_id,tracker_node,tracker_point,x,y,z,rms_px,inlier_observations,observations\n",
    );
    for point in &data.points {
        let inliers = point.observations.iter().filter(|o| o.inlier).count();
        let _ = writeln!(
            out,
            "{},{},{},{},{},{},{},{},{}",
            point.track,
            point.node.map(|node| node.to_string()).unwrap_or_default(),
            point.point.map(|index| index.to_string()).unwrap_or_default(),
            number(point.world[0]),
            number(point.world[1]),
            number(point.world[2]),
            point.rms_px.map(number).unwrap_or_default(),
            inliers,
            point.observations.len(),
        );
    }
    out
}

/// A self-contained Blender script that rebuilds the camera, lens and linear
/// keyframes. Matrix keys avoid Euler-order conversion entirely.
pub fn export_blender(data: &SolveExportData) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Generated by Noda 3D Camera Tracker. Run in Blender's Scripting workspace.");
    let _ = writeln!(out, "import bpy");
    let _ = writeln!(out);
    let _ = writeln!(out, "scene = bpy.context.scene");
    let _ = writeln!(out, "scene.render.resolution_x = {}", data.width.round() as i32);
    let _ = writeln!(out, "scene.render.resolution_y = {}", data.height.round() as i32);
    let _ = writeln!(out, "scene.render.resolution_percentage = 100");
    let _ = writeln!(out, "scene.render.fps = {}", data.fps.round() as i32);
    let _ = writeln!(out, "camera_data = bpy.data.cameras.new('NodaSolvedCamera')");
    let _ = writeln!(out, "camera_data.lens = {}", number(data.focal_mm));
    let _ = writeln!(out, "camera_data.sensor_fit = 'HORIZONTAL'");
    let _ = writeln!(out, "camera_data.sensor_width = {}", number(data.aperture_mm));
    let _ = writeln!(out, "camera_data.shift_x = {}", number(0.5 - data.principal[0]));
    let _ = writeln!(out, "camera_data.shift_y = {}", number(data.principal[1] - 0.5));
    for (name, value) in [
        ("lens_distortion_k1", data.radial[0]),
        ("lens_distortion_k2", data.radial[1]),
        ("lens_distortion_k3", data.radial[2]),
        ("lens_distortion_p1", data.tangential[0]),
        ("lens_distortion_p2", data.tangential[1]),
    ] {
        let _ = writeln!(
            out,
            "if hasattr(camera_data, '{name}'):\n    camera_data.{name} = {}",
            number(value)
        );
    }
    let _ = writeln!(out, "camera = bpy.data.objects.new('NodaSolvedCamera', camera_data)");
    let _ = writeln!(out, "scene.collection.objects.link(camera)");
    let _ = writeln!(out, "scene.camera = camera");
    let _ = writeln!(out, "camera.rotation_mode = 'QUATERNION'");
    let _ = writeln!(out);
    for frame in data.frames.iter().filter(|frame| frame.solved) {
        let rotation = quaternion(blender_rotation(pose_matrix(&frame.pose)));
        let location = [frame.pose[0], -frame.pose[2], frame.pose[1]];
        let _ = writeln!(
            out,
            "camera.rotation_quaternion = ({}, {}, {}, {})",
            number(rotation[0]), number(rotation[1]), number(rotation[2]), number(rotation[3]),
        );
        let _ = writeln!(out, "camera.location = ({}, {}, {})", number(location[0]), number(location[1]), number(location[2]));
        let _ = writeln!(out, "camera.keyframe_insert(data_path='location', frame={})", frame.frame);
        let _ = writeln!(out, "camera.keyframe_insert(data_path='rotation_quaternion', frame={})", frame.frame);
    }
    let _ = writeln!(out);
    let _ = writeln!(out, "if camera.animation_data and camera.animation_data.action:");
    let _ = writeln!(out, "    for curve in camera.animation_data.action.fcurves:");
    let _ = writeln!(out, "        for key in curve.keyframe_points:");
    let _ = writeln!(out, "            key.interpolation = 'LINEAR'");
    out
}

/// COLMAP's three text files. Unsolved frames are omitted so every `IMAGE_ID`
/// has a real pose; observations on those frames are omitted too.
pub fn export_colmap(data: &SolveExportData) -> (String, String, String) {
    let lens = CameraIntrinsics::new(data.width, data.height, data.focal_mm, data.aperture_mm)
        .with_distortion(data.radial, data.tangential, data.principal)
        .sanitised();
    let focal = lens.focal_mm * lens.width / lens.aperture_mm;
    let cx = lens.principal[0] * lens.width;
    let cy = lens.principal[1] * lens.height;
    let distorted = lens.radial != [0.0; 3] || lens.tangential != [0.0; 2];

    let mut cameras = String::new();
    let _ = writeln!(cameras, "# Camera list: CAMERA_ID, MODEL, WIDTH, HEIGHT, PARAMS");
    if distorted {
        let _ = writeln!(
            cameras,
            "1 FULL_OPENCV {} {} {} {} {} {} {} {} {} {} {} 0 0 0",
            lens.width.round() as i32,
            lens.height.round() as i32,
            number(focal),
            number(focal),
            number(cx),
            number(cy),
            number(lens.radial[0]),
            number(lens.radial[1]),
            number(lens.tangential[0]),
            number(lens.tangential[1]),
            number(lens.radial[2]),
        );
    } else {
        let _ = writeln!(
            cameras,
            "1 PINHOLE {} {} {} {} {} {}",
            lens.width.round() as i32,
            lens.height.round() as i32,
            number(focal),
            number(focal),
            number(cx),
            number(cy),
        );
    }

    let solved: Vec<&ExportFrame> = data.frames.iter().filter(|frame| frame.solved).collect();
    let image_ids: BTreeMap<i32, usize> = solved
        .iter()
        .enumerate()
        .map(|(index, frame)| (frame.frame, index + 1))
        .collect();

    let mut observations: BTreeMap<usize, Vec<(usize, f32, f32, usize)>> = BTreeMap::new();
    let mut points_lines = Vec::new();
    for (point_index, point) in data.points.iter().enumerate() {
        let mut track = Vec::new();
        for observation in point.observations.iter().filter(|o| o.inlier) {
            let Some(image_id) = image_ids.get(&observation.frame).copied() else {
                continue;
            };
            let px = observation.x * lens.width;
            let py = observation.y * lens.height;
            track.push((image_id, px, py));
            observations
                .entry(image_id)
                .or_default()
                .push((image_id, px, py, point_index + 1));
        }
        if track.len() < 2 {
            continue;
        }
        let mut line = format!(
            "{} {} {} {} 255 255 255 {}",
            point_index + 1,
            number(point.world[0]),
            number(point.world[1]),
            number(point.world[2]),
            point.rms_px.map(number).unwrap_or_else(|| "0.000000".to_string()),
        );
        for (image_id, px, py) in track {
            let _ = write!(line, " {image_id} {} {}", number(px), number(py));
        }
        points_lines.push(line);
    }

    let mut images = String::new();
    let _ = writeln!(images, "# Image list: IMAGE_ID, QW, QX, QY, QZ, TX, TY, TZ, CAMERA_ID, NAME");
    let _ = writeln!(images, "# Followed by: POINT_X POINT_Y POINT3D_ID ...");
    for frame in solved {
        let rotation = pose_matrix(&frame.pose);
        let world_to_camera = colmap_rotation(rotation);
        let q = quaternion(world_to_camera);
        let center = [frame.pose[0], frame.pose[1], frame.pose[2]];
        let rotated_center = transform(world_to_camera, center);
        let image_id = image_ids[&frame.frame];
        let _ = writeln!(
            images,
            "{} {} {} {} {} {} {} {} 1 frame_{:06}.png",
            image_id,
            number(q[0]), number(q[1]), number(q[2]), number(q[3]),
            number(-rotated_center[0]), number(-rotated_center[1]), number(-rotated_center[2]),
            frame.frame,
        );
        let mut line = String::new();
        if let Some(items) = observations.remove(&image_id) {
            for (_, px, py, point_id) in items {
                let _ = write!(line, " {} {} {}", number(px), number(py), point_id);
            }
        }
        let _ = writeln!(images, "{line}");
    }

    let mut points3d = String::new();
    let _ = writeln!(points3d, "# 3D points: POINT_ID, X, Y, Z, R, G, B, ERROR, TRACK");
    for line in points_lines {
        let _ = writeln!(points3d, "{line}");
    }
    (cameras, images, points3d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::tracking3d::{CameraIntrinsics, CameraTrackSolution, TrackObservation};

    fn sample_data() -> SolveExportData {
        let intrinsics = CameraIntrinsics::new(1280.0, 720.0, 35.0, 24.0);
        let solution = CameraTrackSolution {
            poses: vec![
                Some(CameraPose::new(Vec3::new(0.0, 0.0, 0.0), Vec3::ZERO)),
                Some(CameraPose::new(Vec3::new(1.0, 2.0, 3.0), Vec3::new(0.0, 5.0, 0.0))),
            ],
            points: vec![Some(Vec3::new(1.0, 2.0, -10.0))],
            inliers: vec![true, true, false],
            rms_error_px: 0.5,
            iterations: 1,
            diagnostics: Default::default(),
        };
        let tracks = AdaptedTracks {
            frame_start: 10,
            frame_count: 2,
            track_count: 1,
            observations: vec![
                TrackObservation::new(0, 0, 0.25, 0.5),
                TrackObservation::new(1, 0, 0.5, 0.5),
                TrackObservation::new(1, 1, 0.9, 0.9),
            ],
            sources: vec![TrackSource {
                node: 7,
                first_track: 0,
                count: 2,
            }],
            ..AdaptedTracks::default()
        };
        build_export_data(&tracks, &solution, &intrinsics, 24.0, true)
    }

    #[test]
    fn solve_export_data_round_trips_through_json() {
        let data = sample_data();
        let json = encode_solve_data(&data);
        let decoded = decode_solve_data(&json).expect("export JSON must decode");
        assert_eq!(decoded, data);
        assert_eq!(decode_solve_data("{ bad json"), None);
    }

    #[test]
    fn csv_export_preserves_project_frames_and_solved_values() {
        let data = sample_data();
        let csv = export_csv(&data);
        let mut lines = csv.lines();
        assert!(lines.next().unwrap().starts_with("frame,time_seconds,solved"));
        let first = lines.next().unwrap().split(',').collect::<Vec<_>>();
        let second = lines.next().unwrap().split(',').collect::<Vec<_>>();
        assert_eq!(first[0], "10");
        assert_eq!(first[1], "0.000000");
        assert_eq!(first[2], "true");
        assert_eq!(second[0], "11");
        assert_eq!(second[1], "0.041667");
        assert_eq!(second[4], "2.000000");
        assert_eq!(second[7], "5.000000");
    }

    #[test]
    fn points_csv_links_each_3d_point_to_its_2d_tracker_point() {
        let data = sample_data();
        assert_eq!(data.points[0].node, Some(7));
        assert_eq!(data.points[0].point, Some(0));
        let csv = export_points_csv(&data);
        let mut lines = csv.lines();
        assert!(lines.next().unwrap().starts_with("point_id,tracker_node,tracker_point"));
        let row = lines.next().unwrap().split(',').collect::<Vec<_>>();
        assert_eq!(row[0], "0");
        assert_eq!(row[1], "7");
        assert_eq!(row[2], "0");
        assert_eq!(row[3], "1.000000");
        assert_eq!(row[5], "-10.000000");
        assert_eq!(row[7], "2");
        assert_eq!(row[8], "2");
        assert_eq!(lines.count(), 0);
    }

    #[test]
    fn blender_export_writes_one_key_per_solved_frame() {
        let script = export_blender(&sample_data());
        assert!(script.contains("camera_data.lens = 35.000000"));
        assert_eq!(script.matches("keyframe_insert").count(), 4, "location and rotation for two frames");
        assert!(script.contains("frame=11"));
        assert!(script.contains("rotation_mode = 'QUATERNION'"));
    }

    #[test]
    fn colmap_export_writes_consistent_image_ids_and_tracks() {
        let (cameras, images, points) = export_colmap(&sample_data());
        assert!(cameras.contains("PINHOLE 1280 720"));
        assert!(images.lines().any(|line| line.starts_with("1 ") && line.ends_with("frame_000010.png")), "{images}");
        assert!(images.lines().any(|line| line.starts_with("2 ") && line.ends_with("frame_000011.png")), "{images}");
        assert!(points.contains("1 1.000000 2.000000 -10.000000"));
        // The rejected observation on the second track must not appear.
        assert!(!points.contains("1 0.900000"));
    }
}
