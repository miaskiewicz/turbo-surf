#!/usr/bin/env node
// Opt-in browser navigation. Cookie presence is never clearance proof.
import { mkdtemp, rm } from "node:fs/promises";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { isAbsolute, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { observeUserAgentData } from "./profile-observations.mjs";

export const LIMITS = Object.freeze({
  inputBytes: 1024 * 1024,
  outputBytes: 1024 * 1024,
  cookies: 512,
  timeoutMs: 120000,
  waitMs: 10000,
  closeMs: 2000,
  profileBytes: 16384,
  profileApplicationBytes: 32768,
});

// The patchright driver already masks the obvious automation leaks, but a few
// anti-bot vendors look for extras the driver does not touch. Inject them as
// the first script every page sees — plain overrides, no behavioral spoofing.
// `MANUAL_INJECTIONS` is the honest list the hardening report carries.
export const MANUAL_INJECTIONS = Object.freeze([
  "navigator.webdriver=undefined",
  "cdc_* driver globals removed",
  "window.chrome.runtime placeholder",
]);
export const ANTI_AUTOMATION_SCRIPT = `
try {
  Object.defineProperty(Navigator.prototype, 'webdriver', { get: () => undefined, configurable: true });
} catch (_) { /* best-effort */ }
try {
  for (const key of Object.getOwnPropertyNames(window)) {
    if (/^cdc_/.test(key)) delete window[key];
  }
} catch (_) { /* best-effort */ }
try {
  if (!window.chrome || typeof window.chrome !== 'object') {
    Object.defineProperty(window, 'chrome', { value: { runtime: {} }, configurable: true, writable: false });
  } else if (!window.chrome.runtime) {
    try { window.chrome.runtime = {}; } catch (_) { /* best-effort */ }
  }
} catch (_) { /* best-effort */ }
`;
const HEADER_NAMES = new Set(["user-agent", "accept", "accept-language"]);
const CLIENT_HINT_NAMES = new Set([
  "sec-ch-ua",
  "sec-ch-ua-mobile",
  "sec-ch-ua-platform",
  "sec-ch-ua-platform-version",
  "sec-ch-ua-arch",
  "sec-ch-ua-bitness",
  "sec-ch-ua-model",
  "sec-ch-ua-full-version",
  "sec-ch-ua-full-version-list",
  "sec-ch-ua-wow64",
]);
const REQUEST_KEYS = new Set([
  "version",
  "url",
  "vendor",
  "userAgent",
  "proxy",
  "timeoutMs",
  "waitMs",
  "cookies",
  "headers",
  "profile",
]);

function fail(code) {
  throw new Error(`managed_sidecar: ${code}`);
}

function object(value, code) {
  if (!value || typeof value !== "object" || Array.isArray(value)) fail(code);
  return value;
}

function hasControls(value) {
  for (const char of value) {
    const code = char.codePointAt(0);
    if (code < 32 || code === 127) return true;
  }
  return false;
}

function text(value, max, code) {
  if (typeof value !== "string" || !value || Buffer.byteLength(value) > max) fail(code);
  if (hasControls(value)) fail(code);
  return value;
}

function integer(value, fallback, min, max, code) {
  if (value === undefined) return fallback;
  if (!Number.isSafeInteger(value) || value < min || value > max) fail(code);
  return value;
}

export function httpUrl(value) {
  text(value, 16384, "invalid_url");
  let url;
  try {
    url = new URL(value);
  } catch {
    fail("invalid_url");
  }
  if (!["http:", "https:"].includes(url.protocol) || url.username || url.password)
    fail("invalid_url");
  return url;
}

export function proxyOptions(value) {
  if (value === undefined) return undefined;
  text(value, 4096, "invalid_proxy");
  if (value.trim() !== value || value.includes("\\")) fail("invalid_proxy");
  let url;
  try {
    url = new URL(value);
  } catch {
    fail("invalid_proxy");
  }
  if (!["http:", "https:", "socks4:", "socks5:", "socks5h:"].includes(url.protocol))
    fail("invalid_proxy");
  if (!url.hostname || (url.pathname && url.pathname !== "/") || url.search || url.hash)
    fail("invalid_proxy");
  const auth = proxyAuth(url, value);
  const scheme = url.protocol === "socks5h:" ? "socks5:" : url.protocol;
  const host = url.protocol.startsWith("socks") ? socksAuthority(url) : url.host;
  return { server: `${scheme}//${host}`, bypass: "<-loopback>", ...auth };
}

function socksAuthority(url) {
  let host;
  try {
    host = new URL(`http://${url.host}/`).hostname;
  } catch {
    fail("invalid_proxy");
  }
  return `${host}${url.port ? `:${url.port}` : ""}`;
}

function proxyAuth(url, source) {
  const authority = source.slice(source.indexOf("://") + 3).split(/[/?#]/u, 1)[0];
  if (url.protocol.startsWith("socks") && authority.includes("@")) fail("unsupported_socks_auth");
  let username;
  let password;
  try {
    username = decodeURIComponent(url.username);
    password = decodeURIComponent(url.password);
  } catch {
    fail("invalid_proxy");
  }
  if (hasControls(username + password)) fail("invalid_proxy");
  const result = {};
  if (username || password) Object.assign(result, { username, password });
  return result;
}

export function headers(value = {}) {
  object(value, "invalid_headers");
  const result = {};
  for (const [name, entry] of Object.entries(value)) {
    const key = name.toLowerCase();
    if (!HEADER_NAMES.has(key) || Object.hasOwn(result, key)) fail("invalid_headers");
    result[key] = text(entry, 4096, "invalid_headers");
  }
  return result;
}

function sameCookieHost(domain, host, hostOnly) {
  const base = domain.replace(/^\./u, "").toLowerCase();
  if (hostOnly) return base === host;
  return base === host || host.endsWith(`.${base}`);
}

function cookieFlags(cookie) {
  if (typeof cookie.secure !== "boolean" || typeof cookie.httpOnly !== "boolean")
    fail("invalid_cookie");
  if (typeof cookie.hostOnly !== "boolean") fail("invalid_cookie");
  if (!["Lax", "Strict", "None"].includes(cookie.sameSite)) fail("invalid_cookie");
  if (!Number.isFinite(cookie.expires) || (cookie.expires !== -1 && cookie.expires < 0))
    fail("invalid_cookie");
  if (cookie.sameSite === "None" && !cookie.secure) fail("invalid_cookie");
}

function cookieNameValue(cookie) {
  const name = text(cookie.name, 256, "invalid_cookie");
  if (!/^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/u.test(name)) fail("invalid_cookie");
  if (
    typeof cookie.value !== "string" ||
    !/^[\x21\x23-\x2b\x2d-\x3a\x3c-\x5b\x5d-\x7e]*$/u.test(cookie.value)
  )
    fail("invalid_cookie");
  if (Buffer.byteLength(cookie.value) > 4096) fail("invalid_cookie");
  return name;
}

function cookiePrefix(cookie, name, domain, path) {
  if (cookie.hostOnly && domain.startsWith(".")) fail("invalid_cookie");
  if (name.startsWith("__Secure-") && !cookie.secure) fail("invalid_cookie");
  if (name.startsWith("__Host-") && (!cookie.secure || !cookie.hostOnly || path !== "/"))
    fail("invalid_cookie");
}

export function cookieRecord(value, host) {
  const cookie = object(value, "invalid_cookie");
  if (cookie.partitionKey !== undefined) fail("partitioned_cookie_unsupported");
  const name = cookieNameValue(cookie);
  const domain = text(cookie.domain, 253, "invalid_cookie").toLowerCase();
  const base = domain.replace(/^\./u, "");
  try {
    if (new URL(`https://${base}`).hostname !== base) fail("invalid_cookie");
  } catch {
    fail("invalid_cookie");
  }
  const path = text(cookie.path, 4096, "invalid_cookie");
  if (!path.startsWith("/") || path.includes(";")) fail("invalid_cookie");
  cookieFlags(cookie);
  if (!sameCookieHost(domain, host, cookie.hostOnly)) fail("cookie_outside_origin");
  cookiePrefix(cookie, name, domain, path);
  return {
    name,
    value: cookie.value,
    domain,
    path,
    expires: cookie.expires,
    secure: cookie.secure,
    httpOnly: cookie.httpOnly,
    sameSite: cookie.sameSite,
    hostOnly: cookie.hostOnly,
  };
}

function proxyForTarget(value, url) {
  const proxy = proxyOptions(value);
  if (proxy?.server.startsWith("socks4:") && url.hostname.startsWith("["))
    fail("unsupported_socks4_ipv6_target");
  return proxy;
}

function profileObject(value, keys) {
  object(value, "invalid_profile");
  if (Object.keys(value).some((key) => !keys.includes(key))) fail("invalid_profile");
  return value;
}

function profileText(value, max = 256, empty = false) {
  if (empty && value === "") return value;
  return text(value, max, "invalid_profile");
}

function profileNumber(value, min, max, whole = false) {
  if (!Number.isFinite(value) || value < min || value > max) fail("invalid_profile");
  if (whole && !Number.isSafeInteger(value)) fail("invalid_profile");
  return value;
}

function profileBoolean(value) {
  if (typeof value !== "boolean") fail("invalid_profile");
  return value;
}

function profileList(value, max, validate) {
  if (!Array.isArray(value) || value.length > max) fail("invalid_profile");
  return value.map(validate);
}

function profileDimensions(value, max) {
  profileObject(value, ["width", "height"]);
  return {
    width: profileNumber(value.width, 1, max, true),
    height: profileNumber(value.height, 1, max, true),
  };
}

function profileNative(value) {
  profileObject(value, ["chromeMajor", "fullVersion"]);
  const chromeMajor = profileNumber(value.chromeMajor, 1, 10000, true);
  const fullVersion = profileText(value.fullVersion);
  if (!/^\d+\.\d+\.\d+\.\d+$/u.test(fullVersion)) fail("invalid_profile");
  if (Number.parseInt(fullVersion, 10) !== chromeMajor) fail("invalid_profile");
  return { chromeMajor, fullVersion };
}

function profileBrands(value) {
  return profileList(value, 8, (entry) => {
    profileObject(entry, ["brand", "version"]);
    return { brand: profileText(entry.brand), version: profileText(entry.version) };
  });
}

function profileAgentData(value) {
  const strings = ["platform", "platformVersion", "architecture", "bitness", "model"];
  profileObject(value, [...strings, "brands", "fullVersionList", "mobile", "wow64"]);
  return {
    ...Object.fromEntries(strings.map((key) => [key, profileText(value[key], 256, true)])),
    brands: profileBrands(value.brands),
    fullVersionList: profileBrands(value.fullVersionList),
    mobile: profileBoolean(value.mobile),
    wow64: profileBoolean(value.wow64),
  };
}

function profileRequested(value) {
  const validators = {
    languages: (entry) => profileList(entry, 8, (language) => profileText(language)),
    vendor: (entry) => profileText(entry, 256, true),
    hardwareConcurrency: (entry) => profileNumber(entry, 1, 256, true),
    deviceMemory: (entry) => profileNumber(entry, 0.25, 32),
    maxTouchPoints: (entry) => profileNumber(entry, 0, 32, true),
    screen: (entry) => profileDimensions(entry, 32768),
    colorDepth: (entry) => profileNumber(entry, 1, 64, true),
    pixelDepth: (entry) => profileNumber(entry, 1, 64, true),
  };
  profileObject(value, Object.keys(validators));
  return Object.fromEntries(
    Object.entries(value).map(([key, entry]) => [key, validators[key](entry)]),
  );
}

function profileProvenance(value) {
  object(value, "invalid_profile");
  const entries = Object.entries(value);
  if (entries.length > 64) fail("invalid_profile");
  for (const [key, entry] of entries) {
    if (!/^[A-Za-z][A-Za-z0-9_.-]{0,127}$/u.test(key)) fail("invalid_profile");
    if (["constructor", "prototype", "__proto__"].includes(key)) fail("invalid_profile");
    profileText(entry);
  }
  return Object.fromEntries(entries);
}

function profileLocale(value) {
  profileText(value);
  try {
    Intl.getCanonicalLocales(value);
    return value;
  } catch {
    fail("invalid_profile");
  }
}

export function parseProfile(value) {
  if (value === undefined) return undefined;
  profileObject(value, [
    "version",
    "native",
    "userAgent",
    "acceptLanguage",
    "locale",
    "platform",
    "viewport",
    "deviceScaleFactor",
    "userAgentData",
    "requested",
    "unsupported",
    "provenance",
  ]);
  if (value.version !== 1) fail("unsupported_profile_version");
  const encoded = JSON.stringify(value);
  if (Buffer.byteLength(encoded) > LIMITS.profileBytes) fail("profile_too_large");
  const userAgent = profileText(value.userAgent, 1024);
  const acceptLanguage = profileText(value.acceptLanguage, 1024);
  if (!/^[\x20-\x7e]+$/u.test(userAgent + acceptLanguage)) fail("invalid_profile");
  const result = {
    version: 1,
    native: profileNative(value.native),
    userAgent,
    acceptLanguage,
    platform: profileText(value.platform, 256, true),
    deviceScaleFactor: profileNumber(value.deviceScaleFactor, 0.1, 8),
    userAgentData: profileAgentData(value.userAgentData),
    requested: profileRequested(value.requested),
    unsupported: profileList(value.unsupported, 64, (entry) => profileText(entry)),
    provenance: profileProvenance(value.provenance),
  };
  if (value.locale !== undefined) result.locale = profileLocale(value.locale);
  if (value.viewport !== undefined) result.viewport = profileDimensions(value.viewport, 16384);
  return result;
}

function profileHeaders(profile, requestHeaders, userAgent) {
  if (!profile) return userAgent;
  if (userAgent !== undefined && userAgent !== profile.userAgent)
    fail("conflicting_profile_user_agent");
  const language = requestHeaders["accept-language"];
  if (language !== undefined && language !== profile.acceptLanguage)
    fail("conflicting_profile_language");
  requestHeaders["accept-language"] = profile.acceptLanguage;
  return profile.userAgent;
}

function healthRequest(value) {
  if (Object.keys(value).some((key) => !["version", "action", "timeoutMs"].includes(key)))
    fail("invalid_health_request");
  if (value.version !== 1) fail("unsupported_version");
  return {
    version: 1,
    action: "health",
    timeoutMs: integer(value.timeoutMs, 30000, 1, LIMITS.timeoutMs, "invalid_timeout"),
  };
}

export function parseRequest(value) {
  object(value, "invalid_request");
  if (value.action === "health") return healthRequest(value);
  if (Object.keys(value).some((key) => !REQUEST_KEYS.has(key))) fail("unknown_request_field");
  if (value.version !== 1) fail("unsupported_version");
  const url = httpUrl(value.url);
  const requestHeaders = headers(value.headers);
  let userAgent =
    value.userAgent === undefined
      ? requestHeaders["user-agent"]
      : text(value.userAgent, 1024, "invalid_user_agent");
  if (userAgent !== undefined) {
    text(userAgent, 1024, "invalid_user_agent");
    if (!/^[\x20-\x7e]+$/u.test(userAgent)) fail("invalid_user_agent");
  }
  if (
    value.userAgent !== undefined &&
    requestHeaders["user-agent"] &&
    requestHeaders["user-agent"] !== userAgent
  )
    fail("conflicting_user_agent");
  const profile = parseProfile(value.profile);
  userAgent = profileHeaders(profile, requestHeaders, userAgent);
  if (value.vendor !== undefined) text(value.vendor, 128, "invalid_vendor");
  const cookies = value.cookies ?? [];
  if (!Array.isArray(cookies) || cookies.length > LIMITS.cookies) fail("invalid_cookies");
  return {
    version: 1,
    url: url.href,
    vendor: value.vendor,
    userAgent,
    profile,
    proxy: proxyForTarget(value.proxy, url),
    timeoutMs: integer(value.timeoutMs, 30000, 1, LIMITS.timeoutMs, "invalid_timeout"),
    waitMs: integer(value.waitMs, 500, 0, LIMITS.waitMs, "invalid_wait"),
    cookies: cookies.map((cookie) => cookieRecord(cookie, url.hostname)),
    headers: requestHeaders,
  };
}

export function parseArgs(args) {
  const config = { headless: true, nativeMajor: 158 };
  const allowed = new Set(["--browser", "--headless", "--profile-root", "--native-major"]);
  const seen = new Set();
  for (let index = 0; index < args.length; index += 2) {
    const key = args[index];
    const value = args[index + 1];
    if (!allowed.has(key) || seen.has(key) || value === undefined) fail("invalid_arguments");
    seen.add(key);
    if (key === "--browser") config.browser = value;
    if (key === "--profile-root") config.profileRoot = value;
    if (key === "--native-major")
      config.nativeMajor = integer(Number(value), 158, 1, 10000, "invalid_native_major");
    if (key === "--headless") {
      if (!["true", "false"].includes(value)) fail("invalid_headless");
      config.headless = value === "true";
    }
  }
  if (!config.browser || !isAbsolute(config.browser)) fail("missing_browser_path");
  text(config.browser, 16384, "invalid_browser_path");
  if (config.profileRoot && !isAbsolute(config.profileRoot)) fail("invalid_profile_path");
  if (config.profileRoot) text(config.profileRoot, 16384, "invalid_profile_path");
  return config;
}

export async function readInput(stream) {
  const chunks = [];
  let bytes = 0;
  for await (const chunk of stream) {
    const buffer = Buffer.from(chunk);
    bytes += buffer.length;
    if (bytes > LIMITS.inputBytes) fail("input_too_large");
    chunks.push(buffer);
  }
  let value;
  try {
    value = JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(Buffer.concat(chunks)));
  } catch {
    fail("invalid_json");
  }
  return parseRequest(value);
}

export function encodeOutput(value) {
  const output = JSON.stringify(value);
  if (Buffer.byteLength(output) > LIMITS.outputBytes) fail("output_too_large");
  return output;
}

export function challengePresent(html, finalUrl, status) {
  if ([403, 429, 503].includes(status)) return true;
  return /\/cdn-cgi\/challenge|\/sorry\/|captcha|verify (?:you are|that you are) human|access denied|checking your browser/iu.test(
    `${finalUrl}\n${html}`,
  );
}

function browserCookie(cookie, host) {
  const candidate = { ...cookie, hostOnly: !cookie.domain.startsWith(".") };
  if (!sameCookieHost(candidate.domain, host, candidate.hostOnly)) return undefined;
  return cookieRecord(candidate, host);
}

function seedCookie(cookie) {
  const { hostOnly, ...result } = cookie;
  if (!hostOnly && !result.domain.startsWith(".")) result.domain = `.${result.domain}`;
  return result;
}

export function identity(version, userAgent, requestedUserAgent, nativeMajor) {
  if (typeof version !== "string" || !/^\d+\.\d+\.\d+\.\d+$/u.test(version))
    fail("invalid_browser_version");
  const browserMajor = Number.parseInt(version, 10);
  if (!Number.isSafeInteger(browserMajor) || browserMajor < 1) fail("invalid_browser_version");
  const requestedMajor = requestedUserAgent?.match(/(?:Chrome|Chromium)\/(\d+)/u)?.[1];
  const majorMatch =
    browserMajor === nativeMajor &&
    (requestedUserAgent === undefined || Number(requestedMajor) === browserMajor);
  return {
    browserVersion: version,
    browserMajor,
    actualUserAgent: userAgent,
    requestedUserAgent: requestedUserAgent ?? null,
    nativeMajor,
    majorMatch,
    profileMatch: false,
    profileStatus: "not_certified",
  };
}

export function browserProfile(root = globalThis) {
  function navigatorValues(nav) {
    const values = nav ?? {};
    const plugins = Array.from(values.plugins ?? [])
      .slice(0, 16)
      .map((plugin) => String(plugin.name).slice(0, 256));
    return {
      webdriver: values.webdriver ?? null,
      userAgent: values.userAgent ?? null,
      platform: values.platform ?? null,
      language: values.language ?? null,
      plugins,
      permissionsAvailable: typeof values.permissions?.query === "function",
    };
  }
  function graphics(document) {
    try {
      const gl = document?.createElement("canvas").getContext("webgl");
      const debug = gl?.getExtension("WEBGL_debug_renderer_info");
      if (debug)
        return {
          vendor: String(gl.getParameter(debug.UNMASKED_VENDOR_WEBGL)).slice(0, 256),
          renderer: String(gl.getParameter(debug.UNMASKED_RENDERER_WEBGL)).slice(0, 256),
        };
    } catch {
      /* Unsupported graphics remains explicit. */
    }
    return null;
  }
  return {
    ...navigatorValues(root.navigator),
    webgl: graphics(root.document),
    chromeRuntimeAvailable: typeof root.chrome?.runtime === "object",
  };
}

export function profileObservations(root = globalThis) {
  function number(value) {
    return Number.isFinite(value) ? value : null;
  }
  function string(value) {
    return typeof value === "string" && value.length <= 1024 ? value : null;
  }
  const nav = root.navigator ?? {};
  const screen = root.screen ?? {};
  return {
    userAgent: string(nav.userAgent),
    platform: string(nav.platform),
    language: string(nav.language),
    languages:
      Array.isArray(nav.languages) && nav.languages.length <= 8 ? nav.languages.map(string) : null,
    vendor: string(nav.vendor),
    hardwareConcurrency: number(nav.hardwareConcurrency),
    deviceMemory: number(nav.deviceMemory),
    maxTouchPoints: number(nav.maxTouchPoints),
    screen: { width: number(screen.width), height: number(screen.height) },
    colorDepth: number(screen.colorDepth),
    pixelDepth: number(screen.pixelDepth),
    viewport: { width: number(root.innerWidth), height: number(root.innerHeight) },
    deviceScaleFactor: number(root.devicePixelRatio),
  };
}

export async function applyProfile(context, page, profile, signal) {
  if (!profile) return;
  // Keep this session attached until its owned context closes.
  const cdp = await abortable(context.newCDPSession(page), signal);
  await abortable(
    cdp.send("Emulation.setUserAgentOverride", {
      userAgent: profile.userAgent,
      acceptLanguage: profile.acceptLanguage,
      platform: profile.platform,
      userAgentMetadata: profile.userAgentData,
    }),
    signal,
  );
  await abortable(
    cdp.send("Emulation.setDeviceMetricsOverride", {
      width: profile.viewport?.width ?? 0,
      height: profile.viewport?.height ?? 0,
      deviceScaleFactor: profile.deviceScaleFactor,
      mobile: false,
    }),
    signal,
  );
}

export function clientHintHeaders(value) {
  object(value, "invalid_client_hints");
  const result = {};
  for (const [name, entry] of Object.entries(value)) {
    const key = name.toLowerCase();
    if (!CLIENT_HINT_NAMES.has(key)) continue;
    if (Object.hasOwn(result, key) || typeof entry !== "string" || Buffer.byteLength(entry) > 1024)
      fail("invalid_client_hints");
    result[key] = entry;
  }
  return result;
}

function clientHintUrl(request) {
  try {
    return httpUrl(request.url());
  } catch {
    fail("invalid_client_hint_url");
  }
}

async function clientHintRequestHeaders(request, signal) {
  try {
    return await abortable(request.allHeaders(), signal);
  } catch {
    signal.throwIfAborted();
    fail("client_hints_unavailable");
  }
}

export function observeClientHints(page, origin) {
  const resources = [];
  let truncated = false;
  let active = true;
  const observe = (request) => {
    if (!active) return;
    try {
      if (request.isNavigationRequest()) return;
      const url = clientHintUrl(request);
      if (url.origin !== origin) return;
      if (resources.length === 7) {
        truncated = true;
        return;
      }
      resources.push({ request, url: url.href });
    } catch {
      truncated = true;
    }
  };
  const stop = () => {
    if (!active) return;
    active = false;
    page.removeListener("request", observe);
  };
  page.on("request", observe);
  return {
    stop,
    async snapshot(navigation, navigationHeaders, signal) {
      stop();
      const url = clientHintUrl(navigation);
      if (url.origin !== origin) fail("invalid_client_hint_navigation");
      const requests = [
        {
          url: url.href,
          phase: "navigation",
          headers: clientHintHeaders(navigationHeaders),
        },
      ];
      const observed = await Promise.all(
        resources.map(async (entry) => {
          const all = await clientHintRequestHeaders(entry.request, signal);
          return {
            url: entry.url,
            phase: "same-origin-resource",
            headers: clientHintHeaders(all),
          };
        }),
      );
      return { requests: [...requests, ...observed], truncated };
    },
  };
}

async function userAgentDataObservation(page, signal) {
  try {
    return await abortable(page.evaluate(observeUserAgentData, undefined, false), signal);
  } catch {
    signal.throwIfAborted();
    fail("user_agent_data_unavailable");
  }
}

async function pageProfileObservations(page, signal) {
  try {
    return await abortable(page.evaluate(profileObservations, undefined, false), signal);
  } catch {
    signal.throwIfAborted();
    fail("profile_observations_unavailable");
  }
}

function unsupportedProfileFields(profile, observed) {
  const collected = observed.userAgentData?.status === "observed";
  return [
    ...new Set([
      ...profile.unsupported,
      ...Object.keys(profile.requested),
      ...(collected ? [] : ["userAgentData.observation"]),
    ]),
  ].filter((field) => !collected || field !== "userAgentData.observation");
}

function comparedProfile(profile) {
  return {
    userAgent: profile.userAgent,
    platform: profile.platform,
    deviceScaleFactor: profile.deviceScaleFactor,
    ...profile.requested,
    ...(profile.viewport ? { viewport: profile.viewport } : {}),
    ...(profile.locale ? { language: profile.locale } : {}),
  };
}

function compareProfileValue(expected, actual, field, mismatched, unavailable) {
  if (actual === undefined || actual === null) {
    unavailable.push(field);
  } else if (expected && typeof expected === "object" && !Array.isArray(expected)) {
    for (const [key, value] of Object.entries(expected))
      compareProfileValue(value, actual[key], `${field}.${key}`, mismatched, unavailable);
  } else if (JSON.stringify(actual) !== JSON.stringify(expected)) {
    mismatched.push(field);
  }
}

export function profileApplication(profile, observed, requestHeaders, browserVersion) {
  const compared = comparedProfile(profile);
  const mismatched = [];
  const unavailable = [];
  for (const [key, expected] of Object.entries(compared)) {
    compareProfileValue(expected, observed[key], key, mismatched, unavailable);
  }
  if (requestHeaders["user-agent"] !== profile.userAgent) mismatched.push("headers.user-agent");
  if (requestHeaders["accept-language"] !== profile.acceptLanguage)
    mismatched.push("headers.accept-language");
  if (Number.parseInt(browserVersion, 10) !== profile.native.chromeMajor)
    mismatched.push("native.chromeMajor");
  if (browserVersion !== profile.native.fullVersion) mismatched.push("native.fullVersion");
  const applied = {
    userAgent: profile.userAgent,
    acceptLanguage: profile.acceptLanguage,
    platform: profile.platform,
    deviceScaleFactor: profile.deviceScaleFactor,
    userAgentData: profile.userAgentData,
  };
  if (profile.viewport) applied.viewport = profile.viewport;
  if (profile.locale) applied.locale = profile.locale;
  const result = {
    version: 1,
    certified: false,
    status: "commands_accepted_unverified",
    requested: profile,
    applied,
    observed: { ...observed, requestHeaders: headers(requestHeaders), browserVersion },
    unsupported: unsupportedProfileFields(profile, observed),
    mismatched,
    unavailable,
    provenance: profile.provenance,
  };
  if (Buffer.byteLength(JSON.stringify(result)) > LIMITS.profileApplicationBytes)
    fail("profile_application_too_large");
  return result;
}

export async function closeContext(context, timeoutMs = LIMITS.closeMs) {
  if (!context) return;
  let timer;
  try {
    await Promise.race([
      context.close(),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error("managed_sidecar: cleanup_timeout")), timeoutMs);
      }),
    ]);
  } finally {
    clearTimeout(timer);
  }
}

