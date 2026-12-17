globalThis.__RESULT = JSON.stringify(
  await (async () => {
    const inspect = (realm, plainPrototype = false) => {
      const objects = [
        new realm.URL("https://clone.test/?x=1"),
        new realm.URLSearchParams("a=1"),
        new realm.TextEncoder(),
        new realm.TextDecoder(),
        new realm.URL("https://clone.test/?x=1").searchParams,
      ];
      return objects.map((object) => {
        let hooks = 0;
        Object.defineProperty(object, "constructor", {
          get() {
            hooks++;
            throw Error("guest constructor");
          },
        });
        if (plainPrototype) Object.setPrototypeOf(object, null);
        try {
          structuredClone(object);
          return { error: null, dom: false, hooks };
        } catch (error) {
          return { error: error.name, dom: error instanceof DOMException, hooks };
        }
      });
    };
    const main = inspect(globalThis),
      changedPrototype = inspect(globalThis, true);
    const fake = [URL, URLSearchParams, TextEncoder, TextDecoder].map(
      (C) =>
        Object.getPrototypeOf(structuredClone(Object.create(C.prototype))) === Object.prototype,
    );
    const frame = document.createElement("iframe");
    const loaded = new Promise((resolve) => (frame.onload = resolve));
    frame.srcdoc = "<body>foreign</body>";
    document.body.append(frame);
    await loaded;
    const foreign = inspect(frame.contentWindow);
    frame.remove();
    let unexpectedMessages = 0;
    const worker = await new Promise((resolve, reject) => {
      const source = `const objects=[new URL('https://clone.test/'),new URLSearchParams('a=1'),new TextEncoder(),new TextDecoder(),new URL('https://clone.test/?a=1').searchParams];const rows=objects.map(object=>{let hooks=0;Object.defineProperty(object,'constructor',{get(){hooks++;throw Error('guest constructor')}});let cloneError=null,postError=null;try{structuredClone(object)}catch(e){cloneError=[e.name,e instanceof DOMException]}try{postMessage(object)}catch(e){postError=[e.name,e instanceof DOMException]}return {cloneError,postError,hooks}});postMessage({kind:'platform-result',rows});`;
      const url = URL.createObjectURL(new Blob([source], { type: "text/javascript" }));
      const w = new Worker(url);
      const timer = setTimeout(() => {
        w.terminate();
        reject(Error("worker clone probe deadline"));
      }, 5000);
      w.onerror = (e) => {
        clearTimeout(timer);
        w.terminate();
        URL.revokeObjectURL(url);
        reject(Error(e.message));
      };
      w.onmessage = ({ data }) => {
        if (data?.kind !== "platform-result") {
          unexpectedMessages++;
          return;
        }
        clearTimeout(timer);
        w.terminate();
        URL.revokeObjectURL(url);
        resolve(data.rows);
      };
    });
    return { main, changedPrototype, fake, foreign, worker, unexpectedMessages };
  })(),
);
