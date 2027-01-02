#!/usr/bin/env python3
"""Real managed browser/native SOCKS proof with owned loopback forwarding only.

SOCKS5/5h must send the exact .invalid hostname to the proxy. SOCKS4 uses the
owned fixture's IPv4 address. Every origin peer port must match a real tunnel.
"""
import argparse
import http.server
import json
import os
from pathlib import Path
import secrets
import selectors
import shlex
import socket
import socketserver
import struct
import sys
import threading
import time


def load_module(path):
    import importlib.util
    spec = importlib.util.spec_from_file_location("surf_owned_" + path.stem.replace("-", "_"), path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def exact(stream, size):
    result = bytearray()
    while len(result) != size:
        part = stream.recv(size - len(result))
        if not part:
            raise EOFError("Incomplete SOCKS handshake")
        result.extend(part)
    return bytes(result)


def cstring(stream):
    result = bytearray()
    for _ in range(256):
        byte = exact(stream, 1)
        if byte == b"\0":
            return bytes(result)
        result.extend(byte)
    raise ValueError("SOCKS field bound")


class Tunnel(socketserver.BaseRequestHandler):
    def handshake(self):
        version = exact(self.request, 1)[0]
        if version == 4:
            command, port, address = struct.unpack("!BH4s", exact(self.request, 7))
            user = cstring(self.request)
            if command != 1 or user:
                raise ValueError("Only unauthenticated CONNECT is in this fixture")
            return version, socket.inet_ntoa(address), port, "ipv4"
        if version != 5:
            raise ValueError("Unsupported SOCKS version")
        methods = exact(self.request, 1)[0]
        if not 1 <= methods <= 32 or 0 not in exact(self.request, methods):
            self.request.sendall(b"\x05\xff")
            raise ValueError("No shared authentication method")
        self.request.sendall(b"\x05\x00")
        current, command, reserved, kind = exact(self.request, 4)
        if (current, command, reserved) != (5, 1, 0):
            raise ValueError("Only SOCKS5 CONNECT is in this fixture")
        if kind == 1:
            host, address_type = socket.inet_ntoa(exact(self.request, 4)), "ipv4"
        elif kind == 3:
            host = exact(self.request, exact(self.request, 1)[0]).decode("ascii")
            address_type = "domain"
        elif kind == 4:
            host, address_type = socket.inet_ntop(socket.AF_INET6, exact(self.request, 16)), "ipv6"
        else:
            raise ValueError("Invalid SOCKS5 address type")
        return version, host, struct.unpack("!H", exact(self.request, 2))[0], address_type

    def relay(self, upstream):
        with selectors.DefaultSelector() as selector:
            selector.register(self.request, selectors.EVENT_READ, upstream)
            selector.register(upstream, selectors.EVENT_READ, self.request)
            transferred = 0
            while not self.server.stopping.is_set():
                for key, _mask in selector.select(timeout=0.2):
                    data = key.fileobj.recv(65536)
                    if not data:
                        return
                    transferred += len(data)
                    if transferred > 8 * 1024 * 1024:
                        raise ValueError("Owned tunnel byte bound")
                    key.data.sendall(data)

    def handle(self):
        self.request.settimeout(5)
        upstream, record = None, None
        with self.server.guard:
            self.server.active.add(self.request)
        try:
            version, host, port, address_type = self.handshake()
            expected = "ipv4" if self.server.scheme == "socks4" else "domain"
            expected_version = 4 if self.server.scheme == "socks4" else 5
            if (version != expected_version or host != self.server.target_host
                    or port != self.server.fixture_port or address_type != expected):
                if version == 4:
                    self.request.sendall(b"\0\x5b" + b"\0" * 6)
                else:
                    self.request.sendall(b"\x05\x02\0\x01" + b"\0" * 6)
                raise ValueError("Unowned target or unexpected DNS mode")
            # A real owned origin connection exists before CONNECT success.
            upstream = socket.create_connection(("127.0.0.1", self.server.fixture_port), timeout=5)
            address, source_port = upstream.getsockname()
            record = {"version": version, "addressType": address_type, "host": host,
                      "port": port, "upstreamPort": source_port, "atNs": time.monotonic_ns(),
                      "closed": False}
            with self.server.guard:
                self.server.active.add(upstream)
                self.server.tunnels.append(record)
            if version == 4:
                response = b"\0\x5a" + struct.pack("!H", source_port) + socket.inet_aton(address)
            else:
                response = b"\x05\0\0\x01" + socket.inet_aton(address) + struct.pack("!H", source_port)
            self.request.sendall(response)
            self.request.settimeout(2)
            upstream.settimeout(2)
            self.relay(upstream)
        except (EOFError, OSError, ValueError, UnicodeError) as error:
            with self.server.guard:
                self.server.rejected.append({"error": type(error).__name__, "reason": str(error)})
        finally:
            if upstream is not None:
                upstream.close()
            with self.server.guard:
                self.server.active.discard(self.request)
                if upstream is not None:
                    self.server.active.discard(upstream)
                if record is not None:
                    record["closed"] = True


class OwnedSocks(socketserver.ThreadingTCPServer):
    daemon_threads = True
    allow_reuse_address = True

    def __init__(self, scheme, target, fixture_port):
        super().__init__(("127.0.0.1", 0), Tunnel)
        self.scheme, self.target_host, self.fixture_port = scheme, target, fixture_port
        self.guard, self.stopping = threading.Lock(), threading.Event()
        self.active, self.tunnels, self.rejected = set(), [], []

    def idle(self):
        with self.guard:
            return not self.active

    def stop_owned(self):
        self.stopping.set()
        with self.guard:
            active = list(self.active)
        for stream in active:
            try:
                stream.shutdown(socket.SHUT_RDWR)
            except OSError:
                pass
        self.shutdown()
        self.server_close()


def origin_handler(helper, base):
    fixture = helper.owned_fixture(base)

    class Origin(fixture):
        def record(self):
            cookie = super().record()
            with self.server.guard:
                self.server.records.append({"method": self.command, "path": self.path,
                                            "cookie": cookie, "atNs": time.monotonic_ns(),
                                            "peerPort": self.client_address[1]})
            return cookie

        def reply(self, status, body, kind="text/html", headers=()):
            if self.path == "/grant" and status == 204:
                updated = []
                for name, value in headers:
                    if name.lower() == "set-cookie" and value.startswith("owned_grant="):
                        token = value.split(";", 1)[0].split("=", 1)[1]
                        with self.guard:
                            self.grants[token] = time.time() + 3
                        value = value.replace("Max-Age=8", "Max-Age=3")
                    updated.append((name, value))
                headers = updated
            with self.server.guard:
                for record in reversed(self.server.records):
                    if record["peerPort"] == self.client_address[1] and record["path"] == self.path:
                        record["status"] = status
                        break
            return super().reply(status, body, kind, headers)

        def pending(self, kind):
            self.record()
            self.server.entered[kind].set()
            self.connection.settimeout(5)
            try:
                if self.connection.recv(1) == b"":
                    self.server.closed[kind].set()
            except OSError:
                pass

        def do_GET(self):
            if self.path == "/pending-native":
                self.pending("native")
                return
            if self.path == "/cancel-protected":
                with self.server.guard:
                    self.server.cancel_gets += 1
                    attempt = self.server.cancel_gets
                if attempt == 1:
                    self.record()
                    self.reply(403, "<script>globalThis.__cf_chl_fixture=true;</script>",
                               headers=[("cf-mitigated", "challenge")])
                else:
                    self.pending("browser")
                return
            return super().do_GET()
    return Origin


def fetch_text(rpc, url):
    result = rpc.request("tools/call", {"name": "fetch_raw", "arguments": {"url": url}})
    assert isinstance(result, dict) and result.get("isError") in (None, False), result
    content = result.get("content")
    assert isinstance(content, list) and len(content) == 1, result
    item = content[0]
    assert isinstance(item, dict) and item.get("type") == "text", result
    text = item.get("text")
    assert isinstance(text, str), result
    assert len(text.encode("utf-8")) <= 8 * 1024 * 1024, "Raw fixture response bound"
    return text


def cancel_pending(rpc, fixture, kind, target):
    rpc.sequence += 1
    request = {"jsonrpc": "2.0", "id": rpc.sequence, "method": "tools/call", "params": {
        "name": "fetch_raw" if kind == "native" else "goto", "arguments": {"url": target}}}
    rpc.trace.write(json.dumps({"request": request}) + "\n")
    rpc.trace.flush()
    rpc.proc.stdin.write(json.dumps(request) + "\n")
    rpc.proc.stdin.flush()
    assert fixture.entered[kind].wait(10), f"Actual {kind} request did not enter fixture"
    notice = {"jsonrpc": "2.0", "method": "notifications/cancelled",
              "params": {"requestId": rpc.sequence}}
    rpc.proc.stdin.write(json.dumps(notice) + "\n")
    rpc.proc.stdin.flush()
    response = rpc.messages.get(timeout=5)
    rpc.trace.write(json.dumps({"response": response}) + "\n")
    rpc.trace.flush()
    assert response["id"] == rpc.sequence and response["error"]["code"] == -32800, response
    assert fixture.closed[kind].wait(5), f"Canceled {kind} tunnel stayed open"
    assert rpc.request("ping") == {}


def wait_idle(proxy):
    deadline = time.monotonic() + 5
    while not proxy.idle() and time.monotonic() < deadline:
        time.sleep(0.02)
    return proxy.idle()


def run_case(args, helper, base, ready, scheme):
    output = args.output / scheme
    output.mkdir()
    fixture = http.server.ThreadingHTTPServer(("127.0.0.1", 0), origin_handler(helper, base))
    fixture.daemon_threads = True
    fixture.guard, fixture.records, fixture.cancel_gets = threading.Lock(), [], 0
    fixture.entered = {kind: threading.Event() for kind in ("native", "browser")}
    fixture.closed = {kind: threading.Event() for kind in ("native", "browser")}
    origin_thread = threading.Thread(target=fixture.serve_forever, daemon=True)
    origin_thread.start()
    host = "127.0.0.1" if scheme == "socks4" else "surf-socks-" + secrets.token_hex(8) + ".invalid"
    proxy = OwnedSocks(scheme, host, fixture.server_port)
    proxy_thread = threading.Thread(target=proxy.serve_forever, daemon=True)
    proxy_thread.start()
    proxy_url = f"{scheme}://127.0.0.1:{proxy.server_address[1]}"
    target = f"http://{host}:{fixture.server_port}"
    observation = output / "sidecar-observations.jsonl"
    config = output / "observer.json"
    config.write_text(json.dumps({"argv": ready["commandArgv"], "proxy": proxy_url,
                                  "host": host, "trace": str(observation)}, indent=2) + "\n")
    command = shlex.join([sys.executable, str(args.proxy_harness), "--observe-sidecar", str(config)])
    launcher = output / "proxied-mcp.sh"
    helper.child_launcher(launcher, args.binary, proxy_url, command)
    session_dir = output / "session"
    session_dir.mkdir()
    rpc = base.Rpc(launcher, session_dir, args.cache)
    summary = {"status": "RUNNING", "scheme": scheme, "browserVersion": ready["version"],
               "scope": "Configured real BrowserSolver and native HTTP, owned SOCKS tunnel only",
               "standaloneMintRpcTested": False, "target": target,
               "dnsClaim": "SOCKS5 target domain is observed at proxy; SOCKS4 target is literal IPv4. No claim about all browser background DNS."}
    try:
        rpc.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}})
        rpc.call("set_mode", {"mode": "no-js"})
        assert "Usable static content" in fetch_text(rpc, target + "/static")
        decision = rpc.call("detect_strategy", {"url": target + "/static", "probe": False})
        assert decision["mode"] == "fetch", decision
        result = rpc.call("goto", {"url": target + "/protected"})
        assert result["status"] == 200 and result["title"] == "Granted", result
        grant = next(value for value in rpc.call("get_cookies") if value["name"] == "owned_grant")
        assert grant["host_only"] and grant["http_only"] and grant["path"] == "/protected", grant
        assert grant["domain"] == host and time.time() * 1000 < grant["expires_at"] <= (time.time() + 3) * 1000, grant
        assert "Usable static content" in fetch_text(rpc, target + "/outside")
        events = [json.loads(line) for line in observation.read_text().splitlines()]
        start = next(value for value in events if value["stage"] == "start")
        done = next(value for value in events if value["stage"] == "done")
        assert start["proxyMatches"] and done["exitCode"] == 0 and done["cookieCount"] > 0, events
        assert done["protocol"] == "managed-legacy-v1" and done["status"] == 200, done
        with fixture.guard:
            records = list(fixture.records)
        browser = [value for value in records if value["method"] == "POST" and value["path"] == "/grant"
                   and value.get("status") == 204 and start["atNs"] <= value["atNs"] <= done["atNs"]]
        native = [value for value in records if value["path"] == "/protected"
                  and value.get("status") == 200 and value["atNs"] > done["atNs"]]
        expected_cookie = "owned_grant=" + grant["value"]
        assert browser and native and any(expected_cookie in value["cookie"] for value in native), records
        assert any(value["path"] == "/protected" and value.get("status") == 403
                   and value["atNs"] < start["atNs"] for value in records)
        assert all("owned_grant" not in value["cookie"] for value in records if value["path"] == "/outside")
        remaining = grant["expires_at"] / 1000 - time.time() + 0.05
        assert remaining < 4, remaining
        if remaining > 0:
            time.sleep(remaining)
        denied = fetch_text(rpc, target + "/protected")
        assert "Owned browser handshake" in denied, denied
        with fixture.guard:
            expired_request = next(value for value in reversed(fixture.records) if value["path"] == "/protected")
            assert expired_request.get("status") == 403 and "owned_grant" not in expired_request["cookie"], expired_request
        assert rpc.call("goto", {"url": target + "/protected"})["status"] == 200
        cancel_pending(rpc, fixture, "native", target + "/pending-native")
        cancel_pending(rpc, fixture, "browser", target + "/cancel-protected")
        with fixture.guard, proxy.guard:
            expected_type = "ipv4" if scheme == "socks4" else "domain"
            expected_version = 4 if scheme == "socks4" else 5
            assert proxy.tunnels and all(value["addressType"] == expected_type and value["version"] == expected_version
                                         for value in proxy.tunnels)
            ports = {value["upstreamPort"] for value in proxy.tunnels}
            assert all(value["peerPort"] in ports for value in fixture.records), "A request bypassed the configured proxy"
        summary.update({"status": "FUNCTIONAL_PASS_PENDING_CLEANUP", "rpcRequests": rpc.sequence,
                        "nativeFetchAndDetect": True, "actualBrowserCookie": True,
                        "nativeReplayAfterDriverExit": True, "sameProxy": True,
                        "pathHttpOnlyExpiry": True, "actualExpiryAndRemint": True, "nativeCancellation": True,
                        "browserCancellation": True, "allOriginRequestsMappedToTunnels": True})
    except BaseException as error:
        summary["status"] = "FAIL"
        summary["error"] = str(error)[:2048]
        raise
    finally:
        rpc.close()
        summary["allClientTunnelsClosed"] = wait_idle(proxy)
        owned_temp = session_dir / "owned-temp"
        remnants = list(owned_temp.glob("turbo-surf-sidecar-*"))
        artifacts = list(owned_temp.glob("playwright-artifacts-*"))
        summary["ownedProfilesRemoved"] = not remnants
        summary["ownedBrowserArtifactsRemoved"] = not artifacts
        summary["remainingOwnedPaths"] = [str(path.relative_to(owned_temp)) for path in remnants + artifacts]
        if not summary["allClientTunnelsClosed"] or not summary["ownedProfilesRemoved"] or not summary["ownedBrowserArtifactsRemoved"]:
            summary["status"] = "FAIL"
        proxy.stop_owned()
        fixture.shutdown()
        fixture.server_close()
        proxy_thread.join(timeout=2)
        origin_thread.join(timeout=2)
        (output / "tunnels.json").write_text(json.dumps(proxy.tunnels, indent=2) + "\n")
        (output / "rejected.json").write_text(json.dumps(proxy.rejected, indent=2) + "\n")
        (output / "requests.json").write_text(json.dumps(fixture.records, indent=2) + "\n")
        (output / "SUMMARY.json").write_text(json.dumps(summary, indent=2) + "\n")
    assert summary["allClientTunnelsClosed"] and summary["ownedProfilesRemoved"] and summary["ownedBrowserArtifactsRemoved"], summary
    summary["status"] = "PASS"
    (output / "SUMMARY.json").write_text(json.dumps(summary, indent=2) + "\n")
    (output / "PASS.json").write_text(json.dumps(summary, indent=2) + "\n")
    return summary


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--cache", type=Path, required=True)
    parser.add_argument("--proxy-harness", type=Path, required=True)
    parser.add_argument("--fixture-harness", type=Path, required=True)
    parser.add_argument("--schemes", nargs="+", choices=("socks4", "socks5", "socks5h"), default=["socks4", "socks5", "socks5h"])
    args = parser.parse_args()
    assert os.name == "posix", "This acceptance launcher uses POSIX child commands"
    for key in ("binary", "output", "cache", "proxy_harness", "fixture_harness"):
        setattr(args, key, getattr(args, key).resolve())
    args.output.mkdir(parents=True, exist_ok=True)
    assert not any(args.output.iterdir()), "Use a new output folder; preserve prior receipts"
    helper, base = load_module(args.proxy_harness), load_module(args.fixture_harness)
    preparation = args.output / "provision-direct"
    preparation.mkdir()
    rpc = base.Rpc(args.binary, preparation, args.cache)
    try:
        rpc.request("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}})
        ready, phases = rpc.provision()
        (preparation / "READY.json").write_text(json.dumps(ready, indent=2) + "\n")
    finally:
        rpc.close()
    results = [run_case(args, helper, base, ready, scheme) for scheme in args.schemes]
    summary = {"status": "PASS", "schemes": args.schemes, "cases": results, "provisionPhases": phases}
    (args.output / "PASS.json").write_text(json.dumps(summary, indent=2) + "\n")
    print(json.dumps(summary))


if __name__ == "__main__":
    main()
