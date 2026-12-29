"""Owned two-origin module/base/policy corpus. No server starts on import."""
import base64
import hashlib
import html
import http.server
import json
import secrets
import threading
import time
from urllib.parse import urlsplit

READS = {
    "inline": ("navigator.userAgent", "navigator.userAgent"),
    "dynamicNoscript": ("navigator.language", "navigator.language"),
    "entry": ("navigator.platform", "navigator.platform"),
    "dep": ("screen.width", "screen.width"),
    "dynamic": ("navigator.language", "navigator.language"),
    "cycleA": ("navigator.vendor", "navigator.vendor"),
    "cycleB": ("navigator.hardwareConcurrency", "navigator.hardwareConcurrency"),
    "base": ("screen.height", "screen.height"),
    "nonce": ("navigator.maxTouchPoints", "navigator.maxTouchPoints"),
    "hash": ("navigator.deviceMemory", "navigator.deviceMemory"),
    "blocked": ("screen.pixelDepth", "screen.pixelDepth"),
    "tlaBefore": ("screen.colorDepth", "screen.colorDepth"),
    "tlaAfter": ("navigator.cookieEnabled", "navigator.cookieEnabled"),
    "state": ("navigator.languages", "Array.from(navigator.languages)"),
}

# Chrome has no diagnostic quota. These deliberate differences must be explicit.
MATRIX = [
    {"name": "original-once", "run": ["inline"], "nativeRun": [], "nativeUnavailable": "noscript", "forbid": ["blocked"], "reads": ["navigator.userAgent"]},
    {"name": "original-template-once", "run": ["inline"], "forbid": ["blocked"], "reads": ["navigator.userAgent"], "readsAbsent": ["screen.pixelDepth"]},
    {"name": "noscript-dynamic", "run": ["inline", "dynamicNoscript"], "forbid": [], "reads": ["navigator.userAgent", "navigator.language"]},
    {"name": "module-graph", "run": ["entry", "dep", "dynamic", "cycleA", "cycleB"], "forbid": [], "reads": [READS[key][0] for key in ("entry", "dep", "dynamic", "cycleA", "cycleB")]},
    *[{"name": "base-" + kind, "run": ["base"], "forbid": [], "reads": ["screen.height"]}
      for kind in ("relative", "empty-first", "nohref-first", "multiple", "absolute", "dynamic", "document-redirect", "invalid-absolute")],
    {"name": "base-invalid", "run": [], "forbid": ["base"], "readsAbsent": ["screen.height"], "partial": True, "malformedBase": True},
    {"name": "module-redirect", "run": ["entry", "dep"], "forbid": [], "reads": ["navigator.platform", "screen.width"]},
    {"name": "csp-none", "run": [], "forbid": ["blocked"], "readsAbsent": ["screen.pixelDepth"]},
    {"name": "csp-nonce", "run": ["nonce"], "forbid": ["blocked"], "reads": ["navigator.maxTouchPoints"], "readsAbsent": ["screen.pixelDepth"]},
    {"name": "csp-hash", "run": ["hash"], "forbid": ["blocked"], "reads": ["navigator.deviceMemory"], "readsAbsent": ["screen.pixelDepth"]},
    {"name": "csp-unsupported-keyword", "run": ["entry"], "forbid": [], "reads": ["navigator.platform"], "unsupportedContains": "script-src: 'wasm-unsafe-eval'"},
    {"name": "csp-report-only", "run": ["inline", "entry"], "forbid": [], "reads": ["navigator.userAgent", "navigator.platform"]},
    {"name": "csp-base-none", "run": ["base"], "forbid": [], "reads": ["screen.height"]},
    {"name": "csp-redirect-deny", "run": [], "forbid": ["blocked"], "readsAbsent": ["screen.pixelDepth"]},
    {"name": "admission-redirect-deny", "run": ["blocked"], "forbid": [], "nativeForbid": ["blocked"], "admission": True, "partial": True},
    {"name": "cors-allow", "run": ["entry"], "forbid": [], "reads": ["navigator.platform"]},
    {"name": "cors-deny", "run": [], "forbid": ["entry"], "readsAbsent": ["navigator.platform"], "partial": True},
    {"name": "module-mime-deny", "run": [], "forbid": ["entry"], "readsAbsent": ["navigator.platform"], "partial": True},
    {"name": "sri-allow", "run": ["entry"], "forbid": [], "reads": ["navigator.platform"]},
    {"name": "sri-deny", "run": [], "forbid": ["entry"], "readsAbsent": ["navigator.platform"], "partial": True},
    {"name": "module-error", "run": [], "forbid": ["entry"], "partial": True},
    {"name": "tla-pending", "run": ["tlaBefore"], "forbid": ["tlaAfter"], "reads": ["screen.colorDepth"], "partial": True, "deadlineMs": 800},
    {"name": "quota-source-count", "run": ["entry"] * 33, "forbid": [], "quota": True},
    {"name": "quota-source-bytes", "run": ["entry"], "forbid": [], "quota": True},
    {"name": "quota-inventory", "run": ["entry"], "forbid": [], "quota": True},
    {"name": "state-isolation", "run": ["state"], "forbid": [], "reads": ["navigator.languages"]},
    {"name": "cancel-module", "run": [], "forbid": ["entry"], "cancel": True, "deadlineMs": 30000},
    {"name": "sourceurl-spoof", "run": ["entry"], "forbid": [], "reads": ["navigator.platform"], "spoof": True},
]