async function abortable(promise, signal) {
  if (signal.aborted) {
    Promise.resolve(promise).catch(() => {});
    signal.throwIfAborted();
  }
  let listener;
  try {
    return await Promise.race([
      promise,
      new Promise((_, reject) => {
        listener = () => reject(signal.reason);
        signal.addEventListener("abort", listener, { once: true });
      }),
    ]);
  } finally {
    signal.removeEventListener("abort", listener);
  }
}

function launchOptions(request, config) {
  const extraHTTPHeaders = { ...request.headers };
  delete extraHTTPHeaders["user-agent"];
  return {
    executablePath: config.browser,
    headless: config.headless,
    timeout: request.timeoutMs,
    viewport: request.profile?.viewport ?? null,
    ...(request.profile?.locale ? { locale: request.profile.locale } : {}),
    acceptDownloads: false,
    chromiumSandbox: true,
    handleSIGINT: false,
    handleSIGTERM: false,
    handleSIGHUP: false,
    proxy: request.proxy,
    userAgent: request.userAgent,
    extraHTTPHeaders,
  };
}

async function collectProfile(
  page,
  response,
  request,
  signal,
  forwarded,
  requestHeaders,
  browserVersion,
  hints,
) {
  if (!request.profile) return undefined;
  const fields = await pageProfileObservations(page, signal);
  const userAgentData = await userAgentDataObservation(page, signal);
  const clientHints = await hints.snapshot(response.request(), requestHeaders, signal);
  return profileApplication(
    request.profile,
    { ...fields, userAgentData, clientHints, observationRealm: "page-main" },
    forwarded,
    browserVersion,
  );
}

