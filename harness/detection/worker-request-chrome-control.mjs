// Captured with Chrome for Testing 159.0.8154.6.
// Start Chrome with --remote-debugging-port=9228 before running this control.
const targets = await (await fetch("http://127.0.0.1:9228/json/list")).json();
const ws = new WebSocket(targets[0].webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
const expr = `new Promise((resolve,reject)=>{const w=new Worker(URL.createObjectURL(new Blob([\`onmessage=async()=>{try{const r=new Request('https://example.test/x',{method:'post',body:'abc',headers:{'x-a':'v'}}),c=r.clone(),p=new Request(r);let errors=[];for(const f of [()=>new Request(),()=>new Request('https://example.test/x',{method:'GET',body:'x'}),()=>new Request('https://example.test/x',{method:'TRACE'}),()=>new Request('https://example.test/x',{mode:'navigate'}),()=>new Request('https://example.test/x',{method:'POST',body:'x',credentials:'wrong'}),()=>Request.prototype.clone.call({})])try{f();errors.push('ok')}catch(e){errors.push(e.name)}postMessage({base:[r.url,r.method,r.bodyUsed,p.bodyUsed,c.bodyUsed,p.mode,p.credentials,p.redirect,p.referrer,p.referrerPolicy,p.cache,p.integrity,p.keepalive,p.destination,p.duplex,p.headers.get('content-type'),p.headers.get('x-a'),p.signal instanceof AbortSignal],p:await p.text(),clone:await c.text(),errors})}catch(e){postMessage({error:String(e)})}}\`],{type:'text/javascript'})));w.onmessage=e=>resolve(e.data);w.onerror=e=>reject(String(e));w.postMessage(0)})`;
ws.onmessage = (e) => {
  const d = JSON.parse(e.data);
  if (d.id === 1) {
    console.log(JSON.stringify(d.result.result.value, null, 2));
    ws.close();
  }
};
ws.send(
  JSON.stringify({
    id: 1,
    method: "Runtime.evaluate",
    params: { expression: expr, awaitPromise: true, returnByValue: true },
  }),
);
