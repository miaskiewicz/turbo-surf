"""Pure fixture/validator tests. Never opens a socket, browser, or MCP."""
import base64
import hashlib
import importlib.util
import json
import re
from pathlib import Path
import subprocess
import types
import unittest
from fixture_server import MATRIX, Run

ROOT = Path(__file__).parent
SPEC = importlib.util.spec_from_file_location("module_policy_acceptance", ROOT / "module-policy-stdio.py")
ACCEPT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ACCEPT)


def run(name):
    corpus = types.SimpleNamespace(main="http://127.0.0.1:10001", other="http://127.0.0.1:10002")
    return Run(corpus, next(case for case in MATRIX if case["name"] == name), "unit-only")


class SnapshotRpc:
    def __init__(self, response):
        self.response = response
        self.requests = []
        self.parsed_calls = []

    def request(self, method, params):
        self.requests.append((method, params))
        if isinstance(self.response, Exception):
            raise self.response
        return self.response

    def call(self, name, args):
        if name == "html":
            raise AssertionError("Raw HTML was passed through the JSON parser")
        self.parsed_calls.append((name, args))
        return {"parsedTool": name}


class SnapshotTest(unittest.TestCase):
    def test_raw_html_success_keeps_exact_non_json_text(self):
        text = ' \n<!DOCTYPE html><html><body>{"not":"RPC JSON"}</body></html>\n '
        rpc = SnapshotRpc({"content": [{"type": "text", "text": text}]})
        self.assertEqual(ACCEPT.html_snapshot(rpc, "selected"), text)
        self.assertEqual(rpc.requests, [("tools/call", {"name": "html", "arguments": {"session_name": "selected"}})])
        self.assertEqual(rpc.parsed_calls, [])

    def test_snapshot_leaves_other_tools_on_parsed_json_path(self):
        text = "<!DOCTYPE html><title>Kept</title>"
        rpc = SnapshotRpc({"isError": False, "content": [{"type": "text", "text": text}]})
        value = ACCEPT.snapshot(rpc, "owner")
        self.assertEqual(value["html"], text)
        self.assertEqual(set(value), {"html", "get_cookies", "requests", "stealth_status"})
        self.assertEqual(rpc.parsed_calls, [(name, {"session_name": "owner"}) for name in ("get_cookies", "requests", "stealth_status")])
        self.assertEqual(value["get_cookies"], {"parsedTool": "get_cookies"})

    def test_html_error_and_invalid_content_never_become_snapshots(self):
        good = {"type": "text", "text": "<html>Kept</html>"}
        cases = [None, [], {}, {"isError": True, "content": [good]},
                 {"isError": "false", "content": [good]}, {"isError": None, "content": [good]},
                 {"content": good}, {"content": []}, {"content": [good, good]},
                 {"content": [None]}, {"content": [{"type": "image", "text": "x"}]},
                 {"content": [{"text": "x"}]}, {"content": [{"type": "text"}]},
                 {"content": [{"type": "text", "text": 1}]},
                 {"content": [{"type": "text", "text": ""}]},
                 {"content": [{"type": "text", "text": " \n\t"}]}]
        for response in cases:
            with self.subTest(response=response), self.assertRaises(AssertionError):
                ACCEPT.html_snapshot(SnapshotRpc(response), "owner")

    def test_html_transport_error_is_preserved(self):
        with self.assertRaisesRegex(RuntimeError, "actual transport failure"):
            ACCEPT.html_snapshot(SnapshotRpc(RuntimeError("actual transport failure")), "owner")


