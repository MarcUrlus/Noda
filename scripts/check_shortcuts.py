#!/usr/bin/env python3
"""Verify the canonical shortcut sheet before portable packaging.

The check is deliberately small: it makes sure the sheet exists, keeps its
sections, and still documents the core bindings extracted from src/. When a
shortcut is added or renamed, update docs/KEYBOARD-SHORTCUTS.md in the same
commit; this check then catches accidental deletion of established bindings.

    python scripts/check_shortcuts.py
"""

from __future__ import annotations

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SHEET = ROOT / "docs" / "KEYBOARD-SHORTCUTS.md"

REQUIRED_TOKENS = (
    "Ctrl+N",
    "Ctrl+O",
    "Ctrl+S",
    "Ctrl+Z",
    "Ctrl+Shift+Z",
    "Ctrl+Y",
    "Ctrl+C",
    "Ctrl+V",
    "Alt+K",
    "Ctrl+Alt+K",
    "Suppr",
    "Backspace",
    "Espace",
    "Ctrl+Espace",
    "Maj+K",
    "Shift+K",
    "Maj+X",
    "Shift+X",
    "Ctrl+J",
    "Ctrl+clic",
    "Alt+clic",
    "Maj+clic",
    "Maj+drag",
    "Espace+drag",
    "Alt+drag",
    "Ctrl/Cmd+drag",
    "Ctrl/Cmd+Entrée",
    "Échap",
    "Entrée",
)

REQUIRED_SECTIONS = (
    "## 1. Global / Général",
    "## 2. Node Graph / Graphe de nodes",
    "## 3. Viewer, masques et gizmos / Viewer, masks and gizmos",
    "## 4. Animation et console / Animation and console",
    "## Maintenance",
)


def verify_shortcuts(root: Path = ROOT) -> None:
    sheet = root / "docs" / "KEYBOARD-SHORTCUTS.md"
    if not sheet.is_file():
        raise SystemExit(f"missing shortcut sheet: {sheet}")

    text = sheet.read_text(encoding="utf-8")
    missing_tokens = [token for token in REQUIRED_TOKENS if token not in text]
    missing_sections = [section for section in REQUIRED_SECTIONS if section not in text]

    package_script = (root / "scripts" / "package_portable.py").read_text(encoding="utf-8")
    if "KEYBOARD-SHORTCUTS.md" not in package_script:
        raise SystemExit("package_portable.py no longer includes the shortcut sheet")

    if missing_tokens or missing_sections:
        details = []
        if missing_tokens:
            details.append("missing shortcuts: " + ", ".join(missing_tokens))
        if missing_sections:
            details.append("missing sections: " + ", ".join(missing_sections))
        raise SystemExit("; ".join(details))

    print(f"shortcut sheet OK: {len(REQUIRED_TOKENS)} core bindings, {len(REQUIRED_SECTIONS)} sections")


def main() -> int:
    verify_shortcuts()
    return 0


if __name__ == "__main__":
    sys.exit(main())
