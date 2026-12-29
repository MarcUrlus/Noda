# VDB test build — build de test VDB

This folder is a Windows portable test distribution for the 0.12.2 VDB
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

## Stage 3 preview — look controls

The VDB Volume inspector now starts with a **Volume Look** row and a **Source
Grids** panel:

- **Neutral**, **Smoke** and **Fire + Smoke** presets change tint and emission
  only. They never rescale the volume or change its density normalization.
- **Source Grids** lists the scalar grids found in the current frame and picks
  the Density, Emission, Temperature and RGB grids from menus. Missing or
  non-scalar grids are reported before rendering.
- **Smoke** drawer: Smoke Opacity (legacy Density Scale), Cut Thin Wisps
  (density threshold), Density Contrast (gamma), Smoke Tint and the density
  normalization controls.
- **Fire** drawer: Emission Mode, Emission Gain, Fire Intensity, Fire Colour and
  Kelvin Scale. Fire Intensity scales fire radiance only; it never changes
  alpha, so the smoke does not become more opaque.
- **Preview** drawer: Solo (Off / Smoke / Fire / Alpha), Sampling Quality and
  Ray Steps. Solo isolates a layer for inspection without editing the look.
- **Render Status** shows the last volume note from the renderer log, for
  example a GPU grid reduction or the Final-quality CPU fallback.

Stage 3 shaded smoke and fire from the volume grids and the smoke/fire colours
only; scene lighting and geometry occlusion arrived in stage 4 below.

## Stage 4 preview — occlusion, scene lighting and self-shadowing

Volumes now composite against opaque geometry and react to the scene lights:

- **Occlusion.** The raymarch stops at the nearest opaque surface. A card in
  front hides the volume, a card behind leaves it unchanged, and a card crossing
  the plume cuts it at the surface. Translucent particles (`depth_write` off)
  do not occlude. The same depth test runs on the CPU rasteriser and on the GPU
  volume pass.
- **Scene Light Response** (Lighting drawer, 0–4, default 1). Smoke is lit by
  every `3D Light` (Point, Direct, Ambient, Spot, Area) and by HDRI environment
  irradiance. `0` keeps the legacy unlit smoke tint; a scene with no usable
  light also keeps the unlit tint. Fire, Blackbody and RGB emission stays
  self-lit and is never darkened by lighting.
- **Self Shadow** (Lighting drawer, 0–1, default 1). Light rays are attenuated
  by the volume's own density, so thick smoke darkens on its far side.
  Shadow-casting meshes also block light on the volume. Each light ray takes
  twelve density steps, and HDRI light is occluded through the same density
  towards world up (scaled by Self Shadow; `0` keeps the unoccluded legacy
  look).
- **Anisotropy** (Lighting drawer, -0.9 to 0.9, default 0). Blends the
  camera-facing response towards a Henyey-Greenstein phase lobe: positive
  values scatter forward, so backlit smoke glows through the plume; negative
  values favour back-scattering. `0` keeps the legacy isotropic response.
- **Multi-Scatter** (Lighting drawer, 0–1, default 0). Mixes a softer
  counter-lobe whose shadow uses the square root of the transmittance, so thick
  smoke no longer collapses to black on the far side of a single-scatter lobe.
- The volume has no surface normal: each sample is shaded as a scatterer
  facing the camera, so the lit side is the side the camera sees.

## Stage 5 preview — gizmo, lighting, card sorting, supersampling, vector grids

- **Volume gizmo.** `VdbIn` volumes are now pickable in the 3D viewport like
  cards: click the volume icon to select it and drag the translate handles to
  move the volume in the scene (writes `translate_x/y/z`), or the centre handle
  to scale it uniformly around its fitted centre (`scale`, lockable with Lock
  Scale). Rotation handles are inert because `VdbIn` has no rotation
  parameters. With a saved fit reference (`vdb_placement = 2`) the gizmo pivots
  on the fitted bounds centre, so scaling keeps the volume in place.
