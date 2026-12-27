//! Q1 interaction benchmark skeleton (checklist Q1-11…Q1-16, Q1-19).
//!
//! Run with `cargo bench --bench interaction`. The scene and method are fixed
//! so results are reproducible; numeric targets live in `targets.toml` and
//! must be agreed by the team before this harness can report a pass.

use slate::engine::Renderer;
use slate::model::{Format, NodeKind, Project};
use std::env;
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

const ITERATIONS: usize = 21;
const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;
const FRAME: i32 = 18;

fn scene() -> (Project, u64, u64) {
    let mut project = Project::default();
    project.name = "bench_interaction".into();
    project.format = Format {
        width: WIDTH,
        height: HEIGHT,
        fps: 24.0,
        start: 1,
        end: 100,
    };
    let source = project
        .graph
        .add_node(NodeKind::Checkerboard, [0.0, 0.0]);
    let blur = project.graph.add_node(NodeKind::Blur, [220.0, 0.0]);
    let grade = project
        .graph
        .add_node(NodeKind::ColorCorrect, [440.0, 0.0]);
    let output = project.graph.add_node(NodeKind::Viewer, [660.0, 0.0]);
    project.graph.connect(source, blur, 0).expect("source→blur");
    project.graph.connect(blur, grade, 0).expect("blur→grade");
    project.graph.connect(grade, output, 0).expect("grade→viewer");
    if let Some(node) = project.graph.node_mut(blur) {
        node.set_f("radius", 8.0);
    }
    if let Some(node) = project.graph.node_mut(grade) {
        node.set_f("gain", 1.05);
    }
    project.viewer = Some(output);
    (project, grade, output)
}

fn percentile(samples: &[f64], fraction: f64) -> f64 {
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let index = ((sorted.len() - 1) as f64 * fraction).round() as usize;
    sorted[index]
}

/// Cold path: a fresh renderer per iteration, so the whole graph is evaluated.
fn measure_cold(project: &Project, output: u64) -> (Vec<f64>, usize) {
    let mut samples = Vec::with_capacity(ITERATIONS);
    let mut peak_bytes = 0usize;
    for _ in 0..ITERATIONS {
        let mut renderer = Renderer::new();
        let start = Instant::now();
        let image = renderer
            .render(&project.graph, output, FRAME, &project.format)
            .expect("cold render");
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        peak_bytes = peak_bytes.max(renderer.cache_bytes());
        assert_eq!(image.w, WIDTH as usize);
        assert_eq!(image.h, HEIGHT as usize);
    }
    (samples, peak_bytes)
}

/// Cache reuse: repeated renders of the same node on one populated renderer.
fn measure_cache_hit(project: &Project, output: u64) -> (Vec<f64>, usize) {
    let mut renderer = Renderer::new();
    renderer
        .render(&project.graph, output, FRAME, &project.format)
        .expect("warm render");
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let start = Instant::now();
        let image = renderer
            .render(&project.graph, output, FRAME, &project.format)
            .expect("cache hit render");
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(image.w, WIDTH as usize);
        assert_eq!(image.h, HEIGHT as usize);
    }
    (samples, renderer.cache_bytes())
}

/// Viewer latency proxy: edit the last node before the Viewer, invalidate the
/// affected branch and re-render while the upstream cache stays warm. This is
/// the CPU-side cost of a slider drag; UI painting and GPU display are excluded.
fn measure_viewer_edit(project: &mut Project, grade: u64, output: u64) -> (Vec<f64>, usize) {
    let mut renderer = Renderer::new();
    renderer
        .render(&project.graph, output, FRAME, &project.format)
        .expect("warm render");
    let fmt = project.format.clone();
    let mut samples = Vec::with_capacity(ITERATIONS);
    for i in 0..ITERATIONS {
        let gain = 1.0 + 0.05 * (i as f32);
        project
            .graph
            .node_mut(grade)
            .expect("grade node")
            .set_f("gain", gain);
        let start = Instant::now();
        renderer.invalidate_from(&project.graph, grade);
        let image = renderer
            .render(&project.graph, output, FRAME, &fmt)
            .expect("edit render");
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(image.w, WIDTH as usize);
        assert_eq!(image.h, HEIGHT as usize);
    }
    (samples, renderer.cache_bytes())
}

