//! Optional local image regression for the stage-3 VDB look controls.
//! Provide the stage-one reference comps and the gasoline sequence:
//! `VDB_STAGE3_OUT`, `VDB_STAGE3_BASE`, `VDB_STAGE3_DATA`.
#![cfg(feature = "vdb-preview")]
use serde_json::json;
use slate::{
    engine::{scene::volume, Image, Renderer},
    model::{NodeKind, Project, Value},
};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    time::Instant,
};

fn set(project: &mut Project, kind: NodeKind, key: &str, value: Value) {
    let param = project
        .graph
        .nodes
        .iter_mut()
        .find(|n| n.kind == kind)
        .unwrap()
        .param_mut(key)
        .unwrap();
    assert!(param.keys.is_empty() && param.expression.is_none(), "animated {key}");
    param.value = value;
}

fn color(rgb: [f32; 3]) -> Value {
    Value::Color([rgb[0], rgb[1], rgb[2], 1.0])
}

/// Look variants layered on top of the placement/density settings that stage 2
/// validated for each asset.
fn apply_look(project: &mut Project, label: &str) {
    let vdb = NodeKind::VdbIn;
    // Start every variant from the legacy Heat defaults so the comparison is
    // independent of whatever the source comp stored.
    set(project, vdb, "emission_mode", Value::Enum(0));
    set(project, vdb, "smoke_color", color([0.18, 0.20, 0.24]));
    set(project, vdb, "fire_color", color([1.0, 0.42, 0.09]));
    set(project, vdb, "emission_gain", Value::Float(2.0));
    set(project, vdb, "fire_intensity", Value::Float(1.0));
    set(project, vdb, "vdb_solo", Value::Enum(0));
    match label {
        "fire-smoke" => {}
        "neutral" => {
            set(project, vdb, "smoke_color", color([0.5, 0.5, 0.5]));
            set(project, vdb, "fire_color", color([1.0, 1.0, 1.0]));
            set(project, vdb, "emission_gain", Value::Float(1.0));
        }
        "smoke" => {
            set(project, vdb, "smoke_color", color([0.35, 0.37, 0.40]));
            set(project, vdb, "emission_gain", Value::Float(0.0));
            set(project, vdb, "fire_intensity", Value::Float(0.0));
        }
        "smoke-grey" => {
            set(project, vdb, "emission_gain", Value::Float(0.8));
        }
        "smoke-teal" => {
            set(project, vdb, "emission_gain", Value::Float(0.8));
            set(project, vdb, "smoke_color", color([0.08, 0.35, 0.42]));
        }
        "fire-x3" => {
            set(project, vdb, "fire_intensity", Value::Float(3.0));
        }
        "solo-smoke" => {
            set(project, vdb, "vdb_solo", Value::Enum(1));
        }
        "solo-fire" => {
            set(project, vdb, "vdb_solo", Value::Enum(2));
        }
        "solo-alpha" => {
            set(project, vdb, "vdb_solo", Value::Enum(3));
        }
        other => panic!("unknown look variant {other}"),
    }
}

