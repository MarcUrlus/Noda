//! Optional local image regression; provide the previous stage's fixtures, not production data.
#![cfg(feature = "vdb-preview")]
use serde_json::json;
use slate::{engine::{scene::volume, Image, Renderer}, model::{NodeKind, Project, Value}};
use std::{fs, io::{BufWriter, Write}, path::{Path, PathBuf}, time::Instant};

fn set(project: &mut Project, kind: NodeKind, key: &str, value: Value) {
    let param = project.graph.nodes.iter_mut().find(|n| n.kind == kind).unwrap().param_mut(key).unwrap();
    assert!(param.keys.is_empty() && param.expression.is_none(), "animated {key}");
    param.value = value;
}

fn overlap(a: &Image, b: &Image) -> f64 {
    let (both, either) = a.px.iter().zip(&b.px).fold((0, 0), |(i, u), (a, b)| {
        let (a, b) = (a[3] >= 0.01, b[3] >= 0.01);
        (i + usize::from(a && b), u + usize::from(a || b))
    });
    both as f64 / either.max(1) as f64
}

#[test]
#[ignore = "requires a local source sequence and stage-one reference comps"]
fn vdb_stage2_images() {
    let out = PathBuf::from(std::env::var_os("VDB_STAGE2_OUT").expect("output directory"));
    let input = PathBuf::from(std::env::var_os("VDB_STAGE2_BASE").expect("stage-one directory"));
    let gasoline = PathBuf::from(std::env::var_os("VDB_STAGE2_DATA").expect("gasoline directory"));
    let pattern = gasoline.join("embergen_gasoline_explosion_a_#.vdb");
    let campfire = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vdb/smallCampfire_0000.vdb");
    let reference = volume::load_frame(&gasoline.join("embergen_gasoline_explosion_a_27.vdb"), 27).unwrap();
    let grid = reference.grid("density").unwrap();
    let ref_peak = grid.min_max().unwrap().1;
    let pivot = volume::grid_center(&grid.transform, grid.bbox_min, grid.bbox_max);
    let (scale, shift) = volume::import_fit(&grid.transform, grid.bbox_min, grid.bbox_max, 0);
    let mut results = Vec::new();
    for (asset, frames) in [("gasoline", &[0, 27, 70, 130][..]), ("campfire", &[0][..])] {
        for &frame in frames {
            // label, GPU, quality, density mode, density scale, fitted placement.
            let mut variants = vec![("cpu256",0,0,0,55.0,false), ("gpu256",1,0,0,55.0,false),
                 ("cpu-final",0,2,0,55.0,false), ("gpu-request-final",1,2,0,55.0,false)];
            if asset == "gasoline" {
                variants.extend([("gpu-draft",1,1,0,55.0,false),
                    ("final-fixed14",0,2,1,14.0,false), ("final-frame14",0,2,0,14.0,false)]);
                if frame == 27 { variants.push(("final-raw-equivalent",0,2,2,14.0 * volume::density_unit(ref_peak),false)); }
                if frame == 27 || frame == 70 { variants.extend([("fit-cpu",0,0,1,55.0,true), ("fit-gpu",1,0,1,55.0,true)]); }
            }
            let mut runs = Vec::new();
            let mut images = std::collections::HashMap::new();
            for (label, backend, quality, density_mode, density_scale, fit) in variants {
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
                set(&mut p, render, "backend", Value::Enum(backend));
                set(&mut p, vdb, "path", Value::Text(if asset == "gasoline" { &pattern } else { &campfire }.to_string_lossy().into_owned()));
                if asset == "campfire" { set(&mut p, vdb, "sequence", Value::Bool(false)); }
                set(&mut p, vdb, "volume_steps", Value::Int(256));
                set(&mut p, vdb, "vdb_quality", Value::Enum(quality));
                set(&mut p, vdb, "vdb_density_mode", Value::Enum(density_mode));
                set(&mut p, vdb, "vdb_density_reference", Value::Float(ref_peak));
                set(&mut p, vdb, "density_scale", Value::Float(density_scale));
                if fit {
                    set(&mut p, vdb, "vdb_placement", Value::Enum(2));
                    set(&mut p, vdb, "vdb_fit_reference", Value::Text("timeline frame 27".into()));
                    for (key, v) in [("scale",scale),("translate_x",shift.x),("translate_y",shift.y),("translate_z",shift.z),
                        ("vdb_pivot_x",pivot.x),("vdb_pivot_y",pivot.y),("vdb_pivot_z",pivot.z)] { set(&mut p, vdb, key, Value::Float(v)); }
                    for (key,v) in [("translate_x",0.0),("translate_y",0.0),("translate_z",5.0)] { set(&mut p, NodeKind::Camera3D,key,Value::Float(v)); }
                }
                p.save(&comp).unwrap();
                let p = Project::load(&comp).unwrap();
                let node = p.graph.nodes.iter().find(|n| n.kind == vdb).unwrap();
                assert_eq!(node.e("vdb_quality"), quality);
                assert_eq!(node.e("vdb_density_mode"), density_mode);
                assert_eq!(node.f("vdb_density_reference"), ref_peak);
                if fit {
                    assert_eq!(node.e("vdb_placement"), 2);
                    assert_eq!(node.f("vdb_pivot_z"), pivot.z);
                }
                // Fresh renderer per variant: cold render and no cross-variant graph caching.
                let mut local = Renderer::new();
                let start = Instant::now();
                let image = local.render(&p.graph, id, frame, &p.format).unwrap();
                let elapsed_ms = start.elapsed().as_millis();
                assert_eq!((image.w,image.h),(640,360));
                assert!(image.px.iter().flatten().all(|v| v.is_finite()));
                let mut raw = BufWriter::new(fs::File::create(out.join(format!("{stem}.rgba32"))).unwrap());
                for pixel in &image.px { for v in pixel { raw.write_all(&v.to_le_bytes()).unwrap(); } }
                raw.flush().unwrap();
                println!("{stem}: {elapsed_ms} ms {:?}", local.log);
                if backend == 1 && matches!(label,"gpu256" | "gpu-draft" | "fit-gpu") {
                    assert!(local.log.iter().any(|s| s.starts_with("VDB GPU completed")), "GPU was not exercised: {:?}", local.log);
                }
                if backend == 1 && quality == 2 && asset == "gasoline" && matches!(frame,70|130) {
                    assert!(local.log.iter().any(|s| s.contains("GPU would have to reduce the grid") && s.contains("using CPU")), "missing Final fallback: {:?}", local.log);
                }
                runs.push(json!({"variant":label,"backend_requested":backend,"quality":quality,"density_mode":density_mode,"density_scale":density_scale,"stem":stem,"elapsed_ms":elapsed_ms,"logs":local.log}));
                images.insert(label, image);
            }
            if frame != 0 || asset == "campfire" {
                let iou = overlap(&images["cpu256"], &images["gpu256"]);
                assert!(iou > 0.94, "{asset} {frame} CPU/GPU silhouette overlap {iou}");
            }
            if asset == "gasoline" && matches!(frame,70|130) {
                assert_eq!(images["cpu-final"].px, images["gpu-request-final"].px, "Final must really fall back to unreduced CPU");
            }
            if let Some(raw) = images.get("final-raw-equivalent") {
                let a = &images["final-fixed14"];
                let error = a.px.iter().zip(&raw.px).map(|(a,b)| (a[3]-b[3]).abs()).fold(0.0f32, f32::max);
                assert!(error < 1e-4, "equivalent raw vs fixed alpha: {error}");
            }
            if let Some(gpu) = images.get("fit-gpu") {
                assert!(overlap(&images["fit-cpu"], gpu) > 0.94, "fitted placements diverge");
            }
            results.push(json!({"asset":asset,"frame":frame,"runs":runs}));
        }
    }
    fs::write(out.join("render-diagnostics.json"),serde_json::to_vec_pretty(&results).unwrap()).unwrap();
}
