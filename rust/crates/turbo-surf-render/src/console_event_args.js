// Capture bounded primitive arguments at emission; never traverse guest objects.
const __eventArgCreate = Object.create;
const __eventArgPlain = Object.setPrototypeOf;
const __eventArgString = String;
const __eventArgApply = Reflect.apply;
const __eventArgSlice = String.prototype.slice;
__G.consoleEventArgs = (args) => {
  const rows = __eventArgPlain([], null);
  for (let i = 0; i < args.length && i < 32; i++) {
    const value = args[i];
    const row = __eventArgCreate(null);
    row.type = value === null ? "null" : typeof value;
    if (row.type === "object" || row.type === "function") {
      row.preview = "[" + row.type + "]";
    } else {
      const text = __eventArgString(value);
      row.text = __eventArgApply(__eventArgSlice, text, [0, 1024]);
      row.truncated = text.length > 1024;
    }
    rows[i] = row;
  }
  return rows;
};