async function collect(context, page, response, request, config, signal, diagnostics, hints) {
  const finalUrl = httpUrl(page.url()).href;
  const source = await abortable(
    page.evaluate(() => (document.documentElement?.outerHTML ?? "").slice(0, 65536)),
    signal,
  );
  if (typeof source !== "string" || source.length > 65536) fail("invalid_document_diagnostic");
  const allCookies = await abortable(context.cookies(), signal);
  if (allCookies.length > LIMITS.cookies) fail("too_many_cookies");
  const host = new URL(request.url).hostname;
  const cookies = allCookies.map((cookie) => browserCookie(cookie, host)).filter(Boolean);
  const requestHeaders = await abortable(response.request().allHeaders(), signal);
  const forwarded = Object.fromEntries(
    Object.entries(requestHeaders).filter(([name]) => HEADER_NAMES.has(name)),
  );
  const browserVersion = context.browser().version();
  const profile = await collectProfile(
    page,
    response,
    request,
    signal,
    forwarded,
    requestHeaders,
    browserVersion,
    hints,
  );
  const result = {
    version: 1,
    status: response.status(),
    finalUrl,
    cookies,
    headers: headers(forwarded),
    identity: {
      ...identity(
        browserVersion,
        requestHeaders["user-agent"] ?? "",
        request.userAgent,
        config.nativeMajor,
      ),
      diagnostics,
      ...(profile ? { profileApplication: profile } : {}),
    },
    evidence: {
      navigation: true,
      challengePresent: challengePresent(source, finalUrl, response.status()),
      cookieCount: cookies.length,
      hardening: {
        library: "patchright",
        version: "1.59.4",
        packageVersion: config.packageVersion,
        manualInjections: MANUAL_INJECTIONS,
        clearanceCertified: false,
      },
    },
  };
  encodeOutput(result);
  return result;
}