class NoscriptBoundaryTest(unittest.TestCase):
    def test_original_html_and_other_prior_cases_stay_exact(self):
        current = run("original-once")
        current.id, current.nonce = "frozen-original", "frozen-nonce"
        current.main, current.other = "http://127.0.0.1:10001/r/frozen-original", "http://127.0.0.1:10002/r/frozen-original"
        self.assertEqual(hashlib.sha256(json.dumps(current.document(), sort_keys=True).encode()).hexdigest(), "9f1614f9657d553ee9d7b1d5253b0936294f68436319c294e4c39caf59b824bb")
        self.assertEqual(len(MATRIX), 35)
        unchanged = [case for case in MATRIX if case["name"] not in ("original-once", "original-template-once", "noscript-dynamic")]
        self.assertEqual(hashlib.sha256(json.dumps(unchanged, sort_keys=True).encode()).hexdigest(), "2999e3df48aa5b8cf7a03b49a3f6a9c91a2a4d861112f04ed39a2b6e9818ba18")
        self.assertEqual(current.case["run"], ["inline"])
        self.assertEqual(current.case["forbid"], ["blocked"])

    def test_new_positive_sources_keep_template_inert_and_live_noscript_dynamic(self):
        template = run("original-template-once")
        self.assertIn("<template><script", template.document()[3])
        self.assertNotIn("<noscript", template.document()[3])
        dynamic = run("noscript-dynamic")
        body = dynamic.document()[3]
        self.assertNotIn("<noscript", body)
        self.assertIn("document.createElement('noscript')", body)
        self.assertIn("document.body.appendChild(n)", body)
        self.assertIn("document.createElement('script')", body)
        self.assertIn("n.appendChild(s)", body)
        self.assertEqual(dynamic.case["run"], ["inline", "dynamicNoscript"])
        for source in re.findall(r"<script[^>]*>(.*?)</script>", body, re.S):
            checked = subprocess.run(["node", "--check", "--input-type=commonjs"], input=source, text=True, capture_output=True, timeout=3)
            self.assertEqual(checked.returncode, 0, checked.stderr)

    def test_only_exact_capability_tool_error_is_accepted(self):
        case = run("original-once").case
        good = {"isError": True, "content": [{"type": "text", "text": ACCEPT.NOSCRIPT_UNAVAILABLE}]}
        self.assertEqual(ACCEPT.validate_native_unavailable(good, case)["unavailable"], ACCEPT.NOSCRIPT_UNAVAILABLE)
        invalid = [{}, {"isError": False, "content": good["content"]},
                   {"isError": True, "content": [{"type": "text", "text": "deadline elapsed"}]},
                   {"isError": True, "content": [{"type": "text", "text": ACCEPT.NOSCRIPT_UNAVAILABLE + "."}]},
                   {"isError": True, "content": [{"type": "image", "text": ACCEPT.NOSCRIPT_UNAVAILABLE}]},
                   {"isError": True, "content": good["content"] * 2}]
        for result in invalid:
            with self.subTest(result=result), self.assertRaises(AssertionError):
                ACCEPT.validate_native_unavailable(result, case)
        with self.assertRaisesRegex(AssertionError, "Unexpected native unavailable waiver"):
            ACCEPT.validate_native_unavailable(good, run("module-graph").case)

    def test_native_unavailable_forbids_all_execution_and_source_io(self):
        item = run("original-once")
        item.records.append({"method": "GET", "url": item.main + "/nav/page.html"})
        ACCEPT.validate_wire(item, True)
        item.beacons.append({"marker": "inline", "count": 1})
        with self.assertRaisesRegex(AssertionError, "execution count"):
            ACCEPT.validate_wire(item, True)
        item.beacons.clear()
        item.records.append({"method": "GET", "url": item.main + "/external.js"})
        with self.assertRaisesRegex(AssertionError, "source/script IO"):
            ACCEPT.validate_wire(item, True)

    def test_boundary_cannot_be_a_successful_empty_or_partial_report(self):
        case = run("original-once").case
        for report in ({}, {"partial": True, "unsupported": [ACCEPT.NOSCRIPT_UNAVAILABLE]}):
            with self.assertRaisesRegex(AssertionError, "cannot return a successful native report"):
                ACCEPT.validate_report(report, case)


class WarmupTest(unittest.TestCase):
    def test_setup_fixture_is_empty_and_not_a_feature_case(self):
        corpus = types.SimpleNamespace(main="http://127.0.0.1:10001", other="http://127.0.0.1:10002")
        item = Run(corpus, {"name": "setup-warmup", "run": [], "forbid": []}, "unit-only")
        self.assertNotIn("<script", item.document()[3])
        self.assertNotIn("setup-warmup", [case["name"] for case in MATRIX])
        self.assertEqual(item.required_requests, [])

    def test_setup_rejects_source_or_execution_evidence(self):
        corpus = types.SimpleNamespace(main="http://127.0.0.1:10001", other="http://127.0.0.1:10002")
        item = Run(corpus, {"name": "setup-warmup", "run": [], "forbid": []}, "unit-only")
        item.records.append({"method": "GET", "url": item.main + "/nav/page.html"})
        report = {"execution": "native-document", "context": {"execution": "native-document"},
                  "completeScriptExecutionVerified": False, "partial": False, "errors": [], "unsupported": [],
                  "reads": {"records": [], "sources": [], "unattributedReads": 0}, "sources": [],
                  "budget": {"decoded_source_bytes": 0, "network_charged_bytes": 0, "network_reserved_bytes": 0, "fatal_reason": None}}
        self.assertEqual(ACCEPT.validate_warmup(report, item)["configuredDeadlineMs"], 20000)
        source = {"id": "extra", "kind": "classic", "identity_sha256": "a" * 64, "script_id": None}
        report["sources"] = [source]
        with self.assertRaisesRegex(AssertionError, "source ledger"):
            ACCEPT.validate_warmup(report, item)
        report["sources"] = []
        item.beacons.append({"marker": "unexpected"})
        with self.assertRaisesRegex(AssertionError, "execution count"):
            ACCEPT.validate_warmup(report, item)


