//! Reader for fSpy camera-matching projects.
//!
//! fSpy recovers a camera from vanishing points traced on a single still. Its
//! project file is a small binary container wrapping a JSON state blob:
//!
//! ```text
//! 0  uint32  file id        0x79707366 ("fspy" read as little-endian)
//! 4  uint32  format version must be 1
//! 8  uint32  state size     bytes of JSON that follow the header
//! 12 uint32  image size     bytes of embedded image, may be 0
//! 16 ...     state JSON
//! ```
//!
//! The JSON carries `horizontalFieldOfView` rather than a focal length, so the
//! focal has to be derived. That turns out to be a happy accident: the ratio
//! the solver actually uses is `focal_mm / aperture_mm`, and that ratio equals
//! `1 / (2 tan(hfov / 2))` whatever sensor width is assumed. A focal imported
//! from fSpy is therefore geometrically correct even when the declared sensor
//! width is wrong; only the millimetre label moves.
//!
//! Written from the published format description. No third-party code is
//! copied: the container layout and the JSON field names are the interface.

use std::path::Path;

/// File id that opens every fSpy project, `fspy` as a little-endian `u32`.
const FILE_ID: u32 = 0x7970_7366;
const FORMAT_VERSION: u32 = 1;
const HEADER_BYTES: usize = 16;

/// A camera recovered from an fSpy project.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FspyCamera {
    /// Horizontal field of view in degrees, as authored in fSpy.
    pub hfov_deg: f32,
    /// Focal length in pixels, independent of any sensor assumption.
    pub focal_px: f32,
    /// Focal length in millimetres for the sensor width that was supplied.
    pub focal_mm: f32,
    /// Sensor width the millimetre value was derived against.
    pub sensor_width_mm: f32,
    /// Principal point in normalised image coordinates, top-left origin.
    pub principal_point: (f32, f32),
    /// Resolution of the still the vanishing points were traced on.
    pub image_width: u32,
    pub image_height: u32,
}

impl FspyCamera {
    /// Image aspect ratio of the still fSpy was calibrated on.
    pub fn aspect(&self) -> f32 {
        if self.image_height == 0 {
            0.0
        } else {
            self.image_width as f32 / self.image_height as f32
        }
    }

    /// `focal_mm / aperture_mm`, the scale-free quantity the solver consumes.
    pub fn focal_ratio(&self) -> f32 {
        if self.sensor_width_mm.abs() < 1e-6 {
            0.0
        } else {
            self.focal_mm / self.sensor_width_mm
        }
    }

    /// One-line summary for the inspector status field.
    pub fn summary(&self) -> String {
        let frame = if self.image_width > 0 && self.image_height > 0 {
            format!(" · still {}×{}", self.image_width, self.image_height)
        } else {
            String::new()
        };
        format!(
            "fSpy: {:.1}° hfov · {:.2} mm at {:.2} mm sensor{frame} · principal ({:.3}, {:.3})",
            self.hfov_deg,
            self.focal_mm,
            self.sensor_width_mm,
            self.principal_point.0,
            self.principal_point.1
        )
    }
}

