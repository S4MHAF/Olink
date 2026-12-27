// Drawings of the phone's back for the sidebar, made for Olink: simple shapes
// in the layout of the real phones, without logos. The makers' own pictures
// can't be shipped (see UI.md).
//
// The phone doesn't tell Olink its model, only "a phone". Its name does by
// default ("OPPO Find X9", "OnePlus 13"), so that picks the drawing; Settings
// has the list for phones that were renamed.

const NS = "http://www.w3.org/2000/svg";
const W = 200;
const H = 424;

// Lenses are [x, y, radius], pills [x, y, width, height], in a 200x424 back.
// `island` is the camera housing: a rounded square (x, y, w, h, r) or a
// circle (cx, cy, r); `glass` makes it black.
const pair = (rest) => ({ island: { x: 12, y: 12, w: 108, h: 112, r: 30 }, lenses: [[43, 43, 23], [43, 93, 23]], ...rest });
const ring = (rest) => ({
  island: { cx: 100, cy: 92, r: 68 },
  lenses: [[100, 51, 19], [59, 92, 19], [141, 92, 19], [100, 133, 19]],
  flash: [25, 25, 7],
  ...rest,
});
const SHAPES = {
  find_x10_pro_max: { color: "white", island: { x: 12, y: 12, w: 120, h: 120, r: 34, glass: true }, lenses: [[46, 46, 23], [99, 46, 18], [46, 98, 23]], flash: [99, 98, 6] },
  find_x10: { color: "blue", island: { x: 12, y: 12, w: 122, h: 122, r: 36 }, lenses: [[46, 46, 25], [46, 100, 25]], pills: [[84, 21, 34, 58]], flash: [101, 104, 7] },
  find_x9_ultra: { color: "black", band: 300, island: { cx: 100, cy: 104, r: 84, glass: true }, lenses: [[100, 56, 20], [55, 92, 20], [145, 92, 20], [72, 146, 17], [128, 146, 17]], flash: [20, 20, 7] },
  find_x9: { color: "grey", island: { x: 12, y: 12, w: 114, h: 116, r: 32 }, lenses: [[44, 43, 24], [44, 96, 24]], pills: [[80, 21, 32, 54]], flash: [96, 98, 13] },
  find_x8: ring({ color: "white" }),
  find_n: ring({ color: "gold", island: { cx: 100, cy: 92, r: 68, glass: true } }),
  reno_16: pair({ color: "white", small: [[93, 40, 14]], flash: [93, 86, 9] }),
  reno_15: pair({ color: "blue", small: [[93, 68, 14]], flash: [93, 34, 9] }),
  reno_12: { color: "purple", island: { x: 14, y: 14, w: 88, h: 160, r: 30 }, lenses: [[46, 46, 21], [46, 94, 21], [46, 142, 21]], flashPill: [80, 34, 11, 26] },
  reno_11: { color: "green", island: { x: 14, y: 14, w: 72, h: 152, r: 36 }, lenses: [[50, 50, 25], [50, 104, 16], [50, 142, 13]], flash: [104, 34, 6] },
  oppo_a: pair({ color: "pink", island: { x: 12, y: 12, w: 100, h: 108, r: 26 }, lenses: [[41, 41, 21], [41, 91, 21]], flash: [87, 41, 8] }),
  oneplus_15: pair({ color: "black", small: [[93, 43, 19]], flash: [93, 92, 8] }),
  oneplus_13: { color: "blue", island: { cx: 74, cy: 80, r: 60 }, lenses: [[52, 58, 18], [96, 58, 18], [52, 102, 18]], flash: [96, 102, 10] },
  oneplus_nord: { color: "white", island: { x: 16, y: 16, w: 52, h: 108, r: 26 }, lenses: [[42, 43, 20], [42, 97, 20]], flash: [90, 36, 8] },
  realme_gt_8: { color: "white", island: { cx: 76, cy: 80, r: 62 }, lenses: [[53, 62, 20], [99, 62, 20], [58, 106, 15]], flash: [97, 106, 8] },
  realme_gt_7: { color: "orange", island: { x: 12, y: 12, w: 116, h: 116, r: 20, glass: true }, lenses: [[43, 43, 22], [43, 96, 22], [97, 96, 17]], flash: [98, 42, 7] },
  realme: pair({ color: "gold", small: [[94, 66, 18]], flash: [94, 31, 7] }),
  plain: { color: "grey", island: { x: 14, y: 14, w: 66, h: 112, r: 28 }, lenses: [[47, 45, 21], [47, 95, 21]], flash: [98, 34, 7] },
};

