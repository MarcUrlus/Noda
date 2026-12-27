# Noda 0.12.2 — Public release notes

Noda is a node-based floating-point compositor written in Rust. Version
**0.12.2** is a patch release on top of 0.12.1: compositing/EXR fidelity
corrections from the audit, measured interaction performance work, and no new
gated workstreams. The already published `v0.12.1` release is left untouched.

## Assets

| Platform | Asset |
| --- | --- |
| Windows x64 (portable ZIP) | `Noda-Portable-0.12.2-windows-x64.zip` |
| Linux x86_64 (tarball) | `Noda-Portable-0.12.2-linux-x86_64.tar.gz` |
| macOS Apple Silicon (ZIP with `Noda.app`) | `Noda-Portable-0.12.2-macos-arm64.zip` |
| macOS Intel (ZIP with `Noda.app`) | `Noda-Portable-0.12.2-macos-x86_64.zip` |

The patch version is part of every archive name, so these assets cannot be
confused with the `0.12` or `0.12.1` files. The Linux and macOS archives are
built by the `.github/workflows/cross-platform.yml` workflow on tag `v0.12.2`.
Every archive carries its own `SHA256SUMS.txt`.

Asset SHA-256:

```text
0d9ae03af31ef2b7f6af39e50fb004853bc494e12bc924392db225db80c774c8  Noda-Portable-0.12.2-windows-x64.zip
85e55b16809cd998a79a73a5e3c46ea8e17dd64f2306d3c2f748c8a4bcce980a  Noda-Portable-0.12.2-linux-x86_64.tar.gz
f20a7dd1072288576c3cfad2aa3b0930a2208c3eb4890ce214ea7e308552abc4  Noda-Portable-0.12.2-macos-arm64.zip
c1e832aa3277aa9b8159fb166953baabe0f5b58143ad2e5403a06a1de9b24b4d  Noda-Portable-0.12.2-macos-x86_64.zip
```

## Highlights

- **HDR-correct Merge (CPU)**: Merge Over and Plus no longer clamp scene-linear
  RGB to alpha. HDR highlights, negative values and additive emission at zero
  alpha survive a merge; only alpha is clamped to `[0, 1]`. The GPU preview
  Over shader already behaved this way, restoring CPU/GPU parity.
- **Merge/Mix GPU parity**: the GPU preview now converts `Straight` inputs to
  associated alpha before Merge Over, and clamps Strength and Fade to the same
  `[0, 1]` range as the CPU path.
- **ZCompose bounds**: depth lookups outside a layer now return far depth
  instead of indexing out of bounds, fixing panics when foreground and
  background have different sizes.
- **EXR alpha fidelity**: associated EXR plates are no longer premultiplied a
  second time on read. Noda-written EXRs carry a `nodaAlphaState` attribute
  (`premultiplied`, `straight`, `opaque`); external EXRs without it are treated
  as associated, and `Straight` sources are converted once only when FileIn
  asks for premultiplication.
- **EXR windows and channels**: independent `dataWindow` and `displayWindow`
  origins and extents (including negative coordinates and overscan) are read
  and written back unchanged through FileIn, FileOut, pass-through nodes and
  Cryptomatte outputs. The EXR writer no longer duplicates `R/G/B/A` sidecar
  entries while keeping auxiliary passes such as `depth.Z`.
- **Interaction performance**: removed two full-frame image copies performed
  for every node with default Strength and no mask; Merge/Mix/KeyMix now borrow
  already-premultiplied inputs instead of cloning both plates; checkpoint
  invalidation only drops snapshots at the edited node and downstream, keeping
  upstream or independent static prefixes; the Viewer GPU preview reuses its
  float textures/framebuffers across frames and uploads pixels zero-copy.
- **Honest benchmark**: `viewer_latency_p95_ms` now measures a real parameter
  edit plus branch invalidation and re-render with the upstream cache warm,
  instead of reporting a 0 ms cache hit. The report states that
  `memory_peak_bytes` covers the render cache only. On the development
  workstation (release bench, 1280×720): cold graph evaluation p95 51.17 ms,
  viewer edit p95 3.87 ms, full-frame render 54.73 ms, render cache peak
  58,982,400 bytes, status `pass`.
- **Scope**: 3D Camera Tracking, VDB volumes and Deep compositing remain
  deferred to later releases. `CameraTracker3D` and `VdbIn` are still gated off;
  Deep EXR is not part of this build.

## Validation

Windows portable package:

- Local build passed: `cargo build --release --locked --bin noda`, shortcut
  sheet check (28 core bindings), public-content scan clean, 187 package files
  plus `SHA256SUMS.txt`, 188 ZIP entries with no backslashes or directory
  entries. Fresh extraction: `sha256sum -c SHA256SUMS.txt` 0 mismatches,
  reduced-PATH `noda.exe --selftest` passed, and reduced-PATH
  `noda.exe --project-render Examples/PythonExpression.noda` passed
  (`id=3 frame=0 scale=1`, `logs=None`). ZIP SHA-256:
  `0d9ae03af31ef2b7f6af39e50fb004853bc494e12bc924392db225db80c774c8`.

