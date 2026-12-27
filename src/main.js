// Frontend logic. Talks to the Rust backend through Tauri's invoke() and
// listens for "phone" events (QR, connected, battery, casting, apps,
// transfers, notifications, errors).
//
// Everything that comes from the phone (names, notification text, file
// names) is shown with textContent, never as HTML. Translated strings go
// through textContent too. The only markup inserted is the QR SVG, which
// our own backend generates, and <b> tags from the locale catalog, which
// i18n.js builds as elements (see applyDom).
//
// In a plain browser (no Tauri) the page shows sample data when opened with
// #demo, so the layout can be previewed.

import { applyDom, t, useLocale } from "./i18n.js";
import { drawPhone, modelFromName } from "./phones.js";

const tauri = window.__TAURI__;
const core = tauri?.core;
const DEMO = !core && location.hash === "#demo";

function uiLog(msg) {
  try { core?.invoke("ui_log", { msg: String(msg) }); } catch (_) {}
}
window.addEventListener("error", (e) => uiLog(`error: ${e.message} @ ${e.filename}:${e.lineno}`));
window.addEventListener("unhandledrejection", (e) => uiLog(`rejection: ${e.reason}`));

async function invoke(cmd, args) {
  if (!core) return demo(cmd, args);
  return core.invoke(cmd, args);
}

const $ = (id) => document.getElementById(id);
const el = (tag, cls, text) => {
  const e = document.createElement(tag);
  if (cls) e.className = cls;
  if (text !== undefined) e.textContent = text;
  return e;
};

// The web view's locale, used only when the backend didn't resolve one
// (#demo, or the settings call failed). Same rules as the Rust side.
function browserLanguage() {
  const tag = (navigator.language || "en").replace(/-/g, "_").toLowerCase().split(".")[0];
  if (!tag || tag === "c" || tag === "posix") return "en";
  if (tag === "zh" || tag.startsWith("zh_")) {
    const parts = tag.split("_");
    const traditional = parts.some((p) => p === "hant" || p === "tw" || p === "hk" || p === "mo");
    const simplified = tag === "zh" || parts.some((p) => p === "hans" || p === "cn" || p === "sg" || p === "chs");
    if (traditional && !simplified) return "en";
    return "zh-CN";
  }
  return "en";
}

function resolveLang(s) {
  const requested = s?.language || "system";
  if (requested === "en" || requested === "zh-CN") return requested;
  if (s?.effective_language === "en" || s?.effective_language === "zh-CN") return s.effective_language;
  return browserLanguage();
}

// ---- Toast ------------------------------------------------------------

function toast(msg, kind = "info") {
  const node = $("toast");
  node.textContent = msg;
  node.className = `toast toast--${kind}`;
  node.hidden = false;
  clearTimeout(toast._t);
  toast._t = setTimeout(() => (node.hidden = true), kind === "error" ? 7000 : 4000);
}
const errorText = (e) => String(e?.message ?? e).replace(/^Error:\s*/, "");
const fail = (e) => toast(errorText(e), "error");

// ---- Connection, battery, casting ---------------------------------------

let connected = false;
let apps = [];
let casting = false;
let peerLabel = "";
let linkKind = ""; // "usb" or "wifi"
let batteryState = null;
let lastAddr = "";
let computerName = "";
// The first-start welcome was answered (kept so saving Settings doesn't undo it).
let setupDone = true;

function setConnected(on, peer, link) {
  const wasConnected = connected;
  connected = on;
  peerLabel = peer || "";
  linkKind = on ? link : "";
  $("conn").textContent = !on ? t("conn.off") : linkKind === "usb" ? t("conn.usb") : linkKind === "wifi" ? t("conn.wifi") : t("conn.on");
  $("conn").title = on && peerLabel ? t("conn.peer", { peer: peerLabel }) : "";
  $("conn").className = `pill ${on ? "pill--on" : "pill--off"}`;
  $("handset").classList.toggle("handset--on", on);
  spinPhone();
  $("cast").hidden = !on;
  $("nav").hidden = !on;
  $("head-send").hidden = !on;
  renderView();
  if (on && !wasConnected) showPhoneName();
  // Only on a new connection: this also runs when the language changes.
  if (on && !wasConnected) setTimeout(() => loadPhoneFolder(pf.path), 1500); // give ~/Phone a moment to mount
  if (!on) {
    $("battery").hidden = true;
    $("level").hidden = true;
    $("phone-name").hidden = true;
    setCasting(false);
  }
}

// ---- Views ----------------------------------------------------------------

// One panel at a time, picked in the sidebar. Without a phone the pairing
// panel shows instead, with any notifications already received under it.
const VIEWS = { apps: "screen-panel", files: "files-panel", storage: "phone-files-panel", notifs: "notif-panel" };
let view = "apps";
let unread = 0;

