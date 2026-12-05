(() => {
  const doc = document;
  const urlGetter = Object.getOwnPropertyDescriptor(Document.prototype, "URL").get;
  const string = String;
  const trim = String.prototype.trim;
  const SetCtor = Set;
  const add = Set.prototype.add;
  const has = Set.prototype.has;
  const owner = window;
  const all = Document.prototype.querySelectorAll;
  const attr = Element.prototype.getAttribute;
  const get = WeakMap.prototype.get;
  const set = WeakMap.prototype.set;
  const remove = WeakMap.prototype.delete;
  const each = Map.prototype.forEach;
  const put = Map.prototype.set;
  const drop = Map.prototype.delete;
  const connected = Object.getOwnPropertyDescriptor(Node.prototype, "isConnected").get;
  const create = Object.create;
  const plain = Object.setPrototypeOf;
  const identities = new WeakMap();
  const retained = new Map();
  const retain = __tsNs.remoteHandleRetain;
  const dispose = __tsNs.remoteHandleDispose;
  const controlSelector =
    "a[href],button,input,select,textarea,[role=button],[role=link],[role=checkbox],[role=tab],[role=menuitem],[contenteditable],[tabindex],[onclick]";
  const field = (node, key) => apply(attr, node, [key]) || "";
  const apply = Reflect.apply;
  const query = Document.prototype.querySelector;
  const state = Object.getOwnPropertyDescriptor(Document.prototype, "readyState").get;
  const rect = Element.prototype.getBoundingClientRect;
  const style = getComputedStyle;
  const visible = (node) => {
    if (!node) return false;
    const box = apply(rect, node, []);
    const css = style(node);
    return (
      box.width > 0 &&
      box.height > 0 &&
      css.visibility !== "hidden" &&
      css.visibility !== "collapse"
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
  const nameOf = (node) => {
    const explicit = field(node, "aria-label") || field(node, "title");
    if (explicit) return explicit;
    const id = field(node, "id");
    let labelText = "";
    const currentLabels = apply(all, doc, ["label"]);
    for (let at = 0; at < currentLabels.length; at++) {
      const label = currentLabels[at];
      if (id && field(label, "for") === id) labelText += " " + apply(text, label, []);
    }
    return apply(trim, labelText || apply(text, node, []), []);
  };
  const controlRecord = (node, name, isControl, id) => {
    const role = nativeRole(node);
    const record = create(null);
    record.key = string(id);
    record.role = role;
    record.name = nameOf(node);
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
  const controls = (formsOnly = false) => {
    const nodes = apply(all, doc, [controlSelector]);
    const result = plain([], null);
    const seen = new SetCtor();
    let total = 0;
    for (let index = 0; index < nodes.length; index++) {
      const node = nodes[index];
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
      result[result.length] = controlRecord(node, name, isControl, id);
    }
    apply(each, retained, [
      (node, id) => {
        if (apply(has, seen, [id]) && apply(connected, node, [])) return;
        dispose(id);
        apply(drop, retained, [id]);
        apply(remove, identities, [node]);
      },
    ]);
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
    if (nodes.length > 4096) throw new Error("Native paint controls exceed 4096");
    const result = plain([], null);
    for (let at = 0; at < nodes.length; at++) {
      const node = nodes[at];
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
    paintControls,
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
