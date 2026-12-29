//! Optional local image regression for stage 4: geometry occlusion of the
//! volume, scene-light response, HDRI lighting and self-shadowing.
//!
//! Provide the stage-one reference comps and the gasoline sequence:
//! `VDB_STAGE4_OUT`, `VDB_STAGE4_BASE`, `VDB_STAGE4_DATA`.
#![cfg(feature = "vdb-preview")]
use serde_json::json;
use slate::{
    engine::{Image, Renderer},
    model::{NodeId, NodeKind, Project, Value},
};
use std::{
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

fn set_kind(project: &mut Project, kind: NodeKind, key: &str, value: Value) {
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

fn set_id(project: &mut Project, id: NodeId, key: &str, value: Value) {
    let param = project
        .graph
        .node_mut(id)
        .unwrap_or_else(|| panic!("missing node {id}"))
        .param_mut(key)
        .unwrap_or_else(|| panic!("missing param {key}"));
    assert!(param.keys.is_empty() && param.expression.is_none(), "animated {key}");
    param.value = value;
}

fn color(rgb: [f32; 3]) -> Value {
    Value::Color([rgb[0], rgb[1], rgb[2], 1.0])
}

fn scene_id(project: &Project) -> NodeId {
    project
        .graph
        .nodes
        .iter()
        .find(|n| n.kind == NodeKind::Scene3D)
        .expect("base comp has a Scene3D hub")
        .id
}

/// Append a node to the Scene3D hub on the first free object socket.
fn wire_to_scene(project: &mut Project, id: NodeId) {
    let scene = scene_id(project);
    let node = project.graph.node_mut(scene).unwrap();
    let slot = node
        .inputs
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, slot)| slot.is_none())
        .map(|(index, _)| index)
        .unwrap_or_else(|| {
            node.inputs.push(None);
            node.inputs.len() - 1
        });
    project.graph.connect(id, scene, slot).unwrap();
}

fn add_card(
    project: &mut Project,
    name: &str,
    centre: [f32; 3],
    width: f32,
    height: f32,
    opacity: f32,
) -> NodeId {
    let id = project.graph.add_node_named(NodeKind::Card3D, name, [0.0, 0.0]);
    for (key, value) in [
        ("translate_x", Value::Float(centre[0])),
        ("translate_y", Value::Float(centre[1])),
        ("translate_z", Value::Float(centre[2])),
        ("width", Value::Float(width)),
        ("height", Value::Float(height)),
        ("project_ratio", Value::Bool(false)),
        ("opacity", Value::Float(opacity)),
        ("double_sided", Value::Bool(true)),
    ] {
        set_id(project, id, key, value);
    }
    wire_to_scene(project, id);
    id
}

fn add_light(
    project: &mut Project,
    name: &str,
    light_type: usize,
    intensity: f32,
    rotate_y: f32,
    hdri_path: &str,
) -> NodeId {
    let id = project.graph.add_node_named(NodeKind::Light3D, name, [0.0, 0.0]);
    for (key, value) in [
        ("light_type", Value::Enum(light_type)),
        ("color", color([1.0, 1.0, 1.0])),
        ("intensity", Value::Float(intensity)),
        ("rotate_y", Value::Float(rotate_y)),
        ("cast_shadow", Value::Bool(true)),
        ("self_shadow", Value::Bool(false)),
        ("shadow_softness", Value::Float(0.0)),
        ("hdri_samples", Value::Int(32)),
        ("hdri_ao_strength", Value::Float(0.0)),
    ] {
        set_id(project, id, key, value);
    }
    if !hdri_path.is_empty() {
        set_id(project, id, "hdri_path", Value::Text(hdri_path.into()));
    }
    wire_to_scene(project, id);
    id
}

/// Campfire base comp at frame 0, 640x360, with the stage-2 placement/density
/// that the previous stages validated.
fn campfire_base(input: &Path, fixture: &Path) -> (Project, NodeId) {
    let mut p = Project::load(&input.join("campfire-base.noda")).unwrap();
    p.format.width = 640;
    p.format.height = 360;
    p.current_frame = 0;
    let render = NodeKind::ScanlineRender;
    let vdb = NodeKind::VdbIn;
    let id = p.graph.nodes.iter().find(|n| n.kind == render).unwrap().id;
    set_kind(&mut p, render, "background", Value::Color([0.0; 4]));
    set_kind(&mut p, render, "backend", Value::Enum(0));
    set_kind(
        &mut p,
        vdb,
        "path",
        Value::Text(fixture.to_string_lossy().into_owned()),
    );
    set_kind(&mut p, vdb, "sequence", Value::Bool(false));
    set_kind(&mut p, vdb, "vdb_quality", Value::Enum(2));
    set_kind(&mut p, vdb, "volume_steps", Value::Int(192));
    set_kind(&mut p, vdb, "density_scale", Value::Float(55.0));
    set_kind(&mut p, vdb, "vdb_density_mode", Value::Enum(0));
    (p, id)
}

