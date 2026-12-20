// Host-only observations; public timeline edits cannot alter this bounded buffer.
const __perfHostCreate = Object.create;
const __perfHostSetPrototype = Object.setPrototypeOf;
const __perfHostStringify = JSON.stringify;
const __perfHostString = String;
const __perfHostApply = Reflect.apply;
const __perfHostSlice = String.prototype.slice;
const __perfHostFinite = Number.isFinite;
const __perfHostInteger = Number.isInteger;
const __perfHostError = TypeError;
const __perfHostFields = __perfHostSetPrototype(
  [
    "domLoading",
    "domInteractive",
    "domContentLoadedEventStart",
    "domContentLoadedEventEnd",
    "domComplete",
    "loadEventStart",
    "loadEventEnd",
  ],
  null,
);
const __perfHostResources = __perfHostSetPrototype([], null);
let __perfHostResourceCount = 0;
let __perfHostDuration = 0;
const __perfHostRecord = () => __perfHostCreate(null);
const __perfHostText = (value, limit) => {
  const text = __perfHostString(value);
  return __perfHostApply(__perfHostSlice, text, [0, limit]);
};
const __performanceHostResource = (name, initiatorType, startTime, endTime) => {
  if (
    !__perfHostFinite(startTime) ||
    !__perfHostFinite(endTime) ||
    startTime < 0 ||
    endTime < startTime
  )
    return;
  __perfHostResourceCount++;
  __perfHostDuration += endTime - startTime;
  if (__perfHostResources.length === 256) return;
  const row = __perfHostRecord();
  row.name = __perfHostText(name, 1024);
  row.name_truncated = __perfHostString(name).length > 1024;
  row.initiatorType = __perfHostText(initiatorType, 32);
  row.startTime = startTime;
  row.duration = endTime - startTime;
  row.responseEnd = endTime;
  row.transferSize = null;
  row.encodedBodySize = null;
  row.decodedBodySize = null;
  __perfHostResources[__perfHostResources.length] = row;
};
__G.performanceSnapshot = (limit) => {
  if (!__perfHostInteger(limit) || limit < 0 || limit > 256)
    throw new __perfHostError("max_resources must be an integer from 0 to 256");
  const result = __perfHostRecord();
  result.model = "turbo-surf-observed-v1";
  result.timeOrigin = __navigationPhases.navigationStart;
  const navigation = __perfHostRecord();
  navigation.startTime = 0;
  for (let i = 0; i < __perfHostFields.length; i++) {
    const field = __perfHostFields[i];
    navigation[field] = __navigationPhases[field]
      ? __navigationPhases[field] - __navigationPhases.navigationStart
      : null;
  }
  navigation.duration = navigation.loadEventEnd;
  result.navigation = navigation;
  const resources = __perfHostSetPrototype([], null);
  for (let i = 0; i < limit && i < __perfHostResources.length; i++)
    resources[i] = __perfHostResources[i];
  result.resources = resources;
  result.resources_seen = __perfHostResourceCount;
  result.resources_returned = resources.length;
  result.resources_truncated = resources.length < __perfHostResourceCount;
  result.resource_duration_sum_ms = __perfHostDuration;
  const unavailable = __perfHostRecord();
  unavailable.navigation_network_phases =
    "DNS/TLS/connection/request/response phases are not captured by this runtime timeline";
  unavailable.resource_sizes =
    "transfer/encoded/decoded byte sizes are not measured by this timeline";
  unavailable.paint_vitals =
    "LCP/CLS/FCP/INP require browser paint or interaction instrumentation unavailable here";
  result.unavailable = unavailable;
  result.resource_scope =
    "parser/declarative script/image/link/css observations only; excludes fetch/XHR/beacon; host buffer keeps first 256 per document, independent of public performance.clearResourceTimings";
  return __perfHostStringify(result);
};
