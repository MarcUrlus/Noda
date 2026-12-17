# Noda 0.1 — Public release notes

Noda is a node-based floating-point compositor written in Rust. This is the
first public Noda release, version **0.1**, with a portable Windows build and
native Linux and macOS builds produced from the same source tree.

## Assets

| Platform | Asset |
| --- | --- |
| Windows x64 (portable ZIP) | `Noda-Portable-0.1-windows-x64.zip` |
| Linux x86_64 (tarball) | `Noda-Portable-0.1-linux-x86_64.tar.gz` |
| macOS Apple Silicon (ZIP with `Noda.app`) | `Noda-Portable-0.1-macos-arm64.zip` |
| macOS Intel (ZIP with `Noda.app`) | `Noda-Portable-0.1-macos-x86_64.zip` |

The Linux and macOS archives are built by the
`.github/workflows/cross-platform.yml` GitHub Actions workflow on a `v*` tag
and attached to this release. The Windows ZIP is validated locally and
uploaded with them. Every archive carries its own `SHA256SUMS.txt`.

Windows x64 SHA-256:

```text
ce5d4a6961148c22cc76eef55ec47ef968610337be57359a98f1d4d2647ba988
```

`noda.exe` inside the Windows ZIP SHA-256:

```text
4e43e71f51c967658825222bb699beb9d6cd9039e06f953a78c2e995126e380b
```

## Highlights

- **Node-based float compositor** with viewer, shelf, node graph, inspector,
  timeline and command console.
- **2D and 3D toolset**: transforms, colour, filters, keying, tracking, Roto
  and Roto Brush, 3D scenes, cameras, lights, HDRI lighting, raytraced and
  scanline rendering, particles, text, VDB and camera tracking code.
- **Shared colour picker** for every swatch, including Grade, with RGB/HSV/Hex
  entry and a saved 20-slot preset palette.
- **Split viewer panes** with independent node-source selection alongside the
  A/B compare mode.
- **Universal node Info button** opening a floating help window instead of
  printing long explanations in Parameters.
- **3D Model Uniform Scale** in both the Scale drawer and the 3D toolbar:
  editing one axis or dragging an axis handle writes the same value to all
  three axes; the square pivot handle always scales uniformly.
- **Interaction performance**: larger render/source caches, FileIn proxy
  rebuild-on-open, mask cache reuse and static prefix checkpoints after
  Reformat/Merge.
- **Public-release cleanup**: retired product names, legacy project
  extensions, old icon assets and backup files are excluded from the Windows
  package, which is scanned before the ZIP is written.

## Scope

VDB Volume and 3D Camera Tracker are present in the source tree but gated off
in this 0.1 build. Projects containing them still load, and the render log
reports any gated node it skips.

## Validation

Windows portable package:

- ZIP test clean; 188 entries; 187 files listed in `SHA256SUMS.txt` with 0
  mismatches; no backslashes or directory entries.
- Legacy-name scan of paths, text assets and `noda.exe`: 0 hits.
- `noda.exe --selftest`: passed from the extracted package with an isolated
  `PATH`.
- Embedded Python example render: passed.

Source suite:

- `cargo test --lib`: 1452 passed, 0 failed, 6 ignored.
- `cargo test --bins`: 3 passed, 0 failed.
- `cargo test --lib --features mcp`: 1455 passed, 0 failed, 6 ignored.
- `cargo check --all-targets`, release build and shortcut-sheet check passed.

Linux and macOS builds are compiled and self-tested by the GitHub Actions
workflow; their results are reported in the workflow run for the `v0.1` tag.
