#!/usr/bin/env python3
"""Build the Linux tarball or macOS .app ZIP for Noda.

Run on the target OS (the GitHub Actions cross-platform workflow does this):

    python3 scripts/package_unix.py --platform linux --binary target/release/noda
    python3 scripts/package_unix.py --platform macos --binary target/release/noda --adhoc-sign

Linux output:  dist/Noda-Portable-<version>-<label>-linux-<arch>.tar.gz
macOS output:  dist/Noda-Portable-<version>-<label>-macos-<arch>.zip

Both archives hold a single top-level folder with the executable (or
`Noda.app`), the shipped docs, the reference comps, the HDRI fixture, the
tool icons and a regenerated SHA256SUMS.txt. Nothing is uploaded anywhere.
"""

from __future__ import annotations

import argparse
import hashlib
import platform
import re
import shutil
import stat
import subprocess
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path

from check_shortcuts import verify_shortcuts

ROOT = Path(__file__).resolve().parents[1]
DIST = ROOT / "dist"

DOCS = (
    ROOT / "docs" / "manuel-utilisateur-fr.md",
    ROOT / "docs" / "user-manual-en.md",
    ROOT / "docs" / "KEYBOARD-SHORTCUTS.md",
    ROOT / "docs" / "VDB-TEST-BUILD.md",
)
OPTIONAL_DOCS = (ROOT / "docs" / "BUILD-CROSS-PLATFORM.md",)
TOP_LEVEL_FILES = ("README.md", "LICENSE-MIT", "LICENSE-APACHE", "NOTICE")
COMPS = (
    "HDRI Reference.noda",
    "HDRI Reference GPU.noda",
    "3D Particles Native.noda",
    "3D Particles Sprite.noda",
    "OCIO Reference.noda",
    "ParticleSprite.png",
)
EXAMPLES = ("PythonExpression.noda",)

DESKTOP_ENTRY = """\
[Desktop Entry]
Type=Application
Name=Noda
Comment=Nodal compositor
Exec=noda %f
Icon=noda
Terminal=false
Categories=Graphics;Video;
StartupWMClass=Noda
"""

INFO_PLIST = """\
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key>
    <string>Noda</string>
    <key>CFBundleDisplayName</key>
    <string>Noda</string>
    <key>CFBundleIdentifier</key>
    <string>com.noda.compositor</string>
    <key>CFBundleExecutable</key>
    <string>noda</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>{version}</string>
    <key>CFBundleVersion</key>
    <string>{version}</string>
    <key>CFBundleIconFile</key>
    <string>noda</string>
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key>
            <string>Noda Project</string>
            <key>CFBundleTypeRole</key>
            <string>Editor</string>
            <key>CFBundleTypeExtensions</key>
            <array>
                <string>noda</string>
            </array>
        </dict>
    </array>
</dict>
</plist>
"""


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def crate_version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    match = re.search(r'(?m)^version\s*=\s*"([^"]+)"', text)
    if not match:
        raise SystemExit("cannot read version from Cargo.toml")
    return match.group(1)


def short_version(version: str) -> str:
    # Patch releases need their own archive names so a new build cannot be
    # confused with already published assets from an earlier version.
    return version


def arch_label() -> str:
    machine = platform.machine().lower()
    if machine in ("x86_64", "amd64", "x64"):
        return "x86_64"
    if machine in ("arm64", "aarch64"):
        return "arm64"
    return re.sub(r"[^a-z0-9]+", "-", machine).strip("-") or "unknown"


def clean_label(label: str) -> str:
    if not label.strip():
        return ""
    cleaned = re.sub(r"[^A-Za-z0-9._-]+", "-", label).strip("-")
    if not cleaned:
        raise SystemExit(f"invalid label: {label!r}")
    return cleaned


def copy_file(source: Path, dest: Path) -> None:
    if not source.is_file():
        raise SystemExit(f"missing file: {source}")
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copy2(source, dest)


