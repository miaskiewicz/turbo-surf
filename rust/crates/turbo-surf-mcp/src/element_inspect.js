(doc, resolve) => {
  const apply = Reflect.apply;
  const LocalError = Error;
  const create = Object.create;
  const own = Object.prototype.hasOwnProperty;
  const descriptor = Object.getOwnPropertyDescriptor;
  const query = Document.prototype.querySelector;
  const connected = descriptor(Node.prototype, "isConnected").get;
  const ownerDocument = descriptor(Node.prototype, "ownerDocument").get;
  const rect = Element.prototype.getBoundingClientRect;
  const style = getComputedStyle;
  const view = globalThis;
  const value = CSSStyleDeclaration.prototype.getPropertyValue;
  const item = CSSStyleDeclaration.prototype.item;
  const length = descriptor(CSSStyleDeclaration.prototype, "length").get;
  const names = ["x", "y", "width", "height", "top", "right", "bottom", "left"];
  const getters = create(null);
  for (let at = 0; at < names.length; at++)
    getters[names[at]] = descriptor(DOMRectReadOnly.prototype, names[at]).get;
  return (locator, operation, properties) => {
    const node = apply(own, locator, ["selector"])
      ? apply(query, doc, [locator.selector])
      : resolve(locator.handle);
    if (!node) return null;
    if (apply(ownerDocument, node, []) !== doc)
      throw new LocalError("Element belongs to another document");
    if (!apply(connected, node, [])) throw new LocalError("Detached element reference");
    const result = create(null);
    if (operation === "get_box") {
      const box = apply(rect, node, []);
      for (let at = 0; at < names.length; at++) {
        const key = names[at];
        result[key] = apply(getters[key], box, []);
      }
      return result;
    }
    const css = apply(style, view, [node]);
    const count = properties === null ? apply(length, css, []) : properties.length;
    if (count > 1024)
      throw new LocalError("Computed style exceeds 1024 properties; select properties");
    let units = 0;
    for (let at = 0; at < count; at++) {
      const key = properties === null ? apply(item, css, [at]) : properties[at];
      const cssText = apply(value, css, [key]);
      units += key.length + cssText.length;
      if (units > 65536)
        throw new LocalError(
          "Computed CSS text exceeds 65536 UTF-16 units; select fewer properties",
        );
      result[key] = cssText;
    }
    return result;
  };
};
