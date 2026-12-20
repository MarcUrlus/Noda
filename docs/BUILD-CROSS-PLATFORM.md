# Building Noda for Linux and macOS

Noda's primary packaged build is the Windows portable ZIP, but the codebase is
portable: windowing, fonts, OFX discovery, FFmpeg lookup and ONNX Runtime
loading already have per-OS branches. This document describes how the Linux
and macOS builds are produced, locally or on GitHub Actions, and what to check
when a platform run fails for the first time.

## GitHub Actions workflow

`.github/workflows/cross-platform.yml` builds Linux and macOS from the same
source tree as the Windows suite. It runs only on:

- **Manual dispatch** (`Actions` → *Cross-platform builds (Linux + macOS)* →
  *Run workflow*), or
- **Version tags** (`v*`); tagged builds omit the `ci-<run>` label so the
  archives are named `Noda-Portable-<major.minor>-linux-x86_64.tar.gz`,
  `Noda-Portable-<major.minor>-macos-arm64.zip` and
  `Noda-Portable-<major.minor>-macos-x86_64.zip`.

It never publishes a release or uploads assets to a GitHub Release; it only
attaches the archives as workflow artifacts. Attaching them to a release
remains a separate, explicit step.

Dispatch inputs:

| Input | Default | Meaning |
| --- | --- | --- |
| `run_tests` | `true` | Run `cargo test --release --locked --lib --bins --tests` on each runner |
| `macos_arm64` | `true` | Build Apple Silicon (`macos-15`) |
| `macos_intel` | `false` | Build Intel (`macos-15-intel`); on `v*` tags both macOS jobs run |

Jobs and artifacts:

| Job | Runner | Artifact |
| --- | --- | --- |
| `linux` | `ubuntu-24.04` | `noda-linux-x86_64` (`.tar.gz`) |
| `macos-arm64` | `macos-15` | `noda-macos-arm64` (`.zip` with `Noda.app`) |
| `macos-intel` | `macos-15-intel` | `noda-macos-x86_64` (`.zip` with `Noda.app`) |

### Minute cost

- **Public repository:** standard GitHub-hosted runners are free, including
  macOS. Prefer making the repository public before running the macOS jobs
  often.
- **Private repository (GitHub Free):** 2,000 included minutes/month with
  multipliers Linux ×1, Windows ×2, **macOS ×10**. A 12-minute macOS build
  therefore costs about 120 minutes of quota. Keep `macos_intel` off while
  iterating, and leave `macos_arm64` on or toggle it per dispatch. Linux is
  cheap enough to run on every dispatch.

## Local Linux build

System packages (Debian/Ubuntu; adapt for Fedora/Arch):

```sh
sudo apt-get install -y \
  python3.12-dev pkg-config \
  libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev \
  libx11-dev libxcb-render0-dev libxcb-shape0-dev libxcb-xfixes0-dev \
  libxrandr-dev libxi-dev libxcursor-dev libxinerama-dev \
  libgl1-mesa-dev libegl1-mesa-dev libvulkan-dev \
  ffmpeg
```

Then:

```sh
PYO3_PYTHON=/usr/bin/python3.12 cargo build --release --bin noda
PYO3_PYTHON=/usr/bin/python3.12 cargo test --release --lib --bins --tests
./target/release/noda --selftest
python3 scripts/package_unix.py --platform linux --binary target/release/noda --label local
```

`eframe` is declared with `default-features = false`; `Cargo.toml` therefore
lists `x11` and `wayland` explicitly. Those features are no-ops on Windows and
macOS. `rfd` already defaults to the XDG portal backend, so GTK development
packages are not required to build.

Output: `dist/Noda-Portable-0.12.1-<label>-linux-<arch>.tar.gz`, containing
`noda`, `INSTALL-LINUX.txt`, `noda.desktop` and a hicolor icon under `share/`,
plus the docs, reference comps, HDRI fixture, tool icons and `SHA256SUMS.txt`.

