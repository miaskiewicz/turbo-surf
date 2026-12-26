#!/usr/bin/env python3
"""Real npm metadata only, through an owned SOCKS/registry fixture.

No browser, package install, public DNS target, external registry or TLS override.
Rust unit tests separately bind this child environment/argv contract to production.
This harness proves the selected npm executable's route behavior, not npm ci itself.
"""

import argparse
import asyncio
import hashlib
import ipaddress
import json
import os
import signal
from pathlib import Path
from urllib.parse import urlsplit


PACKAGE = "turbo-surf-owned-proxy-fixture"
MAX_OUTPUT = 65536
PROXY_KEYS = (
    "HTTP_PROXY", "HTTPS_PROXY", "http_proxy", "https_proxy",
    "npm_config_proxy", "npm_config_https_proxy", "NPM_CONFIG_PROXY", "NPM_CONFIG_HTTPS_PROXY",
)
NO_PROXY_KEYS = ("NO_PROXY", "no_proxy", "npm_config_noproxy", "NPM_CONFIG_NOPROXY")


def child_contract(env, proxy, fixed):
    """Match the production contract; preserve all other inherited settings."""
    child = dict(env)
    effective = "socks5h:" + proxy.split(":", 1)[1] if fixed and urlsplit(proxy).scheme == "socks5" else proxy
    for key in PROXY_KEYS:
        child[key] = effective
    child.update({
        "PLAYWRIGHT_SKIP_BROWSER_DOWNLOAD": "1",
        "PATCHRIGHT_SKIP_BROWSER_DOWNLOAD": "1",
        "npm_config_update_notifier": "false",
    })
    if fixed:
        for key in NO_PROXY_KEYS:
            child[key] = ""
        if urlsplit(proxy).scheme == "socks4":
            inherited = child.get("NODE_OPTIONS", "")
            child["NODE_OPTIONS"] = inherited + (" " if inherited else "") + "--dns-result-order=ipv4first"
    return child


def packument(version):
    return json.dumps({
        "name": PACKAGE,
        "dist-tags": {"latest": version},
        "versions": {version: {"name": PACKAGE, "version": version}},
    }).encode()


async def http_reply(reader, writer, version, requests):
    head = await reader.readuntil(b"\r\n\r\n")
    assert len(head) <= 16384, "HTTP request exceeded fixture bounds"
    first = head.split(b"\r\n", 1)[0].decode("ascii")
    requests.append(first)
    method, target, _ = first.split(" ", 2)
    assert method == "GET" and urlsplit(target).path == f"/{PACKAGE}", f"unexpected fixture request: {first}"
    body = packument(version)
    writer.write(
        b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nCache-Control: no-store\r\n"
        + f"Content-Length: {len(body)}\r\nConnection: close\r\n\r\n".encode()
        + body
    )
    await writer.drain()


async def cstring(reader):
    value = await reader.readuntil(b"\0")
    assert len(value) <= 1025, "SOCKS string exceeded fixture bounds"
    return value[:-1]


async def socks4(reader, writer, first, record):
    assert first == b"\x04"
    command = await reader.readexactly(1)
    port = int.from_bytes(await reader.readexactly(2), "big")
    address = await reader.readexactly(4)
    userid = await cstring(reader)
    assert command == b"\x01", "SOCKS4 command must be CONNECT"
    assert not userid, "SOCKS4 cases do not claim password authentication"
    if address[:3] == b"\0\0\0" and address[3] != 0:
        host = (await cstring(reader)).decode("ascii")
        kind = "domain"
    else:
        host = str(ipaddress.IPv4Address(address))
        kind = "ipv4"
    record.update({"version": 4, "target": host, "kind": kind, "port": port})
    writer.write(b"\x00\x5a" + port.to_bytes(2, "big") + address)
    await writer.drain()


