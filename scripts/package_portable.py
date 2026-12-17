#!/usr/bin/env python3
"""Build the portable Windows ZIP with the shipped documentation.

Run from anywhere:

    python scripts/package_portable.py dist/Noda-Portable-YYYY-MM-DD-label.zip

The script copies README.md, both user manuals and the canonical keyboard
shortcut sheet into dist/Noda-Portable, verifies the shortcut sheet, regenerates
SHA256SUMS.txt (LF only, no BOM), then writes a ZIP whose entries all use "/"
separators and contain no directory entries.

Set NODA_FFMPEG_DIR to bundle a portable FFmpeg folder as ffmpeg/bin, and
optionally NODA_FFMPEG_LICENSE to copy the full licence text into ffmpeg/.
Noda discovers that folder automatically without PATH or admin rights.
"""

from __future__ import annotations

import argparse
import hashlib
import os
import re
import shutil
import sys
import zipfile
from pathlib import Path

from check_shortcuts import verify_shortcuts

ROOT = Path(__file__).resolve().parents[1]
PACKAGE = Path(
    os.environ.get("NODA_PACKAGE_DIR", ROOT / "dist" / "Noda-Portable")
)
DOCS = (
    ROOT / "docs" / "manuel-utilisateur-fr.md",
    ROOT / "docs" / "user-manual-en.md",
    ROOT / "docs" / "KEYBOARD-SHORTCUTS.md",
    ROOT / "docs" / "VDB-TEST-BUILD.md",
)

# A public archive must not carry historical product names, old project
# extensions, editor backups or the retired icon assets.
LEGACY_PATH = re.compile(
    r"(?i)(?:^|/)(?:shark|slate|compfactory|spektrafilm)[^/]*|"
    r"\.(?:slt|shk|cfp)$|\.nodabckp$|\.bak$|"
    r"^assets/(?:film-slate\.png|sharky\.png)$"
)
LEGACY_TEXT = re.compile(r"(?i)\b(?:shark|slate|compfactory)\b|_shark_|_slate_|<slate>")
TEXT_SUFFIXES = {".md", ".txt", ".cube", ".custools", ".ocio", ".cmd", ".json", ".manifest", ".rc", ".pth"}


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


FFMPEG_NOTICE = """This portable package includes FFmpeg and ffprobe in ffmpeg/bin.

The supplied build was compiled with --enable-gpl and --enable-version3, so the
binaries are distributed under the GNU General Public License version 3. The
full licence text is in LICENSE-GPLv3.txt.

Upstream project: https://ffmpeg.org/
Source and build instructions for this Windows build: https://www.gyan.dev/ffmpeg/builds/

Noda calls FFmpeg as a separate command-line tool; no FFmpeg code is linked into
noda.exe. Remove the ffmpeg folder if you prefer to use a system installation.
"""


def bundle_ffmpeg() -> None:
    source = Path(os.environ.get("NODA_FFMPEG_DIR", "").strip())
    if not str(source) or not source.is_dir():
        return

    destination = PACKAGE / "ffmpeg" / "bin"
    destination.mkdir(parents=True, exist_ok=True)
    copied = 0
    for path in sorted(source.iterdir()):
        if path.is_file() and (
            path.suffix.lower() == ".dll"
            or path.stem.lower() in ("ffmpeg", "ffprobe")
            or path.name.lower() in ("ffmpeg.exe", "ffprobe.exe")
        ):
            shutil.copy2(path, destination / path.name)
            copied += 1
    if copied == 0:
        raise SystemExit(f"no FFmpeg binaries found in {source}")

    licence = Path(os.environ.get("NODA_FFMPEG_LICENSE", "").strip())
    if licence and licence.is_file():
        shutil.copy2(licence, PACKAGE / "ffmpeg" / "LICENSE-GPLv3.txt")
    (PACKAGE / "ffmpeg" / "FFMPEG-NOTICE.txt").write_bytes(FFMPEG_NOTICE.encode("utf-8"))
    print(f"bundled FFmpeg files: {copied}")