## Local macOS build

Prerequisites: Xcode Command Line Tools, Rust stable, and a Python 3.12
framework build (python.org installer or `brew install python@3.12`).

```sh
export PYO3_PYTHON="$(command -v python3.12)"
cargo build --release --bin noda
cargo test --release --lib --bins --tests
./target/release/noda --selftest
python3 scripts/package_unix.py --platform macos --binary target/release/noda --label local --adhoc-sign
```

The script builds `Noda.app` (with `Info.plist` and a `noda.icns` generated
from `assets/noda.png` through `sips` and `iconutil`), signs it ad-hoc with
`codesign --sign -`, and zips the staged folder. The bundle is not notarized;
on another Mac, Gatekeeper may require `xattr -dr com.apple.quarantine Noda.app`
or right-click → *Open*.

Output: `dist/Noda-Portable-0.12.1-<label>-macos-<arch>.zip`.

## Runtime notes

- **Graphics:** the viewer uses OpenGL through `eframe/glow`; wgpu paths
  (raytracing, GPU preview, particles) use Vulkan on Linux and Metal on macOS.
  A Linux machine needs a Mesa Vulkan or OpenGL driver and an X11 or Wayland
  session.
- **Python:** the Script node needs a Python 3.12+ shared library at runtime.
  PyO3 links against the interpreter used at build time; on macOS that is the
  framework Python chosen with `PYO3_PYTHON`.
- **FFmpeg:** read from `FFMPEG`/`FFPROBE`, then `PATH`, then `/usr/bin` and
  `/usr/local/bin`; Windows install paths are ignored elsewhere.
- **OpenFX:** `OFX_PLUGIN_PATH` plus the standard per-OS roots
  (`/Library/Application Support/OFX` on macOS, `/usr/OFX/Plugins` on Linux).
  Bundled plugins must be built for the matching OS and architecture.
- **Depth Map (ONNX Runtime):** `onnxruntime.dll` on Windows,
  `libonnxruntime.dylib` on macOS, `libonnxruntime.so` on Linux; still a
  user-supplied runtime.
- **Diagnostic outputs:** the headless CLI modes (`--selftest`,
  `--project-render`, `--ofx-node-render`, `--ofx-render`) write their PNG to
  the platform temp directory, or to `NODA_TEMP_DIR` when that variable is set.

## First-run checklist

These are the points most likely to surface on the first CI run:

1. **PyO3 link:** if `cargo build` cannot find `libpython3.12`, confirm
   `PYO3_PYTHON` points at the 3.12 interpreter that owns the shared library
   (`/usr/bin/python3.12` on Ubuntu 24.04, the framework Python on macOS).
2. **Intel macOS runner label:** `macos-15-intel` is the current Intel label.
   If GitHub retires or renames it, update the `runs-on` of the
   `macos-intel` job; the ARM job is unaffected.
3. **Platform-specific test assumptions:** the suite was written on Windows.
   A first Linux or macOS run may reveal tests that compare Windows-style
   paths or expect Windows-only tools (for example FFmpeg). Fix them as they
   appear rather than skipping the test step.
4. **Headless tests:** unit tests and `--selftest` do not open a window, so
   they run without a display. Interactive GPU checks still need a real
   desktop session.

## Packaging script reference

`scripts/package_unix.py`:

- `--platform linux|macos` (required)
- `--binary <path>` (required)
- `--label <text>` (default `local`; appears in the archive name)
- `--output <path>` (optional; default under `dist/`)
- `--icns <path>` (macOS only; prebuilt icon instead of generating one)
- `--adhoc-sign` (macOS only; runs `codesign --force --deep --sign -`)

The script verifies the keyboard shortcut sheet, copies the same docs and
fixtures as the Windows packager, regenerates `SHA256SUMS.txt`, forces the
executable mode on `noda` inside the archive regardless of the host
filesystem, and prints the archive path and SHA-256.
