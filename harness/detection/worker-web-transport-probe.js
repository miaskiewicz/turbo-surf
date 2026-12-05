(async () => {
  const fixture = globalThis.__workerWebTransportFixture;
  const source = `globalThis.__webTransportFixture=${JSON.stringify(fixture.config)};
(${fixture.probe.trim().replace(/;$/, "")}).then(result=>postMessage({result,globals:[typeof window,typeof document,typeof HTMLElement],ownConstructor:Object.getPrototypeOf(WebTransport)===Function.prototype}),error=>postMessage({error:String(error)}));`;
  const worker = new Worker(URL.createObjectURL(new Blob([source], { type: "text/javascript" })));
  return await new Promise((resolve, reject) => {
    worker.onmessage = ({ data }) => {
      worker.terminate();
      resolve(data);
    };
    worker.onerror = (error) => {
      worker.terminate();
      reject(new Error(error.message));
    };
  });
})();