function sameOrigin(page, url) {
  if (httpUrl(page.url()).origin !== new URL(url).origin) fail("cross_origin_navigation");
}

async function navigate(context, request, config, signal) {
  const page = context.pages()[0] ?? (await context.newPage());
  await applyProfile(context, page, request.profile, signal);
  const diagnostics = await abortable(page.evaluate(browserProfile), signal);
  let latest;
  const observe = (response) => {
    try {
      if (response.frame() === page.mainFrame() && response.request().isNavigationRequest())
        latest = response;
    } catch {
      /* Worker responses have no page frame. */
    }
  };
  const hints = request.profile ? observeClientHints(page, new URL(request.url).origin) : undefined;
  page.on("response", observe);
  try {
    const response = await abortable(
      page.goto(request.url, { waitUntil: "domcontentloaded", timeout: request.timeoutMs }),
      signal,
    );
    if (!response) fail("missing_navigation_response");
    latest ??= response;
    sameOrigin(page, request.url);
    await abortable(sleep(request.waitMs), signal);
    sameOrigin(page, request.url);
    const snapshot = latest;
    const result = await collect(
      context,
      page,
      snapshot,
      request,
      config,
      signal,
      diagnostics,
      hints,
    );
    if (latest !== snapshot || page.url() !== result.finalUrl)
      fail("navigation_changed_during_capture");
    return result;
  } finally {
    page.removeListener("response", observe);
    hints?.stop();
  }
}

