#!/usr/bin/env python3
"""Build the portable Windows ZIP with the shipped documentation.

Run from anywhere:

    python scripts/package_portable.py dist/Noda-Portable-YYYY-MM-DD-label.zip

The script copies README.md, both user manuals and the canonical keyboard
shortcut sheet into dist/Noda-Portable, verifies the shortcut sheet, regenerates
SHA256SUMS.txt (LF only, no BOM), then writes a ZIP whose entries all use "/"
separators and contain no directory entries.
"""

from __future__ import annotations

import argparse
import hashlib
import os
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


def sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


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
        "ParticleSprite.png",
    ):
        source = ROOT / "Comps" / name
        if not source.is_file():
            raise SystemExit(f"missing shipped reference comp: {source}")
        shutil.copy2(source, PACKAGE / "Comps" / name)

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