def digest(value):
    return hashlib.sha256(value.encode()).hexdigest()


class Run:
    def __init__(self, corpus, case, engine):
        self.corpus, self.case, self.engine = corpus, dict(case), engine
        self.id = case["name"] + "-" + secrets.token_hex(8)
        self.nonce = secrets.token_hex(16)
        self.records, self.beacons, self.sources = [], [], {}
        self.guard, self.entered, self.closed = threading.Lock(), threading.Event(), threading.Event()
        self.main = corpus.main + "/r/" + self.id
        self.other = corpus.other + "/r/" + self.id
        self.forbidden_requests, self.required_requests = [], []

    def js(self, marker, prefix="", suffix="", source=None):
        read, expression = READS[marker]
        payload = "{run:" + json.dumps(self.id) + ",nonce:" + json.dumps(self.nonce) + ",marker:" + json.dumps(marker) + ",read:" + json.dumps(read) + ",source:" + json.dumps(source or marker) + ",value:(" + expression + "),count:(globalThis.__fixtureCount??0)}"
        code = prefix + "\nvoid fetch(" + json.dumps(self.main + "/beacon") + ",{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(" + payload + ")});\n" + suffix
        return code

    def script(self, marker, module=False, src=None, nonce=None, integrity=None, prefix="", suffix=""):
        attrs = {"type": "module"} if module else {}
        if src: attrs["src"] = src
        if nonce: attrs["nonce"] = nonce
        if integrity: attrs["integrity"] = integrity
        encoded = " ".join(key + '="' + html.escape(value, quote=True) + '"' for key, value in attrs.items())
        return "<script " + encoded + ">" + ("" if src else self.js(marker, prefix, suffix)) + "</script>"

    def route(self, origin, path):
        name = self.case["name"]
        headers, mime, status = [], "text/javascript", 200
        if path == "/nav/redirect.html":
            return 302, [("Location", self.main + "/nav/page.html")], "text/html", ""
        if path.endswith("/entry-redirect.mjs"):
            target = self.other + "/denied.mjs" if name == "csp-redirect-deny" else self.other.replace("127.0.0.1", "localhost") + "/denied.mjs" if name == "admission-redirect-deny" else self.main + "/final/entry.mjs"
            return 302, [("Location", target)], mime, ""
        if path == "/nav/page.html":
            return self.document()
        if path == "/hold.mjs":
            return None
        if path.endswith("/dep.mjs"):
            body = self.js("dep")
        elif path == "/cycle-a.mjs":
            body = self.js("cycleA", "import './cycle-b.mjs';")
        elif path == "/cycle-b.mjs":
            body = self.js("cycleB", "import './cycle-a.mjs';")
        elif path == "/dynamic.mjs":
            body = self.js("dynamic")
        elif path in ("/assets/read.js", "/changed/read.js", "/nav/read.js"):
            body = self.js("base", source=self.main + path)
        elif path == "/denied.mjs":
            body = self.js("blocked")
        elif path.endswith(".mjs") or path == "/external.js":
            prefix, suffix = "", ""
            if name == "module-graph":
                prefix = "import './dep.mjs';import './dep.mjs';import './cycle-a.mjs';"
                suffix = "await import('./dynamic.mjs');"
            elif name == "module-redirect" and path == "/final/entry.mjs":
                prefix = "import './dep.mjs';"
            elif name == "module-error":
                return 404, [], mime, "missing actual module"
            elif name == "tla-pending":
                body = self.js("tlaBefore", suffix="await new Promise(()=>{});\n" + self.js("tlaAfter"))
                return status, headers, mime, body
            elif name == "cancel-module":
                prefix = "import './hold.mjs';"
            elif name == "quota-source-bytes":
                prefix = "/*" + "x" * (1024 * 1024 + 1) + "*/"
            elif name == "quota-inventory":
                prefix = "for(let i=0;i<5000;i++)void navigator.userAgent;"
            elif name == "sourceurl-spoof":
                suffix = "//# sourceURL=https://spoof.invalid/not-compiled-by-host.mjs"
            body = self.js("entry", prefix, suffix)
        else:
            return 404, [], "text/plain", "unowned route"
        if origin == "other" and name in ("cors-allow", "admission-redirect-deny"):
            headers.append(("Access-Control-Allow-Origin", self.corpus.main))
        if name == "module-mime-deny":
            mime = "text/plain"
            headers.append(("X-Content-Type-Options", "nosniff"))
        if name == "csp-none" or (name == "csp-nonce" and path == "/external.js"):
            body = self.js("blocked")
        return status, headers, mime, body

    def document(self):
        name, scripts, base, headers = self.case["name"], "", "", []
        entry = self.main + "/entry.mjs"
        if name == "setup-warmup":
            pass
        elif name == "original-once":
            scripts = self.script("inline", prefix="globalThis.__fixtureCount=(globalThis.__fixtureCount??0)+1;")
            scripts += "<template>" + self.script("blocked") + "</template><noscript>" + self.script("blocked") + "</noscript>"
        elif name == "original-template-once":
            scripts = self.script("inline", prefix="globalThis.__fixtureCount=(globalThis.__fixtureCount??0)+1;")
            scripts += "<template>" + self.script("blocked") + "</template>"
        elif name == "noscript-dynamic":
            scripts = self.script("inline", prefix="globalThis.__fixtureCount=(globalThis.__fixtureCount??0)+1;")
            scripts += "<script>const n=document.createElement('noscript');document.body.appendChild(n);const s=document.createElement('script');s.textContent=" + json.dumps(self.js("dynamicNoscript")) + ";n.appendChild(s);</script>"
        elif name.startswith("base-") or name == "csp-base-none":
            bases = {
                "base-relative": '<base href="../assets/">',
                "base-empty-first": '<base href=""><base href="../assets/">',
                "base-nohref-first": '<base><base href="../assets/">',
                "base-multiple": '<base href="../assets/"><base href="../changed/">',
                "base-absolute": '<base href="' + self.main + '/assets/">',
                "base-invalid": '<base href="http://[">',
                "base-invalid-absolute": '<base href="http://[">',
                "base-dynamic": '<base href="../assets/">',
                "base-document-redirect": '<base href="../assets/">',
                "csp-base-none": '<base href="' + self.other + '/assets/">',
            }
            base = bases[name]
            if name == "base-dynamic":
                scripts += "<script>document.querySelector('base').href='../changed/';</script>"
            scripts += '<script src="' + (self.main + '/nav/read.js' if name == "base-invalid-absolute" else 'read.js') + '"></script>'
            expected = "/nav/read.js" if name in ("base-empty-first", "base-invalid", "base-invalid-absolute", "csp-base-none") else "/changed/read.js" if name == "base-dynamic" else "/assets/read.js"
            self.required_requests = [self.main + expected]
            if name == "csp-base-none":
                headers.append(("Content-Security-Policy", "base-uri 'none'; script-src 'self'; connect-src 'self'"))
                self.forbidden_requests = [self.other + "/assets/read.js"]
        elif name == "csp-none":
            headers.append(("Content-Security-Policy", "script-src 'none'; connect-src 'self'"))
            scripts = self.script("blocked") + self.script("blocked", src=self.main + "/external.js")
            self.forbidden_requests = [self.main + "/external.js"]
        elif name == "csp-nonce":
            headers.append(("Content-Security-Policy", "script-src 'nonce-" + self.nonce + "'; connect-src 'self'"))
            scripts = self.script("nonce", nonce=self.nonce) + self.script("blocked") + self.script("blocked", src=self.main + "/external.js")
            self.forbidden_requests = [self.main + "/external.js"]
        elif name == "csp-hash":
            body = self.js("hash")
            encoded = base64.b64encode(hashlib.sha256(body.encode()).digest()).decode()
            headers.append(("Content-Security-Policy", "script-src 'sha256-" + encoded + "'; connect-src 'self'"))
            scripts = "<script>" + body + "</script>" + self.script("blocked")
        elif name == "csp-unsupported-keyword":
            headers.append(("Content-Security-Policy", "script-src 'self' 'wasm-unsafe-eval'; connect-src 'self'"))
            scripts = self.script("entry", src=self.main + "/external.js")
        elif name == "csp-report-only":
            headers.append(("Content-Security-Policy-Report-Only", "script-src 'none'; report-uri " + self.main + "/report"))
            scripts = self.script("inline") + self.script("entry", module=True, src=entry)
        elif name == "admission-redirect-deny":
            scripts = self.script("entry", module=True, src=self.main + "/entry-redirect.mjs")
            self.forbidden_requests = [self.other.replace("127.0.0.1", "localhost") + "/denied.mjs"]
        elif name == "csp-redirect-deny":
            headers.append(("Content-Security-Policy", "script-src 'self'; connect-src 'self'"))
            scripts = self.script("entry", module=True, src=self.main + "/entry-redirect.mjs")
            self.forbidden_requests = [self.other + "/denied.mjs"]
        elif name.startswith("cors-"):
            scripts = self.script("entry", module=True, src=self.other + "/entry.mjs")
        elif name in ("sri-allow", "sri-deny"):
            body = self.js("entry")
            integrity = "sha256-" + base64.b64encode(hashlib.sha256(body.encode()).digest() if name == "sri-allow" else bytes(32)).decode()
            scripts = self.script("entry", module=True, src=entry, integrity=integrity)
        elif name == "state-isolation":
            scripts = self.script("state", prefix="document.title='diagnostic-mutated';document.cookie='diagnosticOnly=1; Path=/';localStorage.setItem('diagnosticOnly','1');")
        elif name == "quota-source-count":
            scripts = "".join(self.script("entry", module=True, src=self.main + f"/module-{index}.mjs") for index in range(33))
        else:
            scripts = self.script("entry", module=True, src=self.main + ("/entry-redirect.mjs" if name == "module-redirect" else "/entry.mjs"))
        body = '<!doctype html><title>Caller unchanged</title><link rel="icon" href="data:,">' + base + '<main id="caller">Original selected document</main>' + scripts
        return 200, headers, "text/html", body

    def public(self):
        # Building the document freezes expected base routes before assertions.
        self.document()
        return {**self.case, "id": self.id, "nonce": self.nonce, "url": self.main + ("/nav/redirect.html" if self.case["name"] == "base-document-redirect" else "/nav/page.html"),
                "stateUrl": self.main + "/state", "requiredRequests": self.required_requests,
                "forbiddenRequests": self.forbidden_requests}

    def state(self):
        with self.guard:
            return {"id": self.id, "case": self.case, "records": list(self.records), "beacons": list(self.beacons), "sources": dict(self.sources), "entered": self.entered.is_set(), "closed": self.closed.is_set()}


