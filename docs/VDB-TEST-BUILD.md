# VDB test build — build de test VDB

This folder is a Windows portable test distribution for the 0.12.1 VDB
workstream. It is the same launcher/runtime layout as the normal portable
build, with the VDB reader, the reference comps and the VDB fixture added.

## What is new

- **VDB Volume** (`VdbIn`) imports OpenVDB frames from EmberGen, Houdini or
  Blender. It accepts a single `.vdb` file or a numbered `%04d` sequence.
- The CPU path raymarches the sparse grid with trilinear sampling and
  front-to-back premultiplied compositing.
- The experimental GPU path converts grids through NanoVDB, bakes a bounded
  sample buffer and raymarches it in WGSL. It falls back to CPU if no adapter
  is available.
- Shading modes are **Heat**, **Blackbody** and **RGB Grids**, with density
  threshold and gamma controls.
- The **File** browse button filters for `.vdb` files. Selecting one frame of
  a numbered series fills the path pattern and the sequence controls; the
  adjacent **Seq** button rescans a path typed by hand. Unpadded Embergen
  names such as `embergen_gasoline_explosion_a_12.vdb` become
  `embergen_gasoline_explosion_a_#.vdb`.
- CPU and GPU playback now decode grids with OpenVDB-rs. This fixes an abort
  on some Embergen BLOSC-compressed frames where the earlier CPU reader tried
  to allocate from a corrupt grid descriptor.
- `Coordinate System` **Z-up (Blender)** is now applied: the volume is rotated
  -90° about X into Noda's Y-up scene, so Embergen explosions appear upright
  instead of lying on their side. **Y-up (Maya)** keeps the node transform.
- Each frame's density peak is normalised to a fixed reference before
  **Density Scale**. The same multiplier is used by CPU and GPU raymarchers,
  so a dense Embergen explosion no longer renders as a saturated grey block
  while the bundled campfire remains visible.

## Included VDB test material

- `Comps/VDB Reference.noda` — CPU reference comp.
- `Comps/VDB Reference GPU Fixed.noda` — the same comp with Scanline Render's
  **Backend** set to **GPU (experimental)**.
- `Comps/VDB Test1 Fixed.noda` — corrected upright `Gasoline_Explosion_01`
  example with a centred camera, Heat emission gain 0.8, Density Scale 55 and
  Density Gamma 1.
- `Comps/VDB Test1 Fixed GPU.noda` — the same example on the GPU backend.
- `Comps/Gasoline Explosion Cinematic.noda` and `... GPU.noda` — a darker,
  blackbody-shaded look with Smoke Colour, Fire Colour and Emission Gain tuned
  toward the source asset's shaded preview.
- `tests/fixtures/vdb/smallCampfire_0000.vdb` — CC0 JangaFX "Small Camp Fire"
  frame 0000. See `tests/fixtures/vdb/SOURCE.txt`.

The comp's VDB path is `tests/fixtures/vdb/smallCampfire_%04d.vdb`. The
launcher changes to the package root before starting Noda, so that path
resolves from the extracted folder. If you start `noda.exe` directly, run it
from the package root.

## Quick check

1. Unzip the archive anywhere.
2. Double-click `Noda.cmd`.
3. Open `Comps/VDB Reference.noda` and render frame 0. A campfire plume should
   appear in front of the dark camera background.
4. Open `Comps/VDB Reference GPU Fixed.noda` to exercise the NanoVDB/wgpu
   path. If the GPU backend is unavailable, the render log reports a CPU
   fallback.
5. From a command prompt in the extracted folder, run `noda.exe --selftest`.
6. Run `sha256sum -c SHA256SUMS.txt` to verify every packaged file.

## Loading `Gasoline_Explosion_01`

With this build, click **…** beside the `VdbIn` node's **File** parameter and
choose any frame in
`C:\Users\MU\Documents\Strata\Workspace\shaker\VDB\Gasoline_Explosion_01`.
The node stores a pattern and detects 131 frames, `0–130`, step `1`, with
grids `density`, `flames` and `temperature`. If you prefer typing the path,
use:

```text
C:\Users\MU\Documents\Strata\Workspace\shaker\VDB\Gasoline_Explosion_01\embergen_gasoline_explosion_a_#.vdb
```

then set First File `0`, Last File `130`, Frame Step `1` and click **Seq** to
confirm. The bundled campfire fixture remains the safest reference when
checking CPU/GPU parity.

For the exact look validated in this build, open `Comps/VDB Test1 Fixed.noda`
(or its GPU variant). It keeps the sequence path above, uses **Coordinate
System** `Z-up (Blender)`, **Emission Mode** `Heat`, **Emission Gain** `0.8`,
**Density Scale** `55`, **Density Gamma** `1`, **Ray Steps** `96`, and a camera
at `(0, -70, 650)` with a 35 mm lens. The original `Comps/VDB_Test1.noda` was
left untouched.

The closer-looking variant is `Comps/Gasoline Explosion Cinematic.noda`. It
uses `Emission Mode = Blackbody`, `Kelvin Scale = 1500`, `Emission Gain = 2`,
Smoke Colour `(0.018, 0.018, 0.021)`, Fire Colour `(1.0, 0.34, 0.035)`,
Density Scale 55, Density Gamma 1 and a 42 mm camera at `(0, -70, 560)` on a
black background. This matches the fire/smoke balance of the supplied preview,
but it does not add the preview's ground grid or volumetric floor shadow:
those are render setup, not data stored in the VDB.

## Validation of this build

- Release suite: 1213 library tests, 2 binary tests, 1 NanoVDB integration
  test and 3 VDB golden tests passed; 0 failed.
- `vdb_reference_comp_loads_and_decodes_volume` exercised the CPU path and
  `vdb_reference_comp_renders_on_the_gpu_backend` exercised the NanoVDB/wgpu
  path; both passed.
- The optional `external_vdb_sequence_plays_without_panicking` test played all
  131 frames of `Gasoline_Explosion_01` on both CPU and GPU with no crash or
  invalid image. Set `NODA_TEST_VDB_FRAMES` to change the number of frames
  checked; the default is 13.
- The reference CPU and GPU renders are statistically close; thin fire
  boundaries can differ by a few pixels because they are sampled at different
  resolutions.
- `Comps/VDB Test1 Fixed.noda` was rendered on CPU at frames 0, 27, 70 and 130
  and on GPU at frame 27. Frames 27 and 70 show an upright, centred plume;
  frame 27 CPU centre `[0.307, 0.233, 0.215, 0.995]` matches GPU centre
  `[0.307, 0.233, 0.215, 0.995]` within quantisation.
- The cinematic blackbody comp was rendered at half resolution on CPU and GPU
  at frame 27 (centres `[0.822, 0.264, 0.017, 1.0]` and
  `[0.822, 0.264, 0.017, 1.0]`) and on CPU at frame 70.

## Known limits

- Volumes are composited over the whole rasterised frame; they are not
  depth-tested against geometry yet.
- Vector grids such as velocity are listed but not sampled.
- RGB Grids samples colour at the nearest voxel; interpolating packed colour
  would corrupt the value.
- Very large grids are downsampled by an integer stride before GPU upload.
