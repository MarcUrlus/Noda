# Noda — Public release notes (0.22)

Noda is a node-based float compositor written in Rust. This is the portable
Windows distribution for the 0.22 line.

## Current Master — 2026-12-13

Asset: `Noda-Portable-0.22-2026-12-13-roto-translate.zip`

ZIP SHA-256:

```text
c1eb1c6d64d61c99500c9a375665c5bc9246916050f7a98e68b8073e202b2619
```

`noda.exe` SHA-256:

```text
298d666bcc2d93ef05abb07c1fd1b8cf72b42b195587f78055d364e05869a2be
```

This is the new Master. The archive contains 237 checksummed files and 238 ZIP
entries. All checksums were verified in both the staging folder and an extracted
copy, the ZIP test was clean, and `noda.exe --selftest` passed from both
locations.

Highlights:

- **Roto** shapes can parent to another shape in the same layer, inheriting
  rotation and scale. Closed Bezier, Rectangle and Ellipse items show a
  three-handle centre gizmo: blue circle to rotate, gold square to scale and a
  green diamond below the centre to move the whole shape. Moving a parent with
  the translate handle carries its children.
- **3D Particles** are enabled with the clean-room simulation, deterministic
  replay, emitters, lifetime curves, camera-facing upright sprites, opt-in
  Random Rotation, Initial State and Motion Blur.
- **Raytrace Render** is enabled with BVH, progressive WGSL path tracing, AOVs,
  GGX visible-normal sampling and the Material3D `Reflection` cheat that can
  remove a specular image without changing diffuse lighting or shadows.
- **OS drag-and-drop** from Explorer/Finder fills or creates `File In` readers,
  including numbered sequences and movie timing.
- **Light 3D** HDRI browsing, procedural Model3D primitives with UVs, projected
  and self shadows, Model3D Unify XYZ, Open Recent and the current tool artwork
  are included.
- **VDB Volume** and **3D Camera Tracker** remain gated off in Master. Existing
  projects still load, but creation and rendering paths are disabled.

Validation: full `cargo test --all-targets` passed with 1311 library tests,
2 binary tests, 1 NanoVDB test, 3 VDB tests and 6 ignored library tests;
0 failures. The interaction benchmark reported `status: pass`.

Older notes below describe previous local and public builds and are retained
for provenance.

## VDB test build (local, not published)

Asset: `Noda-Portable-0.22-vdb.zip`

SHA-256:

```text
0c5497cb248231846d02004260d756bbdaf45d0db77b1234514f6edd32a7765f
```

The packaged executable is `noda.exe` beside `Noda.cmd`. Its SHA-256 is:

```text
9179a7504368457a0901bac1bfefc12fa1f38ebda54cb33830f769f71b6ab0a9
```

This build closes the VDB workstream on `master`. It adds **VDB Volume**
(`VdbIn`) with native OpenVDB reading, numbered frame sequences, a bounded
frame cache, deterministic CPU raymarching and an experimental NanoVDB/wgpu
raymarch. Shading supports **Heat**, **Blackbody** and **RGB Grids**, plus
density threshold and gamma.

The ZIP contains `Comps/VDB Reference.noda` for the CPU path and
`Comps/VDB Reference GPU.noda` for the GPU path, together with the CC0
JangaFX campfire frame at `tests/fixtures/vdb/smallCampfire_0000.vdb` and
`docs/VDB-TEST-BUILD.md`. 220 files are checksummed and the archive has 221
entries. `noda.exe --selftest` and all packaged checksums passed.

This is a test distribution, not a replacement for the published 0.22 asset
below. The GitHub draft was not refreshed with this ZIP.

## VDB picker-fix addendum (local, not published)

Asset: `Noda-Portable-0.22-vdb-picker.zip`

SHA-256:

```text
b4d78252fd3dbc921d0d3314c908de90183c917d23f0aa4713fa1e2f8565e30b
```

`noda.exe` SHA-256:

```text
ddcf7c0f84abced1f713ddfc166d1b4ce9f6348067e2acb6cbb3d23797ceecff
```

