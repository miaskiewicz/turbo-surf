#!/usr/bin/env python3
"""Opt-in real browser/native proxy proof through an owned HTTP fixture.

Provisioning uses the ordinary direct connection first. The proxied MCP child
then uses the returned real BrowserSolver command, without provisioning again.
This proves controlled server cookie plumbing, not any real-vendor clearance.
"""
import argparse
import hashlib
import http.client
import http.server
import importlib.util
import json
import os
from pathlib import Path
import secrets
import shlex
import subprocess
import sys
import threading
import time
import urllib.parse


def append_event(path, event):
    with Path(path).open("a") as stream:
        stream.write(json.dumps(event) + "\n")


def observe_sidecar(configuration):
    """Pass the actual managed command envelope through without changing it."""
    config = json.loads(Path(configuration).read_text())
    raw = sys.stdin.buffer.read(1024 * 1024 + 1)
    assert len(raw) <= 1024 * 1024, "Observer input bound"
    request = json.loads(raw)
    assert request.get("proxy") == config["proxy"], "Native/browser proxy mismatch"
    parsed = urllib.parse.urlsplit(request["url"])
    assert parsed.hostname == config["host"], "Unexpected browser target"
    append_event(config["trace"], {"stage": "start", "atNs": time.monotonic_ns(),
                                 "proxyMatches": True, "host": parsed.hostname})
    child = subprocess.Popen(config["argv"], stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        output, error = child.communicate(raw, timeout=30)
    except subprocess.TimeoutExpired:
        child.kill()
        child.communicate()
        raise
    assert len(output) <= 1024 * 1024 and len(error) <= 65536, "Observer output bound"
    response = json.loads(output) if child.returncode == 0 else {}
    cookies = response.get("cookieRecords", [])
    append_event(config["trace"], {"stage": "done", "atNs": time.monotonic_ns(),
                                 "exitCode": child.returncode,
                                 "protocol": response.get("protocol"),
                                 "status": response.get("status"),
                                 "cookieCount": len(cookies),
                                 "outputSha256": hashlib.sha256(output).hexdigest()})
    sys.stderr.buffer.write(error)
    sys.stderr.buffer.flush()
    sys.stdout.buffer.write(output)
    sys.stdout.buffer.flush()
    return child.returncode


HOP_HEADERS = {"connection", "proxy-connection", "proxy-authorization", "keep-alive",
               "transfer-encoding", "te", "trailer", "upgrade", "content-length"}


class OwnedProxy(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *_args):
        pass

    def reject(self, reason):
        with self.server.guard:
            self.server.rejected.append({"method": self.command, "reason": reason})
        self.send_error(502, "Only the owned HTTP fixture may be forwarded")

    def do_CONNECT(self):
        self.reject("CONNECT is not forwarded")

    def do_GET(self):
        self.forward()

    def do_POST(self):
        self.forward()

    def do_HEAD(self):
        self.forward()

    def target(self):
        value = self.path
        if value.startswith("/"):
            value = "http://" + self.headers.get("Host", "") + value
        parsed = urllib.parse.urlsplit(value)
        if (parsed.scheme != "http" or parsed.hostname != self.server.test_host
                or parsed.port not in (None, 80) or parsed.username or parsed.password
                or parsed.fragment):
            return None
        return parsed.path or "/", parsed.query

    def forward(self):
        try:
            target = self.target()
        except ValueError:
            target = None
        if target is None:
            self.reject("Unowned target")
            return
        path, query = target
        path += "?" + query if query else ""
        if self.headers.get("Transfer-Encoding"):
            self.reject("Streaming request is outside this fixture")
            return
        try:
            length = int(self.headers.get("Content-Length", "0"))
        except ValueError:
            self.reject("Invalid body length")
            return
        if not 0 <= length <= 65536:
            self.reject("Body bound")
            return
        payload = self.rfile.read(length)
        if len(payload) != length:
            self.reject("Incomplete body")
            return
        headers = {name: value for name, value in self.headers.items()
                   if name.lower() not in HOP_HEADERS}
        record = {"method": self.command, "path": path, "atNs": time.monotonic_ns(),
                  "host": self.server.test_host, "cookie": self.headers.get("Cookie", ""),
                  "userAgent": self.headers.get("User-Agent", ""),
                  "absoluteForm": self.path.startswith("http://")}
        with self.server.guard:
            self.server.records.append(record)
        # The only relay destination is a literal owned loopback address.
        connection = http.client.HTTPConnection("127.0.0.1", self.server.fixture_port, timeout=10)
        try:
            connection.request(self.command, path, body=payload, headers=headers)
            response = connection.getresponse()
            body = response.read(8 * 1024 * 1024 + 1)
            assert len(body) <= 8 * 1024 * 1024, "Owned response bound"
            with self.server.guard:
                record["status"] = response.status
            self.send_response_only(response.status, response.reason)
            for name, value in response.getheaders():
                if name.lower() not in HOP_HEADERS:
                    self.send_header(name, value)
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)
            self.close_connection = True
        finally:
            connection.close()


