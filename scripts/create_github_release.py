#!/usr/bin/env python3
"""Create a draft GitHub release and upload one or more package assets.

The script uses the GitHub credentials already cached by Git for github.com.
It never prints the token. The release is created as a draft unless
``--publish`` is passed explicitly; uploading assets never changes repository
visibility.

    python scripts/create_github_release.py \
        --tag v0.11 \
        --title "Noda 0.11" \
        --notes docs/release/PUBLIC_RELEASE_NOTES.md \
        --asset dist/Noda-Portable-0.11-windows-x64.zip \
        --asset dist/Noda-Portable-0.11-linux-x86_64.tar.gz \
        --asset dist/Noda-Portable-0.11-macos-arm64.zip
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def cached_token() -> str:
    result = subprocess.run(
        ["git", "credential", "fill"],
        input=b"protocol=https\nhost=github.com\n\n",
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        check=False,
    )
    text = result.stdout.decode("utf-8", "replace")
    for line in text.splitlines():
        if line.startswith("password="):
            return line.split("=", 1)[1]
    raise SystemExit("no cached GitHub credentials for github.com")


def repo_from_remote() -> tuple[str, str]:
    url = subprocess.check_output(
        ["git", "remote", "get-url", "origin"], cwd=ROOT, text=True
    ).strip()
    url = url.removesuffix(".git")
    if "github.com/" in url:
        slug = url.split("github.com/", 1)[1]
    elif url.startswith("git@github.com:"):
        slug = url.split("git@github.com:", 1)[1]
    else:
        raise SystemExit(f"cannot parse GitHub remote: {url}")
    owner, repo = slug.split("/", 1)
    return owner, repo


def request(
    method: str,
    url: str,
    token: str,
    payload=None,
    content_type=None,
    allow_404=False,
    expect_json=True,
):
    data = None
    headers = {
        "Authorization": f"Bearer {token}",
        "Accept": "application/vnd.github+json",
        "User-Agent": "noda-release",
    }
    if isinstance(payload, bytes):
        data = payload
    elif payload is not None:
        data = json.dumps(payload).encode("utf-8")
        headers["Content-Type"] = "application/json"
    if content_type is not None:
        headers["Content-Type"] = content_type
    req = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=180) as response:
            raw = response.read()
            if not expect_json or response.status == 204 or not raw:
                return None
            return json.loads(raw)
    except urllib.error.HTTPError as exc:
        if allow_404 and exc.code == 404:
            return None
        body = exc.read().decode("utf-8", "replace")
        raise SystemExit(f"{method} {url} failed: HTTP {exc.code}: {body[:500]}")


def asset_content_type(path: Path) -> str:
    name = path.name.lower()
    if name.endswith(".zip"):
        return "application/zip"
    if name.endswith(".tar.gz") or name.endswith(".tgz"):
        return "application/gzip"
    return "application/octet-stream"


def resolve_path(path: Path) -> Path:
    return path if path.is_absolute() else (ROOT / path)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--title", required=True)
    parser.add_argument("--notes", type=Path, required=True)
    parser.add_argument(
        "--asset",
        type=Path,
        action="append",
        required=True,
        help="package asset to upload; repeat for several platforms",
    )
    parser.add_argument("--target", default="master")
    parser.add_argument(
        "--publish",
        action="store_true",
        help="publish the release instead of leaving it as a draft",
    )
    args = parser.parse_args()

    notes = resolve_path(args.notes).read_text(encoding="utf-8")
    assets = [resolve_path(path) for path in args.asset]
    for asset in assets:
        if not asset.is_file():
            raise SystemExit(f"missing asset: {asset}")
    names = [asset.name for asset in assets]
    if len(names) != len(set(names)):
        raise SystemExit("duplicate asset names in --asset list")

    token = cached_token()
    owner, repo = repo_from_remote()
    base = f"https://api.github.com/repos/{owner}/{repo}"

    existing = request("GET", f"{base}/releases/tags/{args.tag}", token, allow_404=True)
    if isinstance(existing, dict) and existing.get("tag_name") == args.tag:
        release = existing
        print(f"reusing release: {release['html_url']}")
    else:
        release = request(
            "POST",
            f"{base}/releases",
            token,
            {
                "tag_name": args.tag,
                "name": args.title,
                "body": notes,
                "draft": True,
                "prerelease": False,
                "target_commitish": args.target,
            },
        )
        print(f"created draft release: {release['html_url']}")

    # GitHub returns an `untagged-...` placeholder while a draft release is
    # still being associated with an existing tag. Pin it explicitly so the
    # published URL and release tag never disagree with the requested tag.
    if release.get("tag_name", "").startswith("untagged-"):
        release = request(
            "PATCH",
            f"{base}/releases/{release['id']}",
            token,
            {"tag_name": args.tag, "target_commitish": args.target},
        )
        print(f"pinned draft tag: {release['tag_name']}")

    is_draft = bool(release.get("draft"))
    if not is_draft:
        print("warning: this release is already published")

    # Replace assets of the same name only while the release is a draft.
    for old in release.get("assets", []):
        if old.get("name") not in names:
            continue
        if not is_draft:
            raise SystemExit(
                f"published release already has asset {old['name']}; refusing to replace it"
            )
        request(
            "DELETE",
            f"{base}/releases/assets/{old['id']}",
            token,
            expect_json=False,
        )
        print(f"removed old draft asset: {old['name']}")

    upload_base = release["upload_url"].split("{", 1)[0]
    for asset in assets:
        upload_url = f"{upload_base}?name={urllib.parse.quote(asset.name)}"
        uploaded = request(
            "POST",
            upload_url,
            token,
            payload=asset.read_bytes(),
            content_type=asset_content_type(asset),
        )
        print(f"asset: {uploaded['name']} ({uploaded['size']} bytes)")

    if args.publish and is_draft:
        release = request(
            "PATCH",
            f"{base}/releases/{release['id']}",
            token,
            {"draft": False},
        )
        print("published: yes")
    else:
        print(f"draft: {'yes' if release.get('draft') else 'no'}")
    print(f"release url: {release['html_url']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
