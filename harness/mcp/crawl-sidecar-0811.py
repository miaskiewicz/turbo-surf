#!/usr/bin/env python3
"""Opt-in real Chrome/localhost proof. Downloads only the managed official browser.

This proves plumbing and controlled JS/cookie recovery, not real-vendor clearance.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import queue
import secrets
import subprocess
import threading
import time


class Fixture(http.server.BaseHTTPRequestHandler):
    requests = []
    grants = {}
    guard = threading.Lock()

    def log_message(self, *_args):
        pass

    def reply(self, status, body, kind="text/html", headers=()):
        body = body.encode() if isinstance(body, str) else body
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        for name, value in headers:
            self.send_header(name, value)
        self.end_headers()
        self.wfile.write(body)

    def record(self):
        cookie = self.headers.get("Cookie", "")
        with self.guard:
            self.requests.append({"method": self.command, "path": self.path,
                                  "cookie": cookie, "at": time.time()})
        return cookie

    def do_POST(self):
        self.record()
        if self.path != "/grant":
            self.reply(404, "missing")
            return
        token = secrets.token_hex(12)
        with self.guard:
            self.grants[token] = time.time() + 8
        self.reply(204, "", headers=[("Set-Cookie", f"owned_grant={token}; Path=/protected; Max-Age=8; HttpOnly; SameSite=Strict")])

    def do_GET(self):
        cookie = self.record()
        if self.path == "/worker.js":
            self.reply(200, "onconnect=e=>{const p=e.ports[0];p.onmessage=()=>p.postMessage('ready');p.start();};", "text/javascript")
            return
        if self.path == "/protected":
            pairs = dict(part.strip().split("=", 1) for part in cookie.split(";") if "=" in part)
            with self.guard:
                accepted = self.grants.get(pairs.get("owned_grant"), 0) > time.time()
            if accepted:
                self.reply(200, "<title>Granted</title><main>Real server-issued scoped cookie accepted by native HTTP replay. Protected content is now available.</main>")
            else:
                self.reply(403, """<title>Checking your browser</title><main>Controlled challenge fixture</main>
<script id=cf-chl-fixture>
try { const w=new SharedWorker('/worker.js'); w.port.onmessage=async()=>{const r=await fetch('/grant',{method:'POST'});if(r.ok)location.reload();}; w.port.start();w.port.postMessage('mint'); }
catch(e){document.body.setAttribute('data-worker-unavailable','true');}
</script>""")
            return
        if self.path == "/spa":
            self.reply(200, """<title>Shell</title><div id=app></div><script>
