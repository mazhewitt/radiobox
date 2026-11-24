"""The vm-service-packaging spec is a historical stub that sends a reader to
resolver-packaging (openspec/specs/vm-service-packaging/spec.md).

Docs-only behaviour: the spec text itself is the implementation, so the test
reads it the way a contributor would and checks the redirect is stated.
"""

import pathlib
import re
import unittest

REPO_ROOT = pathlib.Path(__file__).resolve().parents[2]
STUB = REPO_ROOT / "openspec" / "specs" / "vm-service-packaging" / "spec.md"
REPLACEMENT = REPO_ROOT / "openspec" / "specs" / "resolver-packaging" / "spec.md"


def requirement_text(spec: str) -> str:
    """The normative prose of the spec: everything outside scenario blocks."""
    kept = []
    in_scenario = False
    for line in spec.splitlines():
        if line.startswith("#### Scenario:"):
            in_scenario = True
            continue
        if line.startswith("### ") or line.startswith("## "):
            in_scenario = False
        if not in_scenario:
            kept.append(line)
    return "\n".join(kept)


class VmServicePackagingRedirectTest(unittest.TestCase):
    # spec: vm-service-packaging/reader-follows-the-superseded-capability-to-its-replacement
    def test_stub_spec_redirects_reader_to_resolver_packaging(self):
        prose = requirement_text(STUB.read_text(encoding="utf-8"))

        # THEN: the reader is told the capability is superseded (a historical
        # stub kept only for archive lineage) ...
        self.assertRegex(
            prose,
            r"`vm-service-packaging` capability SHALL remain as a historical stub",
        )
        # ... and its replacement is resolver-packaging, which exists.
        self.assertIn("`resolver-packaging`", prose)
        self.assertTrue(REPLACEMENT.is_file(), f"missing {REPLACEMENT}")

        # AND: new packaging requirements go to resolver-packaging, not here.
        self.assertRegex(
            prose,
            re.compile(
                r"New packaging requirements .* MUST be added under "
                r"`resolver-packaging`, not here",
                re.DOTALL,
            ),
        )

        # The stub carries no live requirement besides the lineage one, so
        # nothing in it competes with the redirect.
        requirements = re.findall(r"^### Requirement: (.+)$", prose, re.MULTILINE)
        self.assertEqual(requirements, ["Capability retained only for archive lineage"])


if __name__ == "__main__":
    unittest.main()
