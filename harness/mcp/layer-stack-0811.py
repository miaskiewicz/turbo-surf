#!/usr/bin/env python3
"""Bounded localhost stdio acceptance for the native layer-stack API."""
import argparse
import datetime
import hashlib
import http.server
import json
import os
from pathlib import Path
import selectors
import signal
import subprocess
import threading
import time


def utc():
    return datetime.datetime.now(datetime.timezone.utc).isoformat()


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Site:
    def __init__(self):
        self.hits = []
        self.lock = threading.Lock()
        site = self

        class Handler(http.server.BaseHTTPRequestHandler):
            def setup(self):
                super().setup()
                self.connection.settimeout(3)

            def do_GET(self):
                with site.lock:
                    site.hits.append({"time": utc(), "host": self.headers.get("Host"), "path": self.path})
                body = site.html(self.path).encode()
                self.send_response(200)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", "close")
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, *_):
                pass

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = False
        self.thread = threading.Thread(target=lambda: self.server.serve_forever(poll_interval=0.01))
        self.thread.start()
        self.port = self.server.server_address[1]

    def url(self, path, cross=False):
        host = "localhost" if cross else "127.0.0.1"
        return f"http://{host}:{self.port}{path}"

    def html(self, path):
        state = "<script>window.inputEvents=0;addEventListener('click',()=>window.inputEvents++);addEventListener('input',()=>window.inputEvents++)</script>"
        if path == "/root":
            return ("<!doctype html><html><head><style>body{margin:0;font:16px Arial}iframe{width:250px;height:160px;border:2px solid black}#same{position:absolute;left:15px;top:100px}#cross{position:absolute;left:300px;top:100px}</style></head><body>" + state +
                    "<button id='root-action' onclick='window.rootClicks=(window.rootClicks||0)+1'>Root action</button>" +
                    f"<iframe id='same' src='{self.url('/same')}'></iframe><iframe id='cross' src='{self.url('/cross', True)}'></iframe></body></html>")
        if path in ("/same", "/cross"):
            label = "Same" if path == "/same" else "Cross"
            return f"<!doctype html><html><body>{state}<button id='{label.lower()}-action' onclick='window.childClicks=(window.childClicks||0)+1'>{label} action</button><div id='{label.lower()}-content'>Native {label.lower()} frame content</div></body></html>"
        if path == "/point":
            return ("<!doctype html><html><head><style>html,body{margin:0}div{position:absolute;left:10px;top:10px;width:120px;height:120px}#back{z-index:1;background:red}#front{z-index:2;background:blue;opacity:0}</style></head><body>" + state +
                    "<div id='back'>Back</div><div id='front'>Transparent front</div></body></html>")
        return "<!doctype html><html><body><p>Local fixture</p></body></html>"

    def close(self):
        self.server.shutdown()
        self.server.server_close()
        self.thread.join(timeout=5)
        assert not self.thread.is_alive(), "HTTP server did not stop"