- **Transparent cards sorted against volumes.** Translucent cards (particles,
  `depth_write` off) whose centre is closer to the camera than the front face
  of every volume along the ray through it are composited over the volume;
  the others are drawn first so the volume layers over them. Solid cards and
  meshes keep cutting the raymarch at their depth. The rule is identical on
  the CPU rasteriser and the GPU backend.
- **GPU supersampling.** The GPU backend now honours the render node's
  `samples` setting (up to 4×): scene, volumes and front cards are rendered at
  the supersampled size and box-filtered down, matching the CPU rasteriser.
- **CPU depth occlusion at edges.** With supersampling, a pixel block is
  clipped at its nearest opaque sample when opaque geometry covers at least
  half of it, and at its farthest covered sample otherwise, so a card sliver
  no longer cuts the volume across the whole pixel and no dark halo appears.
- **Vector grids.** Three-component grids (`velocity` and similar, float,
  double or int) are decoded alongside scalar grids and shown in the source
  grid list. Pick one with **Velocity Grid** (empty auto-selects the first grid
  whose name contains `vel`, else the first vector grid) and set
  **Velocity Streaks** (Motion drawer, 0–2, default 0): the density is sampled
  at three points advected backwards along the velocity field over the shutter,
  so fast plumes smear along their flow. `0` keeps the crisp legacy sample.
  Velocity streaks run on the CPU volume raymarch; selecting them on a GPU
  backend falls back to CPU for that scene with a log note.

## Import sizing — reference Cube

- Choosing a VDB file with the **…** browse button now fits the volume
  automatically. The largest grid dimension is matched to the visible `Model3D`
  **Cube** in the volume's `3D Scene` (its **Size** multiplied by the node's
  own scale and any parent `Transform3D` scale). A scene without a visible Cube
  uses the size remembered on the node (see below), or the previous 2-unit
  default for a fresh node.
- **Auto Fit on Import** (Volume group, on by default) switches this off. The
  **Fit to Scene** button always uses the current reference.
- The Cube is a size reference only: the volume is still centred on the scene
  origin, and the Cube can be hidden or removed afterwards. The measured size
  is stored as **Scene Reference Size** (`vdb_fit_size`) on the `VdbIn` node
  whenever a Cube is used, so later imports and **Fit to Scene** without a
  Cube keep the same standard size (`Import target: reference 6.00 u`).
- **Fit reference** records the frame and the Cube used, for example
  `timeline frame 0 · Cube1 (3.00 u)`. Choosing **Keep Source Scale** never
  forgets the stored reference size.
- A Cube in another `3D Scene` is ignored while the volume's own scene has one;
  `Plane`, `Sphere`, `File` models and hidden Cubes are never used.

## Deep Compositing bridge (ScanlineRender)

- **Emit Deep Samples** (`deep_samples`, off by default) and **Max Samples**
  (`max_samples`, 1–1024, default 64) in the **Deep** group of `ScanlineRender`
  make the scene render emit a deep sample payload alongside the usual flat
  image. This feeds `DeepMerge`, `DeepHoldout`, `DeepCompress`, `DeepTransform`,
  `DeepBlur` and deep EXR export (`FileOut`).
- Each non-negligible density step of the CPU VDB raymarch becomes one sample
  with `Z` = camera distance to the step centre (world units, smaller is
  nearer) and premultiplied RGBA. Opaque geometry and background form one base
  sample at the opaque distance (`INFINITY` for empty space), and front
  translucent cards form one sample at their nearest centre distance. Samples
  are sorted front-to-back, so flattening reproduces the ordinary render.
- Deep output uses the CPU volume raymarch: selecting the GPU backend with
  **Emit Deep Samples** on falls back to CPU with an explicit log note.

## Known limits

- Velocity streaks, velocity grid decoding and the extra vector grid sampling
  are CPU-only; the GPU volume path falls back to CPU when streaks are enabled.
- Multiple scattering is a two-lobe approximation (single-scatter lobe plus a
  softer counter-lobe with square-root transmittance), not a full transport
  solve.
- RGB Grids samples colour at the nearest voxel; interpolating packed colour
  would corrupt the value.
- Very large grids are downsampled by an integer stride before GPU upload.
