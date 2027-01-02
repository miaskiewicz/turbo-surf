#!/usr/bin/env python3
"""Offline stdio acceptance for native timezone, frame refs and network authority."""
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
            self.send_header("Content-Type", "text/html")
            self.send_header("Access-Control-Allow-Origin", "*")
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
        tool("network_policy", {"allowedHosts":["127.0.0.1"]})
        tool("set_mode", {"mode":"no-js"})
        tool("goto", {"url":f"http://127.0.0.1:{port}/page"})
        outcomes = {}
        for host, path in [("127.0.0.1", "/allowed-xhr"), ("localhost", "/forbidden-xhr")]:
            url = f"http://{host}:{port}{path}"
            source = "(()=>{try{const x=new XMLHttpRequest();x.open('GET',"+json.dumps(url)+",false);x.send();return JSON.stringify({status:x.status,body:x.responseText});}catch(e){return JSON.stringify({name:e.name,message:e.message});}})()"
            outcomes[path] = tool("eval_js", {"script":source})
        assert json.loads(outcomes["/allowed-xhr"])["status"] == 200
        assert json.loads(outcomes["/forbidden-xhr"])["name"] == "NetworkError"
        assert not any(hit["path"] == "/forbidden-xhr" for hit in hits)
        listed = call("tools/list", {})["tools"]
        zone_schema = next(item for item in listed if item["name"] == "set_timezone")
        assert set(zone_schema["inputSchema"]["properties"]) == {"timezone", "session_name"}
        zone = json.loads(tool("set_timezone", {"timezone":"UTC"}))
        assert zone["timezone"] == "UTC" and zone["source"] == "explicit"
        tool("set_timezone", {"timezone":"Invalid/DefinitelyNotAZone"}, error="Invalid timezone")
        assert json.loads(tool("stealth_status", {}))["timezone"] == zone
        html = "<button onclick='window.rootClicks=(window.rootClicks||0)+1'>Root</button><iframe srcdoc=\"<input aria-label='Email' value='old'><button onclick='window.childClicks=(window.childClicks||0)+1'>Child</button>\"></iframe>"
        tool("create_page", {"url":f"http://127.0.0.1:{port}/inline", "html":html})
        snapshot = json.loads(tool("snapshot", {"view":"interactive", "compact":True}))
        controls = snapshot["controls"]
        for narrow_args in [{"view":"interactive","inline_frames":False}, {"view":"interactive","inline_frames":False,"compact":True}]:
            narrow = json.loads(tool("snapshot", narrow_args))
            diff = json.loads(tool("snapshot_diff", {"baseline":snapshot["id"],"current":narrow["id"]}))
            assert not diff["removed"] and diff["complete"] is False, diff
        root = next(item for item in controls if item["name"] == "Root")
        child = next(item for item in controls if item["name"] == "Child")
        email = next(item for item in controls if item["name"] == "Email")
        frame = child["scope"]["frame"]
        tool("click", {"ref":root["ref"]})
        tool("click", {"ref":child["ref"]})
        tool("fill", {"ref":email["ref"], "value":"changed"})
        assert json.loads(tool("evaluate", {"script":"window.rootClicks"})) == 1
        assert json.loads(tool("evaluate", {"frame":frame,"script":"window.childClicks"})) == 1
        assert json.loads(tool("evaluate", {"frame":frame,"script":"document.querySelector('input').value==='changed'"})) is True
        tool("set_timezone", {"timezone":"Asia/Kolkata"})
        for address in [{}, {"frame":frame}]:
            assert json.loads(tool("evaluate", {**address,"script":"new Date(0).getTimezoneOffset()"})) == -330
        tool("close_session", {})
        receipt = {"binary":str(binary),"binarySha256":hashlib.sha256(binary.read_bytes()).hexdigest(),"outcomes":outcomes,"actualHttpHits":hits,"requests":len(transcript)}
        (output / "observed.json").write_text(json.dumps(receipt,indent=2)+"\n")
        process.stdin.close()
        assert process.wait(timeout=10) == 0
        receipt = {**receipt, "pass": True, "probeCompleted": True, "policyPassed": True, "binary": str(binary),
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
