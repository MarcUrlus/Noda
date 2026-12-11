#!/usr/bin/env python3
"""Create a draft GitHub release and upload the portable ZIP as an asset.

The script uses the GitHub credentials already cached by Git for github.com.
It never prints the token. The release is created as a draft; publishing it is
a separate, explicit step.

    python scripts/create_github_release.py \
        --tag v2026.12.11 \
        --title "Noda 2026-12-11 Portable" \
        --notes docs/release/PUBLIC_RELEASE_NOTES.md \
        --asset dist/Noda-Portable-2026-12-11-public.zip
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import urllib.error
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


def request(method: str, url: str, token: str, payload=None, content_type=None, allow_404=False):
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
        with urllib.request.urlopen(req, timeout=120) as response:
            return json.load(response)
    except urllib.error.HTTPError as exc:
        if allow_404 and exc.code == 404:
            return None
        body = exc.read().decode("utf-8", "replace")
        raise SystemExit(f"{method} {url} failed: HTTP {exc.code}: {body[:500]}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--title", required=True)
    parser.add_argument("--notes", type=Path, required=True)
    parser.add_argument("--asset", type=Path, required=True)
    parser.add_argument("--target", default="master")
    args = parser.parse_args()

    notes = (ROOT / args.notes).read_text(encoding="utf-8")
    asset = ROOT / args.asset
    if not asset.is_file():
        raise SystemExit(f"missing asset: {asset}")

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

    if release.get("draft") is False:
        print("warning: this release is already published")

    upload_url = release["upload_url"].split("{", 1)[0]
    upload_url = f"{upload_url}?name={asset.name}"
    uploaded = request(
        "POST",
        upload_url,
        token,
        payload=asset.read_bytes(),
        content_type="application/zip",
    )
    print(f"asset: {uploaded['name']} ({uploaded['size']} bytes)")
    print(f"release url: {release['html_url']}")
    print("draft: yes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