def populate_common(stage: Path) -> None:
    for name in TOP_LEVEL_FILES:
        source = ROOT / name
        if source.is_file():
            copy_file(source, stage / name)
    for doc in DOCS:
        copy_file(doc, stage / "docs" / doc.name)
    for doc in OPTIONAL_DOCS:
        if doc.is_file():
            copy_file(doc, stage / "docs" / doc.name)
    for name in COMPS:
        copy_file(ROOT / "Comps" / name, stage / "Comps" / name)
    for name in EXAMPLES:
        copy_file(ROOT / "Examples" / name, stage / "Examples" / name)
    for name in ("studio_blue_warm.exr", "SOURCE.txt"):
        copy_file(ROOT / "tests" / "fixtures" / "hdri" / name, stage / "tests" / "fixtures" / "hdri" / name)
    for png in sorted((ROOT / "assets").glob("*.png")):
        # Historical product artwork is never part of a public package.
        if png.name.lower() in ("film-slate.png", "sharky.png"):
            continue
        copy_file(png, stage / "assets" / png.name)


def make_icns(source_png: Path) -> Path:
    """Convert the 1024px app icon into an .icns with the macOS toolchain."""
    if sys.platform != "darwin":
        raise SystemExit(
            "macOS packaging needs `sips` and `iconutil`; run it on macOS "
            "or pass --icns with a prebuilt icon"
        )
    tmp = Path(tempfile.mkdtemp(prefix="noda-iconset-"))
    iconset = tmp / "noda.iconset"
    iconset.mkdir()
    try:
        for size in (16, 32, 128, 256, 512):
            for scale, suffix in ((1, ""), (2, "@2x")):
                out = iconset / f"icon_{size}x{size}{suffix}.png"
                px = size * scale
                subprocess.run(
                    ["sips", "-z", str(px), str(px), str(source_png), "--out", str(out)],
                    check=True,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                )
        icns = tmp / "noda.icns"
        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset), "-o", str(icns)],
            check=True,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        return icns
    except FileNotFoundError as exc:
        raise SystemExit(f"missing macOS icon tool: {exc}") from exc