async def socks5(reader, writer, first, record, reject):
    assert first == b"\x05"
    methods = await reader.readexactly((await reader.readexactly(1))[0])
    selected = 0
    assert selected in methods, "npm did not offer required authentication method"
    writer.write(bytes((5, selected)))
    await writer.drain()
    header = await reader.readexactly(4)
    assert header[:3] == b"\x05\x01\x00", "SOCKS5 command must be CONNECT"
    if header[3] == 1:
        host = str(ipaddress.IPv4Address(await reader.readexactly(4)))
        kind = "ipv4"
    elif header[3] == 4:
        host = str(ipaddress.IPv6Address(await reader.readexactly(16)))
        kind = "ipv6"
    else:
        assert header[3] == 3, "unsupported SOCKS address type"
        host = (await reader.readexactly((await reader.readexactly(1))[0])).decode("ascii")
        kind = "domain"
    port = int.from_bytes(await reader.readexactly(2), "big")
    record.update({"version": 5, "target": host, "kind": kind, "port": port})
    code = 5 if reject else 0
    writer.write(bytes((5, code, 0, 1, 127, 0, 0, 1)) + port.to_bytes(2, "big"))
    await writer.drain()
    if reject:
        record["connectRejected"] = True
        return False
    return True


async def capped(pipe):
    output = bytearray()
    while chunk := await pipe.read(8192):
        output.extend(chunk)
        assert len(output) <= MAX_OUTPUT, "npm fixture output exceeded cap"
    return bytes(output)


async def run_npm(argv, cwd, env):
    process = await asyncio.create_subprocess_exec(
        *argv, cwd=cwd, env=env, stdout=asyncio.subprocess.PIPE, stderr=asyncio.subprocess.PIPE,
        start_new_session=os.name != "nt",
    )
    try:
        status, stdout, stderr = await asyncio.wait_for(
            asyncio.gather(process.wait(), capped(process.stdout), capped(process.stderr)), 15,
        )
        return status, stdout, stderr
    finally:
        if process.returncode is None:
            if os.name != "nt":
                os.killpg(process.pid, signal.SIGKILL)
            else:
                process.kill()
            await process.wait()