const defaults = {
  makeProfile: (root = tmpdir()) => mkdtemp(join(root, "turbo-surf-sidecar-")),
  removeProfile: (path) => rm(path, { recursive: true, force: true }),
  chromium: async () => (await import("patchright")).chromium,
  libraryVersion: () => createRequire(import.meta.url)("patchright/package.json").version,
};

async function withContext(request, config, supplied, operation) {
  const deps = { ...defaults, ...supplied };
  const controller = new AbortController();
  const outer = supplied.signal;
  const abort = () => controller.abort(new Error("managed_sidecar: cancelled"));
  outer?.addEventListener("abort", abort, { once: true });
  if (outer?.aborted) abort();
  const timer = setTimeout(
    () => controller.abort(new Error("managed_sidecar: deadline")),
    request.timeoutMs,
  );
  let context;
  let profile;
  let launch;
  try {
    controller.signal.throwIfAborted();
    profile = await deps.makeProfile(config.profileRoot);
    const chromium = await abortable(deps.chromium(), controller.signal);
    const packageVersion = deps.libraryVersion();
    if (!["1.59.4", "v1.59.4"].includes(packageVersion)) fail("unsupported_library_version");
    launch = chromium.launchPersistentContext(profile, launchOptions(request, config));
    context = await abortable(launch, controller.signal);
    await abortable(context.addInitScript({ content: ANTI_AUTOMATION_SCRIPT }), controller.signal);
    if (request.cookies.length)
      await abortable(context.addCookies(request.cookies.map(seedCookie)), controller.signal);
    return await operation(context, request, { ...config, packageVersion }, controller.signal);
  } finally {
    clearTimeout(timer);
    outer?.removeEventListener("abort", abort);
    if (!context && launch) {
      // The parent owns the profile root and kills the group if launch will not stop.
      const lateClose = launch.then(
        (late) => closeContext(late),
        () => {},
      );
      await closeContext({ close: () => lateClose });
    }
    await closeContext(context);
    if (profile) await deps.removeProfile(profile);
  }
}

