(ops) => {
  const begin = ops.op_diagnostic_begin;
  const read = ops.op_diagnostic_read;
  const fault = ops.op_diagnostic_fault;
  const string = String;
  const apply = Reflect.apply;
  return Object.freeze({
    begin() {
      return apply(begin, undefined, []);
    },
    record(target, prop, kind, defined) {
      try {
        const name = string(prop);
        apply(read, undefined, [target, name, kind, defined]);
      } catch {
        apply(fault, undefined, ["recording"]);
      }
    },
  });
};
