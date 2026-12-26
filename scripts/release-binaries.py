#!/usr/bin/env python3
"""Shared workspace release binary resolver and parity verifier for ruvi-harness.

Reads `cargo metadata --no-deps --format-version 1` to discover every workspace
member binary target (strictly targets whose `kind` includes `"bin"`, excluding
examples, tests, benches, and libraries) so CI, local checks, and GitHub
Releases stay in lockstep.
"""

from __future__ import annotations

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tomllib
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent
DEFAULT_PLUGIN_MANIFEST = REPO_ROOT / "ruvi-plugin.toml"
DEFAULT_RELEASE_WORKFLOW = REPO_ROOT / ".github" / "workflows" / "release.yml"
OVERLAPPING_GLOB_RE = re.compile(r"(?:dist/)?ruvi-harness-\*")


def resolve_binaries_from_metadata(metadata: dict[str, Any]) -> list[str]:
    """Return sorted unique binary target names for workspace members."""
    member_ids = set(metadata.get("workspace_members", []))
    binaries = {
        target["name"]
        for pkg in metadata.get("packages", [])
        if pkg.get("id") in member_ids
        for target in pkg.get("targets", [])
        if "bin" in target.get("kind", [])
    }
    return sorted(binaries)


def load_workspace_binaries(repo_root: Path = REPO_ROOT) -> list[str]:
    """Run `cargo metadata --no-deps --format-version 1` and resolve binaries."""
    proc = subprocess.run(
        ["cargo", "metadata", "--no-deps", "--format-version", "1"],
        cwd=repo_root,
        capture_output=True,
        text=True,
        check=False,
    )
    if proc.returncode != 0:
        detail = proc.stderr.strip() or proc.stdout.strip()
        raise RuntimeError(f"cargo metadata failed (exit {proc.returncode}): {detail}")

    metadata = json.loads(proc.stdout)
    binaries = resolve_binaries_from_metadata(metadata)
    if not binaries:
        raise RuntimeError("cargo metadata returned no workspace binary targets")
    return binaries


def load_plugin_release_assets(
    manifest_path: Path = DEFAULT_PLUGIN_MANIFEST,
) -> dict[str, str]:
    """Load `[release.assets]` from `ruvi-plugin.toml`."""
    with manifest_path.open("rb") as f:
        data = tomllib.load(f)
    assets = data.get("release", {}).get("assets")
    if not isinstance(assets, dict) or not assets:
        raise RuntimeError(f"{manifest_path} [release.assets] is missing or empty")
    return {str(target): str(name) for target, name in assets.items()}


def select_targets(
    plugin_assets: dict[str, str],
    *,
    platform: str | None = None,
    targets: list[str] | None = None,
) -> list[str]:
    """Select target triples from `ruvi-plugin.toml` by platform or explicit name."""
    if targets:
        missing = [t for t in targets if t not in plugin_assets]
        if missing:
            raise RuntimeError(
                "ruvi-plugin.toml [release.assets] does not list: "
                + ", ".join(missing)
            )
        return sorted(set(targets))

    if platform == "linux":
        selected = sorted(t for t in plugin_assets if t.endswith("-linux"))
        if not selected:
            raise RuntimeError("ruvi-plugin.toml [release.assets] lists no Linux targets")
        return selected

    if platform == "macos":
        selected = sorted(t for t in plugin_assets if t.endswith("-macos"))
        if not selected:
            raise RuntimeError("ruvi-plugin.toml [release.assets] lists no macOS targets")
        return selected

    if platform == "all":
        return sorted(plugin_assets)

    raise RuntimeError("either --platform or --target must be specified")


def expected_asset_names(
    binaries: list[str],
    plugin_assets: dict[str, str],
    selected_targets: list[str],
) -> list[str]:
    """Return sorted unique asset filenames for the given binaries and targets."""
    names: set[str] = set()
    for target in selected_targets:
        names.add(plugin_assets[target])
        for binary in binaries:
            names.add(f"{binary}-{target}")
    return sorted(names)


def verify_dist_dir(
    dist_dir: Path,
    binaries: list[str],
    plugin_assets: dict[str, str],
    selected_targets: list[str],
    *,
    ignore: set[str] | None = None,
) -> list[str]:
    """Return a list of verification error messages (empty on success)."""
    ignored = ignore or set()
    expected = set(expected_asset_names(binaries, plugin_assets, selected_targets))
    if not dist_dir.is_dir():
        return [f"dist directory does not exist: {dist_dir}"]

    built = {name for name in os.listdir(dist_dir) if name not in ignored}
    errors: list[str] = []
    for name in sorted(expected - built):
        errors.append(f"expected release asset {name} was not built")
    for name in sorted(built - expected):
        errors.append(
            f"{name} was built but is not expected from Cargo metadata and ruvi-plugin.toml"
        )
    return errors


