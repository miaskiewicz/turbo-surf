(doc, resolve) => {
  const apply = Reflect.apply;
  const create = Object.create;
  const attr = Element.prototype.getAttribute;
  const query = Element.prototype.querySelector;
  const all = Element.prototype.querySelectorAll;
  const matches = Element.prototype.matches;
  const descriptor = Object.getOwnPropertyDescriptor;
  const listLength = descriptor(NodeList.prototype, "length").get;
  const listItem = NodeList.prototype.item;
  const tag = descriptor(Element.prototype, "tagName").get;
  const parent = descriptor(Node.prototype, "parentNode").get;
  const text = descriptor(Node.prototype, "textContent").get;
  const slice = String.prototype.slice;
  const point = String.prototype.codePointAt;
  const wellFormed = String.prototype.toWellFormed;
  const MapCtor = Map;
  const mapGet = Map.prototype.get;
  const mapSet = Map.prototype.set;
  const WeakMapCtor = WeakMap;
  const weakGet = WeakMap.prototype.get;
  const weakSet = WeakMap.prototype.set;
  const trim = String.prototype.trim;
  const bounded = (source) => {
    let end = 0;
    let count = 0;
    while (end < source.length && count < 512) {
      end += apply(point, source, [end]) > 65535 ? 2 : 1;
      count++;
    }
    return apply(wellFormed, apply(slice, source, [0, end]), []);
  };
  const field = (node, name) => bounded(apply(attr, node, [name]) || "");
  const childField = (node, selector, name) => {
    const child = apply(query, node, [selector]);
    return child ? field(child, name) : "";
  };
  const sprite = (node) => {
    const child = apply(query, node, ["use"]);
    return child ? field(child, "href") || field(child, "xlink:href") : "";
  };
  const classes = (node) => {
    let value = field(node, "class");
    const children = apply(all, node, ["[class]"]);
    for (let at = 0; at < apply(listLength, children, []) && at < 16; at++) {
      value += " " + field(apply(listItem, children, [at]), "class");
      if (value.length >= 1024) break;
    }
    return bounded(value);
  };
  const context = (node, cache) => {
    let current = apply(parent, node, []);
    while (current && current !== doc) {
      const name = apply(tag, current, []);
      if (name === "TR" || name === "LI" || name === "ARTICLE") {
        let value = apply(weakGet, cache, [current]);
        if (value === undefined) {
          value = bounded(apply(text, current, []));
          apply(weakSet, cache, [current, value]);
        }
        return value;
      }
      current = apply(parent, current, []);
    }
    return "";
  };
  const signals = (node, cache) => {
    const result = create(null);
    result.data_icon = field(node, "data-icon");
    if (apply(trim, result.data_icon, []) === "")
      result.data_icon = childField(node, "[data-icon]", "data-icon");
    result.sprite = sprite(node);
    result.classes = classes(node);
    const imageSelector = "img[src],input[type=image][src]";
    result.image = apply(matches, node, [imageSelector])
      ? field(node, "src")
      : childField(node, imageSelector, "src");
    result.test_id = field(node, "data-testid");
    result.name = field(node, "name");
    result.id = field(node, "id");
    result.context = context(node, cache);
    return result;
  };
  return (records) => {
    const counts = new MapCtor();
    const cache = new WeakMapCtor();
    for (let at = 0; at < records.length; at++) {
      const name = records[at].name;
      apply(mapSet, counts, [name, (apply(mapGet, counts, [name]) || 0) + 1]);
    }
    for (let at = 0; at < records.length; at++) {
      const record = records[at];
      if (apply(trim, record.name, []) !== "" && apply(mapGet, counts, [record.name]) < 2) continue;
      const node = resolve(+record.key);
      if (node) record._hint_signals = signals(node, cache);
    }
  };
};
