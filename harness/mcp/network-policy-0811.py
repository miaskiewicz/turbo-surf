#!/usr/bin/env python3
"""Offline MCP network-policy control against the supplied real server binary."""
import argparse
import hashlib
import http.server
import json
import os
from pathlib import Path
import selectors
import subprocess
import threading
import time


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    profiles = output / "profiles"
    profiles.mkdir()
    hits = []
    lock = threading.Lock()

    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            with lock:
                hits.append({"host": self.headers["Host"], "path": self.path})
            body = b"network policy fixture"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(body)))
            self.send_header("Connection", "close")
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.daemon_threads = True
    thread = threading.Thread(target=lambda: server.serve_forever(poll_interval=0.01))
    thread.start()
    port = server.server_address[1]
    env = dict(os.environ)
    env.pop("TURBO_SURF_ALLOWED_ORIGINS", None)
    env.pop("TURBO_SURF_MAX_OUTPUT_BYTES", None)
    env.update(TURBO_SURF_CONTENT_BOUNDARIES="0", TURBO_SURF_MCP_PROFILE="full",
               LLVM_PROFILE_FILE=str(profiles / "stdio-%p-%m.profraw"))
    stderr = (output / "stderr.log").open("wb")
    process = subprocess.Popen([str(binary)], stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=stderr, env=env)
    selector = selectors.DefaultSelector()
    selector.register(process.stdout, selectors.EVENT_READ)
    buffer = bytearray()
    transcript = []

    def call(method, params):
        request_id = len(transcript) + 1
        request = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
        process.stdin.write((json.dumps(request) + "\n").encode())
        process.stdin.flush()
        deadline = time.monotonic() + 10
        while b"\n" not in buffer:
            remaining = deadline - time.monotonic()
            assert remaining > 0 and selector.select(remaining), "MCP reply deadline"
            chunk = os.read(process.stdout.fileno(), 65536)
            assert chunk, "MCP closed before its reply"
            buffer.extend(chunk)
            assert len(buffer) <= 2 * 1024 * 1024, "Excessive MCP reply"
        line, _, rest = buffer.partition(b"\n")
        buffer[:] = rest
        reply = json.loads(line)
        assert reply.get("id") == request_id, reply
        transcript.append({"request": request, "response": reply})
        (output / "transcript.json").write_text(json.dumps(transcript, indent=2) + "\n")
        assert "error" not in reply, reply
        return reply["result"]

    def tool(name, arguments, error=None):
        result = call("tools/call", {"name": name, "arguments": arguments})
        text = result["content"][0]["text"]
        if error is None:
            assert result.get("isError", False) is False, result
        else:
            assert result.get("isError") is True and error in text, result
        return text

    try:
        initialized = call("initialize", {"protocolVersion": "2024-11-05",
                            "capabilities": {}, "clientInfo": {"name": "offline-policy-proof", "version": "1"}})
        assert initialized["serverInfo"]["version"] == "0.8.11"
        tools = {tool["name"]: tool for tool in call("tools/list", {})["tools"]}
        assert "allowedHosts" in tools["network_policy"]["inputSchema"]["properties"]
        assert "allowedHosts" in tools["session_create"]["inputSchema"]["properties"]
        assert "blockTrackers" not in tools["dialog_pending"]["inputSchema"]["properties"]
        default = json.loads(tool("network_policy", {}))
        assert default["domainRestricted"] is False and default["blockTrackers"] is False
        enabled = json.loads(tool("network_policy", {"trackerHosts": ["localhost"], "blockTrackers": True}))
        assert enabled["blockTrackers"] is True and enabled["domainRestricted"] is False
        tool("fetch_raw", {"url": f"http://localhost:{port}/tracker-denied"}, "TRACKER_BLOCKED")
        assert hits == []
        disabled = json.loads(tool("network_policy", {"blockTrackers": False}))
        assert disabled["blockedTrackers"] == 1 and disabled["blockTrackers"] is False
        assert "network policy fixture" in tool("fetch_raw", {"url": f"http://localhost:{port}/permitted"})
        assert len(hits) == 1
        tool("network_policy", {"allowedHosts": ["127.0.0.1"]}, "immutable")
        tool("session_create", {"name": "contained", "allowedHosts": ["127.0.0.1"]})
        tool("fetch_raw", {"session_name": "contained", "url": f"http://localhost:{port}/domain-denied"}, "DOMAIN_NOT_ALLOWED")
        assert len(hits) == 1
        assert "network policy fixture" in tool("fetch_raw", {"session_name": "contained", "url": f"http://127.0.0.1:{port}/contained"})
        assert len(hits) == 2
        tool("dialog_pending", {"blockTrackers": True}, "configure network_policy")
        tool("network_policy", {"session_name": "contained", "allowedHosts": []}, "1..256")
        contained = json.loads(tool("network_policy", {"session_name": "contained"}))
        assert contained["domainRestricted"] is True and contained["blockTrackers"] is False
        assert contained["blockedTrackers"] == 0
        process.stdin.close()
        assert process.wait(timeout=10) == 0
        receipt = {"pass": True, "binary": str(binary),
                   "binarySha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                   "requests": len(transcript), "actualHttpHits": hits, "exit": process.returncode}
        (output / "PASS.json").write_text(json.dumps(receipt, indent=2) + "\n")
        print(json.dumps(receipt))
    finally:
        if process.poll() is None:
            process.kill()
            process.wait(timeout=10)
        selector.close()
        stderr.close()
        server.shutdown()
        server.server_close()
        thread.join(timeout=10)
        assert not thread.is_alive()


if __name__ == "__main__":
    main()