class Handler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_args):
        pass

    def do_GET(self):
        self.dispatch()

    def do_POST(self):
        self.dispatch()

    def reply(self, status, headers, mime, body):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(status)
        for name, value in [("Content-Type", mime), ("Content-Length", str(len(data))), ("Cache-Control", "no-store"), ("Connection", "close"), *headers]:
            self.send_header(name, value)
        self.end_headers()
        try:
            self.wfile.write(data)
        except (BrokenPipeError, ConnectionResetError):
            pass
        self.close_connection = True

    def dispatch(self):
        parts = urlsplit(self.path).path.split("/", 3)
        if len(parts) != 4 or parts[1] != "r" or parts[2] not in self.server.corpus.runs:
            self.reply(404, [], "text/plain", "unknown owned run")
            return
        run, path = self.server.corpus.runs[parts[2]], "/" + parts[3]
        if path == "/state":
            self.reply(200, [], "application/json", json.dumps(run.state()))
            return
        origin = self.server.corpus.main if self.server.origin == "main" else self.server.corpus.other
        authority = self.headers.get("Host", urlsplit(origin).netloc)
        row = {"url": "http://" + authority + self.path, "serverOrigin": origin,
               "method": self.command, "atNs": time.monotonic_ns(), "headers": dict(self.headers.items()), "peerPort": self.client_address[1]}
        with run.guard:
            run.records.append(row)
        if path in ("/beacon", "/report"):
            length = int(self.headers.get("Content-Length", "0"))
            if length > 16384:
                self.reply(413, [], "text/plain", "bounded body")
                return
            value = json.loads(self.rfile.read(length) or b"null")
            if path == "/beacon":
                if not isinstance(value, dict) or value.get("run") != run.id or value.get("nonce") != run.nonce:
                    self.reply(403, [], "text/plain", "bad server nonce")
                    return
                with run.guard:
                    run.beacons.append(value)
            row["status"] = 204
            self.reply(204, [], "text/plain", "")
            return
        if path == "/hold.mjs":
            run.entered.set()
            self.connection.settimeout(40)
            try:
                if self.connection.recv(1) == b"":
                    run.closed.set()
            except OSError:
                pass
            return
        status, headers, mime, body = run.route(self.server.origin, path)
        row.update(status=status, bytes=len(body.encode()), sourceSha256=digest(body), mime=mime)
        with run.guard:
            run.sources[row["url"]] = {"sha256": digest(body), "bytes": len(body.encode()), "mime": mime, "status": status}
        self.reply(status, headers, mime, body)


class Corpus:
    def __init__(self):
        self.runs = {}
        self.servers = [http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler) for _ in range(2)]
        self.main = "http://127.0.0.1:" + str(self.servers[0].server_port)
        self.other = "http://127.0.0.1:" + str(self.servers[1].server_port)
        self.threads = []
        for origin, server in zip(("main", "other"), self.servers):
            server.corpus, server.origin, server.daemon_threads = self, origin, True
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            self.threads.append(thread)

    def new(self, case, engine):
        run = Run(self, case, engine)
        self.runs[run.id] = run
        return run

    def close(self):
        for server in self.servers:
            server.shutdown(); server.server_close()
        for thread in self.threads:
            thread.join(timeout=2)
