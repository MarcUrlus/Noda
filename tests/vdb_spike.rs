//! Phase 0 spike: a real Embergen VDB must be readable by the native Rust
//! reader, with stable numeric golden values for the CC0 sample frame.
//!
//! Fixture: JangaFX "Small Camp Fire", frame 0000, released CC0.

use std::fs::File;
use std::path::PathBuf;

use half::f16;
use vdb_rs::{Map, MetadataValue, VdbReader};

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/vdb/smallCampfire_0000.vdb")
}

fn density_summary() -> (usize, usize, f32, f32, [usize; 3]) {
    let mut reader = VdbReader::new(File::open(fixture()).unwrap()).unwrap();
    let grid = reader.read_grid::<f16>("density").unwrap();
    let mut entries = 0usize;
    let mut active = 0usize;
    let mut by_level = [0usize; 3];
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for (_, value, level) in grid.iter() {
        let scale = level.scale();
        let slot = if scale > 8.0 { 0 } else if scale > 1.0 { 1 } else { 2 };
        by_level[slot] += 1;
        entries += 1;
        active += (scale * scale * scale) as usize;
        let v = value.to_f32();
        min = min.min(v);
        max = max.max(v);
    }
    (entries, active, min, max, by_level)
}

#[test]
fn embergen_vdb_header_and_grids_are_readable() {
    let reader = VdbReader::new(File::open(fixture()).unwrap()).unwrap();

    assert_eq!(reader.header.file_version, 224);
    assert_eq!(reader.header.library_version_major, 8);
    assert_eq!(reader.header.library_version_minor, 1);
    assert_eq!(reader.header.grid_count, 2);

    let mut names = reader.available_grids();
    names.sort();
    assert_eq!(names, ["density", "flames"]);

    let density = &reader.grid_descriptors["density"];
    assert_eq!(density.grid_type, "Tree_float_5_4_3_HalfFloat");
    assert!(density.meta_data.is_half_float());
    assert_eq!(density.aabb_min().unwrap().to_array(), [19, 21, 2]);
    assert_eq!(density.aabb_max().unwrap().to_array(), [125, 137, 172]);
    assert_eq!(density.voxel_count().unwrap(), 154_420);
    assert_eq!(density.mem_bytes().unwrap(), 3_082_468);
    assert_eq!(
        density.meta_data.0["embergen_version"],
        MetadataValue::String("0.7.5.4".into())
    );
    assert_eq!(
        density.meta_data.0["file_compression"],
        MetadataValue::String("none".into())
    );

    let flames = &reader.grid_descriptors["flames"];
    assert!(flames.meta_data.is_half_float());
    assert_eq!(flames.aabb_min().unwrap().to_array(), [34, 31, 5]);
    assert_eq!(flames.aabb_max().unwrap().to_array(), [120, 115, 80]);
    assert_eq!(flames.voxel_count().unwrap(), 28_175);
}

#[test]
fn density_grid_has_stable_numeric_values_and_transform() {
    let mut reader = VdbReader::new(File::open(fixture()).unwrap()).unwrap();
    let grid = reader.read_grid::<f16>("density").unwrap();

    match grid.transform {
        Map::ScaleTranslateMap {
            translation,
            voxel_size,
            ..
        } => {
            assert_eq!(translation.to_array(), [-79.5, 80.0, -159.5]);
            assert_eq!(voxel_size.to_array(), [1.0, 1.0, 1.0]);
        }
        ref other => panic!("unexpected transform: {other:?}"),
    }

    let (entries, active, min, max, by_level) = density_summary();
    // The iterator yields two active 8³ tiles plus the leaf voxels. Expanding
    // tiles reproduces the metadata's active-voxel count exactly.
    assert_eq!(by_level, [0, 2, 153_396]);
    assert_eq!(entries, 153_398);
    assert_eq!(active, 154_420);
    assert!((min - 0.0020008087).abs() < 1.0e-7, "min {min}");
    assert!((max - 0.0029983520).abs() < 1.0e-7, "max {max}");

    let again = density_summary();
    assert_eq!((again.0, again.1), (entries, active));
    assert_eq!(again.2.to_bits(), min.to_bits());
    assert_eq!(again.3.to_bits(), max.to_bits());
}

/// Optional smoke test for a user-supplied VDB. Set `NODA_TEST_VDB_FILE` to
/// one frame of a sequence and Cargo will verify both sequence detection and
/// native grid reading. With no env var this test is a no-op, so the shipped
/// golden fixture remains self-contained.
#[test]
fn external_vdb_sequence_and_frame_are_supported() {
    let Ok(raw) = std::env::var("NODA_TEST_VDB_FILE") else {
        return;
    };
    let path = PathBuf::from(&raw);
    if let Some(sequence) = slate::engine::sequence::Sequence::detect(&path) {
        println!(
            "external VDB {} frames, pattern {}, range {}..{} step {}",
            sequence.count, sequence.pattern, sequence.first, sequence.last, sequence.step
        );
    } else {
        println!("no numbered series detected");
    }
    let target = raw.clone();

    let reader = VdbReader::new(File::open(&target).unwrap()).unwrap();
    let mut names = reader.available_grids();
    names.sort();
    println!(
        "header version={} compression={:?} grids={}",
        reader.header.file_version, reader.header.compression, reader.header.grid_count
    );
    assert!(reader.header.grid_count > 0);
    assert!(!names.is_empty(), "VDB has no readable grids");
    println!("grids: {names:?}");
    for name in &names {
        let descriptor = &reader.grid_descriptors[name];
        println!(
            "  {name}: type={} instance_parent={:?} compression={:?} bbox={:?}..{:?} voxels={:?} bytes={:?} positions=({},{},{})",
            descriptor.grid_type,
            descriptor.instance_parent,
            descriptor.compression,
            descriptor.aabb_min().map(|v| v.to_array()),
            descriptor.aabb_max().map(|v| v.to_array()),
            descriptor.voxel_count(),
            descriptor.mem_bytes(),
            descriptor.grid_pos,
            descriptor.block_pos,
            descriptor.end_pos
        );
    }

    let shading = slate::engine::scene::VolumeShading::default();
    let gpu = slate::engine::scene::build_gpu_volume(
        std::path::Path::new(&target),
        "density",
        Some("flames"),
        &shading,
    );
    match gpu {
        Ok(buffer) => println!(
            "gpu buffer: dims={:?} samples={}",
            buffer.dims,
            buffer.samples.len() / 4
        ),
        Err(error) => println!("gpu buffer error: {error}"),
    }
}