fn fire_smoke_look(project: &mut Project) {
    let vdb = NodeKind::VdbIn;
    set_kind(project, vdb, "smoke_color", color([0.18, 0.20, 0.24]));
    set_kind(project, vdb, "fire_color", color([1.0, 0.42, 0.09]));
    set_kind(project, vdb, "emission_mode", Value::Enum(0));
    set_kind(project, vdb, "emission_gain", Value::Float(2.0));
    set_kind(project, vdb, "fire_intensity", Value::Float(1.0));
    set_kind(project, vdb, "vdb_solo", Value::Enum(0));
}

fn smoke_look(project: &mut Project) {
    let vdb = NodeKind::VdbIn;
    set_kind(project, vdb, "smoke_color", color([0.5, 0.5, 0.5]));
    set_kind(project, vdb, "emission_mode", Value::Enum(0));
    set_kind(project, vdb, "emission_gain", Value::Float(0.0));
    set_kind(project, vdb, "fire_intensity", Value::Float(0.0));
}

fn shoot(project: &Project, id: NodeId, out: &Path, stem: &str) -> (Arc<Image>, u128) {
    let mut local = Renderer::new();
    let start = Instant::now();
    let image = local
        .render(&project.graph, id, project.current_frame, &project.format)
        .unwrap();
    let elapsed_ms = start.elapsed().as_millis();
    assert_eq!((image.w, image.h), (640, 360));
    assert!(image.px.iter().flatten().all(|v| v.is_finite()));
    let mut raw = BufWriter::new(fs::File::create(out.join(format!("{stem}.rgba32"))).unwrap());
    for pixel in &image.px {
        for v in pixel {
            raw.write_all(&v.to_le_bytes()).unwrap();
        }
    }
    raw.flush().unwrap();
    (image, elapsed_ms)
}

fn max_channel(image: &Image, channels: std::ops::Range<usize>) -> f32 {
    image
        .px
        .iter()
        .flat_map(|p| channels.clone().map(move |c| p[c]))
        .fold(0.0f32, f32::max)
}

fn sum_alpha(image: &Image) -> f32 {
    image.px.iter().map(|p| p[3]).sum()
}

fn mean_rgb_visible(image: &Image) -> f32 {
    let mut total = 0.0;
    let mut count = 0.0;
    for p in &image.px {
        if p[3] > 0.05 {
            total += (p[0] + p[1] + p[2]) / 3.0;
            count += 1.0;
        }
    }
    if count > 0.0 { total / count } else { 0.0 }
}

fn diff_sum(a: &Image, b: &Image) -> f64 {
    a.px
        .iter()
        .zip(&b.px)
        .map(|(p, q)| {
            (0..4).map(|c| (p[c] - q[c]).abs() as f64).sum::<f64>()
        })
        .sum()
}

fn diff_max(a: &Image, b: &Image) -> f32 {
    a.px
        .iter()
        .zip(&b.px)
        .flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs()))
        .fold(0.0f32, f32::max)
}

fn alpha_equal(a: &Image, b: &Image) -> bool {
    a.px.iter().zip(&b.px).all(|(p, q)| (p[3] - q[3]).abs() < 1e-6)
}

fn run(project: &mut Project, id: NodeId, out: &Path, stem: &str) -> Arc<Image> {
    let comp = out.join(format!("{stem}.noda"));
    project.save(&comp).unwrap();
    let reloaded = Project::load(&comp).unwrap();
    let (image, elapsed_ms) = shoot(&reloaded, id, out, stem);
    println!("{stem}: {elapsed_ms} ms");
    image
}