function renderView() {
  $("pair-panel").hidden = connected;
  for (const [name, id] of Object.entries(VIEWS)) $(id).hidden = !connected || name !== view;
  const count = $("notifs").children.length;
  if (!connected && count) $("notif-panel").hidden = false;
  $("notif-empty").hidden = count > 0;
  if (!$("notif-panel").hidden) unread = 0;
  $("notif-badge").textContent = unread || "";
  $("notif-badge").hidden = !unread;
  for (const b of $("nav").children) {
    if (b.dataset.view === view) b.setAttribute("aria-current", "page");
    else b.removeAttribute("aria-current");
  }
}

for (const b of $("nav").children) {
  b.addEventListener("click", () => {
    view = b.dataset.view;
    renderView();
    $("content").scrollTop = 0;
  });
}

// The phone's picture in the sidebar, the first of these there is: the user's
// own photo (Settings), the photo this build came with (unless Settings names
// a model or a colour), or a still drawing of the model (phones.js).
const picture = { own: "", model: "auto", color: "auto", name: "", photo: true, drawn: "" };

function showPicture() {
  const own = !!picture.own;
  const drawn = !own && (!picture.photo || picture.model !== "auto" || picture.color !== "auto");
  if (own) $("handset-own").src = picture.own;
  else $("handset-own").removeAttribute("src");
  $("handset-own").hidden = !own;
  $("handset").classList.toggle("handset--own", own);
  $("photo-remove").hidden = !own;
  $("photo-models").hidden = own;
  $("handset").classList.toggle("handset--drawn", drawn);
  $("handset-photo").hidden = drawn || own;
  const model = picture.model === "auto" ? modelFromName(picture.name) : picture.model;
  const key = drawn ? `${model} ${picture.color}` : "";
  if (key !== picture.drawn) {
    picture.drawn = key;
    $("handset-drawing").replaceChildren(...(drawn ? [drawPhone(model, picture.color)] : []));
  }
  spinPhone();
}

function setOwnPhoto(url) {
  picture.own = String(url || "").startsWith("data:image/") ? url : "";
  showPicture();
}

$("photo-pick").addEventListener("click", async () => {
  try {
    const url = await invoke("pick_phone_photo");
    if (url) setOwnPhoto(url);
  } catch (e) {
    fail(e);
  }
});
$("photo-remove").addEventListener("click", async () => {
  try {
    await invoke("remove_phone_photo");
    setOwnPhoto("");
    $("photo-pick").focus();
  } catch (e) {
    fail(e);
  }
});
// Not a picture after all: back to the drawing.
$("handset-own").addEventListener("error", () => picture.own && setOwnPhoto(""));

function setPicture(settings) {
  picture.model = settings?.phone_model || "auto";
  picture.color = settings?.phone_color || "auto";
  showPicture();
}

function setupPhoto() {
  const img = $("handset-photo");
  const missing = () => {
    picture.photo = false;
    showPicture();
  };
  if (img.complete && !img.naturalWidth) missing();
  else img.addEventListener("error", missing);
}

// While the phone is connected and the window can be seen, its picture turns.
// The optional sheet beside the photo holds SPIN.frames views of one turn, in
// rows of SPIN.cols; the photo is the first view. Each drawn frame blends the
// two nearest views, so the turn has no visible steps. 30 draws a second is a
// deliberate limit: every draw repaints the window (see UI.md).
const SPIN = { src: "./assets/phone-spin-sheet.webp", frames: 300, cols: 26, w: 152, h: 334, turnMs: 24000, fps: 30 };
const stillPhone = matchMedia("(prefers-reduced-motion: reduce)");
const spin = { sheet: null, loading: false, missing: false, canvas: null, pos: 0, last: 0, raf: 0 };

function spinPhone() {
  const img = $("handset-photo");
  const still = $("handset").matches(".handset--drawn, .handset--own");
  if (spin.missing || (still && !spin.canvas)) return;
  const wanted = connected && !still && !stillPhone.matches;
  if (wanted && !spin.sheet) return loadSpin();
  if (!wanted) {
    // Back to the photo; let go of the decoded sheet (about 60 MB).
    cancelAnimationFrame(spin.raf);
    spin.raf = 0;
    spin.pos = 0;
    spin.sheet?.close();
    spin.sheet = null;
    if (spin.canvas) spin.canvas.hidden = true;
    img.hidden = still;
    return;
  }
  if (!spin.canvas) {
    spin.canvas = document.createElement("canvas");
    spin.canvas.className = "handset__photo handset__spin";
    img.after(spin.canvas);
    new ResizeObserver(spinPhone).observe($("handset"));
  }
  spin.canvas.hidden = false;
  img.hidden = true;
  // No size: the layout is too small to show the phone.
  const height = Math.round(spin.canvas.clientHeight * devicePixelRatio);
  if (height && spin.canvas.height !== height) {
    spin.canvas.height = height;
    spin.canvas.width = Math.round((height * SPIN.w) / SPIN.h);
  }
  if (height) drawSpin();
  const run = height > 0 && !document.hidden;
  if (run && !spin.raf) {
    spin.last = 0;
    spin.raf = requestAnimationFrame(turnPhone);
  } else if (!run) {
    cancelAnimationFrame(spin.raf);
    spin.raf = 0;
  }
}

