#!/usr/bin/env python3
"""Parent-run actual localhost probe/Chrome acceptance. No server starts on import."""
import argparse
from collections import Counter
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import time
from fixture_server import Corpus, MATRIX


def require(value, message):
    if not value:
        raise AssertionError(message)


def save(path, value):
    path.write_text(json.dumps(value, indent=2, sort_keys=True) + "\n")


def load(path):
    spec = importlib.util.spec_from_file_location("module_policy_rpc", path)
    value = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(value)
    return value


def markers(state):
    return Counter(row["marker"] for row in state["beacons"])


def validate_wire(run, native):
    state, case = run.state(), run.case
    observed = markers(state)
    if case.get("quota") and native:
        if case["name"] == "quota-source-count":
            require(sum(observed.values()) <= 32, "Diagnostic count quota exceeded")
            require(sum(row["method"] == "GET" and re.search(r"/module-[0-9]+\.mjs$", row["url"]) is not None for row in state["records"]) <= 32, "Source quota admitted too many actual requests")
        if case["name"] == "quota-source-bytes":
            require(not state["beacons"], "Oversized source actually executed")
    elif not case.get("cancel"):
        expected = case.get("nativeRun", [] if case.get("admission") else case["run"]) if native else case["run"]
        require(observed == Counter(expected), f"Actual execution count differs {run.id}: {observed}, expected {expected}")
    forbidden = case.get("nativeForbid", case["forbid"]) if native else case["forbid"]
    require(not any(observed[key] for key in forbidden), f"Blocked source executed: {run.id}")
    requested = [row["url"] for row in state["records"]]
    if native or not case.get("admission"):
        require(not any(url in requested for url in run.forbidden_requests), f"Forbidden actual request: {run.id}")
    if not case.get("partial") and not case.get("quota"):
        require(all(url in requested for url in run.required_requests), f"Effective-base source missing: {run.id}")
    final_html = run.main + "/nav/page.html"
    require(sum(row["method"] == "GET" and row["url"] == final_html for row in state["records"]) == 1, "Original document was fetched more than once")
    if (case["name"].startswith("base-") or case["name"] == "csp-base-none") and "base" in case["run"]:
        require(state["beacons"] and state["beacons"][0]["source"] == run.required_requests[0], "Wrong effective-base source actually executed")
    if case["name"] in ("original-once", "original-template-once", "noscript-dynamic") and not (native and case.get("nativeUnavailable")):
        require(all(row["count"] == 1 for row in state["beacons"]), "Original inline script executed more than once")
    if native and case.get("nativeUnavailable"):
        require(all(row["method"] == "GET" and row["url"] == final_html for row in state["records"]), "Unavailable noscript document performed source/script IO")
    return state


def error_text(result):
    return " ".join(str(row.get("text", "")) for row in result.get("content", []))[:16384]


def report_value(result):
    require(result.get("isError") is not True, error_text(result))
    return json.loads(result["content"][0]["text"])


NOSCRIPT_UNAVAILABLE = "Native scripting-enabled noscript parsing is unavailable in turbo-dom 0.8.11"


def validate_native_unavailable(result, case):
    require(case["name"] == "original-once" and case.get("nativeUnavailable") == "noscript" and case.get("nativeRun") == [], "Unexpected native unavailable waiver")
    require(isinstance(result, dict) and result.get("isError") is True, "Noscript boundary must return an explicit tool error")
    content = result.get("content")
    require(isinstance(content, list) and len(content) == 1 and isinstance(content[0], dict) and content[0].get("type") == "text", "Noscript boundary error must contain one text item")
    require(content[0].get("text") == NOSCRIPT_UNAVAILABLE, "Noscript boundary returned the wrong capability reason")
    return {"unavailable": NOSCRIPT_UNAVAILABLE, "deferredDomIssue": 696, "deferredSurfIssue": 655}