def validate_public_contents() -> None:
    bad_paths = []
    bad_text = []
    for path in sorted(p for p in PACKAGE.rglob("*") if p.is_file()):
        rel = path.relative_to(PACKAGE).as_posix()
        if LEGACY_PATH.search(rel):
            bad_paths.append(rel)
            continue
        if path.name == "noda.exe":
            data = path.read_bytes()
            for needle in (b"Slate", b"Shark", b"CompFactory", b"COMPFACTORY", b"_shark_", b"<slate>"):
                if needle in data:
                    bad_text.append(f"{rel}: {needle.decode('ascii', 'replace')}")
        elif path.suffix.lower() in TEXT_SUFFIXES:
            text = path.read_text("utf-8", errors="replace")
            for match in LEGACY_TEXT.finditer(text):
                bad_text.append(f"{rel}: {match.group(0)}")
                break
    if bad_paths or bad_text:
        details = "\n".join(bad_paths + bad_text)
        raise SystemExit(f"public package contains legacy material://n{details}")
    print("public package scan: clean")


def prepare_package() -> None:
    if not PACKAGE.is_dir():
        raise SystemExit(f"missing portable package directory: {PACKAGE}")

    shutil.copy2(ROOT / "README.md", PACKAGE / "README.md")

    docs_dir = PACKAGE / "docs"
    docs_dir.mkdir(exist_ok=True)
    for doc in DOCS:
        if not doc.is_file():
            raise SystemExit(f"missing shipped document: {doc}")
        shutil.copy2(doc, docs_dir / doc.name)

    # The HDRI reference comp uses a project-relative EXR, so ship the fixture
    # and its provenance note with the same layout as the source tree.
    hdri_src = ROOT / "tests" / "fixtures" / "hdri"
    hdri_dst = PACKAGE / "tests" / "fixtures" / "hdri"
    hdri_dst.mkdir(parents=True, exist_ok=True)
    for name in ("studio_blue_warm.exr", "SOURCE.txt"):
        source = hdri_src / name
        if not source.is_file():
            raise SystemExit(f"missing shipped HDRI fixture: {source}")
        shutil.copy2(source, hdri_dst / name)

    for name in (
        "HDRI Reference.noda",
        "HDRI Reference GPU.noda",
        "3D Particles Native.noda",
        "3D Particles Sprite.noda",
        "OCIO Reference.noda",
        "ParticleSprite.png",
    ):
        source = ROOT / "Comps" / name
        destination = PACKAGE / "Comps" / name
        if source.is_file():
            shutil.copy2(source, destination)
        elif not destination.is_file():
            raise SystemExit(f"missing shipped reference comp: {source}")
        # A staged package may already carry a reference comp that was removed
        # from the working tree. Keep that copy instead of failing the build;
        # this does not write back into the user's Comps folder.

    example_src = ROOT / "Examples" / "PythonExpression.noda"
    example_dst = PACKAGE / "Examples" / "PythonExpression.noda"
    if example_src.is_file():
        example_dst.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(example_src, example_dst)
    elif not example_dst.is_file():
        raise SystemExit(f"missing shipped example: {example_src}")

    bundle_ffmpeg()
    validate_public_contents()

    files = sorted(
        p for p in PACKAGE.rglob("*") if p.is_file() and p.name != "SHA256SUMS.txt"
    )
    lines = [f"{sha256(p)}  {p.relative_to(PACKAGE).as_posix()}" for p in files]
    (PACKAGE / "SHA256SUMS.txt").write_bytes(("\n".join(lines) + "\n").encode("utf-8"))
    print(f"package files: {len(lines)}")


def build_zip(output: Path) -> None:
    if not output.is_absolute():
        output = ROOT / output
    output.parent.mkdir(parents=True, exist_ok=True)

    files = sorted(p for p in PACKAGE.rglob("*") if p.is_file())
    with zipfile.ZipFile(output, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=6) as archive:
        for path in files:
            archive.write(path, path.relative_to(PACKAGE).as_posix())

    with zipfile.ZipFile(output) as archive:
        names = archive.namelist()
        backslashes = sum("\\" in name for name in names)
        dirs = sum(name.endswith("/") for name in names)

    if backslashes or dirs:
        raise SystemExit(f"bad ZIP entries: backslashes={backslashes}, dirs={dirs}")

    print(f"zip entries: {len(files)}")
    print(f"zip: {output}")
    print(f"zip sha256: {sha256(output)}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="ZIP path (absolute or relative to repo root)")
    args = parser.parse_args()
    verify_shortcuts(ROOT)
    prepare_package()
    build_zip(args.output)
    return 0


if __name__ == "__main__":
    sys.exit(main())