async function loadSpin() {
  if (spin.loading) return;
  spin.loading = true;
  try {
    const img = new Image();
    img.src = SPIN.src;
    await img.decode();
    spin.sheet = await createImageBitmap(img);
  } catch {
    spin.missing = true;
  }
  spin.loading = false;
  spinPhone(); // the phone may have gone meanwhile
}

function turnPhone(now) {
  spin.raf = requestAnimationFrame(turnPhone);
  const gap = now - spin.last;
  if (spin.last && gap < 1000 / SPIN.fps - 4) return;
  // After a stall, go on from the same angle instead of jumping ahead.
  if (spin.last) spin.pos = (spin.pos + (Math.min(gap, 100) / SPIN.turnMs) * SPIN.frames) % SPIN.frames;
  spin.last = now;
  drawSpin();
}

function drawSpin() {
  const { width, height } = spin.canvas;
  const ctx = spin.canvas.getContext("2d");
  const view = Math.floor(spin.pos);
  const part = spin.pos - view;
  const put = (n, alpha, mode) => {
    ctx.globalCompositeOperation = mode;
    ctx.globalAlpha = alpha;
    const x = (n % SPIN.cols) * SPIN.w;
    const y = Math.floor(n / SPIN.cols) * SPIN.h;
    ctx.drawImage(spin.sheet, x, y, SPIN.w, SPIN.h, 0, 0, width, height);
  };
  put(view % SPIN.frames, 1 - part, "copy");
  put((view + 1) % SPIN.frames, part, "lighter");
}
document.addEventListener("visibilitychange", spinPhone);
stillPhone.addEventListener("change", spinPhone);
setupPhoto();

// The phone's own name, from the pairing record.
async function showPhoneName() {
  let name = "";
  try {
    name = (await invoke("phone_name")) || "";
  } catch (_) {}
  $("phone-name").textContent = name;
  $("phone-name").title = name;
  $("phone-name").hidden = !name || !connected;
  picture.name = name;
  showPicture();
}

function setBattery(level, charging) {
  batteryState = { level, charging };
  const b = $("battery");
  b.hidden = false;
  b.textContent = t(charging ? "battery.charging" : "battery.level", { level });
  b.title = t("battery.title");
  const low = level <= 15 && !charging;
  b.classList.toggle("chip--low", low);
  // The figure in the sidebar; the chip carries the same for screen readers.
  const n = $("level");
  n.hidden = false;
  n.textContent = `${level}%`;
  n.style.setProperty("--level", `${level}%`);
  n.title = `${b.title}: ${b.textContent}`;
  n.className = `level${low ? " level--low" : ""}${charging ? " level--charging" : ""}`;
}

function setCasting(on) {
  casting = on;
  $("casting").hidden = !on;
  $("cast").disabled = on;
  for (const b of $("apps").querySelectorAll("button")) b.disabled = on;
}

// ---- App picker -----------------------------------------------------------

// "com.instagram.android" → "Instagram" when the phone hasn't told us a name.
function guessName(pkg) {
  const parts = pkg.split(".").filter((p) => !["com", "org", "android", "app", "net", "www"].includes(p));
  const word = parts[parts.length - 1] || pkg;
  return word.charAt(0).toUpperCase() + word.slice(1);
}
const appName = (a) => a.name || guessName(a.pkg);

function appTile(a) {
  const b = el("button", "tile");
  b.type = "button";
  b.title = t("apps.show", { name: appName(a), pkg: a.pkg });
  b.disabled = casting;
  // Icons are data: URLs the backend checked and re-encoded (WebP/PNG/JPEG).
  if (a.icon && a.icon.startsWith("data:image/")) {
    const img = el("img", "tile__icon");
    img.src = a.icon;
    img.alt = "";
    img.loading = "lazy";
    b.appendChild(img);
  } else {
    b.appendChild(el("span", "tile__icon tile__icon--letter", appName(a).charAt(0).toUpperCase()));
  }
  b.appendChild(el("span", "tile__name", appName(a)));
  b.addEventListener("click", () => castApp(a));
  return b;
}

function renderApps() {
  const box = $("apps");
  const q = $("app-search").value.trim().toLowerCase();
  const match = (a) => !q || appName(a).toLowerCase().includes(q) || a.pkg.toLowerCase().includes(q);
  box.replaceChildren();
  if (!apps.length) {
    box.appendChild(el("p", "apps__empty", t("apps.waiting")));
    return;
  }
  const recent = apps.filter((a) => a.recent && match(a));
  const rest = apps.filter((a) => !a.recent && match(a));
  if (!recent.length && !rest.length) {
    box.appendChild(el("p", "apps__empty", t("apps.none", { query: $("app-search").value.trim() })));
    return;
  }
  const group = (title, list) => {
    if (!list.length) return;
    box.appendChild(el("div", "apps__group", title));
    const grid = el("div", "apps__grid");
    for (const a of list) grid.appendChild(appTile(a));
    box.appendChild(grid);
  };
  group(t("apps.recent"), recent);
  group(t(recent.length ? "apps.all" : "apps.apps"), rest);
}

