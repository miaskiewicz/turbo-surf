// Published Chrome controls plus explicit cascade/mutation reductions.
// The batch oracle must compare the full table with the same Chrome DOM.
const RED = [255, 0, 0];
const BLUE = [0, 0, 255];
const WHITE = [255, 255, 255];
export const LOGICAL_ORACLE = {
  browser: "158.0.8127.88",
  upstream: "turbo-dom v0.8.11",
  flowProbeSha256: "ba70a30f69e21ec37b2de60ad7047d074af0f5e660517acbacce6056ea7b78bf",
  source: "crates/turbo-dom-layout/tests/fixtures/logical_box_chrome158.json",
};
export const LOGICAL_RED_PNG = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAgAAAAICAIAAABLbSncAAAAEklEQVR4nGP8z4AdMOEQH6QSAM1BAQ/oQeJvAAAAAElFTkSuQmCC",
  "base64",
);
export const LOGICAL_RED_URL = `data:image/png;base64,${LOGICAL_RED_PNG.toString("base64")}`;

function box(name, css, body, rects, pixels) {
  return {
    name,
    html: `<!doctype html><style>body{margin:0;background:white}${css}</style>${body}`,
    rects,
    pixels,
  };
}
function single(name, css, width, inline = "") {
  return box(
    name,
    css,
    `<div class=weak id=c data-probe=c style="${inline}"></div>`,
    [["c", 0, 0, width, 20]],
    [
      [0, 0, RED],
      [width - 1, 19, RED],
      [width, 10, WHITE],
      [10, 20, WHITE],
    ],
  );
}
export const LOGICAL_CASES = [
  box(
    "original-four-boxes",
    ".test{inline-size:52px;block-size:52px;background:red}.physical{width:52px;height:52px;background:blue}.logical-inset{position:absolute;inset-inline-start:90px;top:110px;width:20px;height:20px}.physical-inset{position:absolute;left:90px;top:150px;width:20px;height:20px}",
    "<div class=test data-probe=logical-size></div><div class=physical data-probe=physical-size></div><div class=logical-inset data-probe=logical-inset></div><div class=physical-inset data-probe=physical-inset></div>",
    [
      ["logical-size", 0, 0, 52, 52],
      ["physical-size", 0, 52, 52, 52],
      ["logical-inset", 90, 110, 20, 20],
      ["physical-inset", 90, 150, 20, 20],
    ],
    [
      [0, 0, RED],
      [51, 51, RED],
      [52, 25, WHITE],
      [25, 52, BLUE],
      [51, 103, BLUE],
      [25, 104, WHITE],
    ],
  ),
  box(
    "red-image-52",
    "img{inline-size:52px;block-size:52px}",
    `<img class=Y2pIgc data-probe=logo src="${LOGICAL_RED_URL}">`,
    [["logo", 0, 0, 52, 52]],
    [
      [0, 0, RED],
      [51, 51, RED],
      [52, 25, WHITE],
      [25, 52, WHITE],
    ],
  ),
  box(
    "red-svg-22",
    "svg{inline-size:22px;block-size:22px}",
    '<svg class=Df6e2 data-probe=icon viewBox="0 0 24 24"><rect width="24" height="24" fill="red"/></svg>',
    [["icon", 0, 0, 22, 22]],
    [
      [0, 0, RED],
      [21, 21, RED],
      [22, 10, WHITE],
      [10, 22, WHITE],
    ],
  ),
  single(
    "physical-after-logical",
    "#c{inline-size:52px;width:40px;height:20px;background:red}",
    40,
  ),
  single(
    "logical-after-physical",
    "#c{width:40px;inline-size:52px;height:20px;background:red}",
    52,
  ),
  single(
    "important-logical-beats-normal-physical",
    "#c{inline-size:52px!important;width:40px;height:20px;background:red}",
    52,
  ),
  single(
    "specific-physical-beats-later-class-logical",
    "#c{width:40px;height:20px;background:red}.weak{inline-size:52px}",
    40,
  ),
  single(
    "inline-physical-beats-stylesheet-logical",
    "#c{inline-size:52px;height:20px;background:red}",
    60,
    "width:60px",
  ),
  single(
    "important-stylesheet-logical-beats-inline-physical",
    "#c{inline-size:52px!important;height:20px;background:red}",
    52,
    "width:60px",
  ),
  box(
    "published-vertical-uppercase",
    "#p{writing-mode:VERTICAL-RL}#c{inline-size:52px;block-size:20px;background:red}",
    "<div id=p><div id=c data-probe=c></div></div>",
    [["c", 0, 0, 20, 52]],
    [
      [0, 0, RED],
      [19, 51, RED],
      [20, 25, WHITE],
      [10, 52, WHITE],
    ],
  ),
  box(
    "published-minmax-vertical-rtl",
    "#a{inline-size:100px;min-inline-size:60px;max-inline-size:80px;block-size:10px;min-block-size:20px;max-block-size:30px;background:red}#p{writing-mode:vertical-rl;width:100px;height:100px}#b{inline-size:60px;min-inline-size:70px;max-inline-size:80px;block-size:30px;min-block-size:40px;max-block-size:50px;background:red}#q{position:absolute;left:200px;top:150px;width:120px;height:20px}#c{position:absolute;direction:rtl;inset-inline-start:5px;top:0;inline-size:20px;block-size:10px;background:red}",
    "<div id=a data-probe=a></div><div id=p><div id=b data-probe=b></div></div><div id=q><div id=c data-probe=c></div></div>",
    [
      ["a", 0, 0, 80, 20],
      ["b", 60, 20, 40, 70],
      ["c", 295, 150, 20, 10],
    ],
    [
      [79, 19, RED],
      [80, 10, WHITE],
      [59, 40, WHITE],
      [60, 20, RED],
      [99, 89, RED],
      [70, 90, WHITE],
      [294, 155, WHITE],
      [295, 150, RED],
      [314, 159, RED],
      [315, 155, WHITE],
      [300, 160, WHITE],
    ],
  ),
  box(
    "published-important-direction-order",
    "#p{position:relative;width:100px;height:80px}#x{position:absolute;width:40px!important;inline-size:52px !IMPORTANT;direction:rtl!important;direction:ltr ! IMPORTANT;inset-inline-start:5px;top:7px;block-size:10px;background:red}",
    "<div id=p><div id=x data-probe=x></div></div>",
    [["x", 5, 7, 52, 10]],
    [
      [4, 10, WHITE],
      [5, 7, RED],
      [56, 16, RED],
      [57, 10, WHITE],
      [10, 17, WHITE],
    ],
  ),
  box(
    "rtl-svg-inset",
    "body{direction:rtl}svg{position:absolute;inset-inline-start:5px;top:0;inline-size:22px;block-size:22px}",
    '<svg data-probe=icon width="100" height="100" viewBox="0 0 1 1"><rect width="1" height="1" fill="red"/></svg>',
    [["icon", 373, 0, 22, 22]],
    [
      [372, 10, WHITE],
      [373, 0, RED],
      [394, 21, RED],
      [395, 10, WHITE],
      [380, 22, WHITE],
    ],
  ),
];
export const LOGICAL_MUTATION = box(
  "live-style-direction-writing-mode",
  "#c{position:absolute;inset-inline-start:5px;top:10px;inline-size:52px;block-size:22px;background:red}",
  "<div id=c data-probe=c></div>",
  [["c", 5, 10, 52, 22]],
  [
    [4, 20, WHITE],
    [5, 10, RED],
    [56, 31, RED],
    [57, 20, WHITE],
    [10, 32, WHITE],
  ],
);
export const LOGICAL_MUTATION_STAGES = [
  {
    name: "rtl-resize",
    style:
      "position:absolute;direction:rtl;inset-inline-start:5px;top:10px;inline-size:40px;block-size:30px;background:red",
    rects: [["c", 355, 10, 40, 30]],
    pixels: [
      [10, 20, WHITE],
      [354, 20, WHITE],
      [355, 10, RED],
      [394, 39, RED],
      [395, 20, WHITE],
      [360, 40, WHITE],
    ],
  },
  {
    name: "vertical-remap",
    style:
      "position:absolute;direction:ltr;writing-mode:vertical-rl;inset-inline-start:5px;inset-block-start:7px;inline-size:52px;block-size:22px;background:red",
    rects: [["c", 371, 5, 22, 52]],
    pixels: [
      [360, 20, WHITE],
      [370, 20, WHITE],
      [371, 5, RED],
      [392, 56, RED],
      [393, 20, WHITE],
      [380, 57, WHITE],
    ],
  },
];