def check_parity(
    binaries: list[str],
    plugin_assets: dict[str, str],
    workflow_text: str,
) -> list[str]:
    """Verify release binary parity between Cargo metadata, ruvi-plugin.toml, and release.yml."""
    errors: list[str] = []
    if not binaries:
        errors.append("no workspace binary targets resolved from cargo metadata")
        return errors

    binary_set = set(binaries)
    linux_targets = [t for t in plugin_assets if t.endswith("-linux")]
    if not linux_targets:
        errors.append("ruvi-plugin.toml [release.assets] lists no Linux targets")

    for target, asset_name in sorted(plugin_assets.items()):
        suffix = f"-{target}"
        if not asset_name.endswith(suffix):
            errors.append(
                f"ruvi-plugin.toml [release.assets].{target} ({asset_name}) "
                f"does not end with {suffix}"
            )
            continue
        primary_bin = asset_name[: -len(suffix)]
        if primary_bin not in binary_set:
            errors.append(
                f"ruvi-plugin.toml [release.assets].{target} references "
                f"unknown workspace binary '{primary_bin}'"
            )

    if "scripts/release-binaries.py" not in workflow_text:
        errors.append(
            ".github/workflows/release.yml does not invoke scripts/release-binaries.py"
        )

    for line_no, line in enumerate(workflow_text.splitlines(), start=1):
        if OVERLAPPING_GLOB_RE.search(line):
            errors.append(
                f".github/workflows/release.yml:{line_no} uses overlapping "
                f"ruvi-harness-* glob: {line.strip()}"
            )

    return errors


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        description="Resolve workspace release binaries from Cargo metadata."
    )
    subparsers = parser.add_subparsers(dest="command")

    subparsers.add_parser(
        "list", help="Print sorted workspace member binary target names (default)."
    )

    assets_cmd = subparsers.add_parser(
        "assets",
        help="Print sorted explicit <binary>-<target> asset names for selected targets.",
    )
    assets_group = assets_cmd.add_mutually_exclusive_group(required=True)
    assets_group.add_argument(
        "--platform",
        choices=["linux", "macos", "all"],
        help="Select targets from ruvi-plugin.toml by platform.",
    )
    assets_group.add_argument(
        "--target",
        action="append",
        dest="targets",
        help="Explicit target triple (repeatable).",
    )
    assets_cmd.add_argument(
        "--prefix",
        default="",
        help="Optional path prefix to prepend to each asset filename (e.g. 'dist/').",
    )

    verify_cmd = subparsers.add_parser(
        "verify-dist",
        help="Verify staged files in a dist directory match Cargo metadata and ruvi-plugin.toml.",
    )
    verify_cmd.add_argument("--dir", required=True, type=Path, help="Staged dist directory.")
    verify_group = verify_cmd.add_mutually_exclusive_group(required=True)
    verify_group.add_argument(
        "--platform",
        choices=["linux", "macos", "all"],
        help="Select targets from ruvi-plugin.toml by platform.",
    )
    verify_group.add_argument(
        "--target",
        action="append",
        dest="targets",
        help="Explicit target triple (repeatable).",
    )
    verify_cmd.add_argument(
        "--ignore",
        action="append",
        default=[],
        help="Filename in dist to ignore (e.g. SHA256SUMS).",
    )

    subparsers.add_parser(
        "check-parity",
        help="Validate Cargo metadata, ruvi-plugin.toml, and release.yml parity.",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    command = args.command or "list"

    try:
        binaries = load_workspace_binaries()
        if command == "list":
            for binary in binaries:
                print(binary)
            return 0

        plugin_assets = load_plugin_release_assets()

        if command == "assets":
            selected = select_targets(
                plugin_assets, platform=args.platform, targets=args.targets
            )
            for asset in expected_asset_names(binaries, plugin_assets, selected):
                print(f"{args.prefix}{asset}")
            return 0

        if command == "verify-dist":
            selected = select_targets(
                plugin_assets, platform=args.platform, targets=args.targets
            )
            errors = verify_dist_dir(
                args.dir,
                binaries,
                plugin_assets,
                selected,
                ignore=set(args.ignore),
            )
            for err in errors:
                print(f"::error::{err}", file=sys.stderr)
            return 1 if errors else 0

        if command == "check-parity":
            workflow_text = DEFAULT_RELEASE_WORKFLOW.read_text(encoding="utf-8")
            errors = check_parity(binaries, plugin_assets, workflow_text)
            for err in errors:
                print(f"::error::{err}", file=sys.stderr)
            return 1 if errors else 0

        parser.error(f"unknown command: {command}")
        return 2
    except RuntimeError as exc:
        print(f"::error::{exc}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
