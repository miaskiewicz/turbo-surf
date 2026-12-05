(async () => {
  const source = `onmessage = ({data}) => {
    const bytes = new Uint8Array(data.buffer);
    postMessage({answer:data.value*2, bytes:Array.from(bytes), name,
      self:self===globalThis, brand:Object.prototype.toString.call(self),
      window:typeof window, document:typeof document, element:typeof Element,
      htmlElement:typeof HTMLElement, parent:typeof parent, opener:typeof opener,
      realm:data instanceof Object, hidden:postMessage.constructor('return typeof document')()
    });
  };`;
  const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
  const worker = new Worker(url, { name: "realm-control" });
  try {
    const buffer = new Uint8Array([0, 127, 255]).buffer;
    const reply = new Promise((resolve, reject) => {
      worker.onmessage = ({ data }) => resolve(data);
      worker.onerror = (event) => reject(new Error(event.message));
    });
    worker.postMessage({ value: 21, buffer }, [buffer]);
    const result = { detached: buffer.byteLength, reply: await reply };
    globalThis.__workerControlResult = result;
    return result;
  } finally {
    worker.terminate();
    URL.revokeObjectURL(url);
  }
})();