document.getElementById('app').innerHTML='<h1>Real native hydration</h1><p>Content exists only after the actual V8 page script runs.</p><a href=/static>Static</a><a href=/protected>Protected</a>';
document.title='Hydrated';</script>""")
            return
        if self.path in ["/static", "/outside"]:
            self.reply(200, "<title>Static</title><main>Usable static content served from the controlled localhost fixture. This text requires no JavaScript.</main>")
            return
        self.reply(404, "missing")


class Rpc:
    def __init__(self, binary, output, cache):
        env = os.environ.copy()
        env["TURBO_SURF_BROWSER_CACHE"] = str(cache)
        env["TURBO_SURF_SOLVER"] = "none"
        env.pop("TURBO_SURF_PROXY", None)
        env["NO_PROXY"] = "127.0.0.1,localhost,::1"
        env["LLVM_PROFILE_FILE"] = str(output / "main-%p.profraw")
        env["RUST_MIN_STACK"] = "8388608"
        temp = output / "owned-temp"
        temp.mkdir(exist_ok=True)
        env["TMPDIR"] = str(temp)
        self.stderr = (output / "server-stderr.log").open("wb")
        isolated = output / "isolated-cwd"
        isolated.mkdir(exist_ok=True)
        self.active_tasks = set()
        self.proc = subprocess.Popen([str(binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                     stderr=self.stderr, text=True, env=env, cwd=isolated)
        self.messages = queue.Queue()
        self.sequence = 0
        self.trace = (output / "rpc.jsonl").open("w")
        self.raw = (output / "server-stdout.raw").open("w")
        self.reader = threading.Thread(target=self.read, daemon=True)
        self.reader.start()

    def read(self):
        try:
            for line in self.proc.stdout:
                self.raw.write(line)
                self.raw.flush()
                try:
                    self.messages.put(json.loads(line))
                except json.JSONDecodeError:
                    self.messages.put({"__transportError": line})
                    return
        finally:
            self.messages.put(None)

    def request(self, method, params=None, timeout=35):
        self.sequence += 1
        request = {"jsonrpc": "2.0", "id": self.sequence, "method": method}
        if params is not None:
            request["params"] = params
        self.trace.write(json.dumps({"request": request}) + "\n")
        self.trace.flush()
        self.proc.stdin.write(json.dumps(request) + "\n")
        self.proc.stdin.flush()
        response = self.messages.get(timeout=timeout)
        assert response is not None, "MCP exited before reply"
        assert "__transportError" not in response, response
        assert response["id"] == self.sequence, response
        self.trace.write(json.dumps({"response": response}) + "\n")
        self.trace.flush()
        assert "error" not in response, response
        return response["result"]

    def call(self, name, arguments=None):
        result = self.request("tools/call", {"name": name, "arguments": arguments or {}})
        assert not result.get("isError"), result
        return json.loads(result["content"][0]["text"])

    def provision(self, session=None):
        arguments = {"channel": "stable", "headless": True, "timeoutMs": 600000}
        if session:
            arguments["session_name"] = session
        created = self.request("tools/call", {"name": "provision_browser_sidecar",
                                              "arguments": arguments, "task": {"ttl": 900000}})
        task = created["task"]["taskId"]
        self.active_tasks.add(task)
        deadline = time.monotonic() + 610
        phases = []
        while True:
            current = self.request("tasks/get", {"taskId": task})
            phase = current.get("statusMessage")
            if phase and (not phases or phases[-1] != phase):
                phases.append(phase)
            if current["status"] != "working":
                break
            assert time.monotonic() < deadline, "Provision task exceeded caller budget"
            time.sleep(0.2)
        result = self.request("tasks/result", {"taskId": task})
        assert not result.get("isError"), result
        ready = json.loads(result["content"][0]["text"])
        self.active_tasks.discard(task)
        assert ready["readiness"]["health"] is True
        assert ready["readiness"]["browserVersion"] == ready["version"]
        assert ready["readiness"]["sandboxRequested"] is True
        assert Path(ready["path"]).is_file()
        return ready, phases

    def close(self):
        try:
            self.proc.stdin.write(json.dumps({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":self.sequence}})+"\n")
            for index, task in enumerate(self.active_tasks):
                self.proc.stdin.write(json.dumps({"jsonrpc":"2.0","id":1000000+index,"method":"tasks/cancel","params":{"taskId":task}})+"\n")
            self.proc.stdin.flush()
            self.proc.stdin.close()
            self.proc.wait(timeout=10)
        except (BrokenPipeError, subprocess.TimeoutExpired):
            self.proc.kill()
            self.proc.wait(timeout=10)
        self.reader.join(timeout=1)
        self.raw.close()
        self.stderr.close()
        self.trace.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cache", type=Path, required=True)
    args = parser.parse_args()
    args.output = args.output.resolve()
    args.output.mkdir(parents=True, exist_ok=True)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    base = f"http://127.0.0.1:{server.server_port}"
    rpc = Rpc(args.binary.resolve(), args.output, args.cache.resolve())
    summary = {"scope": "Controlled localhost browser/native correctness; no real-vendor clearance or timing claim"}
    try:
        init = rpc.request("initialize", {"protocolVersion": "2025-11-25",
                           "capabilities": {"experimental": {"toolProfile": "full"}}})
        assert init["protocolVersion"] == "2025-11-25"
        listed = rpc.request("tools/list")
        assert {"detect_strategy", "mint_cookie", "provision_browser_sidecar"} <= {tool["name"] for tool in listed["tools"]}
        static = rpc.call("detect_strategy", {"url": base + "/static", "probe": False})
        assert static["mode"] == "fetch", static
        spa = rpc.call("detect_strategy", {"url": base + "/spa", "probe": False})
        assert spa["mode"] == "render" and spa["signals"]["js_required"], spa
        ready, phases = rpc.provision()
        summary["provision"] = {"version": ready["version"], "cached": ready["cached"], "phases": phases,
                                "archiveSha256": ready["archiveSha256"], "sandboxRequested": True}
        rpc.call("set_mode", {"mode": "no-js"})
        minted = rpc.call("mint_cookie", {"url": base + "/protected", "waitMs": 1500})
        assert minted["ok"] and minted["replay"]["status"] == 200, minted
        cookies = rpc.call("get_cookies")
        grant = next(cookie for cookie in cookies if cookie["name"] == "owned_grant")
        assert grant["http_only"] and grant["host_only"] and grant["path"] == "/protected"
        rpc.call("session_create", {"name": "other"})
        assert rpc.call("get_cookies", {"session_name": "other"}) == []
        rpc.call("goto", {"url": base + "/outside"})
        with Fixture.guard:
            assert "owned_grant" not in next(row["cookie"] for row in reversed(Fixture.requests) if row["path"] == "/outside")
        remaining = grant["expires_at"] / 1000 - time.time() + 0.08
        assert remaining < 10, remaining
        if remaining > 0:
            time.sleep(remaining)
        expired = rpc.call("goto", {"url": base + "/protected"})
        assert expired["status"] == 403, expired
        with Fixture.guard:
            assert "owned_grant" not in next(row["cookie"] for row in reversed(Fixture.requests) if row["path"] == "/protected")
        reminted = rpc.call("mint_cookie", {"url": base + "/protected", "waitMs": 1500})
        assert reminted["ok"], reminted
        rpc.call("session_create", {"name": "auto"})
        cached, cache_phases = rpc.provision("auto")
        if cached["version"] == ready["version"]:
            assert cached["cached"], cached
        rpc.call("set_mode", {"mode": "auto", "allowBrowser": True, "probe": True, "session_name": "auto"})
        recovered = rpc.call("goto", {"url": base + "/protected", "session_name": "auto"})
        assert recovered["status"] == 200, recovered
        assert any(step.get("via") == "browser" and step.get("ok") for step in recovered["strategy"]["attempts"]), recovered
        batch = rpc.call("batch", {"urls": [base + "/static", base + "/protected"], "session_name": "auto"})
        assert len(batch) == 2 and all(row["status"] == 200 for row in batch), batch
        crawl = rpc.call("crawl", {"url": base + "/spa", "maxPages": 3, "maxDepth": 1,
                                  "concurrency": 3, "session_name": "auto"})
        assert len(crawl) == 3 and all(row["status"] == 200 for row in crawl), crawl
        rpc.call("create_page", {"url":base + "/outside", "html":"<title>Kept UI</title><main id=kept>Retained UI stays here</main>"})
        inspection = {"script":"({url:location.href,title:document.title,kept:!!document.getElementById('kept')})"}
        before_ui = rpc.call("evaluate", inspection)
        retained_mint = rpc.call("mint_cookie", {"url":base + "/protected", "waitMs":1500})
        assert retained_mint["ok"], retained_mint
        assert rpc.call("evaluate", inspection) == before_ui
        cookies_before_failure = rpc.call("get_cookies")
        retained_failure = rpc.call("mint_cookie", {"url":base + "/missing", "waitMs":0})
        assert retained_failure["ok"] is False, retained_failure
        assert rpc.call("evaluate", inspection) == before_ui
        assert rpc.call("get_cookies") == cookies_before_failure
        rpc.call("close_session")
        summary.update({"status": "PASS", "rpcRequests": rpc.sequence, "staticMode": static["mode"],
                        "spaMode": spa["mode"], "nativeReplay": minted["replay"], "realExpiry": True,
                        "remint": True, "sessionIsolation": True, "pathScope": True,
                        "autoSidecar": True, "batchPages": len(batch), "crawlPages": len(crawl),
                        "retainedUiSuccessAndFailure":True,
                        "cachedProvisionPhases": cache_phases, "profileIdentity": minted["identity"]})
        (args.output / "PASS.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps({"status": "PASS", "rpcRequests": rpc.sequence, "version": ready["version"]}))
    finally:
        rpc.close()
        server.shutdown()
        server.server_close()
        (args.output / "fixture-requests.json").write_text(json.dumps(Fixture.requests, indent=2) + "\n")
        (args.output / "SUMMARY.json").write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    main()