#[test]
#[ignore = "requires a local source sequence and stage-one reference comps"]
fn vdb_stage3_images() {
    let out = PathBuf::from(std::env::var_os("VDB_STAGE3_OUT").expect("output directory"));
    let input = PathBuf::from(std::env::var_os("VDB_STAGE3_BASE").expect("stage-one directory"));
    let gasoline = PathBuf::from(std::env::var_os("VDB_STAGE3_DATA").expect("gasoline directory"));
    let pattern = gasoline.join("embergen_gasoline_explosion_a_#.vdb");
    let campfire = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vdb/smallCampfire_0000.vdb");

    let reference =
        volume::load_frame(&gasoline.join("embergen_gasoline_explosion_a_27.vdb"), 27).unwrap();
    let grid = reference.grid("density").unwrap();
    let ref_peak = grid.min_max().unwrap().1;
    let pivot = volume::grid_center(&grid.transform, grid.bbox_min, grid.bbox_max);
    let (scale, shift) = volume::import_fit(&grid.transform, grid.bbox_min, grid.bbox_max, 0);

    // Sheet A: presets and tint independence. Sheet B: fire intensity and solo.
    let looks: &[(&str, &[&str])] = &[
        (
            "looks",
            &["fire-smoke", "neutral", "smoke", "smoke-grey", "smoke-teal"],
        ),
        (
            "preview",
            &["fire-smoke", "fire-x3", "solo-smoke", "solo-fire", "solo-alpha"],
        ),
    ];

    let mut results = Vec::new();
    for (asset, frame) in [("campfire", 0), ("gasoline", 27)] {
        for (sheet, variants) in looks {
            let mut runs = Vec::new();
            let mut images = std::collections::HashMap::new();
            for &label in *variants {
                let stem = format!("{asset}-{frame:03}-{label}");
                let comp = out.join(format!("{stem}.noda"));
                let mut p = Project::load(&input.join(format!("{asset}-base.noda"))).unwrap();
                p.format.width = 640;
                p.format.height = 360;
                p.current_frame = frame;
                let render = NodeKind::ScanlineRender;
                let vdb = NodeKind::VdbIn;
                let id = p.graph.nodes.iter().find(|n| n.kind == render).unwrap().id;
                set(&mut p, render, "background", Value::Color([0.0; 4]));
                set(&mut p, render, "backend", Value::Enum(0));
                set(
                    &mut p,
                    vdb,
                    "path",
                    Value::Text(
                        if asset == "gasoline" { &pattern } else { &campfire }
                            .to_string_lossy()
                            .into_owned(),
                    ),
                );
                set(&mut p, vdb, "vdb_quality", Value::Enum(2));
                set(&mut p, vdb, "volume_steps", Value::Int(256));
                if asset == "campfire" {
                    set(&mut p, vdb, "sequence", Value::Bool(false));
                    set(&mut p, vdb, "density_scale", Value::Float(55.0));
                    set(&mut p, vdb, "vdb_density_mode", Value::Enum(0));
                } else {
                    set(&mut p, vdb, "density_scale", Value::Float(14.0));
                    set(&mut p, vdb, "vdb_density_mode", Value::Enum(1));
                    set(&mut p, vdb, "vdb_density_reference", Value::Float(ref_peak));
                    set(&mut p, vdb, "vdb_placement", Value::Enum(2));
                    set(
                        &mut p,
                        vdb,
                        "vdb_fit_reference",
                        Value::Text("timeline frame 27".into()),
                    );
                    for (key, v) in [
                        ("scale", scale),
                        ("translate_x", shift.x),
                        ("translate_y", shift.y),
                        ("translate_z", shift.z),
                        ("vdb_pivot_x", pivot.x),
                        ("vdb_pivot_y", pivot.y),
                        ("vdb_pivot_z", pivot.z),
                    ] {
                        set(&mut p, vdb, key, Value::Float(v));
                    }
                    for (key, v) in [
                        ("translate_x", 0.0),
                        ("translate_y", 0.0),
                        ("translate_z", 5.0),
                    ] {
                        set(&mut p, NodeKind::Camera3D, key, Value::Float(v));
                    }
                }
                apply_look(&mut p, label);
                p.save(&comp).unwrap();

                // Save/reopen: the look controls must survive a round trip.
                let reloaded = Project::load(&comp).unwrap();
                let node = reloaded.graph.nodes.iter().find(|n| n.kind == vdb).unwrap();
                assert_eq!(
                    node.f("fire_intensity"),
                    match label {
                        "fire-x3" => 3.0,
                        "smoke" => 0.0,
                        _ => 1.0,
                    }
                );
                assert_eq!(
                    node.e("vdb_solo"),
                    match label {
                        "solo-smoke" => 1,
                        "solo-fire" => 2,
                        "solo-alpha" => 3,
                        _ => 0,
                    }
                );

                let mut local = Renderer::new();
                let start = Instant::now();
                let image = local.render(&reloaded.graph, id, frame, &reloaded.format).unwrap();
                let elapsed_ms = start.elapsed().as_millis();
                assert_eq!((image.w, image.h), (640, 360));
                assert!(image.px.iter().flatten().all(|v| v.is_finite()));
                let mut raw =
                    BufWriter::new(fs::File::create(out.join(format!("{stem}.rgba32"))).unwrap());
                for pixel in &image.px {
                    for v in pixel {
                        raw.write_all(&v.to_le_bytes()).unwrap();
                    }
                }
                raw.flush().unwrap();
                println!("{stem}: {elapsed_ms} ms");
                runs.push(json!({
                    "variant": label,
                    "stem": stem,
                    "elapsed_ms": elapsed_ms,
                    "max_rgb": max_channel(&image, 0..3),
                    "max_alpha": max_channel(&image, 3..4),
                }));
                images.insert(label.to_string(), image);
            }

            // ---- assertions that pin the independence guarantees ----------
            let base = &images["fire-smoke"];
            let alpha_equal = |a: &Image, b: &Image| {
                a.px.iter().zip(&b.px).all(|(p, q)| p[3] == q[3])
            };
            match *sheet {
                "looks" => {
                    assert!(alpha_equal(base, &images["neutral"]), "{asset}: preset changed alpha");
                    assert!(alpha_equal(base, &images["smoke"]), "{asset}: Smoke preset changed alpha");
                    assert!(alpha_equal(base, &images["smoke-grey"]), "{asset}: gain changed alpha");
                    assert!(alpha_equal(base, &images["smoke-teal"]), "{asset}: tint changed alpha");
                    // Smoke preset removes fire: every covered pixel equals tint * alpha.
                    let tint = [0.35f32, 0.37, 0.40];
                    for p in &images["smoke"].px {
                        for c in 0..3 {
                            assert!(
                                (p[c] - tint[c] * p[3]).abs() < 1e-4,
                                "{asset}: Smoke preset is not pure smoke tint: {p:?}"
                            );
                        }
                    }
                }
                _ => {
                    assert!(alpha_equal(base, &images["fire-x3"]), "{asset}: Fire Intensity changed alpha");
                    assert!(alpha_equal(base, &images["solo-smoke"]), "{asset}: solo smoke changed alpha");
                    assert!(alpha_equal(base, &images["solo-alpha"]), "{asset}: solo alpha changed alpha");
                    // Solo Alpha is a white premultiplied matte.
                    for p in &images["solo-alpha"].px {
                        for c in 0..3 {
                            assert!((p[c] - p[3]).abs() < 1e-5, "{asset}: solo alpha not white: {p:?}");
                        }
                    }
                    // Solo Fire never exceeds the full render's coverage.
                    assert!(
                        images["solo-fire"].px.iter().zip(&base.px).all(|(p, q)| p[3] <= q[3] + 1e-6),
                        "{asset}: solo fire exceeded full alpha"
                    );
                    assert!(
                        max_channel(&images["fire-x3"], 0..3) > max_channel(base, 0..3) * 1.5,
                        "{asset}: Fire Intensity did not brighten the fire"
                    );
                    assert!(max_channel(&images["solo-smoke"], 0..3) > 0.0);
                    assert!(max_channel(&images["solo-fire"], 0..3) > 0.0);
                }
            }
            results.push(json!({
                "asset": asset,
                "frame": frame,
                "sheet": sheet,
                "runs": runs,
            }));
        }
    }
    fs::write(
        out.join("render-diagnostics.json"),
        serde_json::to_vec_pretty(&results).unwrap(),
    )
    .unwrap();
}

fn max_channel(image: &Image, channels: std::ops::Range<usize>) -> f32 {
    image
        .px
        .iter()
        .flat_map(|p| channels.clone().map(move |c| p[c]))
        .fold(0.0f32, f32::max)
}