Source suite:

- `cargo check --all-targets` passed. `cargo test --lib --bins --tests`:
  1481 library tests, 3 binary tests and 4 integration tests passed, 7
  ignored, 0 failed. `cargo bench --bench interaction` (release bench):
  `status: pass`, `graph_eval_p95_ms=51.17`, `viewer_latency_p95_ms=3.87`,
  `cache_reuse_p95_ms=0.00`, `full_frame_render_ms=54.73`,
  `memory_peak_bytes=58982400`.

Linux and macOS archives:

- Built, tested, packaged and self-tested by the cross-platform workflow run
  `52169077487` on tag `v0.12.2`: Linux x86_64, macOS Apple Silicon and macOS
  Intel all passed. The three archives were downloaded from that run, their
  SHA-256 digests matched the CI log, and each internal `SHA256SUMS.txt`
  verified with 129 entries and 0 mismatches. The tag's Q1 gate run
  `52169077500` also passed.

---

# Noda 0.12.1 — Public release notes

Noda is a node-based floating-point compositor written in Rust. Version
**0.12.1** is a patch release on top of 0.12. The already published `v0.12`
release is left untouched.

## Assets

| Platform | Asset |
| --- | --- |
| Windows x64 (portable ZIP) | `Noda-Portable-0.12.1-windows-x64.zip` |
| Linux x86_64 (tarball) | `Noda-Portable-0.12.1-linux-x86_64.tar.gz` |
| macOS Apple Silicon (ZIP with `Noda.app`) | `Noda-Portable-0.12.1-macos-arm64.zip` |
| macOS Intel (ZIP with `Noda.app`) | `Noda-Portable-0.12.1-macos-x86_64.zip` |

The patch version is part of every archive name, so these assets cannot be
confused with the `0.12` files. The Linux and macOS archives are built by the
`.github/workflows/cross-platform.yml` workflow on tag `v0.12.1`. Every archive
carries its own `SHA256SUMS.txt`.

Asset SHA-256:

```text
d99e1aa0f1497d90bb16a3dedda23577b8caed6dc200a86cb6235ccf71a2790a  Noda-Portable-0.12.1-windows-x64.zip
2a0d2aae365003e684c1bd85513b8bbd7762900998db79ae49d2efd8ebf34de7  Noda-Portable-0.12.1-linux-x86_64.tar.gz
f5311a08021d1b4c84af7deaf64f81a38f02dbcde4b3e72880f18db18bd676dd  Noda-Portable-0.12.1-macos-arm64.zip
700961efd3d01129ca5265b78820e9c9798fc007a9c0af1c3ecc6eb02ef3cd14  Noda-Portable-0.12.1-macos-x86_64.zip
```

## Highlights

- **Welcome window**: clicks inside the greeting no longer dismiss it. The
  update checkbox can be ticked, persists in `preferences.json` until unticked,
  and starts the GitHub check immediately; the greeting closes when the check
  finishes. A **Continue** button and clicks outside the window still dismiss
  it.
- **3D Card Uniform Scale**: beside Lock Scale in the Size drawer and 3D
  viewport toolbar, linking Width, Height and Scale Z. Editing one of the three,
  or dragging the card scale handle, writes the same value to all three.
- **Scale header layout**: Uniform Scale now sits directly beside Lock Scale in
  both the 3D Model Scale drawer and the 3D Card Size drawer.
- **Uniform Scale edits**: only the axis the artist moved is captured, then the
  value is written to all linked axes. An unedited axis can no longer overwrite
  the edit and snap it back.
- **Scale slider travel**: 3D Model and 3D Card scale sliders now move at
  0.001 units per pixel (0.0001 with Shift). Card Width/Height use the same
  precision slider instead of a full-range 0.001–10000 slider. Numeric fields
  still accept large typed values.
- Everything from 0.12 remains available: live scoped MCP control, the shared
  colour picker, split viewer panes, universal node Info windows, first-launch
  welcome, opt-in update download, quit confirmation and the interaction
  performance work.

## Validation

Windows portable package:

- Local build passed: 188 ZIP entries, no backslashes, no directory entries,
  no legacy-name hits, clean `sha256sum -c`, reduced-PATH `--selftest` and a
  reduced-PATH render of `Examples/PythonExpression.noda`. Full evidence is in
  the release audit.

Source suite:

- `cargo check --all-targets` and `cargo test --all-targets`: passed. Library:
  1470 passed, 7 ignored. Binary: 3 passed. Integration: 4 passed. Failures:
  0.

Linux and macOS archives:

- Built, tested, packaged and self-tested by cross-platform workflow run
  `50594939868` on tag `v0.12.1`: Linux x86_64, macOS Apple Silicon and macOS
  Intel all passed. The three archives were transferred into the release by
  run `50596173274` and their SHA-256 digests verified.

---

# Noda 0.12 — Public release notes