async function castApp(a) {
  try {
    await invoke("start_cast", { app: a.pkg });
    toast(t("apps.asking", { name: appName(a) }));
  } catch (e) {
    fail(e);
  }
}

// ---- Notifications --------------------------------------------------------

const MAX_NOTIFS = 20;
function addNotification({ app, title, text }) {
  const li = el("li", "notif");
  const head = el("div", "notif__head");
  head.append(
    el("span", "notif__app", app),
    el("span", "notif__time", new Date().toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })),
  );
  li.append(head, el("div", "notif__title", title), el("div", "notif__text", text));
  const ul = $("notifs");
  ul.prepend(li);
  while (ul.children.length > MAX_NOTIFS) ul.lastChild.remove();
  unread = Math.min(unread + 1, MAX_NOTIFS);
  renderView();
}

// ---- Transfers -------------------------------------------------------------

function fmtBytes(n) {
  if (n < 1024) return `${n} B`;
  const units = ["KB", "MB", "GB"];
  let v = n / 1024;
  let i = 0;
  while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
  return `${v < 10 ? v.toFixed(1) : Math.round(v)} ${units[i]}`;
}

// Progress of the newest running transfer, beside "Files" in the sidebar.
function renderFilesBadge() {
  const active = [...transferRows.values()].reverse().find((r) => r.li.dataset.state === "sending" || r.li.dataset.state === "receiving");
  $("files-badge").hidden = !active;
  $("files-badge").textContent = active ? `${active.pct}%` : "";
}

// One row per transfer, updated in place as events arrive (keyed by id).
const MAX_TRANSFERS = 12;
const transferRows = new Map();
function onTransfer(transfer, opts = {}) {
  let row = transferRows.get(transfer.id);
  if (!row) {
    const li = el("li", "transfer");
    const dir = el("span", "transfer__dir");
    dir.setAttribute("aria-hidden", "true");
    const body = el("div", "transfer__body");
    const name = el("div", "transfer__name");
    const state = el("div", "transfer__state");
    const bar = el("div", "transfer__bar");
    const fill = el("div", "transfer__fill");
    bar.appendChild(fill);
    body.append(name, state, bar);
    const cancel = el("button", "btn btn--small transfer__cancel", t("transfer.cancel"));
    cancel.type = "button";
    cancel.addEventListener("click", async () => {
      cancel.disabled = true;
      try {
        await invoke("cancel_transfer", { id: transfer.id });
      } catch (e) {
        fail(e);
        cancel.disabled = false;
      }
    });
    li.append(dir, body, cancel);
    row = { li, dir, name, state, bar, fill, cancel };
    transferRows.set(transfer.id, row);
    const ul = $("transfers");
    ul.prepend(li);
    while (ul.children.length > MAX_TRANSFERS) {
      const last = ul.lastChild;
      for (const [id, r] of transferRows) if (r.li === last) transferRows.delete(id);
      last.remove();
    }
  }
  row.payload = transfer;
  const files = transfer.files || [];
  row.dir.dataset.dir = transfer.outgoing ? "out" : "in";
  row.li.title = t(transfer.outgoing ? "transfer.to" : "transfer.from", { files: files.join("\n") });
  row.name.textContent = files.length > 1 ? t("transfer.more", { name: files[0], count: files.length - 1 }) : files[0] || t("transfer.files");
  const pct = transfer.bytes > 0 ? Math.min(100, Math.round((transfer.done / transfer.bytes) * 100)) : 0;
  const size = fmtBytes(transfer.bytes);
  const stateText = {
    waiting: t("transfer.waiting", { size }),
    sending: t("transfer.sending", { pct, size }),
    receiving: t("transfer.receiving", { pct, size }),
    done: t(transfer.outgoing ? "transfer.sent" : "transfer.saved", { size }),
    failed: t(transfer.outgoing ? "transfer.not_sent" : "transfer.not_saved"),
  }[transfer.state] || transfer.state;
  row.state.textContent = stateText;
  row.cancel.textContent = t("transfer.cancel");
  row.li.dataset.state = transfer.state;
  row.bar.hidden = !(transfer.state === "sending" || transfer.state === "receiving");
  // Transfers to the phone can be stopped from here (the phone can stop any).
  row.cancel.hidden = !(transfer.outgoing && (transfer.state === "waiting" || transfer.state === "sending"));
  row.fill.style.transform = `scaleX(${pct / 100})`;
  row.pct = pct;
  renderFilesBadge();
  if (opts.quiet) return;
  if (transfer.state === "done") toast(t(transfer.outgoing ? "transfer.toast_sent" : "transfer.toast_received"));
  if (transfer.state === "failed") toast(stateText, "error");
}

// ---- Events ------------------------------------------------------------------