async def run_case(npm, output, name, scheme, fixed=True, reject=False):
    root = output / name
    root.mkdir(parents=True, exist_ok=False)
    # These are deliberate test-only conflicting host/project settings.
    (root / "package.json").write_text(json.dumps({"name": "owned-npm-route-fixture", "private": True}))
    (root / ".npmrc").write_text("noproxy=localhost\n")
    userconfig = root / "fixture-user.npmrc"
    userconfig.write_text("noproxy=localhost\n")
    baseline = dict(os.environ)
    baseline.update({key: "localhost" for key in NO_PROXY_KEYS})
    baseline["npm_config_userconfig"] = str(userconfig)
    baseline["NPM_CONFIG_USERCONFIG"] = str(userconfig)
    handlers = set()
    failures = []
    proxied = []
    proxy_requests = []
    direct_requests = []
    writers = set()

    def handler(action):
        async def serve(reader, writer):
            task = asyncio.current_task()
            handlers.add(task)
            writers.add(writer)
            try:
                await asyncio.wait_for(action(reader, writer), 5)
            except Exception as error:
                failures.append(type(error).__name__ + ": " + str(error))
            finally:
                writer.close()
                try:
                    await writer.wait_closed()
                except (ConnectionError, OSError):
                    pass
                writers.discard(writer)
                handlers.discard(task)
        return serve

    async def direct(reader, writer):
        await http_reply(reader, writer, "0.0.0", direct_requests)

    trap4 = await asyncio.start_server(handler(direct), "127.0.0.1", 0, limit=16384)
    target_port = trap4.sockets[0].getsockname()[1]
    trap6 = None
    try:
        trap6 = await asyncio.start_server(handler(direct), "::1", target_port, limit=16384)
    except OSError:
        pass  # IPv4 trap still detects direct fallback on an IPv4-only host.

    async def proxy(reader, writer):
        record = {}
        proxied.append(record)
        first = await reader.readexactly(1)
        if scheme.startswith("socks4"):
            await socks4(reader, writer, first, record)
        elif not await socks5(reader, writer, first, record, reject):
            return
        assert record["port"] == target_port
        if scheme in ("socks5", "socks5h"):
            assert record["kind"] == "domain" and record["target"] == "localhost"
        else:
            assert ipaddress.ip_address(record["target"]).is_loopback
        if scheme == "socks4":
            assert record["kind"] == "ipv4", "SOCKS4 requires an IPv4 lookup result"
        # The owned proxy serves the owned registry response in this tunnel.
        # It never connects to the trap destination; any trap accept is bypass.
        await http_reply(reader, writer, "1.0.0", proxy_requests)

    proxy_server = await asyncio.start_server(handler(proxy), "127.0.0.1", 0, limit=16384)
    proxy_port = proxy_server.sockets[0].getsockname()[1]
    proxy_url = f"{scheme}://127.0.0.1:{proxy_port}/"
    env = child_contract(baseline, proxy_url, fixed)
    argv = [
        npm, "view", PACKAGE, "version", "--json", "--ignore-scripts", "--no-audit", "--no-fund",
        "--loglevel=error", "--prefer-online", "--fetch-retries=0", "--fetch-timeout=5000",
        "--registry", f"http://localhost:{target_port}/", "--cache", str(root / "npm-cache"),
    ]
    if fixed:
        argv.append("--noproxy=")
    try:
        status, stdout, stderr = await run_npm(argv, root, env)
        if not fixed:
            assert status == 0 and json.loads(stdout) == "0.0.0", "negative control must reach direct trap"
            assert direct_requests and not proxied, "negative control did not prove the inherited bypass"
        elif reject:
            assert status != 0, "rejected SOCKS connection must fail"
            assert proxied and all(item.get("connectRejected") and item.get("kind") == "domain" for item in proxied)
            assert not direct_requests, "failed proxy connection fell back to direct"
        else:
            assert status == 0 and json.loads(stdout) == "1.0.0", "npm did not receive proxied registry metadata"
            assert proxied and proxy_requests and not direct_requests, "npm bypassed explicit proxy"
        assert not failures, failures
        result = {
            "name": name, "scheme": scheme, "effectiveScheme": urlsplit(env["HTTP_PROXY"]).scheme,
            "fixedContract": fixed, "connectRejected": reject,
            "npmExit": status, "stdoutSha256": hashlib.sha256(stdout).hexdigest(),
            "stderrSha256": hashlib.sha256(stderr).hexdigest(),
            "proxyHandshakes": proxied, "proxyRequests": proxy_requests,
            "directRequests": direct_requests, "nodeOptionsPrefixPreserved":
                env.get("NODE_OPTIONS", "").startswith(baseline.get("NODE_OPTIONS", "")),
            "packageInstalled": False, "browserRun": False, "publicNetworkTarget": False,
        }
        (root / "PASS.json").write_text(json.dumps(result, indent=2) + "\n")
        return result
    finally:
        for server in (proxy_server, trap4, trap6):
            if server:
                server.close()
                await server.wait_closed()
        for writer in list(writers):
            writer.close()
        for task in list(handlers):
            task.cancel()
        await asyncio.gather(*list(handlers), return_exceptions=True)


async def main(args):
    output = Path(args.out).resolve()
    output.mkdir(parents=True, exist_ok=False)
    results = []
    for name, scheme, fixed, reject in [
        ("old-no-proxy-control", "socks5", False, False),
        ("socks4-local-dns", "socks4", True, False),
        ("socks5-public-proxy-dns", "socks5", True, False),
        ("socks5h-proxy-dns", "socks5h", True, False),
        ("socks5h-connect-rejection", "socks5h", True, True),
    ]:
        result = await run_case(args.npm, output, name, scheme, fixed, reject)
        results.append(result)
        print(json.dumps({"case": name, "pass": True}), flush=True)
    receipt = {"kind": "owned localhost npm metadata route acceptance", "cases": results,
               "limits": ["No production npm ci/package install", "No browser acceptance", "No remote registry"]}
    (output / "PASS.json").write_text(json.dumps(receipt, indent=2) + "\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--npm", default="npm")
    parser.add_argument("--out", required=True)
    asyncio.run(main(parser.parse_args()))
