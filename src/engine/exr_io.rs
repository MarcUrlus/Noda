//! OpenEXR input with support for arbitrary named channels.
//!
//! The `image` crate flattens an EXR to RGBA, which discards auxiliary
//! channels such as `Z`, `depth.Z` or cryptomatte AOVs. This module reads the
//! full channel set instead and keeps samples as `f32` end to end.

use std::collections::BTreeMap;
use std::path::Path;

use crate::engine::{AlphaState, Image, ImageWindow, ImageWindows};
use exr::meta::attribute::AttributeValue;
use exr::prelude::*;

/// Custom header attribute used to round-trip Noda's alpha convention. OpenEXR
/// has no standard flag for associated versus straight RGB, so external files
/// are treated as associated (the usual render convention) and Noda-written
/// files carry the exact state.
pub(crate) const ALPHA_STATE_ATTRIBUTE: &str = "nodaAlphaState";

type LayerData = exr::image::Layer<exr::image::AnyChannels<exr::image::FlatSamples>>;
type ChannelData = exr::image::AnyChannel<exr::image::FlatSamples>;
type ExrImage = exr::image::Image<exr::image::Layers<exr::image::AnyChannels<exr::image::FlatSamples>>>;

/// Cryptomatte view modes: all IDs as stable colours, or only the selection.
pub const CRYPTO_VIEW_COMBINED: usize = 0;
pub const CRYPTO_VIEW_MATTE: usize = 1;

/// One decoded Cryptomatte channel set (objects, materials, assets, ...).
#[derive(Clone, Debug)]
pub struct CryptomatteSet {
    /// Metadata key, e.g. `adb0a84`.
    pub key: String,
    /// Type name from the header, e.g. `CryptoObject`.
    pub name: String,
    /// Qualified names of the numbered channels, rank order.
    /// Each group of four is `R=ID0, G=coverage0, B=ID1, A=coverage1`.
    pub channels: Vec<String>,
    /// Object/material name → float ID, from the header or sidecar manifest.
    pub manifest: Vec<(String, f32)>,
}

impl CryptomatteSet {
    /// Stable caption used by both the inspector and the script console.
    pub fn label(&self) -> String {
        if self.key.trim().is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.key)
        }
    }

    /// Number of ID/coverage pairs available in this set.
    pub fn rank_count(&self) -> usize {
        self.channels.len() / 4
    }
}

fn read_image(path: &str) -> std::result::Result<ExrImage, String> {
    read()
        .no_deep_data()
        .largest_resolution_level()
        .all_channels()
        .all_layers()
        .all_attributes()
        .from_file(path)
        .map_err(|e| e.to_string())
}