function onEvent(ev) {
  switch (ev.kind) {
    case "qr":
      // SVG generated by our own backend (qrcode crate), not by the phone.
      $("qr").innerHTML = ev.svg;
      lastAddr = ev.addr || "";
      $("addr").textContent = t("pair.addr", { addr: lastAddr });
      break;
    case "connected":
      setConnected(true, ev.peer, ev.link);
      toast(t("toast.connected"));
      break;
    case "disconnected":
      setConnected(false);
      toast(t("toast.disconnected"));
      break;
    case "battery":
      setBattery(ev.level, ev.charging);
      break;
    case "casting":
      setCasting(ev.on);
      break;
    case "notification":
      addNotification(ev);
      break;
    case "apps":
      apps = ev.apps || [];
      renderApps();
          break;
    case "transfer":
      onTransfer(ev);
      break;
    case "error":
      toast(ev.msg, "error");
      break;
    case "fatal":
      $("fatal").textContent = ev.msg;
      $("fatal").hidden = false;
      break;
    case "pair_request":
      askPairing(ev);
      break;
    case "pair_request_done":
      if (pairAsk && pairAsk.id === ev.id) closePairAsk();
      if (!ev.allowed) toast(t("pair.ask.denied"));
      break;
  }
}

// ---- Pairing approval --------------------------------------------------------------

// A phone finished the pairing handshake; nothing is saved until the user
// allows it here (the backend times out after 20 s and treats that as "no").
let pairAsk = null;

function askPairing({ id, name, model, addr }) {
  closePairAsk();
  let left = 20;
  const render = () => {
    $("pair-ask-name").textContent = name || t("pair.ask.unknown");
    const parts = [];
    if (model) parts.push(t("pair.ask.model", { model }));
    if (addr) parts.push(t("pair.ask.at", { addr }));
    $("pair-ask-meta").textContent = parts.join(" · ");
    $("pair-ask-timer").textContent = t("pair.ask.timer", { seconds: left });
  };
  render();
  pairAsk = {
    id,
    render,
    timer: setInterval(() => { left = Math.max(0, left - 1); render(); }, 1000),
  };
  $("pair-ask").showModal();
  $("pair-deny").focus(); // the safe choice is the default
}

function closePairAsk() {
  if (!pairAsk) return;
  clearInterval(pairAsk.timer);
  pairAsk = null;
  if ($("pair-ask").open) $("pair-ask").close();
}

async function answerPairing(allow) {
  if (!pairAsk) return;
  const { id } = pairAsk;
  closePairAsk();
  try {
    await invoke("answer_pairing", { id, allow });
    if (allow) toast(t("pair.ask.allowed"));
  } catch (e) {
    fail(e);
  }
}

$("pair-allow").addEventListener("click", () => answerPairing(true));
$("pair-deny").addEventListener("click", () => answerPairing(false));
// Escape closes the dialog: that's a "no".
$("pair-ask").addEventListener("cancel", (e) => {
  e.preventDefault();
  answerPairing(false);
});

// ---- Actions -------------------------------------------------------------------

$("cast").addEventListener("click", async () => {
  try {
    await invoke("start_cast", { app: null });
    toast(t("screen.asking"));
  } catch (e) {
    fail(e);
  }
});

$("app-search").addEventListener("input", renderApps);

$("send-files").addEventListener("click", async () => {
  try {
    await invoke("pick_files_to_send", { folders: false });
  } catch (e) {
    fail(e);
  }
});

$("send-folder").addEventListener("click", async () => {
  try {
    await invoke("pick_files_to_send", { folders: true });
  } catch (e) {
    fail(e);
  }
});

$("open-received").addEventListener("click", async () => {
  try {
    await invoke("open_received_folder");
  } catch (e) {
    fail(e);
  }
});

// ---- Settings ----------------------------------------------------------------------

const settingsForm = $("settings").querySelector("form");

function readSettingsForm() {
  const f = settingsForm.elements;
  return {
    cast_quality: f.cast_quality.value,
    scroll_mode: f.scroll_mode.value,
    desktop_notifications: f.desktop_notifications.checked,
    notification_apps: f.notification_apps.value.split("\n").map((a) => a.trim()).filter(Boolean),
    share_clipboard: f.share_clipboard.checked,
    start_on_login: f.start_on_login.checked,
    theme: f.theme.value || "system",
    phone_model: f.phone_model.value || "auto",
    phone_color: f.phone_color.value || "auto",
    pc_name: f.pc_name.value.trim(),
    language: f.language.value || "system",
    setup_done: setupDone,
  };
}

function fillSettingsForm(s) {
  const f = settingsForm.elements;
  f.cast_quality.value = s.cast_quality;
  f.scroll_mode.value = s.scroll_mode;
  f.desktop_notifications.checked = !!s.desktop_notifications;
  f.notification_apps.value = (s.notification_apps || []).join("\n");
  f.share_clipboard.checked = !!s.share_clipboard;
  f.start_on_login.checked = !!s.start_on_login;
  f.theme.value = s.theme || "system";
  f.phone_model.value = s.phone_model || "auto";
  f.phone_color.value = s.phone_color || "auto";
  f.pc_name.value = s.pc_name || "";
  f.language.value = s.language || "system";
  computerName = s.computer_name || "";
  setupDone = !!s.setup_done;
  f.pc_name.placeholder = computerName;
}