class Client:
    def __init__(self, binary, output, output_limit=None):
        self.binary = binary.resolve(strict=True)
        self.binary_sha = digest(self.binary)
        self.output = output.resolve()
        self.output.mkdir(parents=True, exist_ok=False)
        (self.output / "profiles").mkdir()
        self.transcript = []
        self.buffer = bytearray()
        self.started = utc()
        env = dict(os.environ)
        for name in ("TURBO_SURF_ALLOWED_ORIGINS", "TURBO_SURF_MAX_OUTPUT_BYTES", "TURBO_SURF_TZ"):
            env.pop(name, None)
        for name in ("HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"):
            env.pop(name, None)
        env["NO_PROXY"] = env["no_proxy"] = "127.0.0.1,localhost,::1"
        if output_limit is not None:
            env["TURBO_SURF_MAX_OUTPUT_BYTES"] = str(output_limit)
        env.update(TURBO_SURF_CONTENT_BOUNDARIES="0", TURBO_SURF_MCP_PROFILE="full",
                   LLVM_PROFILE_FILE=str(self.output / "profiles/stdio-%p-%m.profraw"))
        self.stderr = (self.output / "stderr.log").open("wb")
        self.process = subprocess.Popen([str(self.binary)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                        stderr=self.stderr, env=env, start_new_session=True)
        self.selector = selectors.DefaultSelector()
        self.selector.register(self.process.stdout, selectors.EVENT_READ)

    def call(self, method, params):
        request_id = len(self.transcript) + 1
        request = {"jsonrpc": "2.0", "id": request_id, "method": method, "params": params}
        self.process.stdin.write((json.dumps(request) + "\n").encode())
        self.process.stdin.flush()
        started = time.monotonic()
        deadline = started + 12
        while b"\n" not in self.buffer:
            remaining = deadline - time.monotonic()
            assert remaining > 0 and self.selector.select(remaining), f"{method}: reply deadline"
            chunk = os.read(self.process.stdout.fileno(), 65536)
            assert chunk, f"{method}: server closed before reply"
            self.buffer.extend(chunk)
            assert len(self.buffer) <= 4 * 1024 * 1024, "MCP reply exceeded harness bound"
        line, _, rest = self.buffer.partition(b"\n")
        self.buffer[:] = rest
        response = json.loads(line)
        self.transcript.append({"time": utc(), "elapsedSeconds": time.monotonic() - started,
                                "request": request, "response": response})
        (self.output / "transcript.json").write_text(json.dumps(self.transcript, indent=2) + "\n")
        assert response.get("id") == request_id, response
        assert "error" not in response, response
        return response["result"]

    def tool(self, name, arguments, error=None):
        result = self.call("tools/call", {"name": name, "arguments": arguments})
        assert len(result["content"]) == 1 and result["content"][0]["type"] == "text", result
        text = result["content"][0]["text"]
        if error is not None:
            assert result.get("isError") is True and error in text, result
            return text
        assert result.get("isError", False) is False, result
        return json.loads(text)

    def finish(self):
        self.process.stdin.close()
        assert self.process.wait(timeout=8) == 0, "MCP process exit failed"
        assert digest(self.binary) == self.binary_sha, "Binary changed during acceptance"

    def close(self):
        if self.process.poll() is None:
            os.killpg(self.process.pid, signal.SIGTERM)
            try:
                self.process.wait(timeout=2)
            except subprocess.TimeoutExpired:
                os.killpg(self.process.pid, signal.SIGKILL)
                self.process.wait(timeout=5)
        self.selector.close()
        self.stderr.close()


def state(client, **address):
    return client.tool("evaluate", {**address, "script": "({html:document.documentElement.outerHTML,inputEvents:window.inputEvents,rootClicks:window.rootClicks||0,childClicks:window.childClicks||0})"})


def decimal_id(value):
    assert isinstance(value, str) and value.isascii() and value.isdecimal(), value
    return value


def native_graph(frame):
    assert frame["status"] == "captured", frame
    layers = frame["layers"]
    assert layers["schema_version"] == 1, layers
    assert layers["items_truncated"] is False and layers["work_budget_exceeded"] is False, layers
    items = layers["items"]
    assert items and layers["total_items"] == len(items), layers
    ids = {item["fragment_id"] for item in items}
    assert len(ids) == len(items), "Duplicate fragment identity"
    for item in items:
        assert item["context_id"] in ids, item
        for key in ("layout_parent", "paint_parent"):
            assert item[key] is None or item[key] in ids, (key, item)
        for clip in item["replayed_clip_fragments"]:
            assert clip in ids, item
        if item["source_id"] is not None:
            decimal_id(item["source_id"])
        for ancestor in item["source_ancestors"]:
            decimal_id(ancestor)
        assert len(item["document_quad"]) == 4
        assert all(len(point) == 2 for point in item["document_quad"])
        assert len(item["border_or_fragment_rect"]) == len(item["document_bounds"]) == 4
        assert len(item["world_transform"]) == 6
    return items


def capture_graph(capture):
    assert capture["schema_version"] == 1 and capture["complete"] is True, capture
    assert isinstance(capture["snapshot_id"], str) and capture["snapshot_id"], capture
    frames = capture["frames"]
    assert frames, capture
    ids = {frame["frame_id"] for frame in frames}
    assert len(ids) == len(frames), "Duplicate frame identity"
    assert capture["selected_frame_id"] in ids, capture
    for frame in frames:
        decimal_id(frame["frame_id"])
        decimal_id(frame["document_generation"])
        parent = frame["parent_frame_id"]
        assert parent is None or parent in ids, frame
        if frame["embedding_source_id"] is not None:
            decimal_id(frame["embedding_source_id"])
        if frame["status"] == "captured":
            native_graph(frame)
        else:
            assert frame["status"] in ("ancestor_metadata", "unavailable"), frame
            assert frame.get("reason") or frame["status"] == "ancestor_metadata", frame
    return frames


def source_named(frame, tag, element_id):
    rows = []
    for source in frame["sources"]:
        html = source.get("html")
        if not isinstance(html, str) or not html.startswith(f"<{tag}"):
            continue
        opening = html.split(">", 1)[0]
        if f'id="{element_id}"' in opening:
            rows.append(source)
    assert len(rows) == 1, (element_id, rows)
    decimal_id(rows[0]["source_id"])
    assert rows[0]["source_id"] in {item["source_id"] for item in frame["layers"]["items"]}, rows[0]
    return rows[0]


def selected_frame(capture):
    return next(frame for frame in capture["frames"] if frame["frame_id"] == capture["selected_frame_id"])


def discover(client):
    initialized = client.call("initialize", {"protocolVersion": "2024-11-05", "capabilities": {},
        "clientInfo": {"name": "layer-stack-localhost-acceptance", "version": "1"}})
    assert initialized["serverInfo"]["version"] == "0.8.11", initialized
    tools = client.call("tools/list", {})["tools"]
    found = [tool for tool in tools if tool["name"] == "layer_stack"]
    assert len(found) == 1, found
    schema = found[0]["inputSchema"]
    assert schema["type"] == "object" and schema["additionalProperties"] is False
    properties = schema["properties"]
    assert properties["include_descendant_frames"]["default"] is True
    assert properties["detail"]["enum"] == ["structural", "geometry", "content"]
    assert properties["max_items"]["maximum"] == 10000
    assert properties["max_content_units"]["maximum"] == 65536
    assert properties["point"]["properties"]["coordinate_space"]["enum"] == ["frame_viewport", "root_viewport", "root_document"]
    assert {"frame", "ref", "session_name", "document_generation"}.issubset(properties)
    client.tool("layer_stack", {"unknown_option": True}, error="unknown_option")
    client.tool("layer_stack", {"max_items": 0}, error="max_items")
    client.tool("layer_stack", {"point": {"x": 1}}, error="y")
    client.tool("layer_stack", {}, error="requires create_page native retained mode")


def check_frames_and_refs(client, site):
    client.tool("create_page", {"url": site.url("/root")})
    snapshot = client.tool("snapshot", {"view": "interactive", "compact": True})
    controls = {control["name"]: control for control in snapshot["controls"]}
    assert {"Root action", "Same action", "Cross action"}.issubset(controls), snapshot
    scopes = {name: control.get("scope", snapshot["scope"]) for name, control in controls.items()}
    before = {name: state(client, frame=scopes[name]["frame"]) for name in ("Root action", "Same action", "Cross action")}
    assert all(value["inputEvents"] == 0 for value in before.values()), before
    capture = client.tool("layer_stack", {"detail": "content", "max_content_units": 65536})
    frames = capture_graph(capture)
    assert len(frames) == 3 and all(frame["status"] == "captured" for frame in frames), frames
    assert capture["scope"] == selected_frame(capture)["scope"], capture
    by_scope = {frame["scope"]["frame"]: frame for frame in frames}
    for name, element_id in (("Root action", "root-action"), ("Same action", "same-action"), ("Cross action", "cross-action")):
        frame = by_scope[scopes[name]["frame"]]
        source_named(frame, "button", element_id)
        joined = client.tool("layer_stack", {"ref": controls[name]["ref"], "detail": "content", "max_content_units": 65536})
        capture_graph(joined)
        selected = selected_frame(joined)
        assert joined["scope"] == scopes[name] == selected["scope"], joined
        assert joined["target_ref"] == controls[name]["ref"], joined
        actual_source = source_named(selected, "button", element_id)
        assert joined["target_source_id"] == actual_source["source_id"], joined
        fragment_ids = joined["target_fragment_ids"]
        assert fragment_ids, joined
        target_items = {str(item["fragment_id"]) for item in selected["layers"]["items"] if item["source_id"] == actual_source["source_id"]}
        assert {decimal_id(fragment) for fragment in fragment_ids}.issubset(target_items), joined
    narrow = client.tool("layer_stack", {"frame": scopes["Same action"]["frame"], "include_descendant_frames": False, "detail": "content"})
    narrow_frames = capture_graph(narrow)
    assert len([frame for frame in narrow_frames if frame["status"] == "captured"]) == 1, narrow
    assert selected_frame(narrow)["scope"] == scopes["Same action"], narrow
    assert any(frame["status"] == "ancestor_metadata" for frame in narrow_frames), narrow
    assert all(frame["scope"]["frame"] != scopes["Cross action"]["frame"] for frame in narrow_frames), narrow
    client.tool("layer_stack", {"max_items": 1}, error="max_items")
    client.tool("layer_stack", {"max_bytes": 1}, error="max_bytes")
    after = {name: state(client, frame=scopes[name]["frame"]) for name in before}
    assert before == after, {"before": before, "after": after}
    client.tool("click", {"ref": controls["Root action"]["ref"]})
    client.tool("click", {"ref": controls["Same action"]["ref"]})
    assert state(client, frame=scopes["Root action"]["frame"])["rootClicks"] == 1
    assert state(client, frame=scopes["Same action"]["frame"])["childClicks"] == 1
    client.tool("session_create", {"name": "foreign"})
    client.tool("create_page", {"session_name": "foreign", "url": site.url("/foreign"), "html": "<button>Foreign</button>"})
    client.tool("layer_stack", {"session_name": "foreign", "ref": controls["Root action"]["ref"]}, error="reference")
    client.tool("session_delete", {"name": "foreign"})
    client.tool("evaluate", {"script": "document.querySelector('#same').src=" + json.dumps(site.url("/replacement")) + ";true"})
    client.tool("snapshot", {"view": "interactive"})
    client.tool("layer_stack", {"ref": controls["Same action"]["ref"]}, error="stale")
    client.tool("evaluate", {"script": "document.querySelector('#cross').remove();true"})
    client.tool("snapshot", {"view": "interactive"})
    client.tool("layer_stack", {"frame": scopes["Cross action"]["frame"]}, error="frame")
    client.tool("close_session", {})
    return {"capturedFrames": len(frames), "snapshotRefFamilies": ["snapshot"], "sourceJoins": 3,
            "readOnlyStateUnchanged": True, "rootAndChildRefActions": True, "staleAndForeignRefsRejected": True}


def check_point(client, site):
    client.tool("create_page", {"url": site.url("/point")})
    before = state(client)
    capture = client.tool("layer_stack", {"detail": "content", "point": {"x": 30, "y": 30, "coordinate_space": "frame_viewport"}})
    frames = capture_graph(capture)
    assert len(frames) == 1, frames
    frame = selected_frame(capture)
    front = source_named(frame, "div", "front")
    back = source_named(frame, "div", "back")
    items = frame["layers"]["items"]
    front_positions = [index for index, item in enumerate(items) if item["source_id"] == front["source_id"]]
    back_positions = [index for index, item in enumerate(items) if item["source_id"] == back["source_id"]]
    assert min(front_positions) > max(back_positions), items
    assert any(item["source_id"] == front["source_id"] and item["own_opacity"] == 0 for item in items), items
    point = frame["point"]
    assert point["status"] == "observed", point
    assert point["semantics"] == "native_readonly_layout_candidates_and_trusted_touch_target", point
    hits = point["source_ids_front_to_back"]
    assert hits and hits[0] == front["source_id"] and back["source_id"] in hits, point
    assert "potential_covers" in frame, frame
    assert point["trusted_target_source_id"] == front["source_id"], point
    assert state(client) == before, "Point capture changed guest state"
    client.tool("close_session", {})
    return {"nativeTransparentBlockerObserved": True, "paintOrderAndSourceJoin": True,
            "point": {"x": 30, "y": 30, "coordinate_space": "frame_viewport"},
            "limitation": "One point is not full-area occlusion or clickability proof."}


def check_transport_cap(binary, output, site):
    client = Client(binary, output, output_limit=1024)
    try:
        client.call("initialize", {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "layer-cap", "version": "1"}})
        opened = client.call("tools/call", {"name": "create_page", "arguments": {"url": site.url("/point")}})
        if opened.get("isError"):
            assert opened.get("_output", {}).get("oversized") is True, opened
        assert client.tool("evaluate", {"script": "document.querySelector('#front')!==null"}) is True
        result = client.call("tools/call", {"name": "layer_stack", "arguments": {"detail": "content", "max_bytes": 4194304}})
        assert result.get("isError") is True, result
        assert result["_output"] == {"limit_bytes": 1024, "oversized": True, "operation_may_have_taken_effect": True}, result
        assert len(json.dumps(result, separators=(",", ":"), ensure_ascii=False).encode()) <= 1024
        try:
            json.loads(result["content"][0]["text"])
        except json.JSONDecodeError:
            pass
        else:
            raise AssertionError("Transport returned a parseable partial graph")
        client.tool("close_session", {})
        client.finish()
        receipt = {"pass": True, "binary": str(client.binary), "binarySha256": client.binary_sha,
                   "startedUtc": client.started, "completedUtc": utc(), "requests": len(client.transcript),
                   "exit": client.process.returncode, "outputLimit": 1024, "partialGraphReturned": False}
        (client.output / "PASS.json").write_text(json.dumps(receipt, indent=2) + "\n")
        return receipt
    finally:
        client.close()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    client = Client(args.binary, args.output)
    site = None
    try:
        site = Site()
        discover(client)
        client.tool("network_policy", {"allowedHosts": ["127.0.0.1", "localhost"]})
        client.tool("set_mode", {"mode": "no-js"})
        client.tool("goto", {"url": site.url("/static")})
        client.tool("layer_stack", {}, error="requires create_page native retained mode")
        frames = check_frames_and_refs(client, site)
        point = check_point(client, site)
        client.finish()
        transport = check_transport_cap(args.binary, client.output / "transport-cap", site)
        with site.lock:
            hits = list(site.hits)
        assert any(hit["host"].startswith("localhost:") and hit["path"] == "/cross" for hit in hits), hits
        assert any(hit["host"].startswith("127.0.0.1:") and hit["path"] == "/same" for hit in hits), hits
        fixture_bodies = {path: site.html(path) for path in ("/root", "/same", "/cross", "/point")}
        (client.output / "fixtures.json").write_text(json.dumps(fixture_bodies, indent=2) + "\n")
        site.close()
        site = None
        receipt = {"pass": True, "binary": str(client.binary), "binarySha256": client.binary_sha,
                   "harnessSha256": digest(Path(__file__)), "startedUtc": client.started, "completedUtc": utc(),
                   "requests": len(client.transcript), "actualHttpHits": hits, "exit": client.process.returncode,
                   "frames": frames, "point": point, "transportCap": transport,
                   "fixtureSha256": digest(client.output / "fixtures.json"),
                   "limitations": ["Localhost controls only; no full Chrome geometry/paint parity claim.",
                                   "Elapsed times are correctness observations, not quiet performance timings."]}
        (client.output / "PASS.json").write_text(json.dumps(receipt, indent=2) + "\n")
        print(json.dumps(receipt))
    finally:
        client.close()
        if site is not None:
            site.close()


if __name__ == "__main__":
    main()