class TlaErrorTest(unittest.TestCase):
    def test_exact_native_unresolved_tla_keeps_existing_deadline_outcome(self):
        item = run("tla-pending")
        ACCEPT.validate_native_error("Top-level await promise never resolved\n    at " + item.main + "/entry.mjs:3:1", item)
        ACCEPT.validate_native_error("Top-level await promise never resolved\n    at " + item.main + "/entry.mjs:79:4", item)
        ACCEPT.validate_native_error("deadline exceeded", item)

    def test_tla_exception_cannot_waive_wrong_case_source_or_unrelated_error(self):
        item = run("tla-pending")
        other = run("module-error")
        for message, selected in (("Top-level await promise never resolved\n    at " + other.main + "/entry.mjs:3:1", other),
                                  ("Top-level await promise never resolved", item),
                                  ("Top-level await promise never resolved\n    at https://unowned.invalid/entry.mjs:3:1", item),
                                  ("Top-level await promise never resolved\n    at " + item.main + "/other.mjs:3:1", item),
                                  ("Top-level await promise resolved\n    at " + item.main + "/entry.mjs:3:1", item),
                                  ("Top-level await promise never resolved\n    at " + item.main + "/entry.mjs:0:1", item),
                                  ("Top-level await promise never resolved\n    at " + item.main + "/entry.mjs:3:1\n    at extra", item),
                                  ("unrelated crash", item)):
            with self.subTest(message=message), self.assertRaises(AssertionError):
                ACCEPT.validate_native_error(message, selected)

    def test_tla_after_beacon_still_fails_wire_proof(self):
        item = run("tla-pending")
        item.records.append({"method": "GET", "url": item.main + "/nav/page.html"})
        item.beacons.append({"marker": "tlaBefore"})
        ACCEPT.validate_wire(item, True)
        item.beacons.append({"marker": "tlaAfter"})
        with self.assertRaisesRegex(AssertionError, "execution count"):
            ACCEPT.validate_wire(item, True)


class BodyLimitErrorTest(unittest.TestCase):
    def test_exact_native_body_limit_keeps_oversized_source_inert(self):
        item = run("quota-source-bytes")
        ACCEPT.validate_native_error("BodyTooLarge: body exceeds maxBytes (> 1048576)", item)
        item.records.append({"method": "GET", "url": item.main + "/nav/page.html"})
        ACCEPT.validate_wire(item, True)
        item.beacons.append({"marker": "entry"})
        with self.assertRaisesRegex(AssertionError, "Oversized source actually executed"):
            ACCEPT.validate_wire(item, True)

    def test_body_limit_cannot_waive_wrong_case_size_or_other_error(self):
        item = run("quota-source-bytes")
        cases = [("BodyTooLarge: body exceeds maxBytes (> 1048576)", run("quota-source-count")),
                 ("BodyTooLarge: body exceeds maxBytes (> 1048576)", run("module-error")),
                 ("BodyTooLarge: body exceeds maxBytes (> 1048575)", item),
                 ("BodyTooLarge: body exceeds maxBytes (> 2097152)", item),
                 ("BodyTooLarge: body exceeds maxBytes (> 1048576) extra", item),
                 ("BodyTooLarge: unknown error", item)]
        for message, selected in cases:
            with self.subTest(message=message, case=selected.case["name"]), self.assertRaises(AssertionError):
                ACCEPT.validate_native_error(message, selected)


