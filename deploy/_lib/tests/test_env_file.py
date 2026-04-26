"""Run from repo root: python3 -m unittest discover -s deploy/_lib/tests -t ."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))

from deploy._lib import env_file  # noqa: E402


class _TmpFile(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.NamedTemporaryFile(
            mode="w", suffix=".env", delete=False
        )
        self._tmp.close()
        self.path = Path(self._tmp.name)

    def tearDown(self) -> None:
        if self.path.exists():
            self.path.unlink()

    def write(self, content: str) -> None:
        self.path.write_text(content)


class ReadValueTests(_TmpFile):
    def test_returns_value_for_simple_key(self):
        self.write("FOO=bar\nBAZ=qux\n")
        self.assertEqual(env_file.read_value(self.path, "FOO"), "bar")
        self.assertEqual(env_file.read_value(self.path, "BAZ"), "qux")

    def test_returns_none_for_missing_key(self):
        self.write("FOO=bar\n")
        self.assertIsNone(env_file.read_value(self.path, "MISSING"))

    def test_returns_none_for_missing_file(self):
        self.path.unlink()
        self.assertIsNone(env_file.read_value(self.path, "FOO"))

    def test_value_can_contain_equals(self):
        self.write("URL=http://x.example.com/path?a=1&b=2\n")
        self.assertEqual(
            env_file.read_value(self.path, "URL"),
            "http://x.example.com/path?a=1&b=2",
        )

    def test_first_match_wins(self):
        self.write("FOO=first\nFOO=second\n")
        self.assertEqual(env_file.read_value(self.path, "FOO"), "first")

    def test_empty_value(self):
        self.write("EMPTY=\n")
        self.assertEqual(env_file.read_value(self.path, "EMPTY"), "")

    def test_partial_prefix_no_match(self):
        # "FOO_BAR=x" must not be picked up when asking for "FOO".
        self.write("FOO_BAR=x\n")
        self.assertIsNone(env_file.read_value(self.path, "FOO"))


class HasKeyTests(_TmpFile):
    def test_present(self):
        self.write("FOO=bar\n")
        self.assertTrue(env_file.has_key(self.path, "FOO"))

    def test_absent(self):
        self.write("FOO=bar\n")
        self.assertFalse(env_file.has_key(self.path, "BAZ"))

    def test_present_but_empty_value(self):
        self.write("FOO=\n")
        self.assertTrue(env_file.has_key(self.path, "FOO"))


class UpsertValueTests(_TmpFile):
    def test_replaces_existing_key(self):
        self.write("FOO=old\nBAR=keep\n")
        env_file.upsert_value(self.path, "FOO", "new")
        self.assertEqual(self.path.read_text(), "FOO=new\nBAR=keep\n")

    def test_appends_when_absent(self):
        self.write("BAR=keep\n")
        env_file.upsert_value(self.path, "FOO", "new")
        self.assertEqual(self.path.read_text(), "BAR=keep\nFOO=new\n")

    def test_creates_file_if_missing(self):
        self.path.unlink()
        env_file.upsert_value(self.path, "FOO", "bar")
        self.assertEqual(self.path.read_text(), "FOO=bar\n")

    def test_only_replaces_first_matching_line(self):
        self.write("FOO=one\nFOO=two\n")
        env_file.upsert_value(self.path, "FOO", "three")
        self.assertEqual(self.path.read_text(), "FOO=three\nFOO=two\n")

    def test_does_not_match_partial_prefix(self):
        self.write("FOO_BAR=x\n")
        env_file.upsert_value(self.path, "FOO", "y")
        self.assertEqual(self.path.read_text(), "FOO_BAR=x\nFOO=y\n")


class AppendIfSetTests(_TmpFile):
    def test_appends_when_value_set(self):
        self.write("X=1\n")
        appended = env_file.append_if_set(self.path, "Y", "2")
        self.assertTrue(appended)
        self.assertEqual(self.path.read_text(), "X=1\nY=2\n")

    def test_skips_when_value_empty(self):
        self.write("X=1\n")
        self.assertFalse(env_file.append_if_set(self.path, "Y", ""))
        self.assertEqual(self.path.read_text(), "X=1\n")

    def test_skips_when_value_none(self):
        self.write("X=1\n")
        self.assertFalse(env_file.append_if_set(self.path, "Y", None))
        self.assertEqual(self.path.read_text(), "X=1\n")


if __name__ == "__main__":
    unittest.main()
