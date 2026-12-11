# Noda — Public release notes (2026-12-11)

Noda is a node-based float compositor written in Rust. This is the first public
portable Windows distribution prepared from the current main trunk.

## Download

Asset: `Noda-Portable-2026-12-11-axis-colors.zip`

SHA-256:

```text
824fa0b01541e6aba2b093df2af439c802e2e5349596e8b2600e525fa7b94cbb
```

`noda.exe` SHA-256:

```text
1a533a6a975f2ba855ea58d9e18f2f7265513716df8c33c8f3a6164e37c3ae2a
```

## Quick start

1. Download and unzip the archive anywhere.
2. Launch `Noda.cmd`. No Python installation, PATH edit or administrator rights
   are required.
3. Run `noda.exe --selftest` to check the installation. The reference PNG must
   hash to `5d61a90d0d700ca75ed10c3fc48745653d8ef0b5781a7dd9248cae5cb04ae03b`.
4. Verify the extracted folder with `sha256sum -c SHA256SUMS.txt`.

## Highlights in this build

- Node copy/paste (`Ctrl+C` / `Ctrl+V`) and Nuke-style instances (`Alt+K`).
- Empty-space clicks and drags now clear the graph selection properly.
- Defocus depth socket is captioned `Z` in the node graph.
- Roto rotation is isotropic in square pixels and the centre gizmo stays
  constant.
- Roto layer drawers, clearer stacked Items and a ContactSheet progress card.
- Light intensity slider travel 1–5 with a slider-only lock checkbox.
- Viewer size now follows the image chain instead of a Camera 3D backdrop.
- Curve Editor axes use fixed RGB colours: X/R pure red, Y/G pure green, Z/B
  pure blue, including keys and Bezier handles.
- Both user manuals ship in `docs/`: `manuel-utilisateur-fr.md` and
  `user-manual-en.md`.

## Contents

The ZIP contains `noda.exe`, the official CPython 3.13.14 embeddable runtime,
Visual C++ runtime DLLs, sample comps, the ACES CG config, the manuals, licences
and notices. `SHA256SUMS.txt` covers all 214 files. The archive has 215 entries
and uses `/` separators only.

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
