(async () => {
  const config = globalThis.__webTransportFixture;
  const transport = new WebTransport(config.url, {
    protocols: ["echo"],
    serverCertificateHashes: [
      { algorithm: "ignored", value: new Uint8Array(32) },
      { algorithm: "sha-256", value: new Uint8Array(config.hash) },
    ],
  });
  await transport.ready;
  const readAll = async (readable) => {
    const result = [];
    const reader = readable.getReader();
    for (;;) {
      const { value, done } = await reader.read();
      if (done) return result;
      result.push(...value);
    }
  };
  const write = async (writable, bytes) => {
    const writer = writable.getWriter();
    await writer.write(new Uint8Array(bytes));
    await writer.close();
  };
  const bidirectional = await transport.createBidirectionalStream();
  await write(bidirectional.writable, [1, 2, 3]);
  const bidi = await readAll(bidirectional.readable);
  await write(await transport.createUnidirectionalStream(), [4, 5]);
  const incomingUni = await transport.incomingUnidirectionalStreams.getReader().read();
  const uni = await readAll(incomingUni.value);
  const incomingBi = await transport.incomingBidirectionalStreams.getReader().read();
  const offered = await readAll(incomingBi.value.readable);
  await write(incomingBi.value.writable, [10, 11]);
  const datagrams = transport.datagrams.readable.getReader();
  await transport.datagrams.writable.getWriter().write(new Uint8Array([6, 7]));
  const datagram = Array.from((await datagrams.read()).value);
  const done = Array.from((await datagrams.read()).value);
  transport.close({ closeCode: 17, reason: "done" });
  const closed = await transport.closed;
  return { protocol: transport.protocol, bidi, uni, offered, datagram, done, closed };
})();