The **File** browser on `VdbIn` now filters for `.vdb` files and detects the
numbered sequence beside the selected frame. It sets the path pattern,
First/Last File, Frame Step and Timeline Start automatically; a **Seq** button
rescans typed paths. Unpadded Embergen sequences such as
`embergen_gasoline_explosion_a_#.vdb` are supported.

With `NODA_TEST_VDB_FILE` pointing at a frame of
`VDB/Gasoline_Explosion_01`, validation confirmed 131 frames (`0–130`, step
`1`) and grids `density`, `flames`, `temperature`. Full release suite: 1208
library tests, 2 binary tests, 1 NanoVDB integration test and 3 VDB golden
tests passed. Packaged selftest and checksums passed. The public 0.22 asset
and GitHub draft remain unchanged.

## VDB playback-fix addendum (local, not published)

Asset: `Noda-Portable-0.22-vdb-playback-fix.zip`

SHA-256:

```text
3b96a3f7f41013f6e6e65d50ee829a2bfa2459c4eb311b337bc58e3414a2c58b
```

`noda.exe` SHA-256:

```text
6c3985f4b209a5adf20f1919d76223b16bc48183f3386bb6e358483fb2fcee6e
```

Playing an EmberGen VDB sequence aborted Noda after the first frames. The
cause was the CPU-only `vdb-rs` tree decoder: a BLOSC-compressed Embergen grid
descriptor made it request an allocation of over one terabyte. CPU frame
loading now uses the same OpenVDB-rs decoder as the GPU path, and empty or
inverted grid bounding boxes are treated as empty samplers instead of dense
allocations.

The optional `external_vdb_sequence_plays_without_panicking` regression played
all 131 frames of `Gasoline_Explosion_01` on both CPU and GPU without a crash.
The final release suite passed 1211 library tests, 2 binary tests, 1 NanoVDB
integration test and 3 VDB golden tests. The packaged `noda.exe --selftest`,
all 220 checksums and all 221 ZIP entries passed. The public 0.22 asset and
GitHub draft remain unchanged.

## VDB axis/density fix addendum (local, not published)

Asset: `Noda-Portable-0.22-vdb-axis-density-fix.zip`

SHA-256:

```text
931703528cbc20a1f4004fb157b05e5dadfe2a347d7b84defe0c573ef241aab5
```

`noda.exe` SHA-256:

```text
575c2756596bacb3a7074472c07234b7c837696a858771b31aac840b89840f95
```

Marc reported that the Gasoline Embergen volume loaded on its side and that
the render was unusable. The two causes were independent: `VdbIn`'s
`Coordinate System` was compiled but not applied, and a fixed density scale
designed around the low-density campfire fixture saturated high-density
Embergen grids. `Z-up (Blender)` now rotates the volume -90° about X into
Noda's Y-up scene; `Y-up (Maya)` remains unchanged. Each frame's density peak
is normalised to a common reference before `Density Scale`, on both CPU and
GPU, and `Density Threshold` is applied in the normalised units.

The build adds `Comps/VDB Test1 Fixed.noda` and its GPU variant. They keep the
user's original comp untouched and use a centred 35 mm camera at
`(0, -70, 650)`, Heat emission gain 0.8, Density Scale 55, Density Gamma 1
and 96 ray steps. Frames 27 and 70 render upright and readable; CPU and GPU
frame 27 match within quantisation.

Full release suite: 1212 library tests, 2 binary tests, 1 NanoVDB integration
test and 3 VDB golden tests passed; 0 failed. The optional 131-frame playback
regression passed on both backends. Packaged selftest and all 223 checksums
passed. The public 0.22 asset and GitHub draft remain unchanged.

## VDB cinematic shading addendum (local, not published)

Asset: `Noda-Portable-0.22-vdb-cinematic.zip`

SHA-256:

```text
dbd99c78a778a9cd8ae9d56936c2bc49600b408ef529d779cc77a59ba276ce8b
```

`noda.exe` SHA-256:

```text
98b664cb0e781782738d24035868d8d2afb83abda4b65241ea7d6a47ccf0851f
```

Marc compared Noda with the shaded `Gasoline Explosion` preview from the source
asset. The preview contains Embergen render setup that is not stored in the
VDB: the sequence only has `density`, `flames` and `temperature`, with no colour
grid, lighting, floor or shadow. Noda can only reproduce the look by shading
those fields.

`VdbIn` now has **Smoke Colour** and **Fire Colour** parameters. **Emission
Gain** also scales emissive intensity in Blackbody and RGB Grids, not just Heat.
`Comps/Gasoline Explosion Cinematic.noda` and its GPU variant use dark smoke
`(0.018, 0.018, 0.021)`, fire `(1.0, 0.34, 0.035)`, Blackbody with Kelvin Scale
1500, Emission Gain 2, Density Scale 55, Density Gamma 1 and a 42 mm camera at
`(0, -70, 560)` on black. CPU and GPU frame 27 match within quantisation.

Full release suite: 1213 library tests, 2 binary tests, 1 NanoVDB integration
test and 3 VDB golden tests passed; 0 failed. The optional 131-frame playback
regression passed on both backends. Packaged selftest and all 225 checksums
passed. The ground grid and volumetric floor shadow from the preview are still
render setup, not VDB data, and are not part of this build.

## Download

Asset: `Noda-Portable-0.22.zip`

SHA-256:

```text
091bc26c95e61203179a6f755ae4c39ed272dea8cbca1ea90a3894df37f61f26
```

`noda.exe` SHA-256:

```text
cac02036bc4f6344966b74bdaef1111ac392fba66bed38ad3935626c39ab175a
```

## Quick start

1. Download and unzip the archive anywhere.
2. Launch `Noda.cmd`. No Python installation, PATH edit or administrator rights
   are required.
