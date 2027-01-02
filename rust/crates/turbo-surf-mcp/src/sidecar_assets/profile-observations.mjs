// Self-contained so Playwright can serialize this function into the page.
export async function observeUserAgentData(root = globalThis) {
  const lowNames = ["brands", "mobile", "platform"];
  const highNames = [
    "architecture",
    "bitness",
    "model",
    "platformVersion",
    "uaFullVersion",
    "fullVersionList",
    "wow64",
  ];
  const allNames = [...lowNames, ...highNames];
  const result = { status: "unavailable", low: {}, high: {}, unavailable: [], invalid: [] };
  let errored = false;

  function record(value) {
    return typeof value === "object" && value !== null && !Array.isArray(value);
  }
  function text(value) {
    return typeof value === "string" && value.length <= 256;
  }
  function brands(value) {
    if (!Array.isArray(value)) return null;
    const length = value.length;
    if (!Number.isInteger(length) || length < 0 || length > 8) return null;
    const rows = [];
    for (let index = 0; index < length; index++) {
      const item = value[index];
      if (!record(item)) return null;
      const brand = item.brand,
        version = item.version;
      if (!text(brand) || !text(version)) return null;
      rows.push({ brand, version });
    }
    return rows;
  }
  function mark(names, kind) {
    result[kind].push(...names.map((name) => (lowNames.includes(name) ? "low." : "high.") + name));
  }
  function property(owner, key) {
    try {
      return owner[key];
    } catch {
      errored = true;
      return undefined;
    }
  }
  function agentData() {
    if (!record(root)) {
      mark(allNames, "invalid");
      return null;
    }
    const navigator = property(root, "navigator");
    if (navigator === undefined) {
      mark(allNames, "unavailable");
      return null;
    }
    if (!record(navigator)) {
      mark(allNames, "invalid");
      return null;
    }
    const agent = property(navigator, "userAgentData");
    if (agent === undefined) {
      mark(allNames, "unavailable");
      return null;
    }
    if (!record(agent)) {
      mark(allNames, "invalid");
      return null;
    }
    return agent;
  }
  function field(owner, key, destination) {
    try {
      const value = owner[key];
      if (value === undefined) {
        mark([key], "unavailable");
        return;
      }
      let copy = value;
      if (key === "brands" || key === "fullVersionList") copy = brands(value);
      else if (key === "mobile" || key === "wow64")
        copy = typeof value === "boolean" ? value : null;
      else copy = text(value) ? value : null;
      if (copy === null) mark([key], "invalid");
      else destination[key] = copy;
    } catch {
      errored = true;
      mark([key], "unavailable");
    }
  }
  async function highEntropy(agent) {
    const method = property(agent, "getHighEntropyValues");
    if (method === undefined) {
      mark(highNames, "unavailable");
      return;
    }
    if (typeof method !== "function") {
      mark(highNames, "invalid");
      return;
    }
    let value;
    try {
      value = await method.call(agent, [...highNames]);
      if (!record(value)) {
        mark(highNames, "invalid");
        return;
      }
    } catch {
      errored = true;
      mark(highNames, "unavailable");
      return;
    }
    for (const key of highNames) field(value, key, result.high);
  }
  let agent;
  try {
    agent = agentData();
  } catch {
    errored = true;
    mark(allNames, "unavailable");
  }
  if (agent) {
    for (const key of lowNames) field(agent, key, result.low);
    await highEntropy(agent);
  }
  if (errored) result.status = "error";
  else if (result.invalid.length) result.status = "invalid";
  else if (Object.keys(result.low).length + Object.keys(result.high).length)
    result.status = "observed";
  return result;
}