// Body colours, muted on purpose: [light, base, dark] of the back.
const COLORS = {
  grey: ["#aaa8a4", "#8b8986", "#6c6a68"],
  black: ["#4a4c51", "#303237", "#1f2125"],
  white: ["#f3f3f1", "#dfdfdd", "#bcbdbe"],
  blue: ["#b0c0d1", "#8a9fb6", "#64798f"],
  green: ["#b0c0b2", "#8aa08e", "#63796a"],
  purple: ["#c6c0d4", "#a39cb7", "#7b748f"],
  pink: ["#dcc3bf", "#c3a39f", "#997b78"],
  gold: ["#d8ccb6", "#bcad92", "#938467"],
  orange: ["#c99a7c", "#ab7757", "#83563c"],
};

export const PHONE_MODELS = Object.keys(SHAPES);
export const PHONE_COLORS = Object.keys(COLORS);

// Most specific first.
const NAMES = [
  [/find ?x10 ?(pro|ultra)/, "find_x10_pro_max"],
  [/find ?x10/, "find_x10"],
  [/find ?x9 ?ultra/, "find_x9_ultra"],
  [/find ?x9/, "find_x9"],
  [/find ?x[78]/, "find_x8"],
  [/find ?n\d(?! ?flip)/, "find_n"],
  [/reno ?(16|13)/, "reno_16"],
  [/reno ?1[45]/, "reno_15"],
  [/reno ?12 ?f/, "find_x8"],
  [/reno ?12/, "reno_12"],
  [/reno ?1[01]/, "reno_11"],
  [/oneplus ?nord/, "oneplus_nord"],
  [/oneplus ?15/, "oneplus_15"],
  [/oneplus ?1[1-3]/, "oneplus_13"],
  [/(realme|\bgt) ?(gt)? ?8 ?pro/, "realme_gt_8"],
  [/(realme|\bgt) ?(gt)? ?7(t| ?pro)?\b/, "realme_gt_7"],
  [/realme/, "realme"],
  [/\boppo ?a\d/, "oppo_a"],
];

/** The drawing for a phone's name; "plain" when the name doesn't say. */
export function modelFromName(name) {
  const n = String(name || "").toLowerCase().replace(/[\s_-]+/g, " ");
  return NAMES.find(([re]) => re.test(n))?.[1] || "plain";
}

function node(tag, attrs, ...children) {
  const e = document.createElementNS(NS, tag);
  for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, v);
  e.append(...children);
  return e;
}

const gradient = (tag, id, attrs, stops) =>
  node(tag, { id: `ph-${id}`, ...attrs }, ...stops.map(([offset, color, opacity = 1]) => node("stop", { offset, "stop-color": color, "stop-opacity": opacity })));
const paint = (id) => `url(#ph-${id})`;

function lens([x, y, r]) {
  return node("g", {},
    node("circle", { cx: x, cy: y + 1.5, r: r + 1, fill: "#000", opacity: 0.28 }),
    node("circle", { cx: x, cy: y, r, fill: paint("metal") }),
    node("circle", { cx: x, cy: y, r: r - 1.8, fill: "#0b0c0f" }),
    node("circle", { cx: x, cy: y, r: r * 0.66, fill: "#15171c", stroke: "#2d3038", "stroke-width": 0.9 }),
    node("circle", { cx: x, cy: y, r: r * 0.42, fill: paint("glass") }),
    node("circle", { cx: x, cy: y, r: r * 0.17, fill: "#050608" }),
    node("ellipse", { cx: x - r * 0.26, cy: y - r * 0.32, rx: r * 0.2, ry: r * 0.11, fill: "#fff", opacity: 0.5, transform: `rotate(-38 ${x - r * 0.26} ${y - r * 0.32})` }),
    node("circle", { cx: x + r * 0.24, cy: y + r * 0.27, r: r * 0.06, fill: "#cfdcff", opacity: 0.55 }),
  );
}

function pill([x, y, w, h]) {
  const r = w / 2;
  return node("g", {},
    node("rect", { x, y, width: w, height: h, rx: r, fill: paint("metal") }),
    node("rect", { x: x + 1.6, y: y + 1.6, width: w - 3.2, height: h - 3.2, rx: r - 1.6, fill: "#0b0c0f" }),
    lens([x + r, y + r + 0.5, r - 4]),
    node("rect", { x: x + r - 5.5, y: y + h - r - 5.5, width: 11, height: 11, rx: 2.5, fill: paint("glass"), stroke: "#2d3038", "stroke-width": 0.8 }),
  );
}

