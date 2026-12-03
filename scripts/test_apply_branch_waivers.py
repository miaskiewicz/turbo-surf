#!/usr/bin/env python3
"""Fail-closed tests for reviewed branch-outcome audit annotations."""
import copy
import hashlib
import importlib.util
import tempfile
import unittest
from pathlib import Path

SPEC = importlib.util.spec_from_file_location("waivers", Path(__file__).with_name("apply-branch-waivers.py"))
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class WaiverTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name).resolve()
        self.path = self.root / "guard.rs"
        self.path.write_text("let Some(context) = document.get_creation_context(scope) else {\nreturn false;\n};\n")
        sha = hashlib.sha256(self.path.read_bytes()).hexdigest()
        self.root.joinpath("pin").write_text("reviewed-engine")
        gap = {"line": 1, "column": 5, "endLine": 1, "endColumn": 18,
               "function": "active", "counts": [3, 0]}
        file = {"path": "guard.rs", "sha256": sha, "changedBranches": {"total": 2, "covered": 1},
                "changedGaps": [gap], "changedFunctionBranches": {"total": 2, "covered": 1},
                "changedFunctionGaps": [copy.deepcopy(gap)]}
        self.audit = {"results": [file], "measurementConfiguration": {"engine": "reviewed"}}
        self.ledger = {"schemaVersion": 1, "entries": [{"id": "one-outcome", "path": "guard.rs",
            "sourceSha256": sha, "configuration": {"engine": "reviewed"}, "span": [1, 5, 1, 18], "function": "active", "outcomeIndex": 1,
            "condition": self.path.read_text().splitlines()[0], "proof": "reviewed.md",
            "dependencies": [{"path": "pin", "sha256": MODULE.digest(self.root / "pin")}]}]}

    def apply(self):
        return MODULE.annotate(self.audit, self.ledger, self.root)

    def test_keeps_raw_counts_and_reports_waived_separately(self):
        before = copy.deepcopy(self.audit)
        result = self.apply()
        self.assertEqual(self.audit, before)
        self.assertEqual(result["results"], before["results"])
        self.assertEqual(result["reviewedUnreachableOutcomes"]["scopes"]["changedBranches"],
                         {"covered": 1, "waived": 1, "total": 2, "eligible": 1, "uncoveredEligible": 0})

    def test_adds_true_predicate_outcome_without_losing_existing_waiver(self):
        path = self.root / "matrix.rs"
        path.write_bytes(self.path.read_bytes())
        file = copy.deepcopy(self.audit["results"][0])
        file["path"] = path.name
        for key in ("changedGaps", "changedFunctionGaps"):
            file[key][0]["counts"] = [0, 96]
        self.audit["results"].append(file)
        entry = copy.deepcopy(self.ledger["entries"][0])
        entry.update(id="matrix-outcome", path=path.name, outcomeIndex=0)
        self.ledger["entries"].append(entry)
        result = self.apply()
        self.assertEqual(result["results"], self.audit["results"])
        reviewed = result["reviewedUnreachableOutcomes"]
        self.assertEqual([outcome["id"] for outcome in reviewed["outcomes"]],
                         ["one-outcome", "matrix-outcome"])
        self.assertEqual(reviewed["scopes"]["changedBranches"],
                         {"covered": 2, "waived": 2, "total": 4, "eligible": 2, "uncoveredEligible": 0})

    def test_newly_reachable_outcome_requires_new_review(self):
        self.audit["results"][0]["changedGaps"][0]["counts"] = [3, 1]
        with self.assertRaisesRegex(ValueError, "reachable"):
            self.apply()

    def test_unexecuted_sibling_cannot_be_waived(self):
        self.audit["results"][0]["changedGaps"][0]["counts"] = [0, 0]
        with self.assertRaisesRegex(ValueError, "unexecuted"):
            self.apply()

    def test_changed_source_or_dependency_fails_closed(self):
        for path in [self.path, self.root / "pin"]:
            with self.subTest(path=path):
                old = path.read_bytes()
                path.write_bytes(old + b"\n")
                with self.assertRaisesRegex(ValueError, "changed"):
                    self.apply()
                path.write_bytes(old)

    def test_wrong_report_hash_function_or_span_fails_closed(self):
        for mutate in [lambda f: f.update(sha256="wrong"),
                       lambda f: f["changedGaps"][0].update(function="other"),
                       lambda f: f["changedGaps"][0].update(column=6)]:
            old = copy.deepcopy(self.audit)
            mutate(self.audit["results"][0])
            with self.assertRaises(ValueError):
                self.apply()
            self.audit = old

    def test_duplicate_or_multi_outcome_exclusion_fails_closed(self):
        self.ledger["entries"].append(copy.deepcopy(self.ledger["entries"][0]))
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.apply()
        self.ledger["entries"].pop()
        self.ledger["entries"][0]["outcomeIndex"] = 2
        with self.assertRaisesRegex(ValueError, "one outcome"):
            self.apply()

    def test_unknown_or_different_engine_configuration_fails_closed(self):
        for configuration in [{}, {"engine": "other"}]:
            self.audit["measurementConfiguration"] = configuration
            with self.assertRaisesRegex(ValueError, "configuration"):
                self.apply()

    def test_dependency_cannot_leave_source_root(self):
        self.ledger["entries"][0]["dependencies"][0]["path"] = "../outside"
        with self.assertRaisesRegex(ValueError, "leaves repository"):
            self.apply()


if __name__ == "__main__":
    unittest.main()