def stage_linux(stage: Path, binary: Path, version: str) -> None:
    target = stage / "noda"
    copy_file(binary, target)
    target.chmod(target.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    populate_common(stage)
    desktop = stage / "share" / "applications" / "noda.desktop"
    desktop.parent.mkdir(parents=True, exist_ok=True)
    desktop.write_text(DESKTOP_ENTRY, encoding="utf-8", newline="\n")
    icon = stage / "share" / "icons" / "hicolor" / "1024x1024" / "apps" / "noda.png"
    copy_file(ROOT / "assets" / "noda.png", icon)
    readme = stage / "INSTALL-LINUX.txt"
    readme.write_text(
        "Noda - Linux portable build\n"
        "===========================\n\n"
        "Run it straight from this folder:\n"
        "    ./noda\n\n"
        "Optional desktop entry and icon for the current user:\n"
        "    mkdir -p ~/.local/bin ~/.local/share/applications ~/.local/share/icons\n"
        "    cp noda ~/.local/bin/\n"
        "    cp share/applications/noda.desktop ~/.local/share/applications/\n"
        "    cp -r share/icons/hicolor ~/.local/share/icons/\n\n"
        "Runtime needs: a Vulkan or OpenGL driver (Mesa), an X11 or Wayland\n"
        "session, and a Python 3.12+ shared library for the Script node.\n"
        "FFmpeg is optional and read from PATH or the FFMPEG variable.\n",
        encoding="utf-8",
        newline="\n",
    )


def stage_macos(stage: Path, binary: Path, version: str, icns: Path | None, adhoc_sign: bool) -> Path:
    app = stage / "Noda.app"
    contents = app / "Contents"
    macos_dir = contents / "MacOS"
    resources = contents / "Resources"
    macos_dir.mkdir(parents=True, exist_ok=True)
    resources.mkdir(parents=True, exist_ok=True)

    target = macos_dir / "noda"
    copy_file(binary, target)
    target.chmod(target.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    (contents / "Info.plist").write_text(
        INFO_PLIST.format(version=version), encoding="utf-8", newline="\n"
    )
    if icns is None:
        icns = make_icns(ROOT / "assets" / "noda.png")
    shutil.copy2(icns, resources / "noda.icns")
    populate_common(stage)

    if adhoc_sign:
        if sys.platform != "darwin":
            raise SystemExit("--adhoc-sign requires macOS (codesign)")
        subprocess.run(
            ["codesign", "--force", "--deep", "--sign", "-", str(app)],
            check=True,
        )
    return app


def write_checksums(stage: Path) -> int:
    files = sorted(
        p for p in stage.rglob("*") if p.is_file() and p.name != "SHA256SUMS.txt"
    )
    lines = [f"{sha256(p)}  {p.relative_to(stage).as_posix()}" for p in files]
    (stage / "SHA256SUMS.txt").write_bytes(("\n".join(lines) + "\n").encode("utf-8"))
    return len(lines)


def member_mode(path: Path) -> int:
    """Unix mode recorded in the archive, independent of the host filesystem.

    Windows cannot store the executable bit, so the mode is chosen from the
    member name instead of trusting `stat()` on the staging copy.
    """
    if path.is_dir():
        return 0o755
    if path.name == "noda" or path.suffix == ".sh":
        return 0o755
    return 0o644


def build_tar_gz(stage: Path, output: Path) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    with tarfile.open(output, "w:gz") as archive:
        info = archive.gettarinfo(str(stage), stage.name)
        info.mode = 0o755
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        archive.addfile(info)
        for path in sorted(stage.rglob("*")):
            arcname = f"{stage.name}/{path.relative_to(stage).as_posix()}"
            info = archive.gettarinfo(str(path), arcname)
            info.mode = member_mode(path)
            info.uid = info.gid = 0
            info.uname = info.gname = ""
            if path.is_file():
                with path.open("rb") as handle:
                    archive.addfile(info, handle)
            else:
                archive.addfile(info)
    with tarfile.open(output, "r:gz") as archive:
        member = archive.getmember(f"{stage.name}/noda")
        if not (member.mode & stat.S_IXUSR):
            raise SystemExit("linux archive lost the executable bit on noda")


def build_zip(stage: Path, output: Path) -> None:
    output.parent.mkdir(parents=True, exist_ok=True)
    files = sorted(p for p in stage.rglob("*") if p.is_file())
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        for path in files:
            arcname = f"{stage.name}/{path.relative_to(stage).as_posix()}"
            info = zipfile.ZipInfo.from_file(path, arcname)
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = ((stat.S_IFREG | member_mode(path)) << 16)
            with path.open("rb") as handle:
                archive.writestr(info, handle.read())
    with zipfile.ZipFile(output) as archive:
        names = archive.namelist()
        backslashes = sum("\\" in name for name in names)
        dirs = sum(name.endswith("/") for name in names)
        if backslashes or dirs:
            raise SystemExit(f"bad ZIP entries: backslashes={backslashes}, dirs={dirs}")
        binary = archive.getinfo(f"{stage.name}/Noda.app/Contents/MacOS/noda")
        mode = binary.external_attr >> 16
        if not (mode & stat.S_IXUSR):
            raise SystemExit("macOS archive lost the executable bit on Noda.app/Contents/MacOS/noda")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", choices=("linux", "macos"), required=True)
    parser.add_argument("--binary", type=Path, required=True, help="compiled `noda` executable")
    parser.add_argument("--label", default="local", help="suffix in the archive name, e.g. ci-42")
    parser.add_argument("--output", type=Path, default=None, help="archive path override")
    parser.add_argument("--icns", type=Path, default=None, help="prebuilt .icns (macOS)")
    parser.add_argument(
        "--adhoc-sign",
        action="store_true",
        help="run `codesign --sign -` on Noda.app (macOS only)",
    )
    args = parser.parse_args()

    binary = args.binary if args.binary.is_absolute() else (Path.cwd() / args.binary)
    if not binary.is_file():
        raise SystemExit(f"missing binary: {binary}")

    verify_shortcuts(ROOT)

    version = crate_version()
    arch = arch_label()
    label = clean_label(args.label)
    label_part = f"-{label}" if label else ""
    stage_name = f"Noda-Portable-{short_version(version)}{label_part}-{args.platform}-{arch}"
    stage = DIST / stage_name
    if stage.exists():
        shutil.rmtree(stage)
    stage.mkdir(parents=True)

    if args.platform == "linux":
        stage_linux(stage, binary, version)
        suffix = ".tar.gz"
    else:
        stage_macos(stage, binary, version, args.icns, args.adhoc_sign)
        suffix = ".zip"

    count = write_checksums(stage)
    output = args.output if args.output is not None else DIST / f"{stage_name}{suffix}"
    if not output.is_absolute():
        output = (Path.cwd() / output).resolve()
    if args.platform == "linux":
        build_tar_gz(stage, output)
    else:
        build_zip(stage, output)

    print(f"stage: {stage}")
    print(f"package files: {count}")
    print(f"archive: {output}")
    print(f"archive sha256: {sha256(output)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