def validate_native_error(message, run):
    if message.startswith("BodyTooLarge"):
        require(run.case["name"] == "quota-source-bytes", "Body limit outcome belongs only to quota-source-bytes")
        require(message == "BodyTooLarge: body exceeds maxBytes (> 1048576)", "Body limit outcome must name the exact configured 1 MiB limit")
    elif message.startswith("Top-level await"):
        require(run.case["name"] == "tla-pending", "Unresolved TLA outcome belongs only to tla-pending")
        pattern = r"Top-level await promise never resolved\n[ \t]+at " + re.escape(run.main + "/entry.mjs") + r":[1-9][0-9]*:[1-9][0-9]*"
        require(re.fullmatch(pattern, message), "Unresolved TLA outcome must name the exact owned entry module")
    else:
        require(re.search(r"module|cors|mime|integrity|deadline|budget|bound|quota|limit|source|inventory|denied|blocked", message, re.I), "Error does not explain explicit unavailable scope")


def validate_report(report, case):
    require(not case.get("nativeUnavailable"), "Noscript boundary cannot return a successful native report")
    require(len(json.dumps(report, ensure_ascii=False).encode()) <= 4 * 1024 * 1024, "Actual report output bound exceeded")
    require(report["execution"] == "native-document", "Not actual original-document execution")
    require(report["context"]["execution"] == "native-document", "Document context binding missing")
    require(report["completeScriptExecutionVerified"] is False, "Unproved completion claim")
    require(isinstance(report["partial"], bool), "Missing explicit partial state")
    require(all(isinstance(report[key], list) and all(isinstance(item, str) for item in report[key]) for key in ("errors", "unsupported")), "Missing explicit error/unsupported lists")
    reads = report["reads"]
    require(isinstance(reads, dict) and isinstance(reads["unattributedReads"], int), "Native read inventory absent")
    require(len(reads["records"]) <= 4096 and len(reads["sources"]) <= 32, "Read/source output quota exceeded")
    source_ids = {row["id"] for row in reads["sources"]}
    for row in reads["records"]:
        require(row["sourceId"] is None or row["sourceId"] in source_ids, "Read source join is invalid")
        require(len(row["prop"].encode("utf-16-le")) // 2 <= 512, "Property-unit bound exceeded")
    for row in reads["sources"]:
        if "unbound" in row["attribution"]:
            require(row.get("ledgerSourceId") is None, "Untrusted native resource/sourceURL joined trusted ledger")
        if case.get("spoof") and "spoof.invalid" in str(row.get("sourceUrlHint", "")):
            require(row.get("ledgerSourceId") is None and row["attribution"] in ("native-callsite-unbound", "unverified-source-hint", "native-callsite-unresolved"), "Guest sourceURL hint was trusted")
    budget = report["budget"]
    require(budget["decoded_source_bytes"] <= 1024 * 1024 and budget["network_charged_bytes"] <= 1024 * 1024 and budget["network_reserved_bytes"] <= 1024 * 1024, "Actual source/network budget exceeded")
    require(len(report["sources"]) <= 32, "Actual source-count budget exceeded")
    ledger_ids = set()
    for source in report["sources"]:
        require(source["id"] not in ledger_ids, "Duplicate source ledger identity")
        ledger_ids.add(source["id"])
        require(re.fullmatch(r"[a-f0-9]{64}", source["identity_sha256"]), "Host source identity hash missing")
        if source["kind"] == "module" and source["script_id"] is None:
            require(not source["compiled"] and not source["evaluated"], "Unobserved Deno compile/evaluate claimed complete")
    observed = {row["target"] + "." + row["prop"] for row in reads["records"] if row["kind"] == "get"}
    if not case.get("quota") and not case.get("admission"):
        require(set(case.get("reads", [])) <= observed, f"Executed fixture read absent: {set(case.get('reads', [])) - observed}")
    absent = set(case.get("readsAbsent", [])) | ({"screen.pixelDepth"} if case.get("admission") else set())
    require(not absent & observed, "Policy/load-rejected source produced forbidden read")
    if case.get("unsupportedContains"):
        require(any(case["unsupportedContains"] in message for message in report["unsupported"]), "Confirmed unsupported policy keyword was silently dropped")
    if case.get("malformedBase"):
        require(report["partial"] and any(re.search(r"base|relative|malformed|resolve|url", message, re.I) for message in report["errors"] + report["unsupported"]), "Malformed relative base returned an empty successful inventory")
    if case.get("partial") or case.get("quota"):
        require(report["partial"] or report["errors"] or report["unsupported"] or budget["fatal_reason"], "Failure/limit was silently called complete")
    elif case["name"].startswith("csp-"):
        require(all(re.search(r"csp|policy|script-src|base-uri|report.only", message, re.I) for message in report["errors"]), f"Unrelated runtime error in policy fixture: {report['errors']}")
    else:
        require(not report["errors"], f"Allowed document has runtime errors: {report['errors']}")
    return {"execution": report["execution"], "partial": report["partial"], "readCount": len(reads["records"]),
            "nativeSources": reads["sources"], "sourceLedger": report["sources"], "budget": budget,
            "unsupported": report["unsupported"], "errors": report["errors"]}


def html_snapshot(rpc, session):
    result = rpc.request("tools/call", {"name": "html", "arguments": {"session_name": session}})
    require(isinstance(result, dict), "HTML snapshot result is not an object")
    require("isError" not in result or result["isError"] is False, "HTML snapshot tool failed")
    content = result.get("content")
    require(isinstance(content, list) and len(content) == 1, "HTML snapshot requires one text item")
    item = content[0]
    require(isinstance(item, dict) and item.get("type") == "text", "HTML snapshot content is not text")
    text = item.get("text")
    require(isinstance(text, str) and bool(text.strip()), "HTML snapshot text is empty or invalid")
    return text


def snapshot(rpc, session):
    result = {"html": html_snapshot(rpc, session)}
    result.update({name: rpc.call(name, {"session_name": session}) for name in ("get_cookies", "requests", "stealth_status")})
    return result


def configure(rpc, name, deadline, restricted=False):
    arguments = {"name": name}
    if restricted:
        arguments["allowedHosts"] = ["127.0.0.1"]
    rpc.call("session_create", arguments)
    rpc.call("set_mode", {"session_name": name, "mode": "auto", "probe": False, "deadlineMs": deadline})
    rpc.call("set_mode", {"session_name": name, "mode": "no-js"})
    rpc.call("set_extra_headers", {"session_name": name, "headers": {"X-Owned-Probe-Session": name}})
    rpc.call("set_cookie", {"session_name": name, "name": "callerSeed", "value": name, "domain": "127.0.0.1", "path": "/"})
    rpc.call("set_fingerprint", {"session_name": name, "overrides": {"platform": "Probe-" + name}})


def validate_warmup(report, run):
    require(run.case["name"] == "setup-warmup", "Setup validator used for a feature case")
    validate_report(report, run.case)
    require(report["sources"] == [], "Empty setup document produced a source ledger")
    state = validate_wire(run, True)
    require(all(row["method"] == "GET" and row["url"] == run.main + "/nav/page.html" for row in state["records"]), "Empty setup document performed source/script IO")
    return {"configuredDeadlineMs": 20000, "report": report, "wire": state,
            "scope": "Setup only; excluded from feature cases and latency/performance claims"}


def warmup(rpc, corpus, out):
    run = corpus.new({"name": "setup-warmup", "run": [], "forbid": []}, "native-setup")
    name = "diagnostic-setup-warmup"
    configure(rpc, name, 20000)
    rpc.call("goto", {"session_name": name, "url": run.public()["url"]})
    raw = rpc.request("tools/call", {"name": "probe", "arguments": {"session_name": name}}, timeout=25)
    save(out / "setup-warmup-rpc.json", raw)
    outcome = validate_warmup(report_value(raw), run)
    save(out / "SETUP.json", outcome)
    rpc.call("session_delete", {"name": name})


def cancel_case(rpc, run, session):
    admitted_at = time.monotonic()
    rpc.sequence += 1
    request = {"jsonrpc": "2.0", "id": rpc.sequence, "method": "tools/call", "params": {"name": "probe", "arguments": {"session_name": session}}}
    rpc.trace.write(json.dumps({"request": request}) + "\n"); rpc.trace.flush()
    rpc.proc.stdin.write(json.dumps(request) + "\n"); rpc.proc.stdin.flush()
    require(run.entered.wait(5), "Actual module fetch did not enter held socket before cancel")
    rpc.proc.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": rpc.sequence}}) + "\n"); rpc.proc.stdin.flush()
    response = rpc.messages.get(timeout=5)
    rpc.trace.write(json.dumps({"response": response}) + "\n"); rpc.trace.flush()
    require(response and response.get("id") == rpc.sequence and response.get("error", {}).get("code") == -32800, f"Actual cancellation reply missing: {response}")
    require(run.closed.wait(5), "Cancel did not retire actual module peer while MCP stays alive")
    retired_after = time.monotonic() - admitted_at
    require(retired_after < run.case["deadlineMs"] / 1000, "Request deadline could have supplied module peer retirement")
    require(rpc.proc.poll() is None and rpc.request("ping") == {}, "MCP died during cleanup proof")
    return {"explicitCancellation": True, "actualPeerEOFBeforeMcpExit": True, "peerRetiredAfterAdmissionSeconds": retired_after,
            "configuredDeadlineMs": run.case["deadlineMs"], "runtimeJoinProof": "Separate native owner/permit tests; this stdio control proves actual request retirement"}


def native(args, corpus, cases):
    base = load(args.rpc_helper)
    out = args.output / "native"
    out.mkdir()
    rpc = base.Rpc(args.binary, out, args.cache)
    results = []
    try:
        rpc.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {"experimental": {"toolProfile": "full"}}})
        warmup(rpc, corpus, out)
        observer_run = corpus.new(next(case for case in MATRIX if case["name"] == "state-isolation"), "native-observer")
        configure(rpc, "observer", 3000)
        rpc.call("goto", {"session_name": "observer", "url": observer_run.public()["url"]})
        observer_before = snapshot(rpc, "observer")
        for index, case in enumerate(cases):
            run = corpus.new(case, "native")
            info = run.public()
            name = "probe-" + str(index)
            configure(rpc, name, case.get("deadlineMs", 3000), case.get("admission", False))
            rpc.call("goto", {"session_name": name, "url": info["url"]})
            before = snapshot(rpc, name)
            if case.get("cancel"):
                outcome = cancel_case(rpc, run, name)
            else:
                raw = rpc.request("tools/call", {"name": "probe", "arguments": {"session_name": name}}, timeout=15)
                save(out / (case["name"] + "-rpc.json"), raw)
                if case.get("nativeUnavailable"):
                    outcome = validate_native_unavailable(raw, case)
                elif raw.get("isError"):
                    require(case.get("partial") or case.get("quota"), f"Allowed document probe failed: {error_text(raw)}")
                    message = error_text(raw)
                    validate_native_error(message, run)
                    if case.get("malformedBase"):
                        require(re.search(r"base|relative|malformed|resolve|url", message, re.I), "Malformed-base error names an unrelated failure")
                    outcome = {"unavailable": message}
                else:
                    report = report_value(raw)
                    save(out / (case["name"] + "-report.json"), report)
                    outcome = validate_report(report, case)
            require(snapshot(rpc, name) == before, "Diagnostic changed selected caller UI/cookies/requests/identity")
            state = validate_wire(run, True)
            require(snapshot(rpc, "observer") == observer_before, "Diagnostic leaked into another named session")
            for beacon in state["beacons"]:
                if beacon["read"] == "navigator.platform":
                    require(beacon["value"] == "Probe-" + name, "Selected identity leaked across diagnostic owners")
            source_requests = [row for row in state["records"] if row["method"] == "GET" and row.get("mime") == "text/javascript" and row["url"].startswith(run.main)]
            for row in source_requests:
                require({key.lower(): value for key, value in row["headers"].items()}.get("x-owned-probe-session") == name, "Selected session source header was lost")
            save(out / (case["name"] + "-journal.json"), state)
            results.append({"case": case["name"], "report": outcome, "callerUnchanged": True})
            rpc.call("session_delete", {"name": name})
        return results
    finally:
        rpc.close()