export function run(request, config, supplied = {}) {
  return withContext(request, config, supplied, navigate);
}

async function inspectHealth(context, _request, config, signal) {
  const page = context.pages()[0] ?? (await context.newPage());
  if (!["about:blank", "chrome://newtab/"].includes(page.url())) fail("unexpected_startup_page");
  const diagnostics = await abortable(page.evaluate(browserProfile), signal);
  const browserVersion = context.browser().version();
  const result = {
    version: 1,
    health: true,
    browserVersion,
    diagnostics,
    sandboxRequested: true,
    packageVersion: config.packageVersion,
    identity: identity(browserVersion, diagnostics.userAgent ?? "", undefined, config.nativeMajor),
  };
  encodeOutput(result);
  return result;
}

export function health(config, supplied = {}) {
  if (!config.profileRoot || !isAbsolute(config.profileRoot))
    fail("health_requires_owned_profile_root");
  text(config.profileRoot, 16384, "invalid_profile_path");
  const request = {
    headers: {},
    cookies: [],
    timeoutMs: integer(config.timeoutMs, 30000, 1, LIMITS.timeoutMs, "invalid_timeout"),
  };
  return withContext(request, config, supplied, inspectHealth);
}

export function hostConfig(args, env = process.env) {
  const config = parseArgs(args);
  const root = env.TURBO_SURF_SIDECAR_PROFILE_ROOT;
  if (root !== undefined) {
    const checked = parseArgs(["--browser", config.browser, "--profile-root", root]).profileRoot;
    if (config.profileRoot && resolve(config.profileRoot) !== resolve(checked))
      fail("conflicting_profile_root");
    config.profileRoot = checked;
  }
  return config;
}

export async function cli(args, io = process, deps = {}) {
  const controller = new AbortController();
  const abort = () => {
    controller.abort();
    io.stdin.destroy();
  };
  io.on("SIGTERM", abort);
  io.on("SIGINT", abort);
  try {
    const config = hostConfig(args, io.env ?? process.env);
    const request = await abortable(readInput(io.stdin), controller.signal);
    const ownedDeps = { ...deps, signal: controller.signal };
    const value =
      request.action === "health"
        ? await health({ ...config, timeoutMs: request.timeoutMs }, ownedDeps)
        : await run(request, config, ownedDeps);
    io.stdout.write(`${encodeOutput(value)}\n`);
    return 0;
  } catch {
    // Browser errors can contain URLs, proxy passwords or cookie values.
    io.stderr.write("managed_sidecar: navigation_failed\n");
    return 1;
  } finally {
    io.removeListener("SIGTERM", abort);
    io.removeListener("SIGINT", abort);
  }
}

if (process.argv[1] && resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  process.exitCode = await cli(process.argv.slice(2));
}
