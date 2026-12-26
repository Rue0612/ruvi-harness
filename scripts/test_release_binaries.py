#!/usr/bin/env python3
"""Unit tests for scripts/release-binaries.py."""

from __future__ import annotations

import importlib.util
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest


SCRIPTS_DIR = Path(__file__).resolve().parent
RESOLVER_PATH = SCRIPTS_DIR / "release-binaries.py"

SPEC = importlib.util.spec_from_file_location("release_binaries", RESOLVER_PATH)
assert SPEC is not None and SPEC.loader is not None
release_binaries = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(release_binaries)


class ReleaseBinariesTests(unittest.TestCase):
    def test_real_workspace_binaries(self) -> None:
        self.assertEqual(
            release_binaries.load_workspace_binaries(),
            [
                "collective",
                "ruvi-harness",
                "ruvi-harness-indexer",
                "ruvi-harnessd",
            ],
        )

    def test_cli_default_outputs_sorted_workspace_binaries(self) -> None:
        proc = subprocess.run(
            [sys.executable, str(RESOLVER_PATH)],
            capture_output=True,
            text=True,
            check=True,
        )
        self.assertEqual(
            proc.stdout.splitlines(),
            [
                "collective",
                "ruvi-harness",
                "ruvi-harness-indexer",
                "ruvi-harnessd",
            ],
        )

    def test_filters_strictly_to_workspace_member_bin_targets(self) -> None:
        metadata = {
            "workspace_members": ["pkg-a", "pkg-b"],
            "packages": [
                {
                    "id": "pkg-a",
                    "targets": [
                        {"name": "alpha-lib", "kind": ["lib"]},
                        {"name": "alpha", "kind": ["bin"]},
                        {"name": "alpha-example", "kind": ["example"]},
                        {"name": "alpha-test", "kind": ["test"]},
                        {"name": "alpha-bench", "kind": ["bench"]},
                        {"name": "build-script-build", "kind": ["custom-build"]},
                    ],
                },
                {
                    "id": "pkg-b",
                    "targets": [
                        {"name": "zeta", "kind": ["bin"]},
                        {"name": "alpha", "kind": ["bin"]},
                    ],
                },
                {
                    "id": "external-dep",
                    "targets": [
                        {"name": "external-bin", "kind": ["bin"]},
                    ],
                },
            ],
        }
        self.assertEqual(
            release_binaries.resolve_binaries_from_metadata(metadata),
            ["alpha", "zeta"],
        )

    def test_expected_assets_have_no_duplicates_for_prefix_overlapping_names(self) -> None:
        plugin_assets = release_binaries.load_plugin_release_assets()
        binaries = release_binaries.load_workspace_binaries()
        linux_targets = release_binaries.select_targets(plugin_assets, platform="linux")
        linux_assets = release_binaries.expected_asset_names(
            binaries, plugin_assets, linux_targets
        )
        self.assertEqual(len(linux_assets), len(set(linux_assets)))
        self.assertEqual(len(linux_assets), len(binaries) * len(linux_targets))
        self.assertIn("ruvi-harness-x86_64-linux", linux_assets)
        self.assertIn("ruvi-harness-indexer-x86_64-linux", linux_assets)
        self.assertIn("ruvi-harness-indexer-aarch64-linux", linux_assets)

        all_targets = release_binaries.select_targets(plugin_assets, platform="all")
        all_assets = release_binaries.expected_asset_names(
            binaries, plugin_assets, all_targets
        )
        self.assertEqual(len(all_assets), len(binaries) * len(all_targets))
        self.assertIn("ruvi-harness-indexer-aarch64-macos", all_assets)

    def test_verify_dist_catches_missing_indexer_and_unexpected_files(self) -> None:
        plugin_assets = release_binaries.load_plugin_release_assets()
        binaries = release_binaries.load_workspace_binaries()
        targets = ["aarch64-macos"]
        expected = release_binaries.expected_asset_names(binaries, plugin_assets, targets)

        with tempfile.TemporaryDirectory() as tmp:
            dist = Path(tmp)
            for name in expected:
                (dist / name).write_bytes(b"bin")
            (dist / "SHA256SUMS").write_text("", encoding="utf-8")

            self.assertEqual(
                release_binaries.verify_dist_dir(
                    dist, binaries, plugin_assets, targets, ignore={"SHA256SUMS"}
                ),
                [],
            )

            (dist / "ruvi-harness-indexer-aarch64-macos").unlink()
            errors = release_binaries.verify_dist_dir(
                dist, binaries, plugin_assets, targets, ignore={"SHA256SUMS"}
            )
            self.assertEqual(len(errors), 1)
            self.assertIn("ruvi-harness-indexer-aarch64-macos", errors[0])

            (dist / "ruvi-harness-indexer-aarch64-macos").write_bytes(b"bin")
            (dist / "unexpected-aarch64-macos").write_bytes(b"extra")
            errors = release_binaries.verify_dist_dir(
                dist, binaries, plugin_assets, targets, ignore={"SHA256SUMS"}
            )
            self.assertEqual(len(errors), 1)
            self.assertIn("unexpected-aarch64-macos", errors[0])

    def test_check_parity_flags_overlapping_globs(self) -> None:
        plugin_assets = release_binaries.load_plugin_release_assets()
        binaries = release_binaries.load_workspace_binaries()
        bad_workflow = """
        - run: python3 scripts/release-binaries.py
        - run: sha256sum ruvi-harness-* > SHA256SUMS
        """
        errors = release_binaries.check_parity(binaries, plugin_assets, bad_workflow)
        self.assertTrue(any("ruvi-harness-*" in err for err in errors))


if __name__ == "__main__":
    unittest.main()