def fixture_module(path):
    spec = importlib.util.spec_from_file_location("surf_proxy_fixture", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def owned_fixture(base):
    class ProxyFixture(base.Fixture):
        def reply(self, status, body, kind="text/html", headers=()):
            if self.path == "/protected" and status == 403:
                # HTTP .invalid is not a secure context; no SharedWorker here.
                body = """<title>Owned browser handshake</title><main>Controlled cookie fixture</main>
<script>globalThis.__cf_chl_fixture=true;fetch('/grant',{method:'POST'}).then(r=>{if(r.ok)location.reload()});</script>"""
                headers = [*headers, ("cf-mitigated", "challenge")]
            return super().reply(status, body, kind, headers)
    return ProxyFixture


def child_launcher(path, binary, proxy, command):
    environment = {"TURBO_SURF_PROXY": proxy, "TURBO_SURF_SOLVER": "browser",
                   "TURBO_SURF_BROWSER_CMD": command,
                   "NO_PROXY": "", "no_proxy": "", "HTTP_PROXY": "", "HTTPS_PROXY": "",
                   "ALL_PROXY": "", "http_proxy": "", "https_proxy": "", "all_proxy": ""}
    assignments = [name + "=" + shlex.quote(value) for name, value in environment.items()]
    path.write_text("#!/bin/sh\nexec env " + " ".join(assignments) + " " + shlex.quote(str(binary)) + "\n")
    path.chmod(0o700)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--fixture-harness", type=Path,
                        default=Path(__file__).with_name("crawl-sidecar-0811.py"))
    args = parser.parse_args()
    assert os.name == "posix", "This real proxy acceptance launcher uses POSIX child commands"
    binary = args.binary.resolve()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    cache = args.cache.resolve()
    base = fixture_module(args.fixture_harness.resolve())
    preparation = output / "provision-direct"
    preparation.mkdir(exist_ok=True)
    rpc = base.Rpc(binary, preparation, cache)
    try:
        rpc.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}})
        ready, phases = rpc.provision()
        (preparation / "READY.json").write_text(json.dumps(ready, indent=2) + "\n")
    finally:
        rpc.close()
    command = ready["commandArgv"]
    assert command and all(isinstance(value, str) and value for value in command)
    assert Path(command[0]).is_file() and Path(command[1]).is_file()
    fixture = http.server.ThreadingHTTPServer(("127.0.0.1", 0), owned_fixture(base))
    fixture.daemon_threads = True
    fixture_thread = threading.Thread(target=fixture.serve_forever, daemon=True)
    fixture_thread.start()
    proxy = http.server.ThreadingHTTPServer(("127.0.0.1", 0), OwnedProxy)
    proxy.daemon_threads = True
    proxy.test_host = "surf-proxy-" + secrets.token_hex(8) + ".invalid"
    proxy.fixture_port = fixture.server_port
    proxy.records, proxy.rejected, proxy.guard = [], [], threading.Lock()
    proxy_thread = threading.Thread(target=proxy.serve_forever, daemon=True)
    proxy_thread.start()
    proxy_url = f"http://127.0.0.1:{proxy.server_port}"
    target = "http://" + proxy.test_host
    observation = output / "sidecar-observations.jsonl"
    config = output / "sidecar-observer.json"
    config.write_text(json.dumps({"argv": command, "proxy": proxy_url,
                                  "host": proxy.test_host, "trace": str(observation)}, indent=2) + "\n")
    observed_command = shlex.join([sys.executable, str(Path(__file__).resolve()),
                                   "--observe-sidecar", str(config)])
    launcher = output / "proxied-mcp.sh"
    child_launcher(launcher, binary, proxy_url, observed_command)
    run = output / "proxied-session"
    run.mkdir(exist_ok=True)
    rpc = base.Rpc(launcher, run, cache)
    summary = {"status": "RUNNING", "scope": "Real managed BrowserSolver and native HTTP through one owned proxy; controlled fixture only",
               "standaloneMintRpcTested": False, "browserVersion": ready["version"],
               "testHost": proxy.test_host, "provisionPhases": phases}
    try:
        rpc.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}})
        rpc.call("set_mode", {"mode": "no-js"})
        raw = rpc.request("tools/call", {"name":"fetch_raw", "arguments":{"url":target + "/static"}})
        assert not raw.get("isError"), raw
        assert "Usable static content" in raw["content"][0]["text"], raw
        strategy = rpc.call("detect_strategy", {"url": target + "/static", "probe": False})
        assert strategy["mode"] == "fetch", strategy
        recovered = rpc.call("goto", {"url": target + "/protected"})
        assert recovered["status"] == 200 and recovered["title"] == "Granted", recovered
        cookies = rpc.call("get_cookies")
        grant = next(cookie for cookie in cookies if cookie["name"] == "owned_grant")
        assert grant["host_only"] and grant["http_only"] and grant["path"] == "/protected", grant
        assert grant["domain"] == proxy.test_host, grant
        assert time.time() * 1000 < grant["expires_at"] <= (time.time() + 8) * 1000, grant
        raw = rpc.request("tools/call", {"name":"fetch_raw", "arguments":{"url":target + "/outside"}})
        assert not raw.get("isError"), raw
        assert "Usable static content" in raw["content"][0]["text"], raw
        events = [json.loads(line) for line in observation.read_text().splitlines()]
        start = next(event for event in events if event["stage"] == "start")
        done = next(event for event in events if event["stage"] == "done")
        assert start["proxyMatches"] and done["exitCode"] == 0 and done["cookieCount"] > 0, events
        assert done["protocol"] == "managed-legacy-v1" and done["status"] == 200, done
        with proxy.guard:
            records = list(proxy.records)
        browser_grant = [record for record in records if record["method"] == "POST"
                         and record["path"] == "/grant" and start["atNs"] <= record["atNs"] <= done["atNs"]]
        native_initial = [record for record in records if record["path"] == "/protected"
                          and record.get("status") == 403 and record["atNs"] < start["atNs"]]
        native_replay = [record for record in records if record["path"] == "/protected"
                         and record.get("status") == 200 and record["atNs"] > done["atNs"]]
        assert browser_grant and native_initial and native_replay, records
        assert any("owned_grant=" in record["cookie"] for record in native_replay), native_replay
        assert all("owned_grant" not in record["cookie"] for record in records if record["path"] == "/outside")
        assert len([record for record in records if record["path"] == "/static"]) >= 2
        summary.update({"status": "PASS", "rpcRequests": rpc.sequence, "sameProxy": True,
                        "nativeStaticAndDetection": True, "actualBrowserServerCookie": True,
                        "nativeReplayAfterDriverExit": True, "pathScope": True,
                        "httpOnlyAndRealExpiry": True, "proxyRequests": len(records)})
        (output / "PASS.json").write_text(json.dumps(summary, indent=2) + "\n")
        print(json.dumps(summary))
    finally:
        rpc.close()
        proxy.shutdown()
        fixture.shutdown()
        proxy.server_close()
        fixture.server_close()
        proxy_thread.join(timeout=2)
        fixture_thread.join(timeout=2)
        (output / "proxy-requests.json").write_text(json.dumps(proxy.records, indent=2) + "\n")
        (output / "proxy-rejected.json").write_text(json.dumps(proxy.rejected, indent=2) + "\n")
        (output / "fixture-requests.json").write_text(json.dumps(base.Fixture.requests, indent=2) + "\n")
        (output / "SUMMARY.json").write_text(json.dumps(summary, indent=2) + "\n")


if __name__ == "__main__":
    if len(sys.argv) == 3 and sys.argv[1] == "--observe-sidecar":
        raise SystemExit(observe_sidecar(sys.argv[2]))
    main()
