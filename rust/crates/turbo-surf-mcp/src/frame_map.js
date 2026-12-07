"use strict";
// Host-only engine read (#563): walk the live frame tree from the addressed
// document, descending only into same-origin content the engine actually holds.
// Captured prototype methods keep guest tampering from steering the read.
const DocProto = Document.prototype;
const ElProto = Element.prototype;
const NodeProto = Node.prototype;
const queryAll = DocProto.querySelectorAll;
const fromPoint = DocProto.elementFromPoint;
const boundingRect = ElProto.getBoundingClientRect;
const readAttr = ElProto.getAttribute;
const presentAttr = ElProto.hasAttribute;
const containsNode = NodeProto.contains;
const readyGetter = Object.getOwnPropertyDescriptor(DocProto, "readyState").get;
const style = getComputedStyle;
const MAX_DEPTH = __MAX_DEPTH__;
let budget = __MAX_FRAMES__;

const attr = (el, name) => (presentAttr.call(el, name) ? readAttr.call(el, name) : null);

const rectOf = (el) => {
  const box = boundingRect.call(el);
  return { x: box.x, y: box.y, width: box.width, height: box.height };
};

const visibleOf = (el, rect) => {
  if (rect.width <= 0 || rect.height <= 0) return false;
  const css = style(el);
  return css.visibility !== "hidden" && css.visibility !== "collapse" && css.display !== "none";
};

const occludedOf = (doc, el, rect) => {
  if (rect.width <= 0 || rect.height <= 0) return false;
  const top = fromPoint.call(doc, rect.x + rect.width / 2, rect.y + rect.height / 2);
  if (!top) return false;
  return top !== el && !containsNode.call(el, top) && !containsNode.call(top, el);
};

const contentOf = (el) => {
  try {
    return el.contentDocument || null;
  } catch {
    return null;
  }
};

const collect = (doc, depth, prefix) => {
  const frames = [];
  const nodes = queryAll.call(doc, "iframe");
  for (let index = 0; index < nodes.length; index++) {
    if (budget <= 0) break;
    budget--;
    const el = nodes[index];
    const path = prefix === "" ? String(index) : prefix + "." + String(index);
    const rect = rectOf(el);
    const content = contentOf(el);
    const accessible = content !== null;
    const record = {
      path,
      depth,
      name: attr(el, "name"),
      src: el.src || "",
      src_attr: attr(el, "src"),
      has_srcdoc: presentAttr.call(el, "srcdoc"),
      sandbox: presentAttr.call(el, "sandbox") ? readAttr.call(el, "sandbox") : null,
      allow: attr(el, "allow"),
      allowfullscreen: presentAttr.call(el, "allowfullscreen"),
      loading: attr(el, "loading"),
      width: attr(el, "width"),
      height: attr(el, "height"),
      rect,
      visible: visibleOf(el, rect),
      occluded: occludedOf(doc, el, rect),
      content_accessible: accessible,
      loaded: accessible ? readyGetter.call(content) !== "loading" : null,
      children: [],
    };
    if (accessible && depth < MAX_DEPTH) {
      record.children = collect(content, depth + 1, path);
    }
    frames.push(record);
  }
  return frames;
};

// The host read wrapper appends `return frameMap;` so this module stays a
// biome-parseable script (no top-level return) while the engine still returns it.
// eslint-disable-next-line no-unused-vars -- Returned by the host read wrapper after concatenation.
const frameMap = { page_url: location.href, frames: collect(document, 1, "") };
