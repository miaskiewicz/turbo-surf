(doc, control, annotateControls) => {
  const apply = Reflect.apply;
  const create = Object.create;
  const plain = Object.setPrototypeOf;
  const descriptor = Object.getOwnPropertyDescriptor;
  const SavedURL = URL;
  const SavedSet = Set;
  const has = Set.prototype.has;
  const slice = String.prototype.slice;
  const starts = String.prototype.startsWith;
  const ends = String.prototype.endsWith;
  const regexReplace = RegExp.prototype[Symbol.replace];
  // Rust Unicode whitespace excludes BOM and includes NEXT LINE.
  const whitespace = /(?:[^\S\uFEFF]|\u0085)+/g;
  Object.defineProperties(whitespace, {
    exec: { value: RegExp.prototype.exec },
    global: { value: true },
    unicode: { value: false },
    unicodeSets: { value: false },
  });
  const WeakMapCtor = WeakMap;
  const weakGet = WeakMap.prototype.get;
  const weakSet = WeakMap.prototype.set;
  const upper = String.prototype.toUpperCase;
  const query = Document.prototype.querySelectorAll;
  const listLength = descriptor(NodeList.prototype, "length").get;
  const listItem = NodeList.prototype.item;
  const body = descriptor(Document.prototype, "body").get;
  const documentElement = descriptor(Document.prototype, "documentElement").get;
  const documentURL = descriptor(Document.prototype, "URL").get;
  const title = descriptor(Document.prototype, "title").get;
  const type = descriptor(Node.prototype, "nodeType").get;
  const value = descriptor(Node.prototype, "nodeValue").get;
  const first = descriptor(Node.prototype, "firstChild").get;
  const next = descriptor(Node.prototype, "nextSibling").get;
  const parent = descriptor(Node.prototype, "parentElement").get;
  const base = descriptor(Node.prototype, "baseURI").get;
  const tagName = descriptor(Element.prototype, "tagName").get;
  const attr = Element.prototype.getAttribute;
  const computed = getComputedStyle;
  const view = globalThis;
  const css = CSSStyleDeclaration.prototype.getPropertyValue;
  const href = descriptor(URL.prototype, "href").get;
  const skipped = new SavedSet(["HEAD", "SCRIPT", "STYLE", "TEMPLATE", "NOSCRIPT"]);
  const statuses = new SavedSet(["status", "alert", "log", "marquee", "timer", "progressbar"]);
  const property = (style, name) => apply(css, style, [name]);
  const computedStyle = (node, budget) => {
    let style = apply(weakGet, budget.styleCache, [node]);
    if (style === undefined) {
      style = apply(computed, view, [node]);
      apply(weakSet, budget.styleCache, [node, style]);
    }
    return style;
  };
  const pruned = (node, budget) => {
    const style = computedStyle(node, budget);
    return property(style, "display") === "none" || property(style, "opacity") === "0";
  };
  const normalize = (source) => {
    const collapsed = apply(regexReplace, whitespace, [source, " "]);
    const begin = apply(starts, collapsed, [" "]) ? 1 : 0;
    const end = collapsed.length - (apply(ends, collapsed, [" "]) ? 1 : 0);
    return apply(slice, collapsed, [begin, end]);
  };
  const rootHidden = (node, budget) => {
    for (let current = node; current; current = apply(parent, current, [])) {
      if (budget.visited === 4096) {
        budget.exhausted = true;
        return true;
      }
      budget.visited++;
      if (pruned(current, budget)) return true;
    }
    return false;
  };
  const selectedControl = (node, options, budget) => {
    let row = apply(weakGet, budget.controlCache, [node]);
    if (row !== undefined) return row;
    row = control(node, options.forms_only, budget.controls.length < 1024, budget);
    if (row === true) {
      budget.source_truncated = true;
      row = null;
    }
    if (row) budget.controls[budget.controls.length] = row;
    apply(weakSet, budget.controlCache, [node, row]);
    return row;
  };
  const blank = (parent) => {
    const record = create(null);
    record.parent = parent;
    record.tag = null;
    record.text = null;
    record.key = null;
    record.role = null;
    record.status = false;
    record.url = null;
    record.url_error = false;
    return record;
  };
  const linkURL = (node, tag, options, record) => {
    if (!options.include_urls || (tag !== "A" && tag !== "AREA" && tag !== "a")) return;
    const source = apply(attr, node, ["href"]);
    if (source === null) return;
    try {
      record.url = apply(href, new SavedURL(source, apply(base, node, [])), []);
    } catch {
      record.url_error = true;
    }
  };
  const elementRecord = (node, parentIndex, options, budget) => {
    const tag = apply(tagName, node, []);
    if (apply(has, skipped, [apply(upper, tag, [])]) || pruned(node, budget)) return null;
    const record = blank(parentIndex);
    record.tag = tag;
    const style = computedStyle(node, budget);
    const visibility = property(style, "visibility");
    const visible = visibility !== "hidden" && visibility !== "collapse";
    if (visible) {
      const row = selectedControl(node, options, budget);
      record.key = row ? row.key : null;
      record.role = apply(attr, node, ["role"]);
      const live = apply(attr, node, ["aria-live"]);
      record.status = apply(has, statuses, [record.role]) || (live !== null && live !== "off");
    }
    linkURL(node, tag, options, record);
    return { record, visible, element: true };
  };
  const textRecord = (node, parentIndex, visible) => {
    if (!visible) return null;
    const content = normalize(apply(value, node, []) || "");
    if (!content) return null;
    const record = blank(parentIndex);
    record.text = content;
    return { record, visible, element: false };
  };
  const nodeRecord = (frame, options, budget) => {
    const kind = apply(type, frame.node, []);
    if (kind === 1) return elementRecord(frame.node, frame.parent, options, budget);
    if (kind === 3 || kind === 4) return textRecord(frame.node, frame.parent, frame.visible);
    return null;
  };
  const walkRoot = (element, options, nodes, budget) => {
    const stack = plain([], null);
    stack[0] = { node: element, parent: null, sibling: false, visible: true };
    while (stack.length) {
      if (budget.visited === 4096) return true;
      budget.visited++;
      const last = stack.length - 1;
      const frame = stack[last];
      stack.length = last;
      if (frame.sibling) {
        const sibling = apply(next, frame.node, []);
        if (sibling)
          stack[stack.length] = {
            node: sibling,
            parent: frame.parent,
            sibling: true,
            visible: frame.visible,
          };
      }
      const captured = nodeRecord(frame, options, budget);
      if (!captured) continue;
      const record = captured.record;
      const cost =
        (record.text?.length || 0) + (record.role?.length || 0) + (record.url?.length || 0);
      if (budget.units + cost > 65536) return true;
      budget.units += cost;
      const index = nodes.length;
      nodes[index] = record;
      if (captured.element) {
        const child = apply(first, frame.node, []);
        if (child)
          stack[stack.length] = {
            node: child,
            parent: index,
            sibling: true,
            visible: captured.visible,
          };
      }
    }
    return false;
  };
  return (options) => {
    const nodes = plain([], null);
    const roots =
      options.selector === null
        ? [apply(body, doc, []) || apply(documentElement, doc, [])]
        : apply(query, doc, [options.selector]);
    const rootCount = options.selector === null ? (roots[0] ? 1 : 0) : apply(listLength, roots, []);
    const result = create(null);
    result.controls = plain([], null);
    result.url = apply(documentURL, doc, []);
    result.title = apply(title, doc, []);
    result.nodes = nodes;
    result.matched_roots = rootCount;
    result.source_truncated = false;
    const budget = {
      labels: null,
      units: 0,
      visited: 0,
      exhausted: false,
      source_truncated: false,
      controls: result.controls,
      controlCache: new WeakMapCtor(),
      styleCache: new WeakMapCtor(),
    };
    for (let root = 0; root < rootCount; root++) {
      const element = options.selector === null ? roots[root] : apply(listItem, roots, [root]);
      if (rootHidden(element, budget)) {
        if (budget.exhausted) {
          result.source_truncated = true;
          break;
        }
        continue;
      }
      if (walkRoot(element, options, nodes, budget)) {
        result.source_truncated = true;
        break;
      }
    }
    result.source_truncated ||= budget.source_truncated;
    result.visited_nodes = budget.visited;
    annotateControls(result.controls);
    return result;
  };
};
