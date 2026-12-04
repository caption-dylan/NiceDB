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


if __name__ == "__main__":
    unittest.main()
