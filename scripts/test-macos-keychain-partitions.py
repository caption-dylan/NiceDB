"""Offline regression checks for scoped metadata decoding and quoting."""
import importlib.util
import json
from pathlib import Path
import plistlib
import subprocess
import unittest
from unittest.mock import patch

spec = importlib.util.spec_from_file_location(
    "partitions", Path(__file__).with_name("macos-keychain-partitions.py"))
partitions = importlib.util.module_from_spec(spec)
spec.loader.exec_module(partitions)

OLD = "cdhash:" + "a" * 40
NEW = "cdhash:" + "b" * 40


def encoded(ids, fmt=plistlib.FMT_XML):
    return plistlib.dumps({"Partitions": ids}, fmt=fmt).hex()


class SnapshotTests(unittest.TestCase):
    def test_per_item_partitions(self):
        raw = json.dumps({"first": encoded([OLD]), "second": encoded([OLD, NEW])})
        self.assertEqual(partitions.decode_snapshot(raw), {
            "first": (OLD,), "second": (OLD, NEW)})

    def test_binary_plist(self):
        self.assertEqual(partitions.decode_snapshot(json.dumps({
            "abc": encoded([OLD], plistlib.FMT_BINARY)})), {"abc": (OLD,)})

    def test_empty(self):
        self.assertEqual(partitions.decode_snapshot("{}"), {})

    def test_unsupported_partition(self):
        with self.assertRaises(ValueError):
            partitions.decode_snapshot(json.dumps({"one": encoded(["unknown"])}))

    def test_bad_encoding(self):
        with self.assertRaises(ValueError):
            partitions.decode_snapshot(json.dumps({"one": "not a plist"}))

    def test_bad_structure(self):
        with self.assertRaises(ValueError):
            partitions.decode_snapshot(json.dumps({
                "one": plistlib.dumps({"unexpected": [OLD]}).hex()}))

    def test_timeout_diagnostic(self):
        with patch.object(partitions.subprocess, "run", side_effect=subprocess.TimeoutExpired("helper", 120)):
            with self.assertRaisesRegex(ValueError, "metadata scan timed out"):
                partitions.snapshot("/helper", "/app")

    def test_quote(self):
        self.assertEqual(partitions.quote('abc "x" \\ y'), '"abc \\"x\\" \\\\ y"')
        with self.assertRaises(ValueError):
            partitions.quote("line\nbreak")


class UnlockTests(unittest.TestCase):
    def test_unlocked_needs_no_password(self):
        with patch.object(partitions.subprocess, "run", return_value=subprocess.CompletedProcess([], 0)), \
                patch.object(partitions, "read_password") as read:
            self.assertIsNone(partitions.prepare_keychain("/helper", "/app", "--apply"))
            read.assert_not_called()

    def test_locked_preview_is_read_only(self):
        with patch.object(partitions.subprocess, "run", return_value=subprocess.CompletedProcess([], 4)) as run, \
                patch.object(partitions, "read_password") as read:
            with self.assertRaisesRegex(ValueError, "locked"):
                partitions.prepare_keychain("/helper", "/app", "--dry-run")
            read.assert_not_called()
            self.assertEqual(run.call_count, 1)

    def test_locked_apply_reuses_password(self):
        with patch.object(partitions.subprocess, "run", side_effect=[
                subprocess.CompletedProcess([], 4), subprocess.CompletedProcess([], 0)]) as run, \
                patch.object(partitions, "read_password", return_value="test-only") as read:
            self.assertEqual(partitions.prepare_keychain("/helper", "/app", "--apply"), "test-only")
            read.assert_called_once()
            self.assertEqual(run.call_args.args[0], ["/helper", "--unlock", "/app"])
            self.assertEqual(run.call_args.kwargs["input"], b"test-only")

    def test_status_failure_is_not_treated_as_locked(self):
        with patch.object(partitions.subprocess, "run", return_value=subprocess.CompletedProcess([], 1)), \
                patch.object(partitions, "read_password") as read:
            with self.assertRaisesRegex(ValueError, "status query failed"):
                partitions.prepare_keychain("/helper", "/app", "--apply")
            read.assert_not_called()


if __name__ == "__main__":
    unittest.main()
