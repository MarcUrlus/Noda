# Noda — Public release notes (0.22)

Noda is a node-based float compositor written in Rust. This is the portable
Windows distribution for the 0.22 line.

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
