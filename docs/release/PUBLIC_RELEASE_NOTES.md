# Noda 0.11 — Public release notes

Noda is a node-based floating-point compositor written in Rust. Version
**0.11** keeps the portable Windows build and adds the same native Linux and
macOS builds produced from the same source tree. It builds on the first public
0.1 release with a first-click welcome window, opt-in GitHub update download
and a Save / Abort / Cancel confirmation on quit.

## Assets

| Platform | Asset |
| --- | --- |
| Windows x64 (portable ZIP) | `Noda-Portable-0.11-windows-x64.zip` |
| Linux x86_64 (tarball) | `Noda-Portable-0.11-linux-x86_64.tar.gz` |
| macOS Apple Silicon (ZIP with `Noda.app`) | `Noda-Portable-0.11-macos-arm64.zip` |
| macOS Intel (ZIP with `Noda.app`) | `Noda-Portable-0.11-macos-x86_64.zip` |

The Linux and macOS archives are built by the
`.github/workflows/cross-platform.yml` GitHub Actions workflow on a `v*` tag
and attached to this release. The Windows ZIP is validated locally and
uploaded with them. Every archive carries its own `SHA256SUMS.txt`.

Every asset name, size and SHA-256 digest was checked against the local file
before publishing. Asset SHA-256:

```text
f3197510c50ab20434b6743feaa138813828f5e89da28cb69f399aa448820c53  Noda-Portable-0.11-windows-x64.zip
414f768e63bb30cf3623285fefaa6e5093354bce728cf8b6f1edb48bc150cd90  Noda-Portable-0.11-linux-x86_64.tar.gz
071cb14af019c2d8c0828d50aaa5608397907dc805c686b4cd16731703a7bcef  Noda-Portable-0.11-macos-arm64.zip
33d181ce48ca724a4dbceadca593b660971e144b4e3982fef77ef0fe68425dfa  Noda-Portable-0.11-macos-x86_64.zip
```

`noda.exe` inside the Windows ZIP SHA-256:

```text
89cae35c17877a892aaab858220f49ddf7b4fea1301755c44acbb4bef05f8fea
```

## Highlights

- **Welcome to Noda** appears at startup and closes on the first UI click.
  Its checkbox opts in to a GitHub release check: when a newer public release
  exists, Noda downloads the portable archive for this platform into the
  user's Downloads folder. It never replaces the running executable. The
  choice is saved in preferences.
- **Quit Noda** confirmation for File > Quit and the window close button,
  with **Save**, **Abort** and **Cancel**. Save writes the current `.noda`
  project before exiting; Cancel returns to the session.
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
  extensions, old icon assets and backup files are excluded from packages,
  which are scanned before each ZIP is written.

## Scope

VDB Volume and 3D Camera Tracker are present in the source tree but gated off
in this 0.11 build. Projects containing them still load, and the render log
reports any gated node it skips.

## Validation

Windows portable package:

- ZIP test clean; no backslashes or directory entries; all files in
  `SHA256SUMS.txt` with 0 mismatches.
- Legacy-name scan of paths, text assets and `noda.exe`: 0 hits.
- `noda.exe --selftest`: passed from the extracted package with an isolated
  `PATH`.
- Embedded Python example render: passed.

Source suite:

- `cargo test --all-targets`: 1455 library tests, 3 binary tests and 4
  integration tests passed; 7 ignored.
- `cargo test --lib --features mcp`: 1458 passed, 0 failed, 7 ignored.
- `cargo check --all-targets`, release build and shortcut-sheet check passed.
- GitHub release feed reachable over HTTPS from the embedded update checker.

Linux and macOS archives:

- Each contains the shipped docs, reference comps and checksum file with 0
  mismatches and 0 legacy-name hits in paths or text assets.
- Built, tested, packaged and self-tested by the GitHub Actions
  `Cross-platform builds (Linux + macOS)` workflow run `50239648821` for tag
  `v0.11`; Linux x86_64, macOS Apple Silicon and macOS Intel all succeeded.
  Each job ran 1455 library tests, 3 binary tests, 1 + 3 integration tests and
  `--selftest` with 0 failures.
