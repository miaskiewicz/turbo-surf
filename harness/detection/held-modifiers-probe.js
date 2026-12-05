globalThis.modifierRows = [];
globalThis.cancelModifier = null;
for (const type of ["keydown", "keyup", "mousemove", "mousedown", "mouseup"]) {
  document.addEventListener(type, (event) => {
    if (type === "keydown" && event.key === cancelModifier) event.preventDefault();
    modifierRows.push({
      type,
      target: event.target.id,
      key: event.key ?? null,
      code: event.code ?? null,
      location: event.location ?? null,
      repeat: event.repeat ?? null,
      alt: event.altKey,
      control: event.ctrlKey,
      meta: event.metaKey,
      shift: event.shiftKey,
      trusted: event.isTrusted,
      prevented: event.defaultPrevented,
    });
  });
}