class FixtureTest(unittest.TestCase):
    def test_case_ids_and_server_nonces_do_not_alias(self):
        first, second = run("module-graph"), run("module-graph")
        self.assertNotEqual(first.id, second.id)
        self.assertNotEqual(first.nonce, second.nonce)
        self.assertEqual(len({case["name"] for case in MATRIX}), len(MATRIX))

    def test_each_html_fixture_is_owned_and_initial_document_stays_plain(self):
        for case in MATRIX:
            item = run(case["name"])
            status, _headers, mime, body = item.document()
            self.assertEqual((status, mime), (200, "text/html"))
            self.assertIn("Caller unchanged", body)
            self.assertIn(item.id, item.public()["url"])
            self.assertEqual(item.state()["records"], [])

    def test_exact_hash_and_sri_bytes_match_the_served_source(self):
        hashed = run("csp-hash")
        _status, headers, _mime, body = hashed.document()
        inline = re.search(r"<script>(.*?)</script>", body, re.S).group(1)
        actual = base64.b64encode(hashlib.sha256(inline.encode()).digest()).decode()
        self.assertIn("'sha256-" + actual + "'", dict(headers)["Content-Security-Policy"])
        for name, valid in (("sri-allow", True), ("sri-deny", False)):
            item = run(name)
            document = item.document()[3]
            integrity = re.search(r'integrity="([^"]+)"', document).group(1)
            served = item.route("main", "/entry.mjs")[3]
            expected = "sha256-" + base64.b64encode(hashlib.sha256(served.encode()).digest()).decode()
            self.assertEqual(integrity == expected, valid)

    def test_base_paths_keep_first_empty_and_nohref_distinct(self):
        expected = {"base-empty-first": "/nav/read.js", "base-nohref-first": "/assets/read.js",
                    "base-relative": "/assets/read.js", "base-multiple": "/assets/read.js", "base-dynamic": "/changed/read.js"}
        for name, suffix in expected.items():
            item = run(name)
            public = item.public()
            self.assertEqual(public["requiredRequests"], [item.main + suffix])
            source = item.route("main", suffix)[3]
            self.assertIn(item.main + suffix, source)

    def test_module_cors_mime_redirect_and_quota_are_real_distinct_responses(self):
        allow = run("cors-allow")
        self.assertEqual(dict(allow.route("other", "/entry.mjs")[1])["Access-Control-Allow-Origin"], allow.corpus.main)
        self.assertNotIn("Access-Control-Allow-Origin", dict(run("cors-deny").route("other", "/entry.mjs")[1]))
        self.assertEqual(run("module-mime-deny").route("main", "/entry.mjs")[2], "text/plain")
        self.assertEqual(run("module-error").route("main", "/entry.mjs")[0], 404)
        self.assertGreater(len(run("quota-source-bytes").route("main", "/entry.mjs")[3]), 1024 * 1024)
        redirect = run("module-redirect")
        self.assertEqual(dict(redirect.route("main", "/entry-redirect.mjs")[1])["Location"], redirect.main + "/final/entry.mjs")

    def test_owned_sources_have_valid_real_ecmascript_syntax(self):
        for name, path in (("module-graph", "/entry.mjs"), ("module-graph", "/cycle-a.mjs"),
                           ("module-graph", "/cycle-b.mjs"), ("module-graph", "/dynamic.mjs"),
                           ("tla-pending", "/entry.mjs"), ("quota-source-bytes", "/entry.mjs"),
                           ("sourceurl-spoof", "/entry.mjs")):
            body = run(name).route("main", path)[3]
            result = subprocess.run(["node", "--check", "--input-type=module"], input=body,
                                    capture_output=True, text=True, timeout=3)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_beacons_are_absolute_even_for_malformed_base(self):
        item = run("base-invalid")
        source = item.route("main", "/nav/read.js")[3]
        self.assertIn('void fetch("' + item.main + '/beacon"', source)
        self.assertIn('<script src="read.js">', item.document()[3])
        positive = run("base-invalid-absolute")
        self.assertIn('<script src="' + positive.main + '/nav/read.js">', positive.document()[3])

    def test_malformed_base_cannot_pass_as_empty_successful_inventory(self):
        report = {"execution": "native-document", "context": {"execution": "native-document"},
                  "completeScriptExecutionVerified": False, "partial": True,
                  "errors": [], "unsupported": ["module completion unverified"],
                  "reads": {"records": [], "sources": [], "unattributedReads": 0}, "sources": [],
                  "budget": {"decoded_source_bytes": 0, "network_charged_bytes": 0, "network_reserved_bytes": 0, "fatal_reason": None}}
        case = run("base-invalid").case
        with self.assertRaisesRegex(AssertionError, "empty successful inventory"):
            ACCEPT.validate_report(report, case)
        report["unsupported"] = ["malformed effective base URL prevents relative source admission"]
        self.assertTrue(ACCEPT.validate_report(report, case)["partial"])

    def test_wire_negative_does_not_accept_a_blocked_execution(self):
        item = run("csp-none")
        item.public()
        item.records.append({"url": item.main + "/nav/page.html", "method": "GET"})
        item.beacons.append({"marker": "blocked"})
        with self.assertRaisesRegex(AssertionError, "execution count"):
            ACCEPT.validate_wire(item, True)


if __name__ == "__main__":
    unittest.main()