function island(s) {
  const shape = (grow, dy, attrs) => "cx" in s
    ? node("circle", { cx: s.cx, cy: s.cy + dy, r: s.r + grow, ...attrs })
    : node("rect", { x: s.x - grow, y: s.y - grow + dy, width: s.w + 2 * grow, height: s.h + 2 * grow, rx: s.r + grow, ...attrs });
  return node("g", {},
    shape(2.5, 3.5, { fill: "#000", opacity: 0.1 }),
    shape(1, 2, { fill: "#000", opacity: 0.16 }),
    shape(0, 0, { fill: paint("rim") }),
    shape(-2.6, 0, { fill: s.glass ? paint("black") : paint("deck") }),
  );
}

/** The drawing as an <svg> element. Unknown values fall back to plain grey. */
export function drawPhone(model, color) {
  const s = SHAPES[model] || SHAPES.plain;
  const [light, base, dark] = COLORS[color] || COLORS[s.color];
  const svg = node("svg", { viewBox: `0 0 ${W + 4} ${H}`, "aria-hidden": "true" },
    node("defs", {},
      gradient("linearGradient", "frame", { x1: 0, y1: 0, x2: 1, y2: 0 }, [[0, dark], [0.03, light], [0.09, base], [0.9, base], [0.97, light], [1, dark]]),
      gradient("linearGradient", "back", { x1: 0.1, y1: 0, x2: 0.7, y2: 1 }, [[0, light], [0.45, base], [1, dark]]),
      gradient("linearGradient", "sheen", { x1: 0, y1: 0.2, x2: 1, y2: 0.75 }, [[0.2, "#fff", 0], [0.42, "#fff", 0.16], [0.5, "#fff", 0.05], [0.75, "#fff", 0]]),
      gradient("linearGradient", "rim", { x1: 0, y1: 0, x2: 1, y2: 1 }, [[0, "#fff"], [0.3, light], [0.7, dark], [1, light]]),
      gradient("linearGradient", "deck", { x1: 0, y1: 0, x2: 1, y2: 1 }, [[0, light], [1, base]]),
      gradient("linearGradient", "black", { x1: 0, y1: 0, x2: 1, y2: 1 }, [[0, "#2a2c32"], [0.5, "#121317"], [1, "#1d1f24"]]),
      gradient("linearGradient", "metal", { x1: 0, y1: 0, x2: 1, y2: 1 }, [[0, "#e6e7e9"], [0.45, "#84868b"], [1, "#3e4045"]]),
      gradient("radialGradient", "glass", { cx: 0.38, cy: 0.35, r: 0.75 }, [[0, "#5d6f9c"], [0.45, "#2a3252"], [1, "#0c0e16"]]),
      node("clipPath", { id: "ph-clip" }, node("rect", { x: 5, y: 3, width: W - 10, height: H - 6, rx: 27 })),
    ),
    node("rect", { x: W - 0.5, y: 120, width: 3, height: 58, rx: 1.4, fill: dark }),
    node("rect", { x: W - 0.5, y: 196, width: 3, height: 34, rx: 1.4, fill: dark }),
    node("rect", { x: 1, y: 0.5, width: W - 1, height: H - 1, rx: 31, fill: paint("frame") }),
    node("rect", { x: 5, y: 3, width: W - 10, height: H - 6, rx: 27, fill: paint("back") }),
    node("rect", { x: 5, y: 3, width: W - 10, height: H - 6, rx: 27, fill: paint("sheen") }),
  );
  if (s.band) {
    svg.append(node("g", { "clip-path": paint("clip") },
      node("rect", { x: 0, y: s.band, width: W, height: H, fill: "#000", opacity: 0.12 }),
      node("rect", { x: 0, y: s.band, width: W, height: 1.2, fill: light, opacity: 0.6 })));
  }
  svg.append(island(s.island), ...s.lenses.map(lens), ...(s.small || []).map(lens), ...(s.pills || []).map(pill));
  if (s.flash) {
    const [cx, cy, r] = s.flash;
    svg.append(
      node("circle", { cx, cy, r, fill: "#f4f1e6", stroke: dark, "stroke-width": 0.9 }),
      node("circle", { cx, cy, r: r * 0.55, fill: "#fffdf4", stroke: "#d9d2ba", "stroke-width": 0.7 }));
  }
  if (s.flashPill) {
    const [x, y, width, height] = s.flashPill;
    svg.append(node("rect", { x, y, width, height, rx: width / 2, fill: "#f8f5ea", stroke: dark, "stroke-width": 0.9 }));
  }
  return svg;
}