Noda is a node-based floating-point compositor written in Rust. Version
**0.12** adds live MCP control of the running GUI while keeping every earlier
0.11 feature: first-click welcome window, opt-in GitHub update download and
Save / Abort / Cancel confirmation on quit.

## Assets

| Platform | Asset |
| --- | --- |
| Windows x64 (portable ZIP) | `Noda-Portable-0.12-windows-x64.zip` |
| Linux x86_64 (tarball) | `Noda-Portable-0.12-linux-x86_64.tar.gz` |
| macOS Apple Silicon (ZIP with `Noda.app`) | `Noda-Portable-0.12-macos-arm64.zip` |
| macOS Intel (ZIP with `Noda.app`) | `Noda-Portable-0.12-macos-x86_64.zip` |

The Linux and macOS archives are built by the
`.github/workflows/cross-platform.yml` GitHub Actions workflow on tag `v0.12`
and attached to this release. The Windows ZIP is validated locally and
uploaded with them. Every archive carries its own `SHA256SUMS.txt`.

Every asset name, size and SHA-256 digest was checked against the local file
before publishing. Asset SHA-256:

```text
caade99be206a3464cda94d54c76e9580aa5bcb76cec28740aa134a3f65cac2b  Noda-Portable-0.12-windows-x64.zip
b9ce46b0d72a8a7075cda03bba55dc27e33e0b69fe82fd67be2ed0b5caafa98a  Noda-Portable-0.12-linux-x86_64.tar.gz
ada529bd0844bd06d97f9f0da83926971bf1b90c0dd8d3fb1138ae67d3d9760d  Noda-Portable-0.12-macos-arm64.zip
843b0af9aed6e754ca788718c4d989a55c6fbf282d598d99a89358df146efc49  Noda-Portable-0.12-macos-x86_64.zip
```

`noda.exe` inside the Windows ZIP SHA-256:

```text
b6a0c704da0c7602e637c8b1d5147fc3aa3e5d04d11afd35cd069708c680f5dd
```

## Highlights

- **Live MCP control**: an opt-in loopback-only server on `127.0.0.1:7654`
  lets MCP clients inspect and drive the open project. Desktop clients can
  launch `noda --mcp-attach [port]` for a stdio bridge; HTTP clients connect
  directly to `/mcp`. Noda remains an MCP server, not an MCP client, so this
  works with any MCP-capable host.
- **Scoped permissions**: read, edit, file and render scopes can be enabled
  independently in Preferences. The server is off by default, binds only
  loopback, and supports an optional bearer token before a tunnel is used.
- **UI-thread command queue**: tool calls are executed on the UI thread and
  become normal undo steps; they trigger the same viewer rebuilds as local
  edits. Destructive calls ask for confirmation in a floating window.
- **Bounded audit log**: MCP decisions and outcomes are recorded in
  `mcp-audit.jsonl` beside the preferences file.
- **Read-only snapshot bridge retained**: `noda --mcp <project>` still exposes
  project inspection over stdio without opening a window.
- **Welcome to Noda** appears at startup and closes on the first UI click.
  Its checkbox opts in to a GitHub release check and download.
- **Quit Noda** confirmation for File > Quit and the native window close
  button, with Save, Abort and Cancel.
- **Shared colour picker**, split viewer panes with independent sources,
  universal node Info windows and Model3D Uniform Scale remain available.
- **Interaction performance** from larger caches, FileIn proxy rebuilds,
  mask reuse and static prefix checkpoints after Reformat/Merge.
- **Public-release cleanup**: retired product names, legacy project
  extensions, old icon assets and backup files are excluded from packages.

## Scope

VDB Volume and 3D Camera Tracker are present in the source tree but gated off
in this 0.12 build. Projects containing them still load, and the render log
reports any gated node it skips.

## Validation

Windows portable package:

- ZIP test clean; no backslashes or directory entries; all files in
  `SHA256SUMS.txt` with 0 mismatches.
- Legacy-name scan of paths, text assets and `noda.exe`: 0 hits.
- `noda.exe --selftest` and the embedded Python example render passed from
  the extracted package with an isolated `PATH`.
- Read-only `--mcp <project>` and `--mcp-attach` CLI paths smoke-tested.

Source suite:

- `cargo test --all-targets`: 1464 library tests, 3 binary tests and 4
  integration tests passed; 7 ignored.
- `cargo check --all-targets`, release build and shortcut-sheet check passed.
- MCP loopback server, token rejection, tool queue and parameter conversion
  regressions included in the library suite.

Linux and macOS archives:

- Each contains the shipped docs, reference comps and checksum file with 0
  mismatches and 0 legacy-name hits in paths or text assets.
- Built, tested, packaged and self-tested by the GitHub Actions
  `Cross-platform builds (Linux + macOS)` workflow run `50266027813` on tag
  `v0.12`; the Q1 gate run `50266028074` also passed. The three archives were
  transferred from that successful run into the release by workflow run
  `50271192090`, with their SHA-256 digests verified against the CI log.

---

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
