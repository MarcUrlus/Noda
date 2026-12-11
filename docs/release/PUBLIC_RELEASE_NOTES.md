# Noda — Public release notes (2026-12-11)

Noda is a node-based float compositor written in Rust. This is the first public
portable Windows distribution prepared from the current main trunk.

## Download

Asset: `Noda-Portable-2026-12-11-shortcuts-material-viewport.zip`

SHA-256:

```text
988da8607d20a3cf65e103eff320c3de552a2a15ad62de9c93fe95976490ed6a
```

`noda.exe` SHA-256:

```text
2ae11100be34b1170e5d97006cc0e18512d56570e7169af3378007fc3e667932
```

## Quick start

1. Download and unzip the archive anywhere.
2. Launch `Noda.cmd`. No Python installation, PATH edit or administrator rights
   are required.
3. Run `noda.exe --selftest` to check the installation. The reference PNG must
   hash to `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.
4. Verify the extracted folder with `sha256sum -c SHA256SUMS.txt`.

## Highlights in this build

- Node copy/paste (`Ctrl+C` / `Ctrl+V`) and Nuke-style instances (`Alt+I`);
  `B` toggles bypass instead of `P`.
- Empty-space clicks and drags now clear the graph selection properly.
- Defocus depth socket is captioned `Z` in the node graph.
- Roto rotation is isotropic in square pixels and the centre gizmo stays
  constant.
- Roto layer drawers, clearer stacked Items and a ContactSheet progress card.
- Light intensity slider travel 1–5 with a slider-only lock checkbox.
- Viewer size now follows the image chain instead of a Camera 3D backdrop.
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
- Particle 3D uses a sphere emitter icon, draws particles as small squares and
  accepts an optional IMG plate for particle colour and alpha. It remains an
  open work item on the main trunk.
- Transform 2D has a dedicated **Motion Blur** drawer with Natron-style
  shutter, offset and sample controls.
- Material 3D sockets are now `A`, `COLOR`, `METAL`, `ROUGH`, `DISP` from top
  to bottom; stored socket indices stay compatible with existing projects.
- The 3D viewport can show colour plates on cards, Text 3D objects and models
  under the wireframe, with a **Lit** toggle that previews Light 3D colour and
  falloff without changing final `Scanline Render` output.
- Text 3D remains a real scene object and shares the installed-font catalogue
  with the 2D Text node. It joins Particle 3D as an open main-trunk work item.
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
