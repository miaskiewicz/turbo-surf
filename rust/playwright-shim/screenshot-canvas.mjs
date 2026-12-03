// Canvas indexes and serialized HTML are captured in one non-pumping actor turn.
export async function captureCanvasSnapshot(page, native) {
  if (page._session == null) return { html: page._html, canvasOps: {} };
  const snapshot = JSON.parse(
    await native.liveReadSnapshotAsync(page._session, "return __tsNs.screenshotCanvasOps();"),
  );
  return { html: snapshot.html, canvasOps: snapshot.value };
}