$("open-settings").addEventListener("click", async () => {
  try {
    fillSettingsForm(await invoke("get_settings"));
    $("settings").showModal();
  } catch (e) {
    fail(e);
  }
});

// Header: send files from any page.
$("head-send").addEventListener("click", () => $("send-files").click());

// Header: switch between light and dark (saved as the theme setting).
const desktopLight = matchMedia("(prefers-color-scheme: light)");
function isLight() {
  const forced = document.documentElement.dataset.theme;
  return forced ? forced === "classic" : desktopLight.matches;
}
function renderThemeToggle() {
  const label = t(isLight() ? "head.dark" : "head.light");
  $("theme-toggle").title = label;
  $("theme-toggle").setAttribute("aria-label", label);
  $("theme-toggle").classList.toggle("head__btn--light", isLight());
}
desktopLight.addEventListener("change", renderThemeToggle);
$("theme-toggle").addEventListener("click", async () => {
  const theme = isLight() ? "midnight" : "classic";
  applyTheme(theme);
  try {
    const saved = await invoke("get_settings");
    if (saved) await invoke("set_settings", { settings: { ...saved, theme } });
  } catch (e) {
    fail(e);
  }
});

// Quit: stops Olink completely (phone link, tray and this window).
$("quit").addEventListener("click", () => $("quit-ask").showModal());
$("quit-ask").addEventListener("close", async () => {
  if ($("quit-ask").returnValue !== "quit") return;
  try {
    await invoke("quit_app");
  } catch (e) {
    fail(e);
  }
});

// Settings → Look: "system" leaves it to prefers-color-scheme; the other
// two force a theme (styles.css keys on <html data-theme>).
function applyTheme(theme) {
  const root = document.documentElement;
  if (theme === "midnight" || theme === "classic") root.dataset.theme = theme;
  else delete root.dataset.theme;
  renderThemeToggle();
}

// ---- First start: choose the language ----------------------------------------------

// Shown once (until answered). Picking a language switches the page at once;
// Continue (or Esc) saves it.
function showWelcome(settings) {
  const dlg = $("welcome");
  const form = dlg.querySelector("form");
  const choice = () => form.elements.welcome_language.value || "system";
  form.elements.welcome_language.value = settings.language || "system";
  form.addEventListener("change", async () => {
    await useLocale(resolveLang({ ...settings, language: choice() }));
    refreshDynamic();
  });
  dlg.addEventListener("close", async () => {
    try {
      const fresh = (await invoke("get_settings")) || settings;
      await invoke("set_settings", { settings: { ...fresh, language: choice(), setup_done: true } });
      setupDone = true;
      await applyLanguage((await invoke("get_settings")) || { ...fresh, language: choice() });
    } catch (e) {
      fail(e);
    }
  }, { once: true });
  dlg.showModal();
  dlg.querySelector("button").focus();
}

async function applyLanguage(s) {
  await useLocale(resolveLang(s));
  refreshDynamic();
}

settingsForm.addEventListener("change", async () => {
  const form = readSettingsForm();
  applyTheme(form.theme);
  try {
    await invoke("set_settings", { settings: form });
    setPicture(form);
    const fresh = await invoke("get_settings");
    if (fresh) await applyLanguage(fresh);
  } catch (e) {
    fail(e);
  }
});

// ---- Phone storage panel ---------------------------------------------------------------
//
// Names come from the phone: always textContent. Paths are phone paths
// (/storage/emulated/0/...); the Rust side maps them to ~/Phone and checks them.

const PHONE_ROOT = "/storage/emulated/0";
const pf = { path: PHONE_ROOT, entries: [], selected: new Set(), loading: false, draggingOut: false, sort: loadSort() };

function loadSort() {
  try {
    const s = JSON.parse(localStorage.getItem("pfSort") || "null");
    if (s && ["name", "size", "modified"].includes(s.key) && typeof s.desc === "boolean") return s;
  } catch (_) {}
  return { key: "name", desc: false };
}

// Folders first (like Files), then by the chosen column.
function sortEntries(list) {
  const { key, desc } = pf.sort;
  const by = {
    name: (a, b) => a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" }),
    size: (a, b) => a.size - b.size,
    modified: (a, b) => a.modified - b.modified,
  }[key];
  return [...list].sort((a, b) => {
    if (a.dir !== b.dir) return a.dir ? -1 : 1;
    const r = by(a, b) || a.name.localeCompare(b.name, undefined, { numeric: true, sensitivity: "base" });
    return desc ? -r : r;
  });
}

function setSort(key) {
  // Same column: flip the order. New column: dates and sizes start newest/biggest first.
  pf.sort = pf.sort.key === key ? { key, desc: !pf.sort.desc } : { key, desc: key !== "name" };
  try { localStorage.setItem("pfSort", JSON.stringify(pf.sort)); } catch (_) {}
  renderPhoneFolder();
}

function pfStatus(text) {
  $("pf-status").textContent = text || "";
  $("pf-status").hidden = !text;
}

