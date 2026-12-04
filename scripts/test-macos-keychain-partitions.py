"""Offline regression checks for the metadata parser and interactive quoting."""
import importlib.util
from pathlib import Path
import unittest

spec = importlib.util.spec_from_file_location(
    "partitions", Path(__file__).with_name("macos-keychain-partitions.py"))
partitions = importlib.util.module_from_spec(spec)
spec.loader.exec_module(partitions)

OLD = "cdhash:" + "a" * 40
NEW = "cdhash:" + "b" * 40


def record(account, ids, service="app.nicedb.desktop", kind="genp"):
    return (f'keychain: "/example/login.keychain-db"\n'
            f'class: "{kind}"\nattributes:\n'
            f'    "acct"<blob>={account}\n'
            f'    "svce"<blob>="{service}"\n'
            'access: 3 entries\n'
            '    entry 0:\n'
            '        authorizations (1): decrypt\n'
            '        description: unrelated\n'
            '    entry 1:\n'
            '        authorizations (1): partition_id\n'
            '        require-password: no\n'
            f'        description: {ids}\n')


class ParserTests(unittest.TestCase):
    def test_exact_service_and_per_item_partitions(self):
        dump = (record('"first"', OLD)
                + record('"second"', OLD + ", " + NEW)
                + record('"other"', "apple:", "other.app"))
        self.assertEqual(partitions.parse_dump(dump), {
            "first": (OLD,), "second": (OLD, NEW)})

    def test_hex_account(self):
        self.assertEqual(partitions.parse_dump(record(
            '0x616263 "abc"', OLD)), {"abc": (OLD,)})

    def test_duplicate_account(self):
        with self.assertRaises(ValueError):
            partitions.parse_dump(record('"same"', OLD) + record('"same"', NEW))

    def test_unsupported_partitions(self):
        with self.assertRaises(ValueError):
            partitions.parse_dump(record('"one"', "unknown"))

    def test_wrong_class(self):
        with self.assertRaises(ValueError):
            partitions.parse_dump(record('"one"', OLD, kind="inet"))

    def test_missing_partition(self):
        with self.assertRaises(ValueError):
            partitions.parse_dump(record('"one"', OLD).replace("partition_id", "other"))

    def test_quote(self):
        self.assertEqual(partitions.quote('abc "x" \\ y'), '"abc \\"x\\" \\\\ y"')
        with self.assertRaises(ValueError):
            partitions.quote("line\nbreak")


if __name__ == "__main__":
    unittest.main()