/// Last dot-separated component of a channel name. Blender writes names such
/// as `ViewLayer.Combined.R` inside a layer already named `ViewLayer.Combined`,
/// so the leaf is needed for RGB discovery as well as the full name.
fn channel_leaf(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

fn qualified_name(layer: &LayerData, channel: &ChannelData) -> String {
    let channel_name = channel.name.to_string();
    let Some(layer_name) = layer
        .attributes
        .layer_name
        .as_ref()
        .map(|name| name.to_string())
        .filter(|name| !name.is_empty())
    else {
        return channel_name;
    };
    // Blender's EXR exports already prefix every packed channel with its
    // layer name. Avoid producing `ViewLayer.Combined.ViewLayer.Combined.R`.
    if channel_name.starts_with(&format!("{}.", layer_name)) {
        channel_name
    } else {
        format!("{}.{}", layer_name, channel_name)
    }
}

fn all_channel_names(image: &ExrImage) -> Vec<String> {
    let mut names = Vec::new();
    for layer in &image.layer_data {
        for channel in &layer.channel_data.list {
            let name = qualified_name(layer, channel);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Every channel in the file, qualified by its layer name where present.
pub fn channel_names(path: &str) -> std::result::Result<Vec<String>, String> {
    if super::deep_exr_io::is_deep_exr(path)? {
        return super::deep_exr_io::channel_names(path);
    }
    Ok(all_channel_names(&read_image(path)?))
}

/// Layer names extracted from qualified channel names, in file order.
pub fn layer_names(channels: &[String]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in channels {
        let Some((layer, _)) = name.rsplit_once('.') else {
            continue;
        };
        if !layer.is_empty() && !names.iter().any(|n| n == layer) {
            names.push(layer.to_string());
        }
    }
    names
}

/// Logical passes that can be handed to a Channels Manager `Output Layer`.
///
/// EXR writers group components below a layer prefix: Blender writes
/// `View Layer.Combined.R/G/B/A`, Cryptomatte uses lowercase `r/g/b/a`,
/// vector passes use `X/Y/Z/W`, and UV passes use `U/V/A`. Each such layer is
/// one pass. Unqualified channels belong to the main image, which Channels
/// Manager calls `Color`.
/// Order follows the file header so generated nodes mirror the EXR layout.
pub fn pass_names(channels: &[String]) -> Vec<String> {
    let mut names = layer_names(channels);
    let has_plain_channels = channels.iter().any(|name| {
        if name.rsplit_once('.').is_some() {
            false
        } else {
            !name.trim().is_empty()
        }
    });
    if has_plain_channels {
        names.insert(0, super::channels_manager::COLOR_LAYER.to_string());
    }
    names
}

fn all_channel_samples(image: &ExrImage) -> BTreeMap<String, Vec<f32>> {
    let mut out = BTreeMap::new();
    for layer in &image.layer_data {
        for channel in &layer.channel_data.list {
            out.insert(qualified_name(layer, channel), samples(channel));
        }
    }
    out
}

fn samples(channel: &ChannelData) -> Vec<f32> {
    channel.sample_data.values_as_f32().collect()
}

fn layer_windows(image: &ExrImage, layer: &LayerData) -> ImageWindows {
    let position = layer.attributes.layer_position;
    let display = image.attributes.display_window;
    ImageWindows {
        data: ImageWindow::new(
            position.x(),
            position.y(),
            layer.size.x(),
            layer.size.y(),
        ),
        display: ImageWindow::new(
            display.position.x(),
            display.position.y(),
            display.size.x(),
            display.size.y(),
        ),
    }
}

fn stored_alpha_state(image: &ExrImage, layer: &LayerData) -> Option<AlphaState> {
    let read = |attrs: &std::collections::HashMap<Text, AttributeValue>| {
        attrs.iter().find_map(|(key, value)| {
            if key.to_string() != ALPHA_STATE_ATTRIBUTE {
                return None;
            }
            match value {
                AttributeValue::Text(text) => Some(text.to_string()),
                _ => None,
            }
        })
    };
    let value = read(&layer.attributes.other).or_else(|| read(&image.attributes.other))?;
    match value.to_ascii_lowercase().as_str() {
        "premultiplied" | "associated" => Some(AlphaState::Premultiplied),
        "straight" | "unassociated" => Some(AlphaState::Straight),
        "opaque" => Some(AlphaState::Opaque),
        _ => None,
    }
}

fn find_channel<'a>(image: &'a ExrImage, name: &str) -> Option<(&'a LayerData, &'a ChannelData)> {
    for layer in &image.layer_data {
        for channel in &layer.channel_data.list {
            let full = qualified_name(layer, channel);
            if full == name || full.ends_with(&format!(".{}", name)) {
                return Some((layer, channel));
            }
        }
    }
    None
}

/// Load an EXR file. With no channel selected, the first layer containing
/// `R`, `G` and `B` is used as the image. Otherwise the requested channel is
/// returned as a linear greyscale image with opaque alpha. In both cases the
/// returned Image carries every qualified float channel in its sidecar map.
///
/// `premultiply` converts straight source RGB to associated alpha. EXR files
/// without a Noda alpha-state attribute are assumed associated, so reading a
/// normal rendered EXR never multiplies RGB by alpha a second time.
pub fn load(path: &str, channel: Option<&str>, premultiply: bool) -> std::result::Result<Image, String> {
    if super::deep_exr_io::is_deep_exr(path)? {
        return super::deep_exr_io::load(path, channel, premultiply);
    }
    let image = read_image(path)?;
    let channel = channel.map(str::trim).filter(|s| !s.is_empty());
    let mut out = match channel {
        Some(name) => extract_channel(&image, name)?,
        None => rgba(&image, premultiply)?,
    };
    // Keep every auxiliary channel so downstream nodes, notably Channels Manager, can
    // pick a whole EXR layer without rereading or re-extracting the file.
    out.channels = all_channel_samples(&image);
    Ok(out)
}

fn rgba(image: &ExrImage, premultiply: bool) -> std::result::Result<Image, String> {
    for layer in &image.layer_data {
        let channels = &layer.channel_data.list;
        // Match the leaf name case-insensitively: standard EXRs use `R/G/B/A`,
        // Blender uses `ViewLayer.Combined.R`, and some DCCs write lowercase.
        let find = |name: &str| {
            // Prefer the true top-level R/G/B/A channels. Some renderers write
            // both `R` and a `Color.R` AOV into the same unnamed EXR layer;
            // sorting the channel list puts `Color.R` first, so a leaf-only
            // match used to display the colour AOV instead of the beauty pass.
            channels
                .iter()
                .find(|c| c.name.to_string().eq_ignore_ascii_case(name))
                .or_else(|| {
                    channels.iter().find(|c| {
                        let full = c.name.to_string();
                        channel_leaf(&full).eq_ignore_ascii_case(name)
                    })
                })
        };
        let (Some(r), Some(g), Some(b)) = (find("R"), find("G"), find("B")) else {
            continue;
        };
        let alpha = find("A").map(samples);
        let rs = samples(r);
        let gs = samples(g);
        let bs = samples(b);
        let (w, h) = (layer.size.x(), layer.size.y());
        let mut out = Image::new(w, h);
        out.windows = Some(layer_windows(image, layer));
        let source_state = stored_alpha_state(image, layer).unwrap_or(AlphaState::Premultiplied);
        let multiply = alpha.is_some() && premultiply && source_state == AlphaState::Straight;
        out.alpha_state = if alpha.is_none() {
            AlphaState::Opaque
        } else if multiply {
            AlphaState::Premultiplied
        } else {
            source_state
        };
        for (i, p) in out.px.iter_mut().enumerate() {
            let a = alpha
                .as_ref()
                .and_then(|v| v.get(i).copied())
                .unwrap_or(1.0);
            let k = if multiply { a } else { 1.0 };
            *p = [
                rs.get(i).copied().unwrap_or(0.0) * k,
                gs.get(i).copied().unwrap_or(0.0) * k,
                bs.get(i).copied().unwrap_or(0.0) * k,
                a,
            ];
        }
        return Ok(out);
    }
    Err("EXR file has no RGB layer".into())
}

fn extract_channel(image: &ExrImage, name: &str) -> std::result::Result<Image, String> {
    let (layer, channel) = find_channel(image, name)
        .ok_or_else(|| format!("no EXR channel '{}'", name))?;
    let values = samples(channel);
    let (w, h) = (layer.size.x(), layer.size.y());
    let mut out = Image::new(w, h).with_alpha_state(AlphaState::Opaque);
    out.windows = Some(layer_windows(image, layer));
    for (i, p) in out.px.iter_mut().enumerate() {
        let v = values.get(i).copied().unwrap_or(0.0);
        *p = [v, v, v, 1.0];
    }
    Ok(out)
}

fn attribute_texts(
    attrs: &std::collections::HashMap<Text, AttributeValue>,
    groups: &mut BTreeMap<String, BTreeMap<String, String>>,
) {
    for (key, value) in attrs {
        let key = key.to_string();
        let Some(rest) = key.strip_prefix("cryptomatte/") else {
            continue;
        };
        let Some((id, field)) = rest.split_once('/') else {
            continue;
        };
        if let AttributeValue::Text(text) = value {
            groups
                .entry(id.to_string())
                .or_default()
                .insert(field.to_string(), text.to_string());
        }
    }
}

fn parse_manifest(text: &str) -> Vec<(String, f32)> {
    let Ok(entries) = serde_json::from_str::<BTreeMap<String, String>>(text) else {
        return Vec::new();
    };
    let mut out: Vec<(String, f32)> = entries
        .into_iter()
        .filter_map(|(name, hex)| parse_id(&hex).map(|id| (name, id)))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// Decode an eight-hex-digit `uint32_to_float32` Cryptomatte ID.
pub fn parse_id(hex: &str) -> Option<f32> {
    let hex = hex.trim().trim_start_matches("0x");
    if hex.len() != 8 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok().map(f32::from_bits)
}

/// Find all Cryptomatte sets declared by an EXR's header.
pub fn cryptomatte_sets(path: &str) -> std::result::Result<Vec<CryptomatteSet>, String> {
    let image = read_image(path)?;
    let mut groups: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    attribute_texts(&image.attributes.other, &mut groups);
    for layer in &image.layer_data {
        attribute_texts(&layer.attributes.other, &mut groups);
    }
    let channels = all_channel_names(&image);
    let mut out = Vec::new();
    for (key, fields) in groups {
        let Some(name) = fields.get("name").filter(|s| !s.is_empty()) else {
            continue;
        };
        let mut ordered = Vec::new();
        for rank in 0..32usize {
            for component in ["R", "G", "B", "A"] {
                // Accept the three common Cryptomatte spellings for one component:
                // Blender/Nuke `.R`, lowercase `.r`, and the Psyop/Fusion-style
                // `.red`. Aether writes the latter, so supporting it here keeps
                // the renderer output vendor-neutral instead of requiring a
                // different EXR per compositing application.
                let aliases: &[&str] = match component {
                    "R" => &["R", "r", "red"],
                    "G" => &["G", "g", "green"],
                    "B" => &["B", "b", "blue"],
                    "A" => &["A", "a", "alpha"],
                    _ => unreachable!(),
                };
                for alias in aliases {
                    let spelling = format!("{}{:02}.{}", name, rank, alias);
                    // Blender prefixes Cryptomatte channels with the containing
                    // layer (`ViewLayer.CryptoObject00.r`), so accept a dot-
                    // bounded suffix as well as an exact qualified name.
                    let found = channels.iter().any(|channel| {
                        channel == &spelling || channel.ends_with(&format!(".{}", spelling))
                    });
                    if found && !ordered.contains(&spelling) {
                        ordered.push(spelling);
                    }
                }
            }
        }
        if ordered.is_empty() {
            continue;
        }
        let mut manifest = Vec::new();
        if let Some(text) = fields.get("manifest") {
            manifest = parse_manifest(text);
        } else if let Some(file) = fields.get("manif_file") {
            let sidecar = Path::new(path)
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(file);
            if let Ok(text) = std::fs::read_to_string(sidecar) {
                manifest = parse_manifest(&text);
            }
        }
        out.push(CryptomatteSet {
            key,
            name: name.clone(),
            channels: ordered,
            manifest,
        });
    }
    Ok(out)
}

/// Resolve a `;`/`,`/newline separated selection of manifest names or raw hex
/// IDs into the float IDs stored in the pixel channels.
pub fn resolve_ids(set: &CryptomatteSet, selection: &str) -> Vec<f32> {
    selection
        .split(|c| c == ';' || c == ',' || c == '\n')
        .filter_map(|token| {
            let token = token.trim();
            if token.is_empty() {
                return None;
            }
            set.manifest
                .iter()
                .find(|(name, _)| name == token)
                .map(|(_, id)| *id)
                .or_else(|| parse_id(token))
        })
        .collect()
}

/// Read the ID/coverage planes of one Cryptomatte set.
fn crypto_planes(
    path: &str,
    set: &CryptomatteSet,
) -> std::result::Result<(usize, usize, Vec<Vec<f32>>, ImageWindows), String> {
    let image = read_image(path)?;
    let mut arrays = Vec::with_capacity(set.channels.len());
    let mut size = None;
    let mut windows = None;
    for name in &set.channels {
        let (layer, channel) = find_channel(&image, name)
            .ok_or_else(|| format!("no EXR channel '{}'", name))?;
        if size.is_none() {
            size = Some((layer.size.x(), layer.size.y()));
            windows = Some(layer_windows(&image, layer));
        }
        arrays.push(samples(channel));
    }
    let (w, h) = size.ok_or_else(|| "Cryptomatte set has no channels".to_string())?;
    Ok((w, h, arrays, windows.unwrap()))
}

/// Sum the coverage of the selected IDs at every pixel. The result is a
/// premultiplied white matte (`[a, a, a, a]`), matching DrawMask.
pub fn decode_matte(
    path: &str,
    set: &CryptomatteSet,
    selected: &[f32],
) -> std::result::Result<Image, String> {
    let (w, h, arrays, windows) = crypto_planes(path, set)?;
    let mut out = Image::new(w, h);
    out.windows = Some(windows);
    for (i, pixel) in out.px.iter_mut().enumerate() {
        let mut coverage = 0.0f32;
        for pair in arrays.chunks_exact(4) {
            for (id_ch, cov_ch) in [(0usize, 1usize), (2, 3)] {
                let Some(id) = pair[id_ch].get(i) else { continue };
                let Some(cov) = pair[cov_ch].get(i) else { continue };
                let hit = selected.iter().any(|x| {
                    x.to_bits() == id.to_bits()
                        || (*x - *id).abs() <= 1e-6 * x.abs().max(1.0)
                });
                if hit {
                    coverage += cov.max(0.0);
                }
            }
        }
        let a = coverage.clamp(0.0, 1.0);
        *pixel = [a, a, a, a];
    }
    Ok(out)
}

/// Deterministic display colour for a Cryptomatte ID. The same ID always gets
/// the same colour, so a combined view is stable across frames and machines.
pub fn id_color(id: f32) -> [f32; 3] {
    let mut x = id.to_bits() ^ 0x9e37_79b9;
    x ^= x >> 16;
    x = x.wrapping_mul(0x85eb_ca6b);
    x ^= x >> 13;
    x = x.wrapping_mul(0xc2b2_ae35);
    x ^= x >> 16;
    let lift = |v: u32| 0.28 + 0.72 * ((v & 0xff) as f32 / 255.0);
    [lift(x >> 16), lift(x >> 8), lift(x)]
}

/// Display every ID in the set as a stable colour, weighted by its coverage.
/// This is the immediate "combined" view shown when a Cryptomatte node is
/// connected but no object has been selected yet.
pub fn decode_combined(path: &str, set: &CryptomatteSet) -> std::result::Result<Image, String> {
    let (w, h, arrays, windows) = crypto_planes(path, set)?;
    let mut out = Image::new(w, h);
    out.windows = Some(windows);
    for (i, pixel) in out.px.iter_mut().enumerate() {
        let mut best_coverage = 0.0f32;
        let mut best_id = 0.0f32;
        for pair in arrays.chunks_exact(4) {
            for (id_ch, cov_ch) in [(0usize, 1usize), (2, 3)] {
                let Some(id) = pair[id_ch].get(i) else { continue };
                let cov = pair[cov_ch].get(i).copied().unwrap_or(0.0).max(0.0);
                if cov > best_coverage {
                    best_coverage = cov;
                    best_id = *id;
                }
            }
        }
        let a = best_coverage.clamp(0.0, 1.0);
        let rgb = id_color(best_id);
        *pixel = [rgb[0] * a, rgb[1] * a, rgb[2] * a, a];
    }
    Ok(out)
}

/// Find the ID with the greatest coverage at a normalised image position.
/// Used by the viewer picker to turn a click into a manifest name.
pub fn pick_id_at(
    path: &str,
    set: &CryptomatteSet,
    u: f32,
    v: f32,
) -> std::result::Result<Option<f32>, String> {
    let (w, h, arrays, _) = crypto_planes(path, set)?;
    if w == 0 || h == 0 {
        return Ok(None);
    }
    let x = (u.clamp(0.0, 0.999_999) * w as f32).floor() as usize;
    let y = (v.clamp(0.0, 0.999_999) * h as f32).floor() as usize;
    let i = y * w + x;
    let mut best_coverage = 0.0f32;
    let mut best_id = None;
    for pair in arrays.chunks_exact(4) {
        for (id_ch, cov_ch) in [(0usize, 1usize), (2, 3)] {
            let cov = pair[cov_ch].get(i).copied().unwrap_or(0.0).max(0.0);
            if cov > best_coverage {
                best_coverage = cov;
                best_id = pair[id_ch].get(i).copied();
            }
        }
    }
    Ok(best_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn pass_names_group_blender_components_and_plain_channels() {
        let channels: Vec<String> = [
            "R",
            "G",
            "B",
            "A",
            "View Layer.Combined.R",
            "View Layer.Combined.G",
            "View Layer.Combined.B",
            "View Layer.Combined.A",
            "View Layer.CryptoObject00.r",
            "View Layer.CryptoObject00.g",
            "View Layer.CryptoObject00.b",
            "View Layer.CryptoObject00.a",
            "View Layer.Depth.Z",
            "View Layer.Normal.X",
            "View Layer.Normal.Y",
            "View Layer.Normal.Z",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();

        let expected: Vec<String> = [
            "Color",
            "View Layer.Combined",
            "View Layer.CryptoObject00",
            "View Layer.Depth",
            "View Layer.Normal",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();
        assert_eq!(pass_names(&channels), expected);
    }

    #[test]
    fn pass_names_keep_file_order_without_plain_channels() {
        let channels: Vec<String> = [
            "beauty.R",
            "beauty.G",
            "beauty.B",
            "depth.Z",
            "depth.X",
        ]
        .iter()
        .map(|name| name.to_string())
        .collect();
        assert_eq!(
            pass_names(&channels),
            vec!["beauty".to_string(), "depth".to_string()]
        );
    }

    fn sample_file(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("test-data");
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(format!("noda_{}.exr", name))
    }

    fn write_sample(path: &PathBuf) {
        let n = 4usize;
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new("R", FlatSamples::F32(vec![0.1, 0.2, 0.3, 0.4])),
            AnyChannel::new("G", FlatSamples::F32(vec![0.5; n])),
            AnyChannel::new("B", FlatSamples::F32(vec![0.6; n])),
            AnyChannel::new("Z", FlatSamples::F32(vec![10.0, 20.0, 30.0, 40.0])),
        ]));
        let layer = Layer::new(
            (2, 2),
            LayerAttributes::named("depth"),
            Encoding::FAST_LOSSLESS,
            channels,
        );
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write test EXR");
    }

    fn write_beauty_and_color_sample(path: &PathBuf) {
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new("Color.R", FlatSamples::F32(vec![1.0; 4])),
            AnyChannel::new("Color.G", FlatSamples::F32(vec![1.0; 4])),
            AnyChannel::new("Color.B", FlatSamples::F32(vec![1.0; 4])),
            AnyChannel::new("A", FlatSamples::F32(vec![0.25, 0.75, 0.5, 1.0])),
            AnyChannel::new("B", FlatSamples::F32(vec![0.6; 4])),
            AnyChannel::new("G", FlatSamples::F32(vec![0.5; 4])),
            AnyChannel::new("R", FlatSamples::F32(vec![0.1, 0.2, 0.3, 0.4])),
        ]));
        let layer = Layer::new(
            (2, 2),
            LayerAttributes::default(),
            Encoding::FAST_LOSSLESS,
            channels,
        );
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write test EXR");
    }

    #[test]
    fn default_rgba_prefers_top_level_beauty_over_an_alphabetically_first_color_aov() {
        let path = sample_file("beauty_before_color");
        write_beauty_and_color_sample(&path);
        let p = path.to_str().unwrap();

        let names = channel_names(p).unwrap();
        assert!(names.iter().position(|n| n == "Color.R").unwrap()
            < names.iter().position(|n| n == "R").unwrap());

        let rgba = load(p, None, false).unwrap();
        assert_eq!(rgba.pixel_at(0, 0), [0.1, 0.5, 0.6, 0.25]);
        assert_eq!(rgba.pixel_at(1, 0), [0.2, 0.5, 0.6, 0.75]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn lists_layer_qualified_channels() {
        let path = sample_file("list_channels");
        write_sample(&path);

        let names = channel_names(path.to_str().unwrap()).unwrap();

        assert!(names.contains(&"depth.R".to_string()));
        assert!(names.contains(&"depth.Z".to_string()));
        std::fs::remove_file(path).unwrap();
    }

    fn write_windowed_sample(path: &PathBuf) {
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new("R", FlatSamples::F32(vec![0.25, 0.5])),
            AnyChannel::new("G", FlatSamples::F32(vec![0.125, 0.25])),
            AnyChannel::new("B", FlatSamples::F32(vec![0.0, 0.0])),
            AnyChannel::new("A", FlatSamples::F32(vec![0.5, 1.0])),
        ]));
        let attrs = LayerAttributes::default().with_position(Vec2(-2, 5));
        let layer = Layer::new((2, 1), attrs, Encoding::FAST_LOSSLESS, channels);
        let mut image = exr::image::Image::from_layer(layer);
        image.attributes.display_window = IntegerBounds {
            position: Vec2(-4, 0),
            size: Vec2(8, 6),
        };
        image
            .write()
            .to_file(path)
            .expect("write windowed test EXR");
    }

    #[test]
    fn external_exr_keeps_associated_rgb_and_window_metadata() {
        let path = sample_file("associated_windows");
        write_windowed_sample(&path);
        let p = path.to_str().unwrap();

        let img = load(p, None, true).unwrap();
        assert_eq!((img.w, img.h), (2, 1));
        assert_eq!(img.alpha_state, AlphaState::Premultiplied);
        assert_eq!(img.pixel_at(0, 0), [0.25, 0.125, 0.0, 0.5]);
        assert_eq!(img.pixel_at(1, 0), [0.5, 0.25, 0.0, 1.0]);
        assert_eq!(
            img.windows,
            Some(ImageWindows {
                data: ImageWindow::new(-2, 5, 2, 1),
                display: ImageWindow::new(-4, 0, 8, 6),
            })
        );
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn file_in_default_premultiply_reads_an_associated_exr_once() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let path = sample_file("associated_file_in");
        write_windowed_sample(&path);
        let p = path.to_str().unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value =
            Value::Text(p.into());

        let fmt = Format {
            width: 2,
            height: 1,
            ..Format::default()
        };
        let out = Renderer::new().render(&g, file, 0, &fmt).unwrap();
        assert_eq!(out.alpha_state, AlphaState::Premultiplied);
        assert_eq!(
            out.pixel_at(0, 0),
            [0.25, 0.125, 0.0, 0.5],
            "FileIn's default Premultiply must not multiply associated EXR RGB twice"
        );
        assert_eq!(
            out.windows,
            Some(ImageWindows {
                data: ImageWindow::new(-2, 5, 2, 1),
                display: ImageWindow::new(-4, 0, 8, 6),
            })
        );
        std::fs::remove_file(path).unwrap();
    }

    fn write_crypto_sample(path: &PathBuf) {
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new("R", FlatSamples::F32(vec![1.0, 2.0, 1.0, 2.0])),
            AnyChannel::new("G", FlatSamples::F32(vec![0.75, 0.25, 0.5, 0.0])),
            AnyChannel::new("B", FlatSamples::F32(vec![2.0, 1.0, 2.0, 1.0])),
            AnyChannel::new("A", FlatSamples::F32(vec![0.25, 0.75, 0.5, 1.0])),
        ]));
        let mut attrs = LayerAttributes::named("CryptoObject00");
        for (key, value) in [
            ("cryptomatte/abc1234/name", "CryptoObject"),
            ("cryptomatte/abc1234/hash", "MurmurHash3_32"),
            ("cryptomatte/abc1234/conversion", "uint32_to_float32"),
            (
                "cryptomatte/abc1234/manifest",
                "{\"bunny\":\"3f800000\",\"sphere\":\"40000000\"}",
            ),
        ] {
            attrs.other.insert(
                Text::from(key),
                AttributeValue::Text(Text::from(value)),
            );
        }
        let layer = Layer::new((2, 2), attrs, Encoding::FAST_LOSSLESS, channels);
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write cryptomatte test EXR");
    }

    #[test]
    fn discovers_and_decodes_a_cryptomatte_set() {
        let path = sample_file("cryptomatte");
        write_crypto_sample(&path);
        let p = path.to_str().unwrap();

        let sets = cryptomatte_sets(p).unwrap();
        assert_eq!(sets.len(), 1);
        let set = &sets[0];
        assert_eq!(set.key, "abc1234");
        assert_eq!(set.name, "CryptoObject");
        assert!(set.channels.contains(&"CryptoObject00.R".to_string()));
        assert!(set.channels.contains(&"CryptoObject00.A".to_string()));
        assert_eq!(set.manifest.len(), 2);

        let ids = resolve_ids(set, "bunny, sphere");
        assert_eq!(ids, vec![1.0, 2.0]);

        let bunny = decode_matte(p, set, &[1.0]).unwrap();
        assert!((bunny.pixel_at(0, 0)[3] - 0.75).abs() < 1e-6);
        assert!((bunny.pixel_at(1, 1)[3] - 1.0).abs() < 1e-6);
        assert_eq!(bunny.pixel_at(0, 0)[0], bunny.pixel_at(0, 0)[3]);

        let sphere = decode_matte(p, set, &[2.0]).unwrap();
        assert!((sphere.pixel_at(0, 0)[3] - 0.25).abs() < 1e-6);
        assert!(sphere.pixel_at(1, 1)[3] < 1e-6);

        let combined = decode_combined(p, set).unwrap();
        assert!((combined.pixel_at(0, 0)[3] - 0.75).abs() < 1e-6);
        let colored = combined.pixel_at(0, 0);
        assert!(colored[0] > 0.0 && colored[0] <= colored[3]);
        assert_eq!(id_color(1.0), id_color(1.0));
        assert_ne!(id_color(1.0), id_color(2.0));

        assert_eq!(pick_id_at(p, set, 0.1, 0.1).unwrap(), Some(1.0));
        assert_eq!(pick_id_at(p, set, 1.5, 1.5).unwrap(), Some(1.0));
        std::fs::remove_file(path).unwrap();
    }

    fn write_psyop_crypto_sample(path: &PathBuf) {
        // Aether writes this spelling: component names are words, not R/G/B/A.
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new(
                "CryptoObject00.red",
                FlatSamples::F32(vec![1.0, 2.0, 1.0, 2.0]),
            ),
            AnyChannel::new(
                "CryptoObject00.green",
                FlatSamples::F32(vec![0.75, 0.25, 0.5, 0.0]),
            ),
            AnyChannel::new(
                "CryptoObject00.blue",
                FlatSamples::F32(vec![2.0, 1.0, 2.0, 1.0]),
            ),
            AnyChannel::new(
                "CryptoObject00.alpha",
                FlatSamples::F32(vec![0.25, 0.75, 0.5, 1.0]),
            ),
        ]));
        let mut attrs = LayerAttributes::named("CryptoObject00");
        for (key, value) in [
            ("cryptomatte/abc1234/name", "CryptoObject"),
            ("cryptomatte/abc1234/hash", "MurmurHash3_32"),
            ("cryptomatte/abc1234/conversion", "uint32_to_float32"),
            (
                "cryptomatte/abc1234/manifest",
                "{\"bunny\":\"3f800000\",\"sphere\":\"40000000\"}",
            ),
        ] {
            attrs.other.insert(
                Text::from(key),
                AttributeValue::Text(Text::from(value)),
            );
        }
        let layer = Layer::new((2, 2), attrs, Encoding::FAST_LOSSLESS, channels);
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write Psyop-style cryptomatte test EXR");
    }

    #[test]
    fn discovers_psyop_style_cryptomatte_channels() {
        let path = sample_file("cryptomatte_psyop");
        write_psyop_crypto_sample(&path);
        let p = path.to_str().unwrap();

        let sets = cryptomatte_sets(p).unwrap();
        assert_eq!(sets.len(), 1);
        let set = &sets[0];
        assert_eq!(set.key, "abc1234");
        assert!(set.channels.contains(&"CryptoObject00.red".to_string()));
        assert!(set.channels.contains(&"CryptoObject00.alpha".to_string()));

        let ids = resolve_ids(set, "bunny");
        let matte = decode_matte(p, set, &ids).unwrap();
        assert!((matte.pixel_at(0, 0)[3] - 0.75).abs() < 1e-6);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cryptomatte_node_renders_a_matte_from_an_upstream_file_in() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let path = sample_file("cryptomatte_render");
        write_crypto_sample(&path);
        let p = path.to_str().unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value = Value::Text(p.into());
        let crypto = g.add_node(NodeKind::Cryptomatte, [120.0, 0.0]);
        g.connect(file, crypto, 0).unwrap();
        g.node_mut(crypto)
            .unwrap()
            .param_mut("view_mode")
            .unwrap()
            .value = Value::Enum(CRYPTO_VIEW_MATTE);
        g.node_mut(crypto)
            .unwrap()
            .param_mut("objects")
            .unwrap()
            .value = Value::Text("bunny".into());

        let fmt = Format {
            width: 2,
            height: 2,
            ..Format::default()
        };
        let out = Renderer::new().render(&g, crypto, 0, &fmt).unwrap();
        assert!((out.pixel_at(0, 0)[3] - 0.75).abs() < 1e-6);
        assert!((out.pixel_at(1, 1)[3] - 1.0).abs() < 1e-6);
        assert_eq!(out.pixel_at(0, 0)[0], out.pixel_at(0, 0)[3]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn cryptomatte_node_shows_combined_view_without_a_selection() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let path = sample_file("cryptomatte_combined");
        write_crypto_sample(&path);
        let p = path.to_str().unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value = Value::Text(p.into());
        let crypto = g.add_node(NodeKind::Cryptomatte, [120.0, 0.0]);
        g.connect(file, crypto, 0).unwrap();

        let fmt = Format {
            width: 2,
            height: 2,
            ..Format::default()
        };
        let out = Renderer::new().render(&g, crypto, 0, &fmt).unwrap();
        assert!((out.pixel_at(0, 0)[3] - 0.75).abs() < 1e-6);
        assert!(out.pixel_at(0, 0)[0] > 0.0);
        assert_ne!(out.pixel_at(0, 0)[0], out.pixel_at(0, 0)[3]);
        assert_eq!(out.pixel_at(1, 1)[3], 1.0);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn extracts_an_auxiliary_channel_as_linear_greyscale() {
        let path = sample_file("extract_channel");
        write_sample(&path);
        let p = path.to_str().unwrap();

        let depth = load(p, Some("depth.Z"), true).unwrap();
        assert_eq!((depth.w, depth.h), (2, 2));
        assert_eq!(depth.pixel_at(0, 0), [10.0, 10.0, 10.0, 1.0]);
        assert_eq!(depth.pixel_at(1, 1), [40.0, 40.0, 40.0, 1.0]);

        let rgba = load(p, None, false).unwrap();
        assert_eq!(rgba.pixel_at(0, 0), [0.1, 0.5, 0.6, 1.0]);
        assert_eq!(rgba.channels.get("depth.Z").unwrap()[3], 40.0);
        assert_eq!(
            layer_names(&channel_names(p).unwrap()),
            vec!["depth".to_string()]
        );

        assert!(load(p, Some("nope"), true).is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn channels_manager_selects_a_whole_exr_layer_from_file_in() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let path = sample_file("shuffle_layer");
        write_sample(&path);
        let p = path.to_str().unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value =
            Value::Text(p.into());
        let channels_manager = g.add_node(NodeKind::ChannelsManager, [120.0, 0.0]);
        g.connect(file, channels_manager, 0).unwrap();
        let node = g.node_mut(channels_manager).unwrap();
        for (key, selector) in [
            ("channel_r", "A.depth.R"),
            ("channel_g", "A.depth.G"),
            ("channel_b", "A.depth.B"),
            ("channel_a", "A.depth.A"),
        ] {
            node.param_mut(key).unwrap().value = Value::Text(selector.into());
        }

        let fmt = Format {
            width: 2,
            height: 2,
            ..Format::default()
        };
        let out = Renderer::new().render(&g, channels_manager, 0, &fmt).unwrap();
        assert_eq!(out.pixel_at(0, 0), [0.1, 0.5, 0.6, 1.0]);
        assert_eq!(out.pixel_at(1, 1), [0.4, 0.5, 0.6, 1.0]);
        std::fs::remove_file(path).unwrap();
    }

    fn write_blender_style_sample(path: &PathBuf) {
        // Blender names the packed channels `ViewLayer.Combined.R` inside a
        // layer that is itself called `ViewLayer.Combined`.
        let prefix = "ViewLayer.Combined";
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new(
                Text::from("ViewLayer.Combined.R"),
                FlatSamples::F32(vec![0.1, 0.2, 0.3, 0.4]),
            ),
            AnyChannel::new(
                Text::from("ViewLayer.Combined.G"),
                FlatSamples::F32(vec![0.5; 4]),
            ),
            AnyChannel::new(
                Text::from("ViewLayer.Combined.B"),
                FlatSamples::F32(vec![0.6; 4]),
            ),
            AnyChannel::new(
                Text::from("ViewLayer.Combined.A"),
                FlatSamples::F32(vec![1.0; 4]),
            ),
        ]));
        let layer = Layer::new(
            (2, 2),
            LayerAttributes::named(prefix),
            Encoding::FAST_LOSSLESS,
            channels,
        );
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write Blender-style test EXR");
    }

    #[test]
    fn loads_blender_style_prefixed_exr_channels() {
        let path = sample_file("blender_style");
        write_blender_style_sample(&path);
        let p = path.to_str().unwrap();

        let names = channel_names(p).unwrap();
        assert!(
            names.contains(&"ViewLayer.Combined.R".to_string()),
            "channel name must not be doubly qualified: {:?}",
            names
        );
        assert_eq!(layer_names(&names), vec!["ViewLayer.Combined".to_string()]);

        let img = load(p, None, false).unwrap();
        assert_eq!((img.w, img.h), (2, 2));
        assert_eq!(img.pixel_at(0, 0), [0.1, 0.5, 0.6, 1.0]);
        assert_eq!(img.channels.get("ViewLayer.Combined.R").unwrap()[3], 0.4);
        std::fs::remove_file(path).unwrap();
    }

    fn write_blender_crypto_sample(path: &PathBuf) {
        let combined = "View Layer.Combined";
        let crypto = "View Layer.CryptoObject00";
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new(
                Text::from(format!("{}.R", combined).as_str()),
                FlatSamples::F32(vec![0.9, 0.9, 0.9, 0.9]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.G", combined).as_str()),
                FlatSamples::F32(vec![0.8, 0.8, 0.8, 0.8]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.B", combined).as_str()),
                FlatSamples::F32(vec![0.7, 0.7, 0.7, 0.7]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.A", combined).as_str()),
                FlatSamples::F32(vec![1.0, 1.0, 1.0, 1.0]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.r", crypto).as_str()),
                FlatSamples::F32(vec![0.11, 0.12, 0.13, 0.14]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.g", crypto).as_str()),
                FlatSamples::F32(vec![0.21, 0.22, 0.23, 0.24]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.b", crypto).as_str()),
                FlatSamples::F32(vec![0.31, 0.32, 0.33, 0.34]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.a", crypto).as_str()),
                FlatSamples::F32(vec![0.41, 0.42, 0.43, 0.44]),
            ),
        ]));
        let layer = Layer::new(
            (2, 2),
            LayerAttributes::default(),
            Encoding::FAST_LOSSLESS,
            channels,
        );
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write Blender-style cryptomatte test EXR");
    }

    #[test]
    fn named_output_layer_extracts_blender_cryptomatte_to_rgba() {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let path = sample_file("blender_crypto_extract");
        write_blender_crypto_sample(&path);
        let p = path.to_str().unwrap();

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value =
            Value::Text(p.into());
        let channels_manager = g.add_node(NodeKind::ChannelsManager, [120.0, 0.0]);
        g.connect(file, channels_manager, 0).unwrap();
        g.node_mut(channels_manager)
            .unwrap()
            .param_mut("output_layer")
            .unwrap()
            .value = Value::Text("View Layer.CryptoObject00".into());

        let fmt = Format {
            width: 2,
            height: 2,
            ..Format::default()
        };
        let out = Renderer::new().render(&g, channels_manager, 0, &fmt).unwrap();
        assert_eq!(out.pixel_at(0, 0), [0.11, 0.21, 0.31, 0.41]);
        assert_eq!(out.pixel_at(1, 1), [0.14, 0.24, 0.34, 0.44]);
        assert_eq!(
            out.channels
                .get("View Layer.Combined.R")
                .unwrap()[0],
            0.9
        );
        std::fs::remove_file(path).unwrap();
    }

    fn write_uv_sample(path: &PathBuf) {
        let combined = "View Layer.Combined";
        let uv = "View Layer.UV";
        let channels = AnyChannels::sort(SmallVec::from_vec(vec![
            AnyChannel::new(
                Text::from(format!("{}.R", combined).as_str()),
                FlatSamples::F32(vec![0.9; 4]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.G", combined).as_str()),
                FlatSamples::F32(vec![0.8; 4]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.B", combined).as_str()),
                FlatSamples::F32(vec![0.7; 4]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.A", combined).as_str()),
                FlatSamples::F32(vec![1.0; 4]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.U", uv).as_str()),
                FlatSamples::F32(vec![0.25, 0.35, 0.45, 0.55]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.V", uv).as_str()),
                FlatSamples::F32(vec![0.10, 0.20, 0.30, 0.40]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.W", uv).as_str()),
                FlatSamples::F32(vec![0.90, 0.80, 0.70, 0.60]),
            ),
            AnyChannel::new(
                Text::from(format!("{}.A", uv).as_str()),
                FlatSamples::F32(vec![1.0, 1.0, 0.0, 1.0]),
            ),
        ]));
        let layer = Layer::new(
            (2, 2),
            LayerAttributes::default(),
            Encoding::FAST_LOSSLESS,
            channels,
        );
        exr::image::Image::from_layer(layer)
            .write()
            .to_file(path)
            .expect("write UV test EXR");
    }

    fn render_uv_sample(name: &str, uv_mapping: Option<usize>) -> (std::sync::Arc<Image>, PathBuf) {
        use crate::engine::Renderer;
        use crate::model::{Format, Graph, NodeKind, Value};

        let path = sample_file(name);
        write_uv_sample(&path);
        let p = path.to_str().unwrap();

        let names = channel_names(p).unwrap();
        assert!(pass_names(&names).contains(&"View Layer.UV".to_string()));

        let mut g = Graph::new();
        let file = g.add_node(NodeKind::FileIn, [0.0, 0.0]);
        g.node_mut(file).unwrap().param_mut("path").unwrap().value =
            Value::Text(p.into());
        let channels_manager = g.add_node(NodeKind::ChannelsManager, [120.0, 0.0]);
        g.connect(file, channels_manager, 0).unwrap();
        let node = g.node_mut(channels_manager).unwrap();
        node.param_mut("output_layer").unwrap().value =
            Value::Text("View Layer.UV".into());
        if let Some(mapping) = uv_mapping {
            node.param_mut("uv_mapping").unwrap().value = Value::Enum(mapping);
        }

        let fmt = Format {
            width: 2,
            height: 2,
            ..Format::default()
        };
        let out = Renderer::new().render(&g, channels_manager, 0, &fmt).unwrap();
        (out, path)
    }

    #[test]
    fn uv_pass_extracts_uvwa_rgba() {
        let (out, path) = render_uv_sample("uv_extract_uvwa", None);

        assert_eq!(out.pixel_at(0, 0), [0.25, 0.10, 0.90, 1.0]);
        assert_eq!(out.pixel_at(1, 0), [0.35, 0.20, 0.80, 1.0]);
        assert_eq!(out.pixel_at(0, 1), [0.45, 0.30, 0.70, 0.0]);
        assert_eq!(out.pixel_at(1, 1), [0.55, 0.40, 0.60, 1.0]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn uv_pass_can_extract_uva_display() {
        let (out, path) = render_uv_sample("uv_extract_uva", Some(1));

        assert_eq!(out.pixel_at(0, 0), [1.0, 0.25, 0.10, 1.0]);
        assert_eq!(out.pixel_at(1, 0), [1.0, 0.35, 0.20, 1.0]);
        assert_eq!(out.pixel_at(0, 1), [0.0, 0.45, 0.30, 0.0]);
        assert_eq!(out.pixel_at(1, 1), [1.0, 0.55, 0.40, 1.0]);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn discovered_uv_pass_selects_uva_display() {
        let path = sample_file("uv_pass_auto_mapping");
        write_uv_sample(&path);
        let names = channel_names(path.to_str().unwrap()).unwrap();
        let pass = "View Layer.UV";
        assert!(pass_names(&names).contains(&pass.to_string()));
        assert_eq!(
            crate::engine::channels_manager::uv_mapping_index_for_pass(&names, pass),
            crate::engine::channels_manager::UV_MAPPING_UVA_INDEX
        );
        std::fs::remove_file(path).unwrap();
    }
}
