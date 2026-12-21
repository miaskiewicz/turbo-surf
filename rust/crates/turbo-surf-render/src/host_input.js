/* eslint-disable no-await-in-loop -- Native input keeps the ordered event timeline. */
// Called through a V8 context slot owned by PageSession, never a guest global.
// Constructors, DOM methods and host dispatch are captured before page execution.
(() => {
  const document = globalThis.document;
  const inputWindow = globalThis;
  const query = document.querySelector.bind(document);
  const focus = HTMLElement.prototype.focus;
  const blur = HTMLElement.prototype.blur;
  const elementGeometry = ops.op_live_element_geometry;
  const humanPlan = createHostHumanInput(query, (target) => {
    const box = elementGeometry(target, true).bounds;
    return { __proto__: null, left: box[0], top: box[1], width: box[2], height: box[3] };
  });
  const slice = String.prototype.slice;
  const apply = Reflect.apply;
  const defineProperty = Object.defineProperty;
  const objectKeys = Object.keys;
  const ownDescriptor = Object.getOwnPropertyDescriptor;
  const hostString = String,
    hostNumber = Number,
    max = Math.max,
    floor = Math.floor,
    ceil = Math.ceil;
  const codePointAt = String.prototype.codePointAt,
    fromCodePoint = String.fromCodePoint;
  const upperCase = String.prototype.toUpperCase;
  const eventAccessors = Object.create(null);
  function capturedEventAccessors(Constructor) {
    const result = Object.create(null);
    for (
      let prototype = Constructor.prototype;
      prototype;
      prototype = Object.getPrototypeOf(prototype)
    ) {
      for (const key of Object.getOwnPropertyNames(prototype)) {
        const descriptor = Object.getOwnPropertyDescriptor(prototype, key);
        if (descriptor.get && !result[key]) result[key] = descriptor.get;
      }
    }
    return result;
  }
  const activeElement = Object.getOwnPropertyDescriptor(Document.prototype, "activeElement").get;
  const documentElement = Object.getOwnPropertyDescriptor(
    Document.prototype,
    "documentElement",
  ).get;
  const connected = Object.getOwnPropertyDescriptor(Node.prototype, "isConnected").get;
  const requestSubmit = HTMLFormElement.prototype.requestSubmit;
  const click = HTMLElement.prototype.click;
  // The draggable eligibility getter: true, img, or a[href] (unless draggable="false").
  const draggable = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "draggable").get;
  const controls = document.querySelectorAll.bind(document);
  const matches = Element.prototype.matches;
  const controlGetters = [HTMLInputElement, HTMLButtonElement].map((Constructor) =>
    Object.fromEntries(
      ["form", "type"].map((key) => [
        key,
        Object.getOwnPropertyDescriptor(Constructor.prototype, key).get,
      ]),
    ),
  );
  const events = Object.fromEntries(
    [
      "Event",
      "SubmitEvent",
      "MouseEvent",
      "PointerEvent",
      "WheelEvent",
      "DragEvent",
      "KeyboardEvent",
      "InputEvent",
    ].map((name) => [name, globalThis[name]]),
  );
  for (const name of Object.keys(events))
    eventAccessors[name] = capturedEventAccessors(events[name]);
  const RawTypeError = TypeError;
  const rawDispatch = EventTarget.prototype.dispatchEvent;
  const rawEvents = Object.create(null);
  for (const name of [
    "Event",
    "CustomEvent",
    "MouseEvent",
    "KeyboardEvent",
    "PointerEvent",
    "InputEvent",
    "FocusEvent",
    "WheelEvent",
    "DragEvent",
    "TouchEvent",
    "ProgressEvent",
    "UIEvent",
    "ErrorEvent",
  ])
    rawEvents[name] = globalThis[name];
  const checkInput = ops.op_host_input_check;
  const dispatch = (event, target) => {
    checkInput();
    ops.op_host_input_dispatch(document, event, target);
    checkInput();
  };
  const pointer = (command) => ops.op_host_pointer(document, command);
  // The one native CSS :hover commit. Trusted, driven off host geometry, it replaces
  // the retired shim data-tc-hover attribute rewrite. The chain is this document's own
  // inclusive ancestors, so admission always accepts; boundary listeners observe the
  // committed :hover first.
  const commitHover = (chain) => ops.op_host_hover_commit(document, chain);
  const parentOf = Object.getOwnPropertyDescriptor(Node.prototype, "parentNode").get;
  const nodeTypeOf = Object.getOwnPropertyDescriptor(Node.prototype, "nodeType").get;
  const shadowHost = Object.getOwnPropertyDescriptor(ShadowRoot.prototype, "host").get;
  const notifyActivation = ops.op_host_user_activation;
  const activate = () => notifyActivation(document);
  const closeRequest = ops.op_host_close_request,
    lightDismiss = ops.op_host_light_dismiss,
    backdropOf = ops.op_host_modal_backdrop,
    openDialog = Object.getOwnPropertyDescriptor(HTMLDialogElement.prototype, "open").get;
  const canceled = Object.getOwnPropertyDescriptor(Event.prototype, "defaultPrevented").get;
  const eventType = Object.getOwnPropertyDescriptor(Event.prototype, "type").get;
  const controlTag = Object.getOwnPropertyDescriptor(Element.prototype, "tagName").get;
  const controlValues = Object.create(null);
  for (const [tag, Constructor] of [
    ["INPUT", HTMLInputElement],
    ["TEXTAREA", HTMLTextAreaElement],
  ]) {
    const prototype = Constructor.prototype;
    controlValues[tag] = {
      value: Object.getOwnPropertyDescriptor(prototype, "value"),
      disabled: Object.getOwnPropertyDescriptor(prototype, "disabled").get,
      readOnly: Object.getOwnPropertyDescriptor(prototype, "readOnly").get,
      selectionStart: Object.getOwnPropertyDescriptor(prototype, "selectionStart").get,
      selectionEnd: Object.getOwnPropertyDescriptor(prototype, "selectionEnd").get,
      setSelectionRange: prototype.setSelectionRange,
    };
  }
  // A file chooser's selection: genuine Files in a new FileList, like Chrome's own.
  const FileInterface = globalThis.File,
    TransferInterface = globalThis.DataTransfer;
  const fileString = String,
    fileNumber = Number,
    fileBytes = Uint8Array,
    fileArray = Array.isArray;
  const fileIterator = Symbol.iterator;
  function fileParts(bytes) {
    return {
      __proto__: null,
      [fileIterator]() {
        let done = false;
        return {
          __proto__: null,
          next() {
            if (done) return { __proto__: null, done: true };
            done = true;
            return { __proto__: null, value: bytes, done: false };
          },
        };
      },
    };
  }
  // The driver publishes only after the complete Window environment is installed.
  const inputFiles = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "files");
  const inputMultiple = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "multiple").get;
  const inputDisabled = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "disabled").get;
  const transferItems = Object.getOwnPropertyDescriptor(TransferInterface.prototype, "items").get;
  const transferFiles = Object.getOwnPropertyDescriptor(TransferInterface.prototype, "files").get;
  const addItem = globalThis.DataTransferItemList.prototype.add;
  const decode = globalThis.atob,
    charCode = String.prototype.charCodeAt;
  function bytesOf(base64) {
    const text = decode(fileString(base64 ?? ""));
    const bytes = new fileBytes(text.length);
    for (let index = 0; index < text.length; index++) bytes[index] = apply(charCode, text, [index]);
    return bytes;
  }
  function chooseFiles(target, files) {
    let list = null;
    try {
      list = apply(inputFiles.get, target, []);
    } catch {}
    if (list === null || !apply(connected, target, []) || apply(inputDisabled, target, []))
      throw new Error("File selection requires a connected, enabled file input");
    if (!fileArray(files)) throw new TypeError("File selection requires an array of files");
    if (files.length > 1 && !apply(inputMultiple, target, []))
      throw new Error("A file input without multiple accepts one file");
    const data = new TransferInterface(),
      items = apply(transferItems, data, []);
    for (let index = 0; index < files.length; index++) {
      const file = files[index];
      const options = { __proto__: null, type: fileString(file.type ?? "") };
      if (file.lastModified !== null && file.lastModified !== undefined)
        options.lastModified = fileNumber(file.lastModified);
      apply(addItem, items, [
        new FileInterface(fileParts(bytesOf(file.base64)), fileString(file.name), options),
      ]);
    }
    apply(inputFiles.set, target, [apply(transferFiles, data, [])]);
    fire(target, "Event", "input", { bubbles: true, composed: true });
    fire(target, "Event", "change", { bubbles: true });
  }
  function editingControl(target) {
    try {
      return controlValues[apply(controlTag, target, [])] || null;
    } catch {
      return null;
    }
  }
  // Optional embedder evidence retains the actual control across snapshots, never a guest global.
  let guardedInput = null;
  function beginInputGuard(request) {
    guardedInput = null;
    const target = request.selector ? query(request.selector) : apply(activeElement, document, []);
    const getters = editingControl(target);
    if (
      !getters ||
      apply(getters.disabled, target, []) ||
      apply(getters.readOnly, target, []) ||
      apply(activeElement, document, []) !== target ||
      !apply(connected, target, [])
    )
      throw new Error("Typing requires the intended connected editable control to remain focused");
    const value = apply(getters.value.get, target, []);
    const start = apply(getters.selectionStart, target, []) ?? value.length;
    const end = apply(getters.selectionEnd, target, []) ?? value.length;
    guardedInput = {
      target,
      getters,
      expected: apply(slice, value, [0, start]) + request.begin + apply(slice, value, [end]),
    };
  }
  function verifyInputGuard() {
    if (!guardedInput) throw new Error("No retained input control to verify");
    const retained = guardedInput;
    guardedInput = null;
    const { target, getters, expected } = retained;
    const state = {
      expected,
      value: apply(getters.value.get, target, []),
      connected: apply(connected, target, []),
      focused: apply(activeElement, document, []) === target,
    };
    if (!state.connected || !state.focused || state.value !== expected) {
      throw new Error(
        "Trusted typing did not produce the expected focused query; Enter was not sent: " +
          JSON.stringify(state),
      );
    }
    guardedInput = retained;
  }
  function inputGuard(request) {
    if (request === "clear") {
      guardedInput = null;
      return;
    }
    if (request && typeof request.begin === "string") {
      beginInputGuard(request);
      return;
    }
    if (request !== "verify") throw new TypeError("Unsupported input guard request");
    verifyInputGuard();
  }
  let activeRun = 0;
  // Human input waits use host time, independent of page timer acceleration.
  const wait = (milliseconds) => ops.op_host_input_delay(ceil(milliseconds));
  const cancel = () => {
    activeRun++;
    guardedInput = null;
    keyboard.cancel();
    // Release continuations first; the native caller contains cleanup exceptions.
    const state = pointerDevice();
    sendPointer("cancel", [state.cursorX, state.cursorY]);
  };
  // The mouse pointer: the elements under it for pointer and for compatibility mouse
  // boundaries, its position (null before the first event), pressed buttons, the
  // pointerdown target a click resolves against, the client position a pointer lock
  // froze, and whether a canceled pointerdown suppresses compatibility mouse events.
  let device;
  let hovered = null,
    mouseHovered = null;
  function pointerDevice() {
    const state = ops.op_host_pointer_device(document);
    if (!state.initialized) {
      state.downTarget = null;
      state.frozen = null;
      state.position = [0, 0];
      state.movementBase = null;
      state.cursorX = state.cursorY = state.pressed = 0;
      state.suppressed = false;
      if (state.seed) {
        state.cursorX = state.seed[0];
        state.cursorY = state.seed[1];
        state.position = state.movementBase = state.seed;
      }
      state.initialized = true;
    }
    return state;
  }
  const keyboard = createHostKeyboardModifiers(pointerDevice, fire, () =>
    apply(activeElement, document, []),
  );
  function fire(target, name, type, init = {}) {
    return !apply(canceled, trusted(target, name, type, init), []);
  }
  // Dispatch the trusted event and return it, so the close-watcher / light-dismiss ops can
  // inspect the actual pointer/key event.
  function eventFieldMatches(getter, event, expected) {
    try {
      return apply(getter, event, []) === expected;
    } catch {
      return false;
    }
  }
  function validateEvent(event, name, type, init) {
    if (apply(eventType, event, []) !== type)
      throw new Error("Host input event was changed by guest conversion");
    const getters = eventAccessors[name],
      keys = objectKeys(init);
    for (let index = 0; index < keys.length; index++) {
      const key = keys[index],
        getter = getters[key];
      if (getter && !eventFieldMatches(getter, event, init[key]))
        throw new Error("Host input event was changed by guest conversion");
    }
  }
  function trusted(target, name, type, init = {}) {
    checkInput();
    const event = new events[name](type, { __proto__: null, ...init });
    // Published constructors can observe guest conversions. Never trust a renamed event.
    validateEvent(event, name, type, init);
    // Only this captured embedder driver can notify activation. Dispatching an
    // identically named guest event never reaches this capability.
    if (
      (type === "pointerdown" && init.pointerType === "mouse") ||
      type === "mousedown" ||
      (type === "keydown" && init.key !== "Escape" && !keyboard.isModifier(init.key))
    )
      activate();
    dispatch(event, target);
    return event;
  }
  function element(selector) {
    const result =
      selector && typeof selector === "object"
        ? ops.op_remote_handle_get(selector.handle, document)
        : query(selector);
    if (!result) throw new Error("Missing input selector " + selector);
    if (!apply(connected, result, [])) throw new Error("Input target is detached");
    return result;
  }
  // The driver installs before public geometry methods; use the captured native op.
  function centerPoint(target) {
    const box = elementGeometry(target, true).bounds;
    return ops.op_host_pointer_coordinates(
      document,
      box[0] + box[2] / 2,
      box[1] + box[3] / 2,
      true,
    );
  }
  function targetCenter(target) {
    const point = centerPoint(target);
    device.cursorX = point[0];
    device.cursorY = point[1];
  }
  // Shadow-including element ancestors, the target first. The driver's own arrays are
  // indexed directly: guest Array.prototype replacements never reach these steps.
  function ancestors(node) {
    const chain = [];
    while (node) {
      defineProperty(chain, chain.length, {
        __proto__: null,
        value: node,
        writable: true,
        enumerable: true,
        configurable: true,
      });
      const parent = apply(parentOf, node, []);
      if (!parent) break;
      const type = apply(nodeTypeOf, parent, []);
      node = type === 1 ? parent : type === 11 ? shadowParent(parent) : null;
    }
    return chain;
  }
  function shadowParent(fragment) {
    try {
      return apply(shadowHost, fragment, []);
    } catch {
      return null;
    }
  }
  const boundaryTypes = {
    pointer: ["PointerEvent", "pointerout", "pointerleave", "pointerover", "pointerenter"],
    mouse: ["MouseEvent", "mouseout", "mouseleave", "mouseover", "mouseenter"],
  };
  const scopedInit = { bubbles: false, cancelable: false, composed: false };
  // Chrome's boundary order: out at the old node, leave from it up to the common ancestor,
  // over at the new node, enter from below the common ancestor down to it. A node that
  // left the document receives nothing.
  function boundary(kind, from, to, init) {
    if (from && !apply(connected, from, [])) from = null;
    if (from === to) return to;
    const names = boundaryTypes[kind],
      type = names[0],
      out = names[1],
      leave = names[2],
      over = names[3],
      enter = names[4];
    init = { ...init, detail: 0 };
    const left = from ? ancestors(from) : [],
      entered = to ? ancestors(to) : [];
    let shared = 0;
    while (
      shared < left.length &&
      shared < entered.length &&
      left[left.length - 1 - shared] === entered[entered.length - 1 - shared]
    )
      shared++;
    // CSS :hover follows the pointer boundary target. Commit the new inclusive hover
    // chain before any listener runs, so listener-side matches(':hover')/computed
    // style agree. The compatibility mouse boundary mirrors it without recommitting.
    if (kind === "pointer") commitHover(entered);
    if (from) {
      fire(from, type, out, { ...init, relatedTarget: to });
      for (let index = 0; index < left.length - shared; index++)
        fire(left[index], type, leave, { ...init, ...scopedInit, relatedTarget: to });
    }
    if (to) {
      fire(to, type, over, { ...init, relatedTarget: from });
      for (let index = entered.length - shared - 1; index >= 0; index--)
        fire(entered[index], type, enter, { ...init, ...scopedInit, relatedTarget: from });
    }
    return to;
  }
  const pointerBoundary = (to, init) => (hovered = boundary("pointer", hovered, to, init));
  const mouseBoundary = (to, init) => (mouseHovered = boundary("mouse", mouseHovered, to, init));
  // The click target: the capture or lock target a released pointerup went to, else the
  // nearest common inclusive ancestor of the pointerdown and pointerup targets.
  function clickTarget(down, up) {
    const chain = ancestors(down),
      candidates = ancestors(up);
    for (let index = 0; index < candidates.length; index++)
      for (let other = 0; other < chain.length; other++)
        if (chain[other] === candidates[index]) return candidates[index];
    return null;
  }
  const pointerTypes = { move: "pointermove", down: "pointerdown", up: "pointerup" },
    mouseTypes = { move: "mousemove", down: "mousedown", up: "mouseup" };
  // One trusted mouse event at the hit element: Chrome's PointerEventManager steps for the
  // pointer event (capture processing, lock/capture retargeting, boundaries) followed by the
  // compatibility mouse event and, for a release, implicit capture release and the click.
  function mouseButtonNumber(kind, command) {
    if (kind === "move" || !command) return 0;
    return { left: 0, middle: 1, right: 2 }[command.button];
  }
  function mouseDetail(kind, command) {
    if (kind === "move" || (kind === "up" && !device.downTarget)) return 0;
    return command?.click_count ?? 1;
  }
  function mouseButtonPlan(kind, command) {
    const button = mouseButtonNumber(kind, command);
    const mask = [1, 4, 2][button];
    const before = device.pressed;
    const matched = (before & mask) !== 0;
    if ((kind === "down" && matched) || (kind === "up" && !matched)) return null;
    const after = kind === "down" ? before | mask : kind === "up" ? before & ~mask : before;
    const pointerKind = kind === "down" && before ? "move" : kind === "up" && after ? "move" : kind;
    return {
      button,
      after,
      pointerKind,
      detail: mouseDetail(kind, command),
    };
  }
  function updatePointerPosition(kind, hit, position) {
    const previous = device.position;
    if (position) {
      device.cursorX = position[0];
      device.cursorY = position[1];
    } else targetCenter(hit);
    device.position = [device.cursorX, device.cursorY];
    ops.op_host_pointer_position(document, device.cursorX, device.cursorY);
    const locked = pointer("locked");
    if (locked === null) {
      if (device.frozen !== null) device.movementBase = null;
      device.frozen = null;
    } else if (device.frozen === null) device.frozen = previous;
    const base = kind === "move" ? device.movementBase : null;
    device.movementBase = device.position;
    return { locked, base };
  }
  function eventModifiers(command) {
    return keyboard.flags(command?.modifiers);
  }
  function pointerEventInit(kind, plan, base, command) {
    const globalClient = device.frozen || device.position;
    const client = ops.op_host_pointer_coordinates(
      document,
      globalClient[0],
      globalClient[1],
      false,
    );
    const shared = {
      ...eventModifiers(command),
      clientX: client[0],
      clientY: client[1],
      movementX: base ? floor(device.position[0]) - floor(base[0]) : 0,
      movementY: base ? floor(device.position[1]) - floor(base[1]) : 0,
      buttons: device.pressed,
      bubbles: true,
      cancelable: true,
      composed: true,
    };
    return {
      init: {
        ...shared,
        button: kind === "move" ? -1 : plan.button,
        pointerId: 1,
        pointerType: "mouse",
        isPrimary: true,
        pressure: device.pressed ? 0.5 : 0,
      },
      mouseInit: {
        ...shared,
        clientX: floor(client[0]),
        clientY: floor(client[1]),
        button: kind === "move" ? 0 : plan.button,
        detail: kind === "move" ? 0 : plan.detail,
      },
    };
  }
  let pendingCapture = null;
  function captureHere() {
    const changes = pointer("process");
    if (changes[0] || changes[1]) pendingCapture = changes;
    return pointer("capture") || pointer("locked");
  }
  function processPointerCapture(init) {
    const processed = pendingCapture || pointer("process");
    pendingCapture = null;
    const captureInit = { ...init, cancelable: false };
    if (processed[0]) fire(processed[0], "PointerEvent", "lostpointercapture", captureInit);
    if (processed[1]) {
      pointerBoundary(processed[1], init);
      fire(processed[1], "PointerEvent", "gotpointercapture", captureInit);
    }
  }
  function compatibilityInput(kind, target, plan, pointerEvent, init, mouseInit, backdrop) {
    if (kind === "down") {
      lightDismiss(pointerEvent, backdrop !== null);
      if (plan.pointerKind === "down") device.suppressed = apply(canceled, pointerEvent, []);
      device.downTarget = target;
    }
    const mouse = !device.suppressed && fire(target, "MouseEvent", mouseTypes[kind], mouseInit);
    if (kind === "down" && mouse && plan.button === 0) apply(focus, target, []);
    if (kind === "down" && plan.button === 2)
      fire(target, "PointerEvent", "contextmenu", {
        ...legacyPointerInit(init, mouseInit),
        detail: 0,
      });
  }
  function legacyPointerInit(init, mouseInit) {
    return { ...init, clientX: mouseInit.clientX, clientY: mouseInit.clientY };
  }
  function releaseClick(target, captured, locked, plan, init, mouseInit, backdrop) {
    const down = device.downTarget;
    device.downTarget = null;
    const released = down && (captured || locked || clickTarget(down, target));
    // Keep pointer release/capture cleanup even when native activation is disabled.
    if (
      !released ||
      apply(matches, released, [":disabled"]) ||
      (backdrop !== null && !apply(openDialog, backdrop, []))
    )
      return;
    fire(released, "PointerEvent", plan.button === 0 ? "click" : "auxclick", {
      ...legacyPointerInit(init, mouseInit),
      isPrimary: false,
      button: plan.button,
      detail: plan.detail,
    });
    if (plan.button === 0 && plan.detail === 2)
      fire(released, "MouseEvent", "dblclick", { ...mouseInit, detail: plan.detail });
  }
  function finishPointerRelease(
    target,
    hit,
    captured,
    locked,
    plan,
    pointerEvent,
    init,
    mouseInit,
    backdrop,
  ) {
    lightDismiss(pointerEvent, backdrop !== null);
    if (!device.pressed) {
      device.suppressed = false;
      pointer("implicit");
    }
    const released = pointer("process")[0];
    if (released)
      fire(released, "PointerEvent", "lostpointercapture", { ...init, cancelable: false });
    releaseClick(target, captured, locked, plan, init, mouseInit, backdrop);
    if (released && locked === null) {
      // Chrome reconciles an off-viewport capture release against this document's root.
      const releasedHit = hit || apply(documentElement, document, []);
      pointerBoundary(releasedHit, init);
      mouseBoundary(releasedHit, mouseInit);
    }
  }
  function pointerAction(kind, hit, backdrop = null, position = null, command = null) {
    device = pointerDevice();
    const plan = mouseButtonPlan(kind, command);
    if (!plan) return;
    const { locked, base } = updatePointerPosition(kind, hit, position);
    device.pressed = plan.after;
    pointer(device.pressed ? "press" : "release");
    const { init, mouseInit } = pointerEventInit(kind, plan, base, command);
    processPointerCapture(init);
    const captured = locked === null ? pointer("capture") : null;
    const target = locked || captured || hit;
    pointerBoundary(target, init);
    mouseBoundary(target, mouseInit);
    if (!target) return;
    const pointerEvent = trusted(target, "PointerEvent", pointerTypes[plan.pointerKind], init);
    compatibilityInput(kind, target, plan, pointerEvent, init, mouseInit, backdrop);
    if (kind === "up")
      finishPointerRelease(
        target,
        hit,
        captured,
        locked,
        plan,
        pointerEvent,
        init,
        mouseInit,
        backdrop,
      );
  }
  const checkedValue = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "checked").get;
  const selectValue = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, "value").set;
  const selectDisabled = Object.getOwnPropertyDescriptor(
    HTMLSelectElement.prototype,
    "disabled",
  ).get;
  const optionValue = Object.getOwnPropertyDescriptor(HTMLOptionElement.prototype, "value").get;
  const optionLabel = Object.getOwnPropertyDescriptor(HTMLOptionElement.prototype, "label").get;
  const optionsOf = Element.prototype.querySelectorAll;
  function checkControl(target, checked) {
    const state = controlState(target);
    if (!state || state.kind !== 0 || (state.type !== "checkbox" && state.type !== "radio"))
      throw new TypeError("Check requires a checkbox or radio input");
    if (apply(inputDisabled, target, [])) throw new Error("Check target is disabled");
    if (apply(checkedValue, target, []) === checked) return;
    pointerAction("down", target);
    pointerAction("up", target);
  }
  function selectControl(target, value) {
    if (apply(selectDisabled, target, [])) throw new Error("Select target is disabled");
    const options = apply(optionsOf, target, ["option"]);
    let chosen = null;
    for (let at = 0; at < options.length; at++) {
      const option = options[at];
      if (apply(optionValue, option, []) === value || apply(optionLabel, option, []) === value) {
        chosen = apply(optionValue, option, []);
        break;
      }
    }
    if (chosen === null) throw new Error("Select option did not match value or label");
    apply(selectValue, target, [chosen]);
    fire(target, "Event", "input", { bubbles: true, composed: true });
    fire(target, "Event", "change", { bubbles: true });
  }
  function fillControl(target, text) {
    const getters = editingControl(target);
    if (!getters || apply(getters.disabled, target, []) || apply(getters.readOnly, target, []))
      throw new Error("Fill requires a connected enabled editable text control");
    apply(focus, target, []);
    const previous = apply(getters.value.get, target, []);
    const selection = apply(getters.selectionStart, target, []);
    const inputType = text ? "insertText" : "deleteContentBackward";
    // A control with no text selection (e.g. number) has no editable range for the native seam;
    // it edits the value directly after its own cancelable beforeinput.
    if (selection === null) {
      const init = { data: text || null, inputType, bubbles: true, composed: true };
      if (!fire(target, "InputEvent", "beforeinput", { ...init, cancelable: true })) return;
      if (!apply(connected, target, []) || apply(activeElement, document, []) !== target)
        throw new Error("Fill target changed during beforeinput");
      apply(getters.value.set, target, [text]);
      fire(target, "InputEvent", "input", init);
      return;
    }
    // Selection-based controls replace the whole value through the binding's editing seam:
    // beforeinput -> native value edit -> input, with the live focused control re-resolved
    // (an empty fill maps to a non-collapsed deleteContentBackward over the selected range).
    apply(getters.setSelectionRange, target, [0, previous.length, "none"]);
    if (editingInput(target, inputType, text || null) === 0)
      throw new Error("Fill target changed during beforeinput");
  }
  function physicalKey(char, ascii, upper) {
    if ((ascii >= 65 && ascii <= 90) || (ascii >= 97 && ascii <= 122)) return "Key" + upper;
    if (ascii >= 48 && ascii <= 57) return "Digit" + char;
    return char === " " ? "Space" : "";
  }
  // Native editing owns caret, live value ranges and selectionchange bookkeeping.
  const replaceControlSelection = __G.replaceControlSelection;
  // Insert one typed character into the focused editable text control. A selection-supporting
  // control (text/search/textarea) routes through the binding's editing seam, which owns
  // beforeinput -> native value edit -> input and re-resolves the live focused control after any
  // beforeinput listener ran. A selectionless control (e.g. number/email) exposes no editable range
  // to that seam, so — like fillControl — it fires its own cancelable beforeinput, inserts through
  // the select-free value-range seam with the live focused control re-resolved, then fires input.
  function typeInsert(target, getters, char) {
    if (apply(getters.selectionStart, target, []) !== null) {
      if (editingInput(target, "insertText", char) === 0)
        throw new Error("Trusted typing requires native text control editing");
      return;
    }
    const init = { data: char, inputType: "insertText", bubbles: true, composed: true };
    if (!fire(target, "InputEvent", "beforeinput", { ...init, cancelable: true })) return;
    if (
      !apply(connected, target, []) ||
      apply(activeElement, document, []) !== target ||
      !replaceControlSelection(target, char)
    )
      throw new Error("Trusted typing requires native text control editing");
    fire(target, "InputEvent", "input", init);
  }
  async function edit(target, text, run, timing) {
    const getters = editingControl(target);
    if (!getters || apply(getters.disabled, target, []) || apply(getters.readOnly, target, []))
      return;
    let keyIndex = 0;
    for (let index = 0; index < text.length; ) {
      const cadence = timing?.[keyIndex++];
      if (cadence) await wait(cadence.delay);
      if (run !== activeRun) return;
      const char = fromCodePoint(apply(codePointAt, text, [index]));
      index += char.length;
      const ascii = apply(charCode, char, [0]);
      const upper = apply(upperCase, char, []);
      const key = {
        ...keyboard.flags(),
        key: char,
        code: physicalKey(char, ascii, upper),
        keyCode: apply(charCode, upper, [0]),
        bubbles: true,
        cancelable: true,
        composed: true,
      };
      const down = fire(target, "KeyboardEvent", "keydown", key);
      if (
        down &&
        fire(target, "KeyboardEvent", "keypress", {
          ...key,
          charCode: ascii,
          keyCode: ascii,
        })
      ) {
        // A guest-canceled beforeinput edits nothing; an unreachable control means typing could
        // not reach editable text.
        typeInsert(target, getters, char);
      }
      await wait(cadence ? cadence.dwell : 110);
      if (run !== activeRun) return;
      fire(target, "KeyboardEvent", "keyup", key);
    }
  }
  function controlState(target) {
    for (let kind = 0; kind < controlGetters.length; kind++) {
      const getters = controlGetters[kind];
      try {
        return {
          form: apply(getters.form, target, []),
          type: apply(getters.type, target, []),
          kind,
        };
      } catch {}
    }
    return null;
  }
  const blockingImplicitStates = {
    __proto__: null,
    text: true,
    search: true,
    tel: true,
    url: true,
    email: true,
    password: true,
    date: true,
    month: true,
    week: true,
    time: true,
    "datetime-local": true,
    number: true,
  };
  const implicitSubmissionStates = {
    __proto__: null,
    ...blockingImplicitStates,
    checkbox: true,
    radio: true,
    range: true,
  };
  function trustedSubmitter(candidate) {
    fire(candidate, "PointerEvent", "click", {
      bubbles: true,
      cancelable: true,
      composed: true,
    });
  }
  function untrustedSubmitter(candidate) {
    apply(click, candidate, []);
  }
  function acceptsImplicitSubmission(state) {
    return state && state.kind === 0 && state.form && implicitSubmissionStates[state.type];
  }
  function submit(target, activateSubmitter = trustedSubmitter) {
    const state = controlState(target);
    if (!acceptsImplicitSubmission(state)) return;
    let fields = 0;
    const candidates = controls("input,button");
    for (let index = 0; index < candidates.length; index++) {
      const candidate = candidates[index],
        value = controlState(candidate);
      if (value?.form !== state.form) continue;
      if (value.type === "submit" || (value.kind === 0 && value.type === "image")) {
        if (!apply(matches, candidate, [":disabled"])) activateSubmitter(candidate);
        return;
      }
      if (value.kind === 0 && blockingImplicitStates[value.type]) fields++;
    }
    if (fields <= 1) apply(requestSubmit, state.form, []);
  }
  let activeChild = null;
  let activeFrame = null;
  // Real pointer input has engaged this Page, so stationary maintenance may run.
  // The seeded start cursor alone never engages it: no hover is fabricated.
  let engaged = false;
  function localHit(point) {
    const local = ops.op_host_pointer_coordinates(document, point[0], point[1], false);
    const hits = ops.op_live_elements_at_point(document, local[0], local[1]);
    return hits.length ? hits[0] : null;
  }
  function boundaryAt(target, point, command) {
    device = pointerDevice();
    const local = ops.op_host_pointer_coordinates(document, point[0], point[1], false);
    const init = {
      ...eventModifiers(command),
      clientX: local[0],
      clientY: local[1],
      buttons: device.pressed,
      bubbles: true,
      cancelable: true,
      composed: true,
      pointerId: 1,
      pointerType: "mouse",
      isPrimary: true,
      pressure: device.pressed ? 0.5 : 0,
      button: -1,
    };
    pointerBoundary(target, init);
    mouseBoundary(target, {
      ...init,
      clientX: floor(init.clientX),
      clientY: floor(init.clientY),
      button: 0,
    });
  }
  // The trusted wheel default action. Capture/lock do not retarget a wheel: it goes
  // to the element under the cursor. A preventDefault on a non-passive listener blocks
  // the default scroll; a passive listener cannot. Ctrl/Meta browser-zoom combinations
  // are rejected before dispatch, never silently turned into a scroll.
  function wheelAction(hit, point, command) {
    if (!hit) throw new Error("Native wheel requires an element under the cursor");
    device = pointerDevice();
    const flags = eventModifiers(command);
    if (flags.ctrlKey || flags.metaKey)
      throw new Error("Native wheel does not support Ctrl/Meta browser zoom");
    const local = ops.op_host_pointer_coordinates(document, point[0], point[1], false);
    const event = trusted(hit, "WheelEvent", "wheel", {
      ...flags,
      clientX: floor(local[0]),
      clientY: floor(local[1]),
      deltaX: command.delta_x,
      deltaY: command.delta_y,
      deltaZ: 0,
      deltaMode: 0,
      buttons: device.pressed,
      bubbles: true,
      cancelable: true,
      composed: true,
    });
    // A canceled default or a target the handlers detached commits no offsets; no
    // stale plan is applied after listeners mutate the page.
    if (apply(canceled, event, []) || !apply(connected, hit, [])) return;
    const moved = ops.op_live_wheel_scroll(hit, command.delta_x, command.delta_y);
    const scheduleScroll = __G.scheduleScroll;
    for (let index = 0; index < moved.elements.length; index++)
      scheduleScroll(moved.elements[index], false);
    if (moved.viewport) scheduleScroll(document, true);
  }
  // Route a wheel to the element under the cursor, descending into the child frame
  // there (that frame owns its own default scroll), without disturbing hover state.
  function wheelPointer(point, command) {
    const hit = localHit(point);
    const child = ops.op_host_child_pointer(document, hit);
    if (child) {
      child("wheel", point, command);
      return;
    }
    wheelAction(hit, point, command);
  }
  // Stationary hover maintenance: re-hit-test the current cursor and update only the
  // boundary/CSS-hover state, never a pointermove. Routing mirrors a move's hit path
  // (into the child frame under the cursor) but acquires no capture and plans no
  // pointer event, so an unchanged chain emits nothing (boundary() no-ops).
  function reconcileAt(point, command) {
    const hit = localHit(point);
    const child = ops.op_host_child_pointer(document, hit);
    if (activeChild && activeChild !== child) activeChild("leave", point, command);
    activeChild = child;
    if (child) {
      activeFrame = hit;
      boundaryAt(activeFrame, point, command);
      child("reconcile", point, command);
      return;
    }
    activeFrame = null;
    boundaryAt(hit, point, command);
  }
  function cancelPointerState(point) {
    if (activeChild) activeChild("cancel", point);
    device = pointerDevice();
    device.pressed = 0;
    device.downTarget = null;
    device.suppressed = false;
    pendingCapture = null;
    pointer("release");
    pointer("implicit");
    pointer("process");
  }
  function touchAt(point) {
    checkInput();
    const client = ops.op_host_pointer_coordinates(document, point[0], point[1], false);
    const hit = ops.op_host_touch_hit(document, client[0], client[1]);
    if (!hit) throw new Error("Native touch requires an element under the point");
    const child = ops.op_host_child_pointer(document, hit);
    if (child) return child("touch", point, null);
    ops.op_host_touch(document, { client, screen: point }, (element) => {
      apply(focus, element, []);
    });
    checkInput();
  }
  function routePointerAt(kind, point, command) {
    engaged = true;
    const hit = localHit(point);
    const childCaptured = activeChild && activeChild("capture");
    const capturedHere = captureHere();
    const child = capturedHere
      ? null
      : childCaptured
        ? activeChild
        : ops.op_host_child_pointer(document, hit);
    if (activeChild && activeChild !== child) activeChild("leave", point, command);
    activeChild = child;
    if (child) {
      if (!childCaptured) activeFrame = hit;
      boundaryAt(activeFrame, point, command);
      child(kind, point, command);
      return;
    }
    activeFrame = null;
    pointerAction(kind, hit, null, point, command);
  }
  function pagePointer(kind, point, command) {
    if (!ops.op_window_active(inputWindow)) return false;
    if (kind === "touch") return touchAt(point);
    if (kind === "cancel") {
      cancelPointerState(point);
      return;
    }
    if (kind === "capture") return !!(captureHere() || (activeChild && activeChild("capture")));
    if (kind === "leave") {
      if (activeChild) activeChild("leave", point, command);
      activeChild = activeFrame = null;
      boundaryAt(null, point, command);
      return;
    }
    if (kind === "reconcile") {
      reconcileAt(point, command);
      return;
    }
    if (kind === "wheel") {
      engaged = true;
      wheelPointer(point, command);
      return;
    }
    routePointerAt(kind, point, command);
  }
  function sendPointer(kind, point, command = null) {
    const root = ops.op_host_page_pointer(document);
    apply(root, undefined, [kind, point, command]);
  }
  // ===================== #536 native HTML5 drag-and-drop lifecycle =====================
  // A trusted dragstart → drag/dragenter/dragover/dragleave → drop/dragend sequence with one
  // operation-owned DataTransfer, distinct from the held-pointer drag above (down/move/up
  // fabricate no drag events). Source and the optional drop target resolve in this one
  // document; the path never descends into a child frame, so the drag stays in its owning
  // document. The operation handle is host-only: a guest observes its event's data, never a
  // trusted handle. The Rust admission already bounded the step; these services own lifecycle
  // ordering, stage access and cleanup.
  const dragBegin = (data) => ops.op_host_drag_begin(document, data);
  const dragAssociate = (stage) => ops.op_host_drag_associate(document, stage);
  const dragDisassociate = () => ops.op_host_drag_disassociate(document);
  const dragFinish = (accepted) => ops.op_host_drag_finish(document, accepted);
  const dragDispose = () => ops.op_host_drag_dispose(document);
  // Each drag event carries the mouse coordinate surface (DragEvent extends MouseEvent) at the
  // current point, with no pressed buttons (the HTML5 drag supersedes the pointer stream).
  function dragInit(point) {
    const local = ops.op_host_pointer_coordinates(document, point[0], point[1], false);
    return {
      ...keyboard.flags(),
      clientX: floor(local[0]),
      clientY: floor(local[1]),
      button: 0,
      buttons: 0,
      bubbles: true,
      cancelable: true,
      composed: true,
    };
  }
  // One trusted drag event: associate the operation-owned DataTransfer for just this dispatch,
  // then disassociate it in a finally so a saved wrapper can never act in a later event.
  // Returns false when the handler called preventDefault.
  function dragDispatch(type, target, point, stage) {
    const transfer = dragAssociate(stage);
    try {
      return fire(target, "DragEvent", type, { ...dragInit(point), dataTransfer: transfer });
    } finally {
      dragDisassociate();
    }
  }
  function dragSamplePoint(from, to, index, steps) {
    if (index === steps) return to;
    return [
      from[0] + ((to[0] - from[0]) * index) / steps,
      from[1] + ((to[1] - from[1]) * index) / steps,
    ];
  }
  // Walk the bounded path from source to target. Each sample fires drag on the source, the
  // boundary dragleave/dragenter when the hit element changes, and dragover on the current
  // target; a canceled dragover accepts the drop there. A source a handler detaches ends the
  // move honestly with whatever was negotiated so far.
  function dragMove(command, source, from, to) {
    let over = null,
      accepted = false;
    for (let index = 1; index <= command.steps; index++) {
      const point = dragSamplePoint(from, to, index, command.steps);
      const hit = localHit(point);
      dragDispatch("drag", source, point, "protected");
      if (!apply(connected, source, [])) return { over, accepted };
      if (hit !== over) {
        if (over) dragDispatch("dragleave", over, point, "protected");
        dragDispatch("dragenter", hit, point, "protected");
        over = hit;
      }
      accepted = !dragDispatch("dragover", over, point, "protected");
    }
    return { over, accepted };
  }
  // The drop/dragend tail. An accepted drop over a still-connected target reads the store
  // (read-only); dragFinish commits the negotiated effect (or none when nothing accepted), and
  // a still-connected source gets dragend. A detached source/target skips its own event.
  function dragComplete(command, source, from, to) {
    const result = dragMove(command, source, from, to);
    if (result.accepted && apply(connected, result.over, []))
      dragDispatch("drop", result.over, centerPoint(result.over), "readOnly");
    dragFinish(result.accepted);
    if (apply(connected, source, []))
      dragDispatch("dragend", source, centerPoint(source), "protected");
  }
  function dragLifecycle(command) {
    const source = element(command.source);
    if (!apply(draggable, source, [])) throw new Error("HTML5 drag source is not draggable");
    if (pointerDevice().pressed) throw new Error("HTML5 drag requires a released pointer button");
    const target = command.target ? element(command.target) : source;
    const from = centerPoint(source);
    const to = centerPoint(target);
    try {
      dragBegin(command.data);
      // A canceled dragstart (or a start handler that detaches the source) ends the drag with
      // no drop and no dragend, exactly as HTML's drag-and-drop defines.
      if (dragDispatch("dragstart", source, from, "readWrite") && apply(connected, source, []))
        dragComplete(command, source, from, to);
    } finally {
      dragDispose();
    }
  }
  // =================== end #536 native HTML5 drag-and-drop lifecycle ===================
  function coordinateMove(command) {
    const state = pointerDevice();
    const start = state.position;
    for (let index = 1; index <= command.steps; index++) {
      const x =
        index === command.steps
          ? command.x
          : start[0] + ((command.x - start[0]) * index) / command.steps;
      const y =
        index === command.steps
          ? command.y
          : start[1] + ((command.y - start[1]) * index) / command.steps;
      sendPointer("move", [x, y], command);
    }
  }
  async function mouseCommand(command, run) {
    if (command.kind === "move") {
      coordinateMove(command);
      return;
    }
    if (command.kind === "wheel") {
      const state = pointerDevice();
      sendPointer("wheel", [state.cursorX, state.cursorY], command);
      return;
    }
    if (command.kind !== "click") {
      const state = pointerDevice();
      sendPointer(command.kind, [state.cursorX, state.cursorY], command);
      return;
    }
    coordinateMove(command);
    for (let detail = 1; detail <= command.click_count; detail++) {
      const step = { ...command, click_count: detail };
      sendPointer("down", [command.x, command.y], step);
      if (command.delay_ms) await ops.op_host_input_delay(command.delay_ms);
      if (run !== activeRun) return;
      sendPointer("up", [command.x, command.y], step);
    }
  }
  function selectorClick(selector) {
    const intended = element(selector);
    const backdrop = backdropOf(intended);
    if (backdrop) {
      pointerAction("down", backdrop, backdrop);
      pointerAction("up", backdrop, backdrop);
      return;
    }
    pointerAction("down", intended);
    pointerAction("up", intended);
  }
  function pointerStep(step) {
    if (step.move) {
      pointerAction("move", element(step.move.selector));
      return true;
    }
    if (
      (step.down !== null && step.down !== undefined) ||
      (step.up !== null && step.up !== undefined)
    ) {
      pointerAction(
        step.down !== null && step.down !== undefined ? "down" : "up",
        element(step.down ?? step.up),
      );
      return true;
    }
    if (step.click) {
      selectorClick(step.click);
      return true;
    }
    return false;
  }
  function retainedControlStep(step) {
    if (step.check) {
      checkControl(element(step.check.selector), step.check.checked);
      return true;
    }
    if (step.select) {
      selectControl(element(step.select.selector), step.select.value);
      return true;
    }
    if (step.submit) {
      apply(requestSubmit, element(step.submit), []);
      return true;
    }
    if (step.fill) {
      fillControl(element(step.fill.selector), hostString(step.fill.value));
      return true;
    }
    return false;
  }
  function exposedInput(step) {
    if (step.rawDispatch) {
      const command = step.rawDispatch;
      const Constructor = rawEvents[command.event_class];
      if (typeof Constructor !== "function")
        throw new RawTypeError("Event constructor is unavailable");
      const target = element(command.locator);
      checkInput();
      apply(rawDispatch, target, [
        new Constructor(command.type, { __proto__: null, ...command.init }),
      ]);
      checkInput();
      return true;
    }
    if (step.surfaceScroll) {
      const command = step.surfaceScroll;
      if (command.locator !== null) sendPointer("move", centerPoint(element(command.locator)), {});
      const state = pointerDevice();
      sendPointer("wheel", [state.cursorX, state.cursorY], {
        delta_x: command.x,
        delta_y: command.y,
      });
      return true;
    }
    if (!step.surfaceIntoView) return false;
    const moved = ops.op_live_scroll_into_view(element(step.surfaceIntoView), 1, 1, 0, false);
    for (let index = 0; index < moved.elements.length; index++)
      __G.scheduleScroll(moved.elements[index], false);
    if (moved.viewport) __G.scheduleScroll(document, true);
    return true;
  }
  function immediateStep(step) {
    if (exposedInput(step)) return true;
    if (step.blur) {
      apply(blur, apply(activeElement, document, []), []);
      return true;
    }
    if (step.focus) {
      apply(focus, element(step.focus), []);
      return true;
    }
    if (step.files) {
      chooseFiles(element(step.files.selector), step.files.files);
      return true;
    }
    return retainedControlStep(step) || pointerStep(step);
  }
  async function escapeKeyup(init, run, dwell) {
    closeRequest(document);
    await wait(dwell ?? 0);
    if (run !== activeRun) return;
    fire(apply(activeElement, document, []), "KeyboardEvent", "keyup", init);
  }
  async function delayedKeyup(target, init, dwell, run) {
    await wait(dwell);
    if (run === activeRun) fire(target, "KeyboardEvent", "keyup", init);
  }
  function pressKey(target, key, run, dwell, information) {
    const keyCode = key === "Enter" ? 13 : key === "Tab" ? 9 : key === "Escape" ? 27 : 0;
    const init = {
      ...keyboard.flags(),
      key,
      code: key,
      keyCode,
      ...information,
      bubbles: true,
      cancelable: true,
      composed: true,
    };
    const down = fire(target, "KeyboardEvent", "keydown", init);
    if (down && key === "Escape") return escapeKeyup(init, run, dwell);
    if (down && (key === "Enter" || key.length === 1)) {
      const code = information
        ? information.which
        : key === "Enter"
          ? 13
          : apply(charCode, key, [0]);
      const pressed = fire(target, "KeyboardEvent", "keypress", { ...init, charCode: code });
      if (pressed && key === "Enter") submit(target);
    }
    if (dwell !== null && dwell !== undefined) return delayedKeyup(target, init, dwell, run);
    fire(target, "KeyboardEvent", "keyup", init);
  }
  // === #542 native keyboard: BEGIN (owned by #542; keep contiguous, never fold into the
  // pointer/mouse/drag path) ===============================================================
  // Granular native keyboard: explicit key down/up/repeat, press/chords, fixed down-anchored
  // holds and keyup->next-keydown cadence, and the admitted canonical editing defaults. It
  // drives the real event timeline (keydown -> keypress -> cancelable beforeinput -> canonical
  // edit -> input -> remaining hold -> keyup) over the M0-proven native seams and shares the
  // single physical-key tracker (`keyboard`) with the mouse path. Blocked canonical editing
  // raises a typed capability error; it is never a silent no-op or a guest-script value edit.
  // Key text never appears in a thrown error string.
  const isContentEditable = Object.getOwnPropertyDescriptor(
    HTMLElement.prototype,
    "isContentEditable",
  ).get;
  const hasAttribute = Element.prototype.hasAttribute;
  const lowerCase = String.prototype.toLowerCase;
  const selectMethods = {
    __proto__: null,
    INPUT: HTMLInputElement.prototype.select,
    TEXTAREA: HTMLTextAreaElement.prototype.select,
  };
  const buttonTypes = { __proto__: null, button: true, submit: true, reset: true };
  const checkTypes = { __proto__: null, checkbox: true, radio: true };
  const ownEnterTypes = { __proto__: null, image: true, file: true, color: true };
  const caretEdits = {
    __proto__: null,
    caretLeft: true,
    caretRight: true,
    caretUp: true,
    caretDown: true,
    home: true,
    end: true,
  };
  const caretOp = ops.op_host_caret_selection;
  const focusStep = ops.op_host_sequential_focus;
  const deleteOp = ops.op_host_keyboard_delete;
  const editingInput = ops.op_host_editing_input;
  function safeTag(target) {
    try {
      return apply(controlTag, target, []);
    } catch {
      return null;
    }
  }
  function safeContentEditable(target) {
    try {
      return apply(isContentEditable, target, []) === true;
    } catch {
      return false;
    }
  }
  // A KeyboardEvent init for a resolved key descriptor under the current modifier state.
  // A printable key's `key` follows the held Shift; a named/typed key carries a fixed `key`.
  function keyboardInit(kd, repeat) {
    const flags = keyboard.flags();
    const key = kd.unshifted !== undefined ? (flags.shiftKey ? kd.shifted : kd.unshifted) : kd.key;
    return {
      __proto__: null,
      ...flags,
      key,
      code: kd.code,
      keyCode: kd.keyCode,
      location: kd.location,
      repeat,
      bubbles: true,
      cancelable: true,
      composed: true,
    };
  }
  // The connected, enabled editable text control at `target`, or null (not editable here).
  function keyboardEditable(target) {
    const getters = editingControl(target);
    if (!getters || apply(getters.disabled, target, [])) return null;
    return getters;
  }
  function rejectUnsupportedEditable(target) {
    if (!editingControl(target) && safeContentEditable(target))
      throw new Error("Native keyboard editing of contenteditable is not supported");
  }
  // The binding's editing seam owns beforeinput -> native value edit -> input, re-resolving the
  // live focused control after any beforeinput listener ran. 0 unreachable (the control went
  // stale after beforeinput), 1 edited, 2 guest-canceled beforeinput (nothing edited).
  function editDefault(target, inputType, data) {
    if (editingInput(target, inputType, data) === 0)
      throw new Error("Native keyboard target changed during beforeinput");
  }
  function insertDefault(target, inputType, data) {
    const getters = keyboardEditable(target);
    if (!getters) {
      rejectUnsupportedEditable(target);
      return;
    }
    if (apply(getters.readOnly, target, [])) return;
    editDefault(target, inputType, data);
  }
  // Backspace/Delete. A noncollapsed selection deletes whole through the canonical select-free
  // replace seam; a collapsed caret removes one grapheme through the dedicated deletion seam
  // (cancelable beforeinput -> native edit -> input -> selectionchange, never a `select`), or
  // no-ops at a value boundary. Neither path is a guest-script value-string edit.
  function deleteDefault(target, forward) {
    const getters = keyboardEditable(target);
    if (!getters) {
      rejectUnsupportedEditable(target);
      return;
    }
    if (apply(getters.readOnly, target, [])) return;
    const start = apply(getters.selectionStart, target, []);
    const end = apply(getters.selectionEnd, target, []);
    if (start === null || end === null)
      throw new Error("Native keyboard deletion requires a text control with a selection range");
    if (start === end) deleteOp(target, forward);
    else editDefault(target, forward ? "deleteContentForward" : "deleteContentBackward", null);
  }
  // Arrow/Home/End caret movement default over the focused text control. Vertical moves with
  // no rendered-line geometry are explicitly unsupported (never an invented caret).
  function caretDefault(target, editKind, extend) {
    if (caretOp(target, editKind, extend === true) === 3)
      throw new Error("Native keyboard vertical caret movement has no rendered-line geometry");
  }
  function selectAllDefault(target) {
    const getters = editingControl(target);
    if (getters && !apply(getters.disabled, target, [])) {
      apply(selectMethods[apply(controlTag, target, [])], target, []);
      return;
    }
    if (safeContentEditable(target))
      throw new Error("Native keyboard select-all of contenteditable is not supported");
  }
  // Tab / Shift+Tab sequential focus within the addressed document, wrapping once at the
  // document edge. A child-frame boundary is not descended into on the raw route.
  function tabDefault(backward) {
    if (focusStep(document, backward, false) === 2) focusStep(document, backward, true);
  }
  function enterDefault(target) {
    const tag = safeTag(target);
    if (tag === "INPUT") {
      submit(target);
      return;
    }
    if (tag === "TEXTAREA") insertDefault(target, "insertLineBreak", null);
  }
  function activationKinds(target) {
    const tag = safeTag(target);
    const state = controlState(target);
    const type = state && state.kind === 0 ? state.type : null;
    const isInput = tag === "INPUT";
    const button = tag === "BUTTON" || (isInput && buttonTypes[type] === true);
    return {
      __proto__: null,
      tag,
      input: isInput,
      type,
      button,
      space: button || (isInput && checkTypes[type] === true),
    };
  }
  function enterActivates(kinds, target, init) {
    if (kinds.button) return true;
    if (kinds.tag === "A" && apply(hasAttribute, target, ["href"])) return true;
    return (
      kinds.input &&
      ownEnterTypes[kinds.type] === true &&
      !init.ctrlKey &&
      !init.metaKey &&
      !init.altKey
    );
  }
  // Keyboard activation of a control: Enter on a button/link at keydown, Space on a
  // button/checkbox/radio at keyup. A disabled control is frozen against activation.
  function keyboardActivate(kd, init, target, phase) {
    if (apply(matches, target, [":disabled"])) return;
    const kinds = activationKinds(target);
    if (phase === "down" && kd.edit === "enter" && enterActivates(kinds, target, init))
      trustedSubmitter(target);
    else if (phase === "up" && kd.unshifted === " " && kinds.space) trustedSubmitter(target);
  }
  function isSelectAll(init) {
    return (init.ctrlKey || init.metaKey) && apply(lowerCase, init.key, []) === "a" && !init.altKey;
  }
  // The uncanceled keydown default: keypress for printable/Enter, then activation and the
  // canonical editing/navigation default. A Control/Meta command chord produces no
  // character, so (like Chrome) it fires no keypress — the select-all and other command
  // defaults below still run.
  function keydownDefault(kd, init, target) {
    const printable = kd.unshifted !== undefined;
    const enter = kd.edit === "enter";
    if ((printable || enter) && !init.ctrlKey && !init.metaKey) {
      const charPoint = enter ? 13 : apply(codePointAt, init.key, [0]);
      if (
        !fire(target, "KeyboardEvent", "keypress", {
          ...init,
          charCode: charPoint,
          keyCode: charPoint,
        })
      )
        return;
    }
    keyboardActivate(kd, init, target, "down");
    if (printable && isSelectAll(init)) {
      selectAllDefault(target);
      return;
    }
    if (init.ctrlKey || init.metaKey || init.altKey) return;
    keyboardEditDefault(kd, init, target, printable, enter);
  }
  function keyboardEditDefault(kd, init, target, printable, enter) {
    if (enter) enterDefault(target);
    else if (kd.edit === "deleteBackward") deleteDefault(target, false);
    else if (kd.edit === "deleteForward") deleteDefault(target, true);
    else if (printable) insertDefault(target, "insertText", init.key);
    else if (kd.edit === "tab") tabDefault(init.shiftKey === true);
    else if (kd.edit === "escape") closeRequest(document);
    else if (caretEdits[kd.edit]) caretDefault(target, kd.edit, init.shiftKey);
  }
  // Down-anchored hold: the elapsed synchronous handler/default time counts toward the hold.
  async function holdRemaining(downTime, holdMs) {
    const remaining = holdMs - (ops.op_now_perf() - downTime);
    if (remaining > 0) await wait(remaining);
  }
  function assertRepeat(kd, assertion) {
    const wasHeld = keyboard.isHeld(kd.code);
    if (assertion !== null && assertion !== undefined && assertion !== wasHeld)
      throw new Error("Native keyboard repeat assertion did not match the held key state");
    return wasHeld;
  }
  function keyboardDown(kd, repeatAssertion) {
    if (kd.modifier) {
      assertRepeat(kd, repeatAssertion);
      keyboard.transition({ kind: "down", key: kd.name, code: kd.code });
      return;
    }
    const repeat = assertRepeat(kd, repeatAssertion);
    keyboard.hold(kd.code);
    const target = apply(activeElement, document, []);
    const init = keyboardInit(kd, repeat);
    if (fire(target, "KeyboardEvent", "keydown", init)) keydownDefault(kd, init, target);
  }
  function keyboardUp(kd) {
    if (kd.modifier) {
      keyboard.transition({ kind: "up", key: kd.name, code: kd.code });
      return;
    }
    keyboard.release(kd.code);
    const target = apply(activeElement, document, []);
    const init = keyboardInit(kd, false);
    if (fire(target, "KeyboardEvent", "keyup", init)) keyboardActivate(kd, init, target, "up");
  }
  async function keyboardPress(command, run) {
    const introduced = [];
    for (let index = 0; index < command.chord.length; index++) {
      const mod = command.chord[index];
      if (!keyboard.isHeld(mod.code)) {
        keyboard.transition({ kind: "down", key: mod.name, code: mod.code });
        defineProperty(introduced, introduced.length, {
          __proto__: null,
          value: mod,
          writable: true,
          enumerable: true,
          configurable: true,
        });
      }
    }
    const kd = command.main;
    const repeat = keyboard.isHeld(kd.code);
    keyboard.hold(kd.code);
    const init = keyboardInit(kd, repeat);
    const down = ops.op_now_perf();
    const target = apply(activeElement, document, []);
    if (fire(target, "KeyboardEvent", "keydown", init)) keydownDefault(kd, init, target);
    await holdRemaining(down, command.holdMs);
    if (run !== activeRun) return;
    keyboard.release(kd.code);
    const releaseTarget = apply(activeElement, document, []);
    const upInit = keyboardInit(kd, false);
    if (fire(releaseTarget, "KeyboardEvent", "keyup", upInit))
      keyboardActivate(kd, upInit, releaseTarget, "up");
    for (let index = introduced.length - 1; index >= 0; index--)
      keyboard.transition({
        kind: "up",
        key: introduced[index].name,
        code: introduced[index].code,
      });
  }
  // Reject the whole admitted batch before any dispatch when the live held state is
  // incompatible: pre-held Control/Meta/Alt, a held Shift against any unshifted character,
  // or a physically held main key being typed again.
  function admitType(command) {
    const flags = keyboard.flags();
    if (flags.ctrlKey || flags.metaKey || flags.altKey)
      throw new Error("Native keyboard typing cannot run while Control, Meta or Alt is held");
    for (let index = 0; index < command.keys.length; index++) {
      const key = command.keys[index];
      if (flags.shiftKey && !key.shift)
        throw new Error(
          "Native keyboard typing with Shift held requires every character to be a shifted key",
        );
      if (keyboard.isHeld(key.code))
        throw new Error("Native keyboard typing cannot repeat a physically held key");
    }
  }
  async function typeOneKey(key, holdMs, run) {
    const target = apply(activeElement, document, []);
    keyboard.hold(key.code);
    const init = keyboardInit(key, false);
    const down = ops.op_now_perf();
    if (fire(target, "KeyboardEvent", "keydown", init)) {
      const charPoint = apply(codePointAt, key.key, [0]);
      if (
        fire(target, "KeyboardEvent", "keypress", {
          ...init,
          charCode: charPoint,
          keyCode: charPoint,
        })
      )
        insertDefault(target, "insertText", key.key);
    }
    await holdRemaining(down, holdMs);
    if (run !== activeRun) return;
    keyboard.release(key.code);
    fire(apply(activeElement, document, []), "KeyboardEvent", "keyup", keyboardInit(key, false));
  }
  async function keyboardType(command, run) {
    admitType(command);
    let tempShift = false;
    for (let index = 0; index < command.keys.length; index++) {
      if (run !== activeRun) return;
      if (index > 0 && command.intervalMs > 0) {
        await wait(command.intervalMs);
        if (run !== activeRun) return;
      }
      const key = command.keys[index];
      if (key.shift && !keyboard.flags().shiftKey) {
        keyboard.transition({ kind: "down", key: "Shift", code: "ShiftLeft" });
        tempShift = true;
      } else if (!key.shift && tempShift) {
        keyboard.transition({ kind: "up", key: "Shift", code: "ShiftLeft" });
        tempShift = false;
      }
      await typeOneKey(key, command.holdMs, run);
      if (run !== activeRun) return;
    }
    if (tempShift) keyboard.transition({ kind: "up", key: "Shift", code: "ShiftLeft" });
  }
  async function keyboardCommand(command, run) {
    if (command.op === "down") keyboardDown(command.kd, command.repeat);
    else if (command.op === "up") keyboardUp(command.kd);
    else if (command.op === "press") await keyboardPress(command, run);
    else await keyboardType(command, run);
  }
  // === #542 native keyboard: END =========================================================
  function immediateDeviceStep(step) {
    if (step.touch) {
      sendPointer("touch", [step.touch.x, step.touch.y]);
      return true;
    }
    if (step.drag) {
      dragLifecycle(step.drag);
      return true;
    }
    if (step.inputGuard !== null && step.inputGuard !== undefined) {
      inputGuard(step.inputGuard);
      return true;
    }
    return false;
  }
  // Preserve the original Promise (or synchronous press) without an extra await.
  function editableInputStep(step, run) {
    const target = apply(activeElement, document, []);
    if (step.type !== null && step.type !== undefined)
      return edit(target, hostString(step.type), run, step.keyTiming);
    if (step.press !== null && step.press !== undefined)
      return pressKey(target, hostString(step.press), run, step.keyDwell, step.keyInfo);
    throw new TypeError("Unsupported input step");
  }
  async function input(steps) {
    // Rust admits the complete request before entering this private callback.
    const run = ++activeRun;
    keyboard.begin();
    const human = steps.length === 1 ? ownDescriptor(steps[0], "human")?.value : null;
    if (human) steps = humanPlan(human.steps, human.options);
    for (let stepIndex = 0; stepIndex < steps.length; stepIndex++) {
      const step = steps[stepIndex];
      if (run !== activeRun) return;
      checkInput();
      if (step.modifier) {
        keyboard.transition(step.modifier);
        continue;
      }
      if (step.mouse) {
        await mouseCommand(step.mouse, run);
        continue;
      }
      if (immediateDeviceStep(step)) continue;
      if (step.wait !== null && step.wait !== undefined) {
        await wait(max(0, hostNumber(step.wait)));
        continue;
      }
      // Keyboard commands are resolved and admitted in Rust.
      if (step.keyboard !== null && step.keyboard !== undefined) {
        await keyboardCommand(step.keyboard, run);
        continue;
      }
      if (immediateStep(step)) continue;
      const pending = editableInputStep(step, run);
      if (pending) await pending;
    }
  }
  // One owner-scoped maintenance pass. The host registers a fresh maintenance
  // authority before this runs. A held button, active capture or pointer lock pins
  // the hover target, and an unengaged Page has no hover to maintain, so each is a
  // no-op. Otherwise re-hit-test the stationary cursor and report whether the
  // pointer-hover chain changed (boundary events fired, native :hover recommitted).
  function reconcile() {
    const state = pointerDevice();
    if (!engaged || state.pressed || pointer("locked") !== null) return false;
    const before = hovered;
    sendPointer("reconcile", [state.cursorX, state.cursorY]);
    return hovered !== before;
  }
  // The shim retains its existing untrusted event contract; only the Rust input
  // capability above uses trusted dispatch. Neither callback is a page global.
  __G.implicitSubmit = (target) => submit(target, untrustedSubmitter);
  __G.keyboardClick = untrustedSubmitter;
  ops.op_set_host_input_driver(
    input,
    cancel,
    (x, y) => {
      const state = pointerDevice();
      state.cursorX = x;
      state.cursorY = y;
      state.position = [x, y];
      state.movementBase = [x, y];
      ops.op_host_pointer_position(document, x, y);
    },
    pagePointer,
    reconcile,
  );
})();
