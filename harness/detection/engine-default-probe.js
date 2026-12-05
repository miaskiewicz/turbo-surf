(async () => {
  const errors = [];
  for (const run of [
    () => Array.prototype.map.call(null, () => 0),
    () => Object.defineProperty(Object.preventExtensions({}), "x", { value: 1 }),
    // oxlint-disable-next-line no-invalid-regexp -- Capture the native syntax error.
    () => new RegExp("[", "u"),
    () => JSON.parse('{"x":}'),
  ]) {
    try {
      run();
      errors.push(null);
    } catch (error) {
      errors.push([error.name, error.message]);
    }
  }
  const language = {
    iterator: Iterator.from([1, 2, 3, 4])
      .map((n) => n * 3)
      .filter((n) => n > 3)
      .take(2)
      .toArray(),
    zipped: Iterator.zip([
      [1, 2],
      ["a", "b"],
    ]).toArray(),
    includes: Iterator.from([1, 2, 3]).includes(2),
    joined: Iterator.from([1, 2, 3]).join(":"),
    currency: new Intl.NumberFormat("de-DE", { style: "currency", currency: "EUR" }).format(1234.5),
    utcDate: new Intl.DateTimeFormat("en-GB", { timeZone: "UTC", dateStyle: "full" }).format(
      new Date(Date.UTC(2020, 0, 2)),
    ),
    asyncArray: await Array.fromAsync([Promise.resolve(2), 5], (n) => n * 2),
    sets: [...new Set([1, 2, 3]).difference(new Set([2]))],
    escaped: RegExp.escape("a-b[c]"),
    bytes: Uint8Array.fromBase64("AP8=").toHex(),
    rawJson: JSON.stringify({ integer: JSON.rawJSON("9007199254740993") }),
  };
  const frame = document.createElement("iframe");
  const navigate = (html) =>
    new Promise((resolve) => {
      frame.onload = resolve;
      frame.srcdoc = html;
      if (!frame.isConnected) document.body.append(frame);
    });
  await navigate("<body>first</body>");
  const proxy = frame.contentWindow;
  const oldDocument = frame.contentDocument;
  await navigate("<body>second</body>");
  const windowProxy = [
    proxy === frame.contentWindow,
    oldDocument !== frame.contentDocument,
    oldDocument.body.textContent,
    proxy.document.body.textContent,
    proxy.parent === window,
    proxy.window === proxy,
  ];
  frame.setAttribute("sandbox", "allow-scripts");
  await navigate("<body>opaque</body>");
  windowProxy.push(proxy === frame.contentWindow, proxy.postMessage === proxy.postMessage);
  try {
    void proxy.document;
    windowProxy.push("allowed");
  } catch (error) {
    windowProxy.push(error.name);
  }
  frame.remove();
  return { language, errors, windowProxy };
})();