fn read_u32(bytes: &[u8], at: usize) -> Result<u32, String> {
    let slice = bytes
        .get(at..at + 4)
        .ok_or_else(|| "fSpy project is shorter than its header".to_string())?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

/// Parse an fSpy project from memory.
///
/// `sensor_width_mm` is only used to express the focal in millimetres; the
/// geometry the solve consumes is unaffected by it.
pub fn parse(bytes: &[u8], sensor_width_mm: f32) -> Result<FspyCamera, String> {
    if bytes.len() < HEADER_BYTES {
        return Err(format!(
            "not an fSpy project: {} byte(s) is shorter than the 16 byte header",
            bytes.len()
        ));
    }
    let file_id = read_u32(bytes, 0)?;
    if file_id != FILE_ID {
        return Err(format!(
            "not an fSpy project: file id {file_id:#010x} should be {FILE_ID:#010x}"
        ));
    }
    let version = read_u32(bytes, 4)?;
    if version != FORMAT_VERSION {
        return Err(format!(
            "unsupported fSpy project version {version}, expected {FORMAT_VERSION}"
        ));
    }
    let state_size = read_u32(bytes, 8)? as usize;
    let image_size = read_u32(bytes, 12)? as usize;
    let state_end = HEADER_BYTES
        .checked_add(state_size)
        .ok_or_else(|| "fSpy project state size overflows".to_string())?;
    if state_end > bytes.len() {
        return Err(format!(
            "fSpy project is truncated: state claims {state_size} byte(s) but only {} remain",
            bytes.len() - HEADER_BYTES
        ));
    }
    // The image blob is optional per the format, so it is only validated when
    // the header advertises one.
    if image_size > 0 && state_end + image_size > bytes.len() {
        return Err(format!(
            "fSpy project is truncated: image claims {image_size} byte(s) but only {} remain",
            bytes.len() - state_end
        ));
    }

    let state: serde_json::Value = serde_json::from_slice(&bytes[HEADER_BYTES..state_end])
        .map_err(|error| format!("fSpy project state is not valid JSON: {error}"))?;

    let camera = state
        .get("cameraParameters")
        .ok_or_else(|| "fSpy project has no cameraParameters block".to_string())?;
    if camera.is_null() {
        return Err(
            "fSpy project has no camera: the vanishing points are not yet valid".to_string(),
        );
    }

    let hfov_deg = camera
        .get("horizontalFieldOfView")
        .and_then(|value| value.as_f64())
        .ok_or_else(|| "fSpy camera has no horizontalFieldOfView".to_string())?;
    if !hfov_deg.is_finite() || !(1.0..179.0).contains(&hfov_deg) {
        return Err(format!(
            "fSpy horizontal field of view {hfov_deg:.2}° is outside the usable 1-179° range"
        ));
    }

    let image_width = camera
        .get("imageWidth")
        .and_then(|value| value.as_u64())
        .unwrap_or(0) as u32;
    let image_height = camera
        .get("imageHeight")
        .and_then(|value| value.as_u64())
        .unwrap_or(0) as u32;

    let principal = camera.get("principalPoint");
    let principal_point = (
        principal
            .and_then(|value| value.get("x"))
            .and_then(|value| value.as_f64())
            .unwrap_or(0.5) as f32,
        principal
            .and_then(|value| value.get("y"))
            .and_then(|value| value.as_f64())
            .unwrap_or(0.5) as f32,
    );
    if !principal_point.0.is_finite() || !principal_point.1.is_finite() {
        return Err("fSpy principal point is not a finite number".to_string());
    }

    let half = (hfov_deg as f32 * 0.5).to_radians();
    let tan_half = half.tan();
    if !tan_half.is_finite() || tan_half <= 1e-6 {
        return Err(format!(
            "fSpy horizontal field of view {hfov_deg:.2}° does not yield a usable focal length"
        ));
    }
    let width = if image_width > 0 {
        image_width as f32
    } else {
        // Fall back to a square frame so the pixel focal stays defined; the
        // millimetre value below does not depend on this at all.
        1.0
    };
    let focal_px = (width * 0.5) / tan_half;
    let sensor = if sensor_width_mm.is_finite() && sensor_width_mm > 0.0 {
        sensor_width_mm
    } else {
        36.0
    };
    let focal_mm = (sensor * 0.5) / tan_half;

    Ok(FspyCamera {
        hfov_deg: hfov_deg as f32,
        focal_px,
        focal_mm,
        sensor_width_mm: sensor,
        principal_point,
        image_width,
        image_height,
    })
}

/// Read and parse an fSpy project from disk.
pub fn read_file(path: &Path, sensor_width_mm: f32) -> Result<FspyCamera, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("could not read {}: {error}", path.display()))?;
    parse(&bytes, sensor_width_mm)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build a synthetic fSpy project. The container is defined by the format
    /// spec, so a hand-built buffer is enough to exercise the reader.
    fn project(state: &str, version: u32, image_bytes: usize) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&FILE_ID.to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(&(state.len() as u32).to_le_bytes());
        out.extend_from_slice(&(image_bytes as u32).to_le_bytes());
        out.extend_from_slice(state.as_bytes());
        out.extend(std::iter::repeat(b'\0').take(image_bytes));
        out
    }

    fn state(hfov: f64, width: u32, height: u32, px: f64, py: f64) -> String {
        format!(
            r#"{{"cameraParameters":{{"horizontalFieldOfView":{hfov},
                "imageWidth":{width},"imageHeight":{height},
                "principalPoint":{{"x":{px},"y":{py}}},
                "cameraTransform":{{"rows":[[1,0,0,0],[0,1,0,0],[0,0,1,0],[0,0,0,1]]}}}}}}"#
        )
    }

    #[test]
    fn parses_a_ninety_degree_field_of_view() {
        let bytes = project(&state(90.0, 1920, 1080, 0.5, 0.5), 1, 0);
        let camera = parse(&bytes, 36.0).expect("parse");
        // hfov 90 means tan(45°) = 1, so focal_px = width / 2 and focal_mm is
        // exactly half the sensor width.
        assert!((camera.focal_px - 960.0).abs() < 1e-3, "{}", camera.focal_px);
        assert!((camera.focal_mm - 18.0).abs() < 1e-4, "{}", camera.focal_mm);
        assert!((camera.focal_ratio() - 0.5).abs() < 1e-6);
        assert_eq!(camera.image_width, 1920);
        assert_eq!(camera.image_height, 1080);
        assert!((camera.aspect() - 1920.0 / 1080.0).abs() < 1e-6);
    }

    #[test]
    fn focal_ratio_is_independent_of_the_sensor_width() {
        // The ratio is what the solver consumes, so two different sensor
        // assumptions must produce the same geometry.
        let bytes = project(&state(73.4, 1920, 1080, 0.5, 0.5), 1, 0);
        let wide = parse(&bytes, 36.0).expect("36 mm");
        let small = parse(&bytes, 24.89).expect("24.89 mm");
        assert!((wide.focal_ratio() - small.focal_ratio()).abs() < 1e-6);
        assert!((wide.focal_mm - 36.0 / 24.89 * small.focal_mm).abs() < 1e-4);
    }

    #[test]
    fn carries_an_offset_principal_point_through() {
        let bytes = project(&state(60.0, 1920, 1080, 0.512, 0.487), 1, 0);
        let camera = parse(&bytes, 36.0).expect("parse");
        assert!((camera.principal_point.0 - 0.512).abs() < 1e-6);
        assert!((camera.principal_point.1 - 0.487).abs() < 1e-6);
    }

    #[test]
    fn accepts_a_project_with_an_embedded_image() {
        let bytes = project(&state(90.0, 800, 600, 0.5, 0.5), 1, 4096);
        let camera = parse(&bytes, 36.0).expect("parse");
        assert_eq!(camera.image_width, 800);
    }

    #[test]
    fn rejects_a_file_that_is_not_an_fspy_project() {
        let bytes = project(&state(90.0, 1920, 1080, 0.5, 0.5), 1, 0);
        let mut wrong = bytes.clone();
        wrong[0] = b'X';
        let error = parse(&wrong, 36.0).expect_err("bad magic");
        assert!(error.contains("not an fSpy project"), "{error}");
    }

    #[test]
    fn rejects_an_unsupported_version() {
        let bytes = project(&state(90.0, 1920, 1080, 0.5, 0.5), 2, 0);
        let error = parse(&bytes, 36.0).expect_err("version 2");
        assert!(error.contains("unsupported fSpy project version 2"), "{error}");
    }

    #[test]
    fn rejects_a_header_shorter_than_the_format() {
        let error = parse(b"fspy", 36.0).expect_err("short header");
        assert!(error.contains("shorter than the 16 byte header"), "{error}");
    }

    #[test]
    fn rejects_a_truncated_state_blob() {
        let mut bytes = project(&state(90.0, 1920, 1080, 0.5, 0.5), 1, 0);
        bytes.truncate(HEADER_BYTES + 8);
        let error = parse(&bytes, 36.0).expect_err("truncated");
        assert!(error.contains("truncated"), "{error}");
    }

    #[test]
    fn rejects_a_project_without_a_camera() {
        let bytes = project(r#"{"cameraParameters":null}"#, 1, 0);
        let error = parse(&bytes, 36.0).expect_err("null camera");
        assert!(error.contains("no camera"), "{error}");
    }

    #[test]
    fn rejects_a_field_of_view_outside_the_usable_range() {
        let bytes = project(&state(179.9, 1920, 1080, 0.5, 0.5), 1, 0);
        let error = parse(&bytes, 36.0).expect_err("hfov too wide");
        assert!(error.contains("outside the usable"), "{error}");
    }

    #[test]
    fn rejects_state_that_is_not_json() {
        let bytes = project("not json at all", 1, 0);
        let error = parse(&bytes, 36.0).expect_err("bad json");
        assert!(error.contains("not valid JSON"), "{error}");
    }

    #[test]
    fn summary_names_the_field_of_view_and_the_sensor() {
        let bytes = project(&state(90.0, 1920, 1080, 0.5, 0.5), 1, 0);
        let camera = parse(&bytes, 36.0).expect("parse");
        let summary = camera.summary();
        assert!(summary.contains("90.0°"), "{summary}");
        assert!(summary.contains("18.00 mm"), "{summary}");
        assert!(summary.contains("36.00 mm sensor"), "{summary}");
        assert!(summary.contains("1920×1080"), "{summary}");
    }
}
