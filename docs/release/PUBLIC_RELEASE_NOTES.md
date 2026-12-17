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

Asset SHA-256:

```text
dd9e099b8d31f736b710ef715984408cd4973c995c3573be15488ef2cf5f60f4  Noda-Portable-0.1-windows-x64.zip
771309107e1caa31ab363535332d41f61f2ac7e3997e1206c82541ef307887e7  Noda-Portable-0.1-linux-x86_64.tar.gz
cfb78744e9ca32e09a2be742d4966b8de8a19dae4e602db6b9d90e5c9dac6182  Noda-Portable-0.1-macos-arm64.zip
9a1d1a892afffb903de750d586686ce264828d7aafc6238b244dc9aee3e59de9  Noda-Portable-0.1-macos-x86_64.zip
```

`noda.exe` inside the Windows ZIP SHA-256:

```text
25315a21fbeef9592e6a40ee7fdc1b8188b093cf354e40ae191950c617dbf8b3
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

Linux and macOS archives:

- Each contains 130 files, 129 entries in `SHA256SUMS.txt` with 0 mismatches,
  and 0 legacy-name hits in paths or text assets.
- Built, tested, packaged and self-tested by the GitHub Actions
  `Cross-platform builds (Linux + macOS)` workflow run `50169832617` for tag
  `v0.1`; Linux x86_64, macOS Apple Silicon and macOS Intel all succeeded.
- Test suite on Linux and macOS: 1452 passed, 0 failed, 6 ignored, plus 3
  binary tests and the integration tests.