async function loadPhoneFolder(path) {
  if (pf.loading) return;
  pf.loading = true;
  pfStatus(t("storage.loading"));
  try {
    const entries = await invoke("phone_list", { path });
    pf.path = path;
    pf.entries = entries || [];
    pf.selected.clear();
    renderPhoneFolder();
    pfStatus(pf.entries.length ? "" : t("storage.empty"));
  } catch (e) {
    pfStatus(t("storage.failed", { error: errorText(e) }));
  } finally {
    pf.loading = false;
  }
}

function renderPhoneFolder() {
  const crumbs = $("pf-crumbs");
  crumbs.replaceChildren();
  const rel = pf.path.slice(PHONE_ROOT.length).split("/").filter(Boolean);
  const parts = [[t("storage.root"), PHONE_ROOT]];
  rel.forEach((name, i) => parts.push([name, PHONE_ROOT + "/" + rel.slice(0, i + 1).join("/")]));
  parts.forEach(([name, path], i) => {
    if (i) crumbs.append(el("span", "pf__sep", "/"));
    const b = el("button", "pf__crumb", name);
    b.type = "button";
    b.addEventListener("click", () => loadPhoneFolder(path));
    crumbs.append(b);
  });
  $("pf-up").disabled = pf.path === PHONE_ROOT;

  for (const c of document.querySelectorAll(".pf__col")) {
    const on = c.dataset.sort === pf.sort.key;
    c.classList.toggle("pf__col--on", on);
    c.dataset.dir = on ? (pf.sort.desc ? "desc" : "asc") : "";
    c.setAttribute("aria-pressed", String(on));
  }
  const ul = $("pf-list");
  ul.replaceChildren();
  for (const e of sortEntries(pf.entries)) {
    const li = el("li", "pf__row");
    li.dataset.path = e.path;
    li.tabIndex = 0;
    const icon = el("span", `pf__icon${e.dir ? " pf__icon--dir" : ""}`);
    icon.setAttribute("aria-hidden", "true");
    const name = el("span", "pf__name", e.name);
    const meta = el("span", "pf__meta", e.dir ? t("storage.folder") : fmtBytes(e.size));
    const date = el("span", "pf__date", e.modified ? new Date(e.modified).toLocaleDateString() : "");
    li.append(icon, name, meta, date);
    li.title = e.name;
    li.addEventListener("click", (ev) => {
      if (!(ev.ctrlKey || ev.metaKey)) pf.selected.clear();
      pf.selected.has(e.path) && (ev.ctrlKey || ev.metaKey) ? pf.selected.delete(e.path) : pf.selected.add(e.path);
      for (const r of ul.children) r.classList.toggle("pf__row--sel", pf.selected.has(r.dataset.path));
    });
    li.addEventListener("dblclick", () => (e.dir ? loadPhoneFolder(e.path) : openPhone(e.path)));
    li.addEventListener("keydown", (ev) => {
      if (ev.key === "Enter") e.dir ? loadPhoneFolder(e.path) : openPhone(e.path);
    });
    // Dragging out: the web view's own drag (started by the real mouse
    // press, which Wayland requires) carrying the file's ~/Phone URI.
    if (e.uri) {
      li.draggable = true;
      li.addEventListener("dragstart", (ev) => dragOut(ev, e));
      li.addEventListener("dragend", () => setTimeout(() => (pf.draggingOut = false), 500));
    }
    ul.append(li);
  }
}

async function openPhone(path) {
  try {
    await invoke("phone_open", { path });
  } catch (e) {
    fail(e);
  }
}

function dragOut(ev, entry) {
  const picked = pf.selected.has(entry.path) && pf.selected.size > 1
    ? pf.entries.filter((x) => pf.selected.has(x.path) && x.uri)
    : [entry];
  const uris = picked.map((x) => x.uri);
  ev.dataTransfer.effectAllowed = "copy";
  ev.dataTransfer.setData("text/uri-list", uris.join("\r\n"));
  ev.dataTransfer.setData("text/plain", uris.join("\n"));
  pf.draggingOut = true;
  // Fetch them from the phone now, while the drag is still going.
  invoke("phone_prefetch", { paths: picked.map((x) => x.path) }).catch(() => {});
}

function setupPhoneFiles() {
  $("pf-up").addEventListener("click", () => {
    if (pf.path === PHONE_ROOT) return;
    loadPhoneFolder(pf.path.slice(0, pf.path.lastIndexOf("/")) || PHONE_ROOT);
  });
  $("pf-refresh").addEventListener("click", () => loadPhoneFolder(pf.path));
  for (const c of document.querySelectorAll(".pf__col")) c.addEventListener("click", () => setSort(c.dataset.sort));
  $("pf-open-folder").addEventListener("click", () => openPhone(pf.path));
}

function renderDrop() {
  $("drop-title").textContent = connected ? t("drop.title") : t("drop.need_title");
  $("drop-sub").textContent = connected ? t("drop.sub") : t("drop.need_sub");
  $("drop").classList.toggle("drop--off", !connected);
}

