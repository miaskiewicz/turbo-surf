(function (namespace, ops, owner) {
  const fallback =
    namespace.mediaTextMatches === namespace.hostMediaProvider
      ? namespace.hostMediaFallback
      : namespace.mediaTextMatches;
  if (typeof fallback !== "function") throw new TypeError("Native media provider unavailable");
  const first = ops.op_capture_media_defaults(owner, fallback, namespace);
  const captured = (!first && namespace.hostMediaPrimordials) || {
    __proto__: null,
    string: String,
    TypeErrorType: TypeError,
  };
  namespace.hostMediaPrimordials = captured;
  namespace.hostMediaFallback = fallback;
  const matches = (query, target) => {
    const view = target == null ? owner : target;
    if (!ops.op_surf_is_window(view)) throw new captured.TypeErrorType("Illegal media owner");
    const text = captured.string(query == null ? "" : query);
    return ops.op_live_media_provider(view, text);
  };
  namespace.hostMediaProvider = matches;
  namespace.mediaTextMatches = matches;
  return matches;
});
