#!/usr/bin/env node
// Explicit adapter for the legacy cookie-map solver envelope.
import { isIP } from "node:net";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import {
  LIMITS,
  cookieRecord,
  encodeOutput,
  headers,
  httpUrl,
  parseArgs,
  parseRequest,
  run,
} from "./managed.mjs";

const KEYS = new Set([
  "version",
  "url",
  "vendor",
  "userAgent",
  "proxy",
  "timeoutMs",
  "waitMs",
  "profile",
]);

function fail(code) {
  throw new Error(`legacy_sidecar: ${code}`);
}

export function legacyRequest(value) {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail("invalid_request");
  if (Object.keys(value).some((key) => !KEYS.has(key))) fail("unknown_request_field");
  const modern = { version: value.version === undefined ? 1 : value.version, url: value.url };
  for (const key of ["vendor", "userAgent", "proxy", "timeoutMs", "waitMs", "profile"]) {
    if (value[key] !== undefined && value[key] !== null) modern[key] = value[key];
  }
  return parseRequest(modern);
}

export async function readLegacyInput(stream) {
  const chunks = [];
  let bytes = 0;
  for await (const chunk of stream) {
    const part = Buffer.from(chunk);
    bytes += part.length;
    if (bytes > LIMITS.inputBytes) fail("input_too_large");
    chunks.push(part);
  }
  let value;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat(chunks)));
  } catch {
    fail("invalid_json");
  }
  return legacyRequest(value);
}

function secureUrl(url) {
  if (url.protocol === "https:") return true;
  const host = url.hostname.replace(/^\[|\]$/gu, "");
  if (host === "localhost" || host.endsWith(".localhost") || host === "::1") return true;
  return isIP(host) === 4 && host.startsWith("127.");
}

function cookiePathMatches(path, cookiePath) {
  if (!path.startsWith(cookiePath)) return false;
  return path === cookiePath || cookiePath.endsWith("/") || path[cookiePath.length] === "/";
}

function liveCookie(cookie, url, nowSeconds) {
  if (cookie.expires !== -1 && cookie.expires <= nowSeconds) return undefined;
  if (cookie.secure && !secureUrl(url)) return undefined;
  if (!cookiePathMatches(url.pathname, cookie.path)) return undefined;
  return cookie;
}

function cookieSnapshot(records, url) {
  if (!Array.isArray(records) || records.length > LIMITS.cookies) fail("invalid_cookies");
  return records.map((record) => cookieRecord(record, url.hostname));
}

function selectedCookies(records, url, nowSeconds) {
  const names = new Set();
  const selected = [];
  for (const record of records) {
    const cookie = liveCookie(record, url, nowSeconds);
    if (!cookie) continue;
    if (names.has(cookie.name)) fail("ambiguous_cookie_name");
    names.add(cookie.name);
    selected.push(cookie);
  }
  if (!selected.length) fail("no_live_applicable_cookie");
  return selected;
}

function lifetime(cookies, nowSeconds) {
  const finite = cookies.filter((cookie) => cookie.expires !== -1).map((cookie) => cookie.expires);
  if (!finite.length) return null;
  const milliseconds = (Math.min(...finite) - nowSeconds) * 1000;
  return Math.min(Number.MAX_SAFE_INTEGER, Math.floor(milliseconds));
}

function readyResponse(response) {
  if (!response || response.version !== 1 || !Number.isInteger(response.status))
    fail("invalid_response");
  if (response.status < 200 || response.status > 299) fail("navigation_not_usable");
  if (response.evidence?.navigation !== true || response.evidence?.challengePresent !== false)
    fail("challenge_not_cleared");
}

export function legacyResult(response, requestUrl, nowSeconds = Date.now() / 1000) {
  if (!Number.isFinite(nowSeconds) || nowSeconds < 0) fail("invalid_clock");
  readyResponse(response);
  const url = httpUrl(requestUrl);
  if (httpUrl(response.finalUrl).origin !== url.origin) fail("cross_origin_navigation");
  if (response.evidence.cookieCount !== response.cookies?.length)
    fail("inconsistent_cookie_evidence");
  const cookieRecords = cookieSnapshot(response.cookies, url);
  const applicable = selectedCookies(cookieRecords, url, nowSeconds);
  const cookies = Object.create(null);
  for (const cookie of applicable) cookies[cookie.name] = cookie.value;
  const result = {
    cookies,
    headers: headers(response.headers),
    ttlMs: lifetime(applicable, nowSeconds),
    cookieRecords,
    identity: response.identity,
    evidence: response.evidence,
    finalUrl: response.finalUrl,
    status: response.status,
    protocol: "managed-legacy-v1",
  };
  encodeOutput(result);
  return result;
}

async function readUntilAbort(stream, signal) {
  signal.throwIfAborted();
  let abort;
  try {
    return await Promise.race([
      readLegacyInput(stream),
      new Promise((_, reject) => {
        abort = () => reject(new Error("legacy_sidecar: cancelled"));
        signal.addEventListener("abort", abort, { once: true });
      }),
    ]);
  } finally {
    signal.removeEventListener("abort", abort);
  }
}

export function legacyConfig(args, env = process.env) {
  const config = parseArgs(args);
  const root = env.TURBO_SURF_SIDECAR_PROFILE_ROOT;
  if (root !== undefined) {
    const checked = parseArgs(["--browser", config.browser, "--profile-root", root]).profileRoot;
    if (config.profileRoot && resolve(config.profileRoot) !== resolve(checked))
      fail("conflicting_profile_root");
    config.profileRoot = checked;
  }
  if (!config.profileRoot) fail("missing_owned_profile_root");
  return config;
}

export async function cli(args, io = process, deps = {}) {
  const controller = new AbortController();
  const abort = () => {
    controller.abort();
    io.stdin.destroy();
  };
  io.on("SIGINT", abort);
  io.on("SIGTERM", abort);
  try {
    const config = legacyConfig(args, io.env ?? process.env);
    const request = await readUntilAbort(io.stdin, controller.signal);
    const response = await run(request, config, { ...deps, signal: controller.signal });
    io.stdout.write(`${encodeOutput(legacyResult(response, request.url))}\n`);
    return 0;
  } catch {
    io.stderr.write("legacy_sidecar: navigation_failed\n");
    return 1;
  } finally {
    io.removeListener("SIGINT", abort);
    io.removeListener("SIGTERM", abort);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await cli(process.argv.slice(2));
}