3. Run `noda.exe --selftest` to check the installation. The reference PNG must
   hash to `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.
4. Verify the extracted folder with `sha256sum -c SHA256SUMS.txt`.

## Highlights in this build

- **3D Particles now follow Fyrox's particle model.** New nodes expose cuboid,
  sphere and cylinder emitters with independent ranges for lifetime, size,
  growth, velocity, rotation and spin, a system-wide acceleration and
  colour-over-lifetime gradient, local/world coordinates, distance fading and
  back-to-front sorting. The deterministic seeded replay still makes a frame
  reproducible. Projects written before this change open in **Legacy** mode so
  their particle renders are unchanged.
- New Text and 3D Text nodes default to the installed **Arial** face through a
  stable `system:Arial` selector; the bundled face remains the fallback when
  Arial is not installed.
- Node copy/paste (`Ctrl+C` / `Ctrl+V`) and Nuke-style instances (`Alt+I`);
  `B` toggles bypass instead of `P`.
- Empty-space clicks and drags now clear the graph selection properly.
- Defocus depth socket is captioned `Z` in the node graph.
- Roto rotation is isotropic in square pixels and the centre gizmo stays
  constant.
- Roto layer drawers, clearer stacked Items and a ContactSheet progress card.
- Light intensity slider travel 1–5 with a slider-only lock checkbox.
- Viewer size now follows the image chain instead of a 3D Camera backdrop.
- Curve Editor axes use fixed RGB colours: X/R pure red, Y/G pure green, Z/B
  pure blue, including keys and Bezier handles. Scalar parameters named for an
  axis (`Translate X`, `Rotate Z`, `X Scale`, `radius_y`) follow their axis
  instead of all defaulting to X; unnamed and discrete channels keep the neutral
  palette.
- A duplicated *Viewer — Control* window can be moved to a control monitor:
  it follows the active comp read-only while editing continues in the main
  Viewer.
- Placed 3D objects no longer show Link X/Y on Translate/Rotate; their
  Scale/Size drawer and 3D toolbar carry a **Lock Scale** checkbox that disables
  the slider and gizmo while typed values stay editable.
- 3D Particles uses a sphere emitter icon, draws particles as small squares and
  accepts an optional IMG plate for particle colour and alpha. It remains an
  open work item on the main trunk.
- Transform 2D has a dedicated **Motion Blur** drawer with Natron-style
  shutter, offset and sample controls.
- 3D Material sockets are now `A`, `COLOR`, `METAL`, `ROUGH`, `DISP` from top
  to bottom; stored socket indices stay compatible with existing projects.
- The 3D viewport can show colour plates on cards and models under the
  wireframe, with a **Lit** toggle that previews 3D Light colour and falloff
  without changing final `Scanline Render` output. 3D Text has no plate: it is
  drawn as a shaded solid once **Fill** is enabled.
- 3D Text is now real geometry. It reads the glyph outlines, flattens the curves,
  triangulates the front and back caps with their holes and bridges the contours
  into extruded side walls, so it has thickness, bevel shoulders and outline
  normals instead of a stack of offset plates. A new **Shading** parameter picks
  `Unlit` (default: the authored colour reaches the image unchanged, as the old
  plate did) or `Lit` (the text becomes a PBR surface coloured by 3D Lights). A
  new **Geometry** parameter selects `Mesh` (default) or `Legacy`; project
  version 24 migrates older comps to `Legacy` so their renders are unchanged.
- 3D Text gained a **Material** socket that takes a `3D Material` exactly like
  3D Model does, so a text can carry COLOR, METAL, ROUGH, A and DISP plates.
  `Opacity` and `Double Sided` stay node controls, and a wired material is
  always shaded lit. A material on a `Legacy` text is reported in the render log
  instead of being ignored silently.
- 3D Text meshes ship **automatic UVs**: one planar frame across the whole
  block, so a plate spans the title instead of restarting on every glyph. Side
  walls use a box projection of the same frame with `v` running from the back
  cap to the front cap, which keeps a vertical stem from smearing the plate and
  makes a bevel read as a rounded shoulder. `DISP` therefore works on text.
- The 3D nodes now use the clearer English display names **3D Camera**, **3D
  Card**, **3D Projector**, **3D Material**, **3D Scene**, **3D Light**, **3D
  Text**, **3D Particles**, **3D Model** and **3D Camera Tracker**; **Transform
  3D** and **Scanline Render** keep their existing names. Class identifiers and
  script aliases stay compatible, and old projects migrate their untouched
  default node names once.
- 3D Material samples the first UV set of meshes imported through 3D Model:
  glTF `TEXCOORD_0`, OBJ `vt`, FBX `LayerElementUV` or Alembic `uv`. UVs are
  interpolated perspective-correctly; `COLOR` is albedo, `METAL` and `ROUGH`
  use luma, `A` is a per-texel alpha cutoff and `DISP` displaces vertices.
  Sampling is nearest-texel with repeat wrapping; there is no UV transform,
  tiling control or alternate-UV-set selector yet.
- Both user manuals ship in `docs/`: `manuel-utilisateur-fr.md` and
  `user-manual-en.md`.
- A canonical bilingual `docs/KEYBOARD-SHORTCUTS.md` sheet ships in every ZIP.
  It is updated in the same commit as any shortcut change and checked before
  packaging.

## Contents

The ZIP contains `noda.exe`, the official CPython 3.13.14 embeddable runtime,
Visual C++ runtime DLLs, sample comps, the ACES CG config, the manuals, the
shortcut sheet, licences and notices. `SHA256SUMS.txt` covers all 215 files. The
archive has 216 entries and uses `/` separators only.

## Licence and support

Noda's own code is MIT-licensed. Third-party components keep their own notices
in `NOTICE` and `THIRD_PARTY-NOTICES-Portable.txt`.

If Noda is useful, development can be supported voluntarily at
<https://buymeacoffee.com/marcurlus>. Donations do not change the licence or add
rights beyond those stated in the repository notices.

## Known limits

- `CameraTracker3D` remains in the model for old projects but is disabled in
  this distribution.
- The 3D renderer is a deterministic CPU scanline path with an opt-in GPU
  preview; it is not a general raytracer.
- No OFX plugins are bundled; install them separately.