#[test]
#[ignore = "requires the stage-one reference comps and a local GPU adapter"]
fn vdb_stage4_images() {
    let out = PathBuf::from(std::env::var_os("VDB_STAGE4_OUT").expect("output directory"));
    let input = PathBuf::from(std::env::var_os("VDB_STAGE4_BASE").expect("stage-one directory"));
    let gasoline = PathBuf::from(std::env::var_os("VDB_STAGE4_DATA").expect("gasoline directory"));
    let _ = &gasoline;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vdb/smallCampfire_0000.vdb");
    let hdri = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hdri/studio_blue_warm.exr");

    let mut results = Vec::new();

    // ------------------------------------------------------------------
    // Sheet A: geometry occlusion. The camera looks down -Z from
    // (0, -72.5, 360); the plume is centred near the origin. Cards are XY
    // quads facing +Z, so they sit in front of, behind or across the volume.
    // ------------------------------------------------------------------
    let mut runs = Vec::new();
    let mut images = std::collections::HashMap::new();

    let (mut p, id) = campfire_base(&input, &fixture);
    images.insert("none".to_string(), run(&mut p, id, &out, "occ-00-none"));

    // A card-only reference for each geometry: same comp with the volume path
    // cleared, so the render shows the geometry alone.
    // In this comp the plume sits around z = -220..-100 (the legacy placement
    // keeps the source origin), so "behind" is -260, "intersecting" -150 and
    // "front" +140.
    let card_cases: &[(&str, &str, [f32; 3], f32, f32)] = &[
        ("behind", "occ-card-behind", [0.0, -72.5, -260.0], 260.0, 180.0),
        ("intersecting", "occ-card-mid", [0.0, -72.5, -150.0], 110.0, 220.0),
        ("front", "occ-card-front", [0.0, -72.5, 140.0], 110.0, 80.0),
    ];
    for (label, stem, centre, width, height) in card_cases {
        let (mut p, id) = campfire_base(&input, &fixture);
        add_card(&mut p, "Card", *centre, *width, *height, 1.0);
        let image = run(&mut p, id, &out, stem);
        images.insert((*label).to_string(), image.clone());
        runs.push(json!({
            "variant": label,
            "stem": stem,
            "max_rgb": max_channel(&image, 0..3),
            "max_alpha": max_channel(&image, 3..4),
            "sum_alpha": sum_alpha(&image),
        }));

        // Card-only reference: clear the VDB path.
        let card_only_stem = format!("{stem}-only");
        let mut p_card = Project::load(&out.join(format!("{stem}.noda"))).unwrap();
        set_kind(&mut p_card, NodeKind::VdbIn, "path", Value::Text(String::new()));
        let card_only = run(&mut p_card, id, &out, &card_only_stem);
        images.insert(format!("{label}-only"), card_only);
    }

    let none = &images["none"];
    let behind = &images["behind"];
    let mid = &images["intersecting"];
    let front = &images["front"];
    let behind_only = &images["behind-only"];
    let mid_only = &images["intersecting-only"];
    let front_only = &images["front-only"];

    // Behind: the card is visible as a rectangle and the volume still draws
    // over it; outside the card the frame equals the volume-only reference.
    let card_pixels = |img: &Image| img.px.iter().filter(|p| p[3] > 0.99).count();
    assert!(card_pixels(behind_only) > 10_000, "behind card must cover a visible area");
    assert!(
        diff_sum(behind, behind_only) > 1000.0,
        "volume must stay visible in front of a card behind it"
    );
    let mut behind_outside_delta = 0.0f32;
    for ((a, b), c) in behind.px.iter().zip(&behind_only.px).zip(&none.px) {
        if b[3] < 0.01 {
            behind_outside_delta = behind_outside_delta.max((a[0] - c[0]).abs() + (a[3] - c[3]).abs());
        }
    }
    assert!(behind_outside_delta < 2e-3, "a card behind must not change the volume outside its area");
    // Front: every pixel covered by the card equals the card-only reference
    // (the volume behind it is hidden), while the plume stays visible around it.
    let mut front_card_delta = 0.0f32;
    let mut front_covered = 0usize;
    for (a, b) in front.px.iter().zip(&front_only.px) {
        if b[3] > 0.99 {
            front_covered += 1;
            for c in 0..4 {
                front_card_delta = front_card_delta.max((a[c] - b[c]).abs());
            }
        }
    }
    assert!(front_covered > 5000, "front card must cover a visible area");
    assert!(
        front_card_delta < 2e-3,
        "a card in front must hide the volume behind it (max delta {front_card_delta})"
    );
    let mut front_around_delta = 0.0f32;
    for ((a, b), c) in front.px.iter().zip(&front_only.px).zip(&none.px) {
        if b[3] < 0.01 {
            front_around_delta = front_around_delta.max((a[0] - c[0]).abs() + (a[3] - c[3]).abs());
        }
    }
    assert!(front_around_delta < 2e-3, "the plume must stay intact around the front card");
    // Intersecting: the frame differs from both the card alone and the volume
    // alone: the front of the plume draws over the card, the back is hidden.
    assert!(
        diff_sum(mid, mid_only) > 500.0,
        "the front of the plume must draw over a crossing card ({})",
        diff_sum(mid, mid_only)
    );
    assert!(
        diff_sum(mid, none) > 500.0,
        "the crossing card must hide part of the plume ({})",
        diff_sum(mid, none)
    );
    // Card pixels that no volume covers must still be pure card.
    let mut card_pixels_kept = 0usize;
    let mut card_pixels_covered = 0usize;
    for (a, b) in mid.px.iter().zip(&mid_only.px) {
        if b[3] > 0.99 {
            if (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3 {
                card_pixels_kept += 1;
            } else {
                card_pixels_covered += 1;
            }
        }
    }
    assert!(card_pixels_kept > 1000, "uncovered card pixels must stay untouched");
    assert!(card_pixels_covered > 100, "the front of the plume must tint the crossing card");
    results.push(json!({
        "sheet": "occlusion",
        "runs": runs,
        "diff_volume_vs_card_only": {
            "behind": diff_sum(behind, behind_only),
            "intersecting": diff_sum(mid, mid_only),
            "front": diff_sum(front, front_only),
        },
        "diff_intersecting_vs_volume_only": diff_sum(mid, none),
    }));

    // ------------------------------------------------------------------
    // Sheet B: scene-light response. Pure grey smoke so the lighting is the
    // whole signal, then the default fire+smoke look under the same light.
    // ------------------------------------------------------------------
    let mut runs = Vec::new();
    let mut light_images = std::collections::HashMap::new();

    let mut make_lighting = |name: &str, light: Option<usize>, lighting: f32, self_shadow: f32, smoke_only: bool| {
        let (mut p, id) = campfire_base(&input, &fixture);
        if smoke_only {
            smoke_look(&mut p);
        } else {
            fire_smoke_look(&mut p);
        }
        set_kind(&mut p, NodeKind::VdbIn, "vdb_lighting", Value::Float(lighting));
        set_kind(&mut p, NodeKind::VdbIn, "vdb_self_shadow", Value::Float(self_shadow));
        match light {
            None => {}
            Some(1) => {
                // Direct light from front-left; cast_shadow enables self-shadow.
                add_light(&mut p, "Key", 1, 2.0, -35.0, "");
            }
            Some(5) => {
                add_light(&mut p, "Environment", 5, 0.6, 0.0, &hdri.to_string_lossy());
            }
            _ => unreachable!(),
        }
        let stem = format!("light-{name}");
        let image = run(&mut p, id, &out, &stem);
        runs.push(json!({
            "variant": name,
            "stem": stem,
            "max_rgb": max_channel(&image, 0..3),
            "max_alpha": max_channel(&image, 3..4),
            "sum_alpha": sum_alpha(&image),
            "mean_rgb_visible": mean_rgb_visible(&image),
        }));
        light_images.insert(name.to_string(), image);
    };

    make_lighting("smoke-unlit", None, 1.0, 1.0, true);
    make_lighting("smoke-lit", Some(1), 1.0, 0.0, true);
    make_lighting("smoke-self-shadow", Some(1), 1.0, 1.0, true);
    make_lighting("smoke-lighting-off", Some(1), 0.0, 1.0, true);
    make_lighting("smoke-hdri", Some(5), 1.0, 1.0, true);
    make_lighting("fire-smoke-lit", Some(1), 1.0, 1.0, false);

    let unlit = &light_images["smoke-unlit"];
    let lit = &light_images["smoke-lit"];
    let self_shadow = &light_images["smoke-self-shadow"];
    let off = &light_images["smoke-lighting-off"];
    let hdri_img = &light_images["smoke-hdri"];
    let fire_lit = &light_images["fire-smoke-lit"];

    assert!(alpha_equal(unlit, lit), "scene lights must not change volume alpha");
    assert!(alpha_equal(lit, self_shadow), "self-shadow must not change volume alpha");
    assert!(alpha_equal(unlit, hdri_img), "HDRI lighting must not change volume alpha");
    assert!(diff_max(unlit, off) < 1e-5, "Scene Light Response 0 must keep the unlit look");
    assert!(
        mean_rgb_visible(lit) > mean_rgb_visible(unlit) * 1.15,
        "a direct light must brighten the smoke: {} vs {}",
        mean_rgb_visible(lit),
        mean_rgb_visible(unlit)
    );
    assert!(
        mean_rgb_visible(self_shadow) < mean_rgb_visible(lit) * 0.95,
        "self-shadow must darken the smoke: {} vs {}",
        mean_rgb_visible(self_shadow),
        mean_rgb_visible(lit)
    );
    assert!(diff_sum(unlit, hdri_img) > 200.0, "HDRI must change the smoke lighting");
    assert!(max_channel(fire_lit, 0..1) > 0.5, "fire emission must stay visible under a scene light");
    results.push(json!({
        "sheet": "lighting",
        "runs": runs,
        "mean_rgb_visible": {
            "unlit": mean_rgb_visible(unlit),
            "lit": mean_rgb_visible(lit),
            "self_shadow": mean_rgb_visible(self_shadow),
            "hdri": mean_rgb_visible(hdri_img),
            "fire_smoke_lit": mean_rgb_visible(fire_lit),
        },
    }));

    // ------------------------------------------------------------------
    // Sheet C: CPU vs GPU on real comps: crossing card + direct light, and
    // HDRI smoke. Both backends must agree on occlusion and lighting.
    // ------------------------------------------------------------------
    let mut runs = Vec::new();
    let mut parity_images = std::collections::HashMap::new();
    let parity_cases: &[(&str, Option<usize>, bool)] = &[
        ("card-light", Some(1), false),
        ("hdri-smoke", Some(5), true),
    ];
    for (label, light, smoke_only) in parity_cases {
        let mut images_backend = Vec::new();
        for backend in [0usize, 1usize] {
            let (mut p, id) = campfire_base(&input, &fixture);
            if *label == "card-light" {
                add_card(&mut p, "Card", [0.0, -72.5, -150.0], 110.0, 220.0, 1.0);
            }
            if *smoke_only {
                smoke_look(&mut p);
            }
            set_kind(&mut p, NodeKind::VdbIn, "vdb_lighting", Value::Float(1.0));
            set_kind(&mut p, NodeKind::VdbIn, "vdb_self_shadow", Value::Float(1.0));
            match light {
                Some(1) => {
                    add_light(&mut p, "Key", 1, 2.0, -35.0, "");
                }
                Some(5) => {
                    add_light(&mut p, "Environment", 5, 0.6, 0.0, &hdri.to_string_lossy());
                }
                _ => {}
            }
            set_kind(&mut p, NodeKind::ScanlineRender, "backend", Value::Enum(backend));
            let stem = format!("parity-{label}-{}", if backend == 0 { "cpu" } else { "gpu" });
            let image = run(&mut p, id, &out, &stem);
            runs.push(json!({
                "variant": format!("{label}-{}", if backend == 0 { "cpu" } else { "gpu" }),
                "stem": stem,
                "max_rgb": max_channel(&image, 0..3),
                "max_alpha": max_channel(&image, 3..4),
            }));
            images_backend.push(image);
        }
        let cpu = &images_backend[0];
        let gpu = &images_backend[1];
        let mut total = 0.0f64;
        let mut worst = 0.0f32;
        for (a, b) in cpu.px.iter().zip(&gpu.px) {
            for c in 0..4 {
                let delta = (a[c] - b[c]).abs();
                total += delta as f64;
                worst = worst.max(delta);
            }
        }
        let mean = total / (640.0 * 360.0 * 4.0);
        assert!(mean < 0.01, "{label}: mean GPU/CPU delta is {mean}");
        assert!(worst < 0.95, "{label}: worst GPU/CPU delta is {worst}");
        parity_images.insert((*label).to_string(), images_backend);
        results.push(json!({
            "sheet": "parity",
            "variant": label,
            "mean_delta": mean,
            "worst_delta": worst,
        }));
    }

    // A small portable demo comp: campfire + crossing card + direct light.
    // The VDB path is project-relative so the comp can ship in the ZIP.
    {
        let (mut p, id) = campfire_base(&input, &fixture);
        fire_smoke_look(&mut p);
        set_kind(
            &mut p,
            NodeKind::VdbIn,
            "path",
            Value::Text("tests/fixtures/vdb/smallCampfire_0000.vdb".into()),
        );
        set_kind(&mut p, NodeKind::VdbIn, "vdb_lighting", Value::Float(1.0));
        set_kind(&mut p, NodeKind::VdbIn, "vdb_self_shadow", Value::Float(1.0));
        add_card(&mut p, "Card", [0.0, -72.5, -150.0], 110.0, 220.0, 1.0);
        add_light(&mut p, "Key", 1, 2.0, -35.0, "");
        let demo = out.join("VDB - Lighting Demo.noda");
        p.save(&demo).unwrap();
        let reloaded = Project::load(&demo).unwrap();
        let (image, _) = shoot(&reloaded, id, &out, "demo-lighting");
        assert!(image.px.iter().flatten().all(|v| v.is_finite()));
    }

    fs::write(
        out.join("render-diagnostics.json"),
        serde_json::to_vec_pretty(&results).unwrap(),
    )
    .unwrap();
    // Keep the parity images alive until here so the borrow checker accepts
    // the references used in the assertions above.
    drop(parity_images);
}