// Static catalog text, then anything built in JS (so a language change
// updates the open window, including rows already on screen).
function refreshDynamic() {
  applyDom();
  renderThemeToggle();
  setConnected(connected, peerLabel, linkKind);
  if (batteryState) setBattery(batteryState.level, batteryState.charging);
  renderApps();
  for (const row of transferRows.values()) {
    if (row.payload) onTransfer(row.payload, { quiet: true });
  }
  if (lastAddr) $("addr").textContent = t("pair.addr", { addr: lastAddr });
  if (pairAsk) pairAsk.render();
  if ($("pc-name")) $("pc-name").placeholder = computerName;
  renderDrop();
  if (pf.entries.length) renderPhoneFolder();
}

// ---- Drag and drop ---------------------------------------------------------------------

// The backend gets the dropped paths from the window event and sends them;
// the page only shows the overlay.
function setupDrop() {
  const wv = tauri?.webview?.getCurrentWebview?.();
  if (!wv) return;
  wv.onDragDropEvent((e) => {
    const type = e.payload.type;
    if (type === "enter") {
      if (pf.draggingOut) return; // our own phone files on their way out
      renderDrop();
      $("drop").hidden = false;
    } else if (type === "leave" || type === "drop") {
      $("drop").hidden = true;
      if (type === "drop") pf.draggingOut = false;
    }
  });
}

// ---- Demo (browser preview only) ---------------------------------------------------------

let demoSettings = {
  cast_quality: "balanced",
  scroll_mode: "swipe",
  desktop_notifications: true,
  notification_apps: [],
  share_clipboard: true,
  start_on_login: true,
  theme: "system",
  phone_model: "auto",
  phone_color: "auto",
  pc_name: "",
  language: "system",
  setup_done: false,
  computer_name: "my-computer",
};
function demo(cmd, args) {
  if (cmd === "get_settings") {
    const language = demoSettings.language || "system";
    const effective_language = language === "en" || language === "zh-CN" ? language : browserLanguage();
    return { ...demoSettings, language, effective_language };
  }
  if (cmd === "set_settings") {
    demoSettings = { ...demoSettings, ...args.settings };
    return null;
  }
  if (cmd === "phone_name") return DEMO ? "Alex's Find X9" : "";
  if (cmd === "phone_state") {
    if (!DEMO) return [];
    const app = (pkg, name, recent = false) => ({ pkg, name, icon: "", recent });
    return [
      { kind: "connected", peer: "192.168.1.20", link: "usb" },
      { kind: "battery", level: 82, charging: true },
      { kind: "apps", apps: [
        app("com.whatsapp", "WhatsApp", true), app("com.spotify.music", "Spotify", true),
        app("com.android.chrome", "Chrome"), app("com.google.android.youtube", "YouTube"),
        app("com.instagram.android", "Instagram"), app("org.telegram.messenger", "Telegram"),
        app("com.google.android.apps.maps", "Maps"), app("com.coloros.gallery3d", "Photos"),
        app("com.netflix.mediaclient", "Netflix"), app("com.discord", "Discord"),
      ] },
      { kind: "transfer", id: "1", outgoing: true, state: "sending", files: ["holiday-video.mp4"], bytes: 734003200, done: 301989888 },
      { kind: "transfer", id: "2", outgoing: false, state: "done", files: ["IMG_2041.jpg", "IMG_2042.jpg", "IMG_2043.jpg"], bytes: 9437184, done: 9437184 },
      { kind: "notification", app: "WhatsApp", title: "Alex", text: "Are you still coming tonight?" },
    ];
  }
  if (cmd === "phone_list") {
    if (!DEMO) return [];
    const f = (name, size, dir = false) => ({ name, path: `${args.path}/${name}`, dir, size, modified: Date.now() - size });
    return [f("DCIM", 0, true), f("Download", 0, true), f("Documents", 0, true), f("Pictures", 0, true),
      f("notes.pdf", 1042989), f("IMG_2041.jpg", 3145728), f("holiday-video.mp4", 734003200)];
  }
  if (cmd === "start_cast" || cmd === "pick_files_to_send" || cmd === "open_received_folder" || cmd === "phone_open" || cmd === "pick_phone_photo" || cmd === "phone_prefetch") {
    throw new Error(t("demo.need_app"));
  }
  return null;
}

(async function init() {
  let settings = null;
  try {
    settings = await invoke("get_settings");
  } catch (_) {}
  if (settings) {
    applyTheme(settings.theme);
    setPicture(settings);
    computerName = settings.computer_name || "";
  }
  try {
    await useLocale(resolveLang(settings));
  } catch (e) {
    uiLog(`i18n: ${e}`);
  }
  refreshDynamic();
  try {
    setOwnPhoto(await invoke("phone_photo"));
  } catch (_) {}
  if (settings) setupDone = !!settings.setup_done;
  if (settings && !settings.setup_done) showWelcome(settings);
  setupDrop();
  setupPhoneFiles();
  if (tauri?.event) {
    await tauri.event.listen("phone", (e) => onEvent(e.payload));
  }
  for (const ev of await invoke("phone_state")) onEvent(ev);
})();