def leftover_chrome(temp):
    result = subprocess.run(["ps", "-axo", "pid=,ppid=,args="], capture_output=True, text=True, timeout=5, check=True)
    marker = str(temp.resolve()) + "/"
    return [line.strip() for line in result.stdout.splitlines() if marker in line and "--user-data-dir=" in line]


def stop_failed_chrome(temp):
    rows = leftover_chrome(temp)
    for row in rows:
        try:
            group = os.getpgid(int(row.split(None, 1)[0]))
            require(group != os.getpgrp(), "Refusing to kill proof parent group")
            os.killpg(group, signal.SIGKILL)
        except ProcessLookupError:
            pass
    return {"scope": "Failure cleanup only, never acceptance", "ownedBrowserProcesses": rows}


def chrome(args, corpus, cases):
    runs = [corpus.new(case, "chrome") for case in cases]
    payload = {"cases": [run.public() for run in runs]}
    argv = [args.node, str(Path(__file__).with_name("chrome-control.mjs")), "--browser", str(args.browser), "--oracle", str(args.oracle), "--playwright-module", str(args.playwright_module)]
    temp = args.output / "chrome-temp"
    temp.mkdir(mode=0o700)
    env = dict(os.environ, TMPDIR=str(temp))
    process = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                               text=True, env=env, start_new_session=True)
    stdout, stderr = "", ""
    try:
        try:
            stdout, stderr = process.communicate(json.dumps(payload), timeout=180)
        except subprocess.TimeoutExpired:
            process.terminate()
            try:
                stdout, stderr = process.communicate(timeout=8)
            except subprocess.TimeoutExpired:
                os.killpg(process.pid, signal.SIGKILL)
                stdout, stderr = process.communicate(timeout=5)
            raise AssertionError("Chrome control exceeded host deadline")
        finally:
            if process.returncode not in (0, None):
                save(args.output / "chrome-failure-cleanup.json", stop_failed_chrome(temp))
    finally:
        if process.poll() is None:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait(timeout=5)
            save(args.output / "chrome-failure-cleanup.json", stop_failed_chrome(temp))
        (args.output / "chrome-stderr.log").write_text(stderr)
        (args.output / "chrome-stdout.json").write_text(stdout)
    require(process.returncode == 0, "Actual Chrome control failed; inspect retained stderr")
    require(not leftover_chrome(temp), "Chrome control left owned browser running")
    result = json.loads(stdout)
    require(result["manualProbeInjection"] is False, "Control reused product instrumentation")
    for run in runs:
        if run.case.get("cancel"):
            require(run.closed.wait(5), "Chrome context close did not retire actual held module socket")
        validate_wire(run, False)
        save(args.output / ("chrome-" + run.case["name"] + "-journal.json"), run.state())
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--rpc-helper", type=Path, required=True)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--chrome", action="store_true")
    parser.add_argument("--node", default="node")
    parser.add_argument("--browser", type=Path)
    parser.add_argument("--oracle", type=Path, help="Required for Chrome controls: repository scripts/agent/oracle.sh")
    parser.add_argument("--playwright-module", type=Path)
    parser.add_argument("--cases", nargs="*")
    args = parser.parse_args()
    for name in ("binary", "rpc_helper", "cache", "output"):
        setattr(args, name, getattr(args, name).resolve())
    args.output.mkdir(parents=True, exist_ok=True)
    require(not any(args.output.iterdir()), "Use a new empty evidence folder")
    cases = [case for case in MATRIX if not args.cases or case["name"] in args.cases]
    require(cases, "No matching case")
    save(args.output / "CASE-MATRIX.json", cases)
    corpus, summary = Corpus(), {"status": "RUNNING", "scope": "Actual owned localhost module/base/CSP diagnostics; Chrome independent ordinary execution"}
    try:
        if args.chrome:
            require(args.browser and args.oracle and args.playwright_module, "Actual Chrome/oracle/library paths required")
            args.browser, args.oracle, args.playwright_module = args.browser.resolve(), args.oracle.resolve(), args.playwright_module.resolve()
            summary["chrome"] = chrome(args, corpus, cases)
        summary["native"] = native(args, corpus, cases)
        summary["status"] = "PASS"
    except BaseException as error:
        summary.update(status="FAIL", error=type(error).__name__ + ": " + str(error))
        raise
    finally:
        for run in corpus.runs.values():
            save(args.output / (run.engine + "-" + run.case["name"] + "-journal-final.json"), run.state())
        corpus.close()
        save(args.output / "SUMMARY.json", summary)
    save(args.output / "PASS.json", summary)


if __name__ == "__main__":
    main()
