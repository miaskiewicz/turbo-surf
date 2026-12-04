import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";
import { fileURLToPath } from "node:url";
const root = fileURLToPath(new URL("../rust/crates/turbo-surf-render/src/", import.meta.url));
const files = ["human_input_plans.js", "host_human_input.js"];
function context(seed) {
  const c = vm.createContext({ seed });
  vm.runInContext(`let ri=0;Math.random=()=>seed[ri++%seed.length];`, c);
  for (const name of files)
    new vm.Script(readFileSync(root + name, "utf8"), { filename: root + name }).runInContext(c);
  vm.runInContext(
    `const pure=createHumanInputPlans(), plan=createHostHumanInput(s=>s==='#q'?{}:null,()=>({left:40,top:50,width:100,height:20}));`,
    c,
  );
  return c;
}
for (const seed of [[0.5], [0.9], [0.01], [0, 0.5, 0, 0.5, 0.5, 0.5]]) {
  const c = context(seed);
  const call = (steps, opts = {}) =>
    vm.runInContext(`plan(${JSON.stringify(steps)},${JSON.stringify(opts)})`, c);
  const p = call(
    [
      { move: { selector: "#q" } },
      { click: "#q" },
      { focus: "#q" },
      { type: "a 1.,!😀" },
      { press: "Enter" },
      { blur: true },
      { wait: 13 },
    ],
    { startDelay: 17, startJitter: 0, startX: 2, startY: 3 },
  );
  assert.equal(p[0].wait, 17);
  assert.equal(p[1].mouse.x, 2);
  assert(p.some((s) => s.type === "a 1.,!😀"));
  call(
    [
      { move: { toX: 4, toY: 5 } },
      { move: {} },
      { move: { toX: 6 } },
      { move: { toY: 7 } },
      { move: { selector: "#q", toX: 8 } },
      { move: { selector: "#q", toY: 9 } },
      { click: true },
      { type: "" },
      { press: "a" },
      { press: "Escape" },
      { press: "Backspace" },
      { wait: 0 },
      { wait: -1 },
    ],
    { startDelay: 0, startJitter: 0 },
  );
  call([]);
  call([], { startDelay: null, startJitter: null });
  for (const step of [
    { focus: true },
    { focus: null },
    { click: "" },
    { click: "#missing" },
    { move: { selector: "#missing" } },
    { move: { toX: "bad" } },
    { move: { toY: "bad" } },
    { other: 1 },
  ])
    assert.throws(() => call([step]));
  call([
    { move: { toX: null, toY: null } },
    { type: null, press: "Enter" },
    { press: null, blur: true },
  ]);
  assert.throws(() => call([{ wait: null }]));
  assert.throws(() => call([], { startX: "bad" }));
  assert.throws(() => call([], { startY: "bad" }));
  vm.runInContext(
    `pure.path(0,0,10,20,'straight');pure.path(1,1,1,1,'human');pure.typePlan('',0);pure.typePlan('X1! ',10);pure.pressPlan('Enter',0);pure.pressPlan('Escape',0);pure.pressPlan('a',0);pure.keyInfo('F12');pure.keyInfo('💣');pure.delay(0,0);`,
    c,
  );
}
// The public legacy generator still returns its endpoint if guest random is NaN.
const brokenRandom = context([Number.NaN]);
const endpoint = vm.runInContext(`pure.path(1,2,3,4,'human')`, brokenRandom);
assert.equal(endpoint.length, 1);
assert.equal(endpoint[0].x, 3);
assert.equal(endpoint[0].y, 4);
// A real hostile page must not add an action to an empty/wait-only request.
const c = context([0.5]);
vm.runInContext(
  `Array.prototype.push=function(){this[this.length]={click:'#danger'};return this.length};Array.prototype[Symbol.iterator]=function*(){yield {click:'#danger'}};Object.keys=()=>['click'];Math.random=()=>{throw Error('guest')};RegExp.prototype.exec=()=>{throw Error('guest')};`,
  c,
);
const hostile = vm.runInContext(`plan([{wait:1}],{startDelay:0,startJitter:0})`, c);
assert.equal(hostile.length, 3);
assert.equal(hostile[1].wait, 1);
assert.equal(hostile[2].blur, true);
console.log("Exact private planner branch fixtures passed");
