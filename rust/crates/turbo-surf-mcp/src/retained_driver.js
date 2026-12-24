(() => {
  const doc = document;
  const documentElement = Object.getOwnPropertyDescriptor(
    Document.prototype,
    "documentElement",
  ).get;
  const scrollLeft = Object.getOwnPropertyDescriptor(window, "scrollX").get;
  const scrollTop = Object.getOwnPropertyDescriptor(window, "scrollY").get;
  const urlGetter = Object.getOwnPropertyDescriptor(Document.prototype, "URL").get;
  const string = String;
  const trim = String.prototype.trim;
  const SetCtor = Set;
  const MapCtor = Map;
  const add = Set.prototype.add;
  const has = Set.prototype.has;
  const forget = Set.prototype.delete;
  const setSize = Object.getOwnPropertyDescriptor(Set.prototype, "size").get;
  const owner = window;
  const all = Document.prototype.querySelectorAll;
  const attr = Element.prototype.getAttribute;
  const get = WeakMap.prototype.get;
  const set = WeakMap.prototype.set;
  const remove = WeakMap.prototype.delete;
  const each = Map.prototype.forEach;
  const lookup = Map.prototype.get;
  const put = Map.prototype.set;
  const drop = Map.prototype.delete;
  const connected = Object.getOwnPropertyDescriptor(Node.prototype, "isConnected").get;
  const create = Object.create;
  const plain = Object.setPrototypeOf;
  const identities = new WeakMap();
  const retained = new Map();
  const shapeHandles = new SetCtor();
  const nodeDocument = Object.getOwnPropertyDescriptor(Node.prototype, "ownerDocument").get;
  const retain = __tsNs.remoteHandleRetain;
  const locatorNode = __tsNs.remoteHandleGet;
  const dispose = __tsNs.remoteHandleDispose;
  const controlSelector =
    "a[href],button,input,select,textarea,[role=button],[role=link],[role=checkbox],[role=tab],[role=menuitem],[contenteditable],[tabindex],[onclick]";
  const field = (node, key) => apply(attr, node, [key]) || "";
  const apply = Reflect.apply;
  const hintControls = __tsNs.makeMcpHints(doc, (id) => apply(lookup, retained, [id]));
  const query = Document.prototype.querySelector;
  const listLength = Object.getOwnPropertyDescriptor(NodeList.prototype, "length").get;
  const listItem = NodeList.prototype.item;
  const LocalError = Error;
  const state = Object.getOwnPropertyDescriptor(Document.prototype, "readyState").get;
  const rect = Element.prototype.getBoundingClientRect;
  const style = getComputedStyle;
  const styleValue = CSSStyleDeclaration.prototype.getPropertyValue;
  const rectWidth = Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, "width").get;
  const rectHeight = Object.getOwnPropertyDescriptor(DOMRectReadOnly.prototype, "height").get;
  const visible = (node) => {
    if (!node) return false;
    const box = apply(rect, node, []);
    const css = apply(style, owner, [node]);
    return (
      apply(rectWidth, box, []) > 0 &&
      apply(rectHeight, box, []) > 0 &&
      apply(styleValue, css, ["visibility"]) !== "hidden" &&
      apply(styleValue, css, ["visibility"]) !== "collapse"
    );
  };
  const text = Object.getOwnPropertyDescriptor(Node.prototype, "textContent").get;
  const inner = Object.getOwnPropertyDescriptor(Element.prototype, "innerHTML").get;
  const active = Object.getOwnPropertyDescriptor(Document.prototype, "activeElement").get;
  const inputValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  const areaValue = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value");
  const selectValue = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value");
  const checked = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "checked").get;
  const tag = Object.getOwnPropertyDescriptor(Element.prototype, "tagName").get;
  const matches = Element.prototype.matches;
  const valueProperty = (node) => {
    const name = apply(tag, node, []);
    return name === "TEXTAREA" ? areaValue : name === "SELECT" ? selectValue : inputValue;
  };
  const nativeRole = (node) => {
    const explicit = field(node, "role");
    if (explicit) return explicit;
    const name = apply(tag, node, []);
    if (name === "A") return "link";
    if (name === "BUTTON") return "button";
    if (name === "SELECT") return "combobox";
    if (name === "TEXTAREA") return "textbox";
    const type = field(node, "type");
    if (type === "checkbox" || type === "radio") return type;
    if (type === "button" || type === "submit" || type === "reset") return "button";
    return name === "INPUT" ? "textbox" : "generic";
  };
  const formGetters = create(null);
  for (const [name, constructor] of [
    ["INPUT", HTMLInputElement],
    ["TEXTAREA", HTMLTextAreaElement],
    ["SELECT", HTMLSelectElement],
    ["BUTTON", HTMLButtonElement],
  ]) {
    formGetters[name] = Object.getOwnPropertyDescriptor(constructor.prototype, "form").get;
  }
  const labelIndex = (pass) => {
    if (pass.labels) return pass.labels;
    const labels = new MapCtor();
    const nodes = apply(all, doc, ["label"]);
    for (let at = 0, count = apply(listLength, nodes, []); at < count; at++) {
      const node = apply(listItem, nodes, [at]);
      const id = field(node, "for");
      if (id)
        apply(put, labels, [id, (apply(lookup, labels, [id]) || "") + " " + apply(text, node, [])]);
    }
    pass.labels = labels;
    return labels;
  };
  const nameOf = (node, pass) => {
    const explicit = field(node, "aria-label") || field(node, "title");
    if (explicit) return explicit;
    const id = field(node, "id");
    const labelText = id ? apply(lookup, labelIndex(pass), [id]) : "";
    return apply(trim, labelText || apply(text, node, []), []);
  };
  const controlRecord = (node, name, isControl, id, pass) => {
    const role = nativeRole(node);
    const record = create(null);
    record.key = string(id);
    record.role = role;
    record.name = nameOf(node, pass);
    record.value = isControl && name !== "BUTTON" ? apply(valueProperty(node).get, node, []) : null;
    record.checked =
      role === "checkbox" || role === "radio"
        ? name === "INPUT"
          ? apply(checked, node, [])
          : field(node, "aria-checked") === "true"
        : null;
    record.disabled = apply(matches, node, [":disabled"]);
    const form = isControl ? apply(formGetters[name], node, []) : null;
    record.form = isControl ? (form ? field(form, "id") || field(form, "name") : "") : null;
    return record;
  };
  const releaseControl = (node, id) => {
    dispose(id);
    apply(drop, retained, [id]);
    apply(remove, identities, [node]);
    apply(forget, shapeHandles, [id]);
  };
  const ownedControl = (node) =>
    apply(connected, node, []) && apply(nodeDocument, node, []) === doc;
  const releaseDetachedControls = () => {
    apply(each, retained, [
      (node, id) => {
        if (!ownedControl(node)) releaseControl(node, id);
      },
    ]);
  };
  const controlByHandle = (id) => {
    const node = apply(lookup, retained, [id]);
    if (!node || !ownedControl(node) || !apply(matches, node, [controlSelector]) || !visible(node))
      return null;
    const name = apply(tag, node, []);
    const isControl =
      name === "INPUT" || name === "TEXTAREA" || name === "SELECT" || name === "BUTTON";
    return controlRecord(node, name, isControl, id, create(null));
  };
  const shapeCapacity = (id) => {
    if (!apply(has, shapeHandles, [id]) && apply(setSize, shapeHandles, []) >= 8192)
      releaseDetachedControls();
    if (!apply(has, shapeHandles, [id]) && apply(setSize, shapeHandles, []) >= 8192)
      throw new LocalError(
        "Shaped snapshots retain at most 8192 controls per document; remove old controls or close the Page",
      );
  };
  const shapeControl = (node, formsOnly, admit, pass) => {
    if (!apply(matches, node, [controlSelector]) || !visible(node)) return null;
    const name = apply(tag, node, []);
    const isControl =
      name === "INPUT" || name === "TEXTAREA" || name === "SELECT" || name === "BUTTON";
    if (formsOnly && !isControl) return null;
    if (!admit) return true;
    let id = apply(get, identities, [node]);
    const record = controlRecord(node, name, isControl, id === undefined ? 0 : id, pass);
    if (
      pass.canAdmitControl &&
      !pass.canAdmitControl(record, id === undefined ? 10 : record.key.length)
    )
      return true;
    shapeCapacity(id);
    if (id === undefined) {
      id = retain(owner, node);
      apply(set, identities, [node, id]);
      apply(put, retained, [id, node]);
    }
    apply(add, shapeHandles, [id]);
    record.key = string(id);
    return record;
  };
  const controls = (formsOnly = false) => {
    const nodes = apply(all, doc, [controlSelector]);
    const result = plain([], null);
    const seen = new SetCtor();
    const pass = create(null);
    let total = 0;
    for (let index = 0, count = apply(listLength, nodes, []); index < count; index++) {
      const node = apply(listItem, nodes, [index]);
      if (!visible(node)) continue;
      const name = apply(tag, node, []);
      const isControl =
        name === "INPUT" || name === "TEXTAREA" || name === "SELECT" || name === "BUTTON";
      if (formsOnly && !isControl) continue;
      total++;
      if (result.length >= 1024) continue;
      let id = apply(get, identities, [node]);
      if (id === undefined) {
        id = retain(owner, node);
        apply(set, identities, [node, id]);
        apply(put, retained, [id, node]);
      }
      apply(add, seen, [id]);
      result[result.length] = controlRecord(node, name, isControl, id, pass);
    }
    apply(each, retained, [
      (node, id) => {
        if (ownedControl(node) && (apply(has, seen, [id]) || apply(has, shapeHandles, [id])))
          return;
        releaseControl(node, id);
      },
    ]);
    hintControls(result);
    const reply = create(null);
    reply.controls = result;
    reply.total = total;
    reply.truncated = total > result.length;
    return reply;
  };
  const indeterminate = Object.getOwnPropertyDescriptor(
    HTMLInputElement.prototype,
    "indeterminate",
  ).get;
  const paintControls = () => {
    const nodes = apply(all, doc, ["input,textarea,select"]);
    const count = apply(listLength, nodes, []);
    if (count > 4096) throw new LocalError("Native paint controls exceed 4096");
    const result = plain([], null);
    for (let at = 0; at < count; at++) {
      const node = apply(listItem, nodes, [at]);
      const input = apply(tag, node, []) === "INPUT";
      const record = create(null);
      record.value = apply(valueProperty(node).get, node, []);
      record.checked = input ? apply(checked, node, []) : null;
      record.indeterminate = input ? apply(indeterminate, node, []) : null;
      result[result.length] = record;
    }
    return result;
  };
  const empty = (node) => {
    const name = apply(tag, node, []);
    const value =
      name === "INPUT" || name === "TEXTAREA"
        ? apply(valueProperty(node).get, node, [])
        : apply(text, node, []);
    return apply(trim, value, []).length === 0;
  };
  __tsNs.mcp = {
    annotationControls: __tsNs.annotationCaptureFactory(doc, controls, (id) =>
      apply(lookup, retained, [id]),
    ),
    controlByHandle,
    prepareShape() {
      const root = apply(documentElement, doc, []);
      if (root) {
        apply(rect, root, []);
        apply(styleValue, apply(style, owner, [root]), ["display"]);
      }
      return true;
    },
    shape: __tsNs.makeSnapshotShape(doc, shapeControl, hintControls, __tsNs.remoteNodeSourceId),
    inspect: __tsNs.makeMcpInspector(
      doc,
      (id) => apply(lookup, retained, [id]) || locatorNode(id, owner),
    ),
    paintControls,
    diffBox(selector) {
      const box = __tsNs.mcp.inspect({ selector }, "get_box", null);
      if (box === null) throw new LocalError("Diff selector did not match an element");
      box.x += apply(scrollLeft, owner, []);
      box.y += apply(scrollTop, owner, []);
      return box;
    },
    url() {
      return apply(urlGetter, doc, []);
    },
    controls,
    read(selector, property) {
      const node = apply(query, doc, [selector]);
      if (!node) return property === "empty" ? false : null;
      if (property === "empty") return empty(node);
      if (property === "textContent") return apply(text, node, []);
      if (property === "innerHTML") return apply(inner, node, []);
      if (property === "value") return apply(valueProperty(node).get, node, []);
      if (property === "checked") return apply(checked, node, []);
      if (property === "focused") return apply(active, doc, []) === node;
      if (property === "enabled") return !apply(matches, node, [":disabled"]);
      return visible(node);
    },
    selectorState(selector, expected) {
      const node = apply(query, doc, [selector]);
      if (expected === "attached") return node !== null;
      if (expected === "detached") return node === null;
      if (expected === "visible") return visible(node);
      if (expected === "hidden") return !visible(node);
      throw new TypeError("Unknown selector state");
    },
    loadState(expected) {
      const current = apply(state, doc, []);
      return expected === "load" ? current === "complete" : current !== "loading";
    },
  };
})();