fn targets() -> Vec<(String, Option<f64>)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("targets.toml");
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut result = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or_default().trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        let parsed = if value == "null" {
            None
        } else {
            value.parse::<f64>().ok()
        };
        result.push((key.trim().to_string(), parsed));
    }
    result
}

fn main() {
    let (mut project, grade, output) = scene();

    let (cold, cold_peak) = measure_cold(&project, output);
    let (cache_hit, cache_peak) = measure_cache_hit(&project, output);
    let (edit, edit_peak) = measure_viewer_edit(&mut project, grade, output);

    let mut full_renderer = Renderer::new();
    let start = Instant::now();
    full_renderer
        .render(&project.graph, output, FRAME, &project.format)
        .expect("full frame render");
    let full_frame_ms = start.elapsed().as_secs_f64() * 1000.0;

    let results = [
        ("graph_eval_p95_ms", percentile(&cold, 0.95)),
        ("viewer_latency_p95_ms", percentile(&edit, 0.95)),
        ("cache_reuse_p95_ms", percentile(&cache_hit, 0.95)),
        ("full_frame_render_ms", full_frame_ms),
        (
            "memory_peak_bytes",
            cold_peak.max(cache_peak).max(edit_peak) as f64,
        ),
    ];

    let configured = targets();
    let any_target = configured.iter().any(|(_, value)| value.is_some());
    let mut failures = Vec::new();
    let target_values: Vec<(String, Option<f64>)> = results
        .iter()
        .map(|(key, value)| {
            let target = configured
                .iter()
                .find(|(name, _)| name.as_str() == *key)
                .and_then(|(_, value)| *value);
            if let Some(limit) = target {
                if *value > limit {
                    failures.push(format!("{}: {:.2} > {:.2}", key, value, limit));
                }
            }
            (key.to_string(), target)
        })
        .collect();

    let status = if !any_target {
        "targets-unset"
    } else if failures.is_empty() {
        "pass"
    } else {
        "fail"
    };

    let report = serde_json::json!({
        "status": status,
        "method": format!(
            "{} iterations per path; cold = fresh Renderer each iteration; cache reuse = repeated render on a populated Renderer; viewer latency = ColorCorrect gain edit + invalidate_from + re-render with upstream cache warm; p95 reported; CPU headless evaluator (no window, UI paint or GPU display); memory_peak_bytes is Renderer::cache_bytes only",
            ITERATIONS
        ),
        "memory_scope": "render_cache_bytes_only (excludes decoded file cache, GPU textures, process overhead)",
        "scene": {
            "name": "bench_interaction",
            "graph": "Checkerboard -> Blur(radius=8) -> ColorCorrect(gain=1.05) -> Viewer",
            "resolution": [WIDTH, HEIGHT],
            "frame": FRAME
        },
        "results": results.iter().map(|(k, v)| (k.to_string(), serde_json::json!(v))).collect::<serde_json::Map<String, serde_json::Value>>(),
        "targets": target_values.iter().map(|(k, v)| (k.clone(), serde_json::json!(v))).collect::<serde_json::Map<String, serde_json::Value>>(),
        "not_measured": {
            "memory_multi_pass_exr_bytes": null,
            "gpu_preview_ms": null,
            "reason": "multi-pass EXR benchmark scene, GPU timing harness and process-wide memory sampling are Q1-13/G4 evidence, not yet implemented"
        }
    });

    let out = env::var_os("NODA_BENCH_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target")
                .join("bench")
                .join("interaction_report.json")
        });
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).expect("create benchmark output directory");
    }
    fs::write(&out, serde_json::to_string_pretty(&report).unwrap()).expect("write benchmark report");

    for (key, value) in &results {
        println!("{key}: {value:.2}");
    }
    println!("status: {status}");
    println!("report: {}", out.display());
    if !failures.is_empty() {
        for failure in &failures {
            eprintln!("target missed: {failure}");
        }
        std::process::exit(1);
    }
}
