// Frontend logic. Talks to the Rust backend through Tauri's invoke() and
// listens for "phone" events (QR, connected, battery, casting, apps,
// transfers, notifications, errors).
//
// Everything that comes from the phone (names, notification text, file
// names) is shown with textContent, never as HTML. The only markup inserted
// is the QR SVG, which our own backend generates.
//
// In a plain browser (no Tauri) the page shows sample data when opened with
// #demo, so the layout can be previewed.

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

// ---- Toast ------------------------------------------------------------

function toast(msg, kind = "info") {
  const t = $("toast");
  t.textContent = msg;
  t.className = `toast toast--${kind}`;
  t.hidden = false;
  clearTimeout(toast._t);
  toast._t = setTimeout(() => (t.hidden = true), kind === "error" ? 7000 : 4000);
}
const errorText = (e) => String(e?.message ?? e).replace(/^Error:\s*/, "");
const fail = (e) => toast(errorText(e), "error");

// ---- Connection, battery, casting ---------------------------------------

let connected = false;
let casting = false;

function setConnected(on, peer) {
  connected = on;
  $("conn").textContent = on ? "Connected" : "Not connected";
  $("conn").title = on && peer ? `Phone at ${peer}` : "";
  $("conn").className = `pill ${on ? "pill--on" : "pill--off"}`;
  $("pair-panel").hidden = on;
  $("screen-panel").hidden = !on;
  $("files-panel").hidden = !on;
  $("phone-files-panel").hidden = !on;
  if (on) setTimeout(() => loadPhoneFolder(pf.path), 1500); // give ~/Phone a moment to mount
  if (!on) {
    $("battery").hidden = true;
    setCasting(false);
  }
}

function setBattery(level, charging) {
  const b = $("battery");
  b.hidden = false;
  b.textContent = `${level}%${charging ? " · charging" : ""}`;
  b.title = "Phone battery";
  b.classList.toggle("chip--low", level <= 15 && !charging);
}

function setCasting(on) {
  casting = on;
  $("casting").hidden = !on;
  $("cast").disabled = on;
  for (const b of $("apps").querySelectorAll("button")) b.disabled = on;
}

// ---- App picker -----------------------------------------------------------

let apps = [];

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
  b.title = `Show ${appName(a)} (${a.pkg})`;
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
    box.appendChild(el("p", "apps__empty", "Waiting for the phone's app list…"));
    return;
  }
  const recent = apps.filter((a) => a.recent && match(a));
  const rest = apps.filter((a) => !a.recent && match(a));
  if (!recent.length && !rest.length) {
    box.appendChild(el("p", "apps__empty", `No app matches “${$("app-search").value.trim()}”.`));
    return;
  }
  const group = (title, list) => {
    if (!list.length) return;
    box.appendChild(el("div", "apps__group", title));
    const grid = el("div", "apps__grid");
    for (const a of list) grid.appendChild(appTile(a));
    box.appendChild(grid);
  };
  group("Recent", recent);
  group(recent.length ? "All apps" : "Apps", rest);
}

async function castApp(a) {
  try {
    await invoke("start_cast", { app: a.pkg });
    toast(`Asking the phone to show ${appName(a)}…`);
  } catch (e) {
    fail(e);
  }
}

// ---- Notifications --------------------------------------------------------

const MAX_NOTIFS = 20;
function addNotification({ app, title, text }) {
  $("notif-panel").hidden = false;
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

// One row per transfer, updated in place as events arrive (keyed by id).
const MAX_TRANSFERS = 12;
const transferRows = new Map();
function onTransfer(t) {
  let row = transferRows.get(t.id);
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
    const cancel = el("button", "btn btn--small transfer__cancel", "Cancel");
    cancel.type = "button";
    cancel.addEventListener("click", async () => {
      cancel.disabled = true;
      try {
        await invoke("cancel_transfer", { id: t.id });
      } catch (e) {
        fail(e);
        cancel.disabled = false;
      }
    });
    li.append(dir, body, cancel);
    row = { li, dir, name, state, bar, fill, cancel };
    transferRows.set(t.id, row);
    const ul = $("transfers");
    ul.prepend(li);
    while (ul.children.length > MAX_TRANSFERS) {
      const last = ul.lastChild;
      for (const [id, r] of transferRows) if (r.li === last) transferRows.delete(id);
      last.remove();
    }
  }
  const files = t.files || [];
  row.dir.textContent = t.outgoing ? "↑" : "↓";
  row.li.title = `${t.outgoing ? "To" : "From"} the phone:\n${files.join("\n")}`;
  row.name.textContent = files.length > 1 ? `${files[0]} + ${files.length - 1} more` : files[0] || "Files";
  const pct = t.bytes > 0 ? Math.min(100, Math.round((t.done / t.bytes) * 100)) : 0;
  const size = fmtBytes(t.bytes);
  row.state.textContent = {
    waiting: `Waiting for you to accept on the phone · ${size}`,
    sending: `Sending · ${pct}% of ${size}`,
    receiving: `Receiving · ${pct}% of ${size}`,
    done: t.outgoing ? `Sent · ${size}` : `Saved · ${size}`,
    failed: t.outgoing ? "Not sent: cancelled, declined on the phone, or the connection dropped" : "Couldn't save all files",
  }[t.state] || t.state;
  row.li.dataset.state = t.state;
  row.bar.hidden = !(t.state === "sending" || t.state === "receiving");
  // Transfers to the phone can be stopped from here (the phone can stop any).
  row.cancel.hidden = !(t.outgoing && (t.state === "waiting" || t.state === "sending"));
  row.fill.style.width = `${pct}%`;
  if (t.state === "done") toast(t.outgoing ? "Sent to the phone" : "Received from the phone");
  if (t.state === "failed") toast(row.state.textContent, "error");
}

// ---- Events ------------------------------------------------------------------

function onEvent(ev) {
  switch (ev.kind) {
    case "qr":
      // SVG generated by our own backend (qrcode crate), not by the phone.
      $("qr").innerHTML = ev.svg;
      $("addr").textContent = `This computer: ${ev.addr}`;
      break;
    case "connected":
      setConnected(true, ev.peer);
      toast("Phone connected");
      break;
    case "disconnected":
      setConnected(false);
      toast("Phone disconnected");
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
      if (!ev.allowed) toast("Pairing not allowed");
      break;
  }
}

// ---- Pairing approval --------------------------------------------------------------

// A phone finished the pairing handshake; nothing is saved until the user
// allows it here (the backend times out after 20 s and treats that as "no").
let pairAsk = null;

function askPairing({ id, name, model, addr }) {
  closePairAsk();
  $("pair-ask-name").textContent = name || "Unknown phone";
  $("pair-ask-meta").textContent = [model && `Model ${model}`, addr && `at ${addr}`].filter(Boolean).join(" · ");
  let left = 20;
  const tick = () => ($("pair-ask-timer").textContent = `This request expires in ${left} s.`);
  tick();
  pairAsk = { id, timer: setInterval(() => { left = Math.max(0, left - 1); tick(); }, 1000) };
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
    if (allow) toast("Allowed. Finishing the connection…");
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
    toast("Asking the phone to share its screen…");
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
    pc_name: f.pc_name.value.trim(),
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
  f.pc_name.value = s.pc_name || "";
  f.pc_name.placeholder = s.computer_name || "";
}

$("open-settings").addEventListener("click", async () => {
  try {
    fillSettingsForm(await invoke("get_settings"));
    $("settings").showModal();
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
// two force a theme (styles.css keys on <html data-theme>), header icon too.
function applyTheme(theme) {
  const root = document.documentElement;
  if (theme === "midnight" || theme === "classic") root.dataset.theme = theme;
  else delete root.dataset.theme;
  const light = $("brand-light");
  if (light) {
    light.media = theme === "classic" ? "all" : theme === "midnight" ? "not all" : "(prefers-color-scheme: light)";
  }
}

settingsForm.addEventListener("change", async () => {
  applyTheme(readSettingsForm().theme);
  try {
    await invoke("set_settings", { settings: readSettingsForm() });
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
  pfStatus("Loading…");
  try {
    const entries = await invoke("phone_list", { path });
    pf.path = path;
    pf.entries = entries || [];
    pf.selected.clear();
    renderPhoneFolder();
    pfStatus(pf.entries.length ? "" : "This folder is empty.");
  } catch (e) {
    pfStatus(`Couldn't read this folder: ${errorText(e)}. If the phone is locked, unlock it and press Refresh.`);
  } finally {
    pf.loading = false;
  }
}

function renderPhoneFolder() {
  const crumbs = $("pf-crumbs");
  crumbs.replaceChildren();
  const rel = pf.path.slice(PHONE_ROOT.length).split("/").filter(Boolean);
  const parts = [["Phone", PHONE_ROOT]];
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
    const ext = e.dir ? "" : (e.name.includes(".") ? e.name.split(".").pop().slice(0, 4).toUpperCase() : "FILE");
    const icon = el("span", `pf__icon${e.dir ? " pf__icon--dir" : ""}`, e.dir ? "▸" : ext);
    const name = el("span", "pf__name", e.name);
    const meta = el("span", "pf__meta", e.dir ? "Folder" : fmtBytes(e.size));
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
      $("drop-title").textContent = connected ? "Drop to send to your phone" : "Connect your phone first";
      $("drop-sub").textContent = connected ? "The phone asks you to accept." : "Then drop the files again.";
      $("drop").classList.toggle("drop--off", !connected);
      $("drop").hidden = false;
    } else if (type === "leave" || type === "drop") {
      $("drop").hidden = true;
      if (type === "drop") pf.draggingOut = false;
    }
  });
}

// ---- Demo (browser preview only) ---------------------------------------------------------

let demoSettings = { cast_quality: "balanced", scroll_mode: "swipe", desktop_notifications: true, notification_apps: [], share_clipboard: true, start_on_login: true, theme: "system", pc_name: "", computer_name: "my-computer" };
function demo(cmd, args) {
  if (cmd === "get_settings") return demoSettings;
  if (cmd === "set_settings") { demoSettings = args.settings; return null; }
  if (cmd === "phone_state") {
    if (!DEMO) return [];
    const app = (pkg, name, recent = false) => ({ pkg, name, icon: "", recent });
    return [
      { kind: "connected", peer: "192.168.1.156" },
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
      { kind: "notification", app: "WhatsApp", title: "Sam", text: "Are you still coming tonight?" },
    ];
  }
  if (cmd === "phone_list") {
    if (!DEMO) return [];
    const f = (name, size, dir = false) => ({ name, path: `${args.path}/${name}`, dir, size, modified: Date.now() - size });
    return [f("DCIM", 0, true), f("Download", 0, true), f("Documents", 0, true), f("Pictures", 0, true),
      f("notes.pdf", 1042989), f("IMG_2041.jpg", 3145728), f("holiday-video.mp4", 734003200)];
  }
  if (cmd === "start_cast" || cmd === "pick_files_to_send" || cmd === "open_received_folder" || cmd === "phone_open" || cmd === "phone_prefetch") {
    throw new Error("Open this inside the app to use the phone.");
  }
  return null;
}

(async function init() {
  invoke("get_settings").then((s) => s && applyTheme(s.theme)).catch(() => {});
  setupDrop();
  setupPhoneFiles();
  if (tauri?.event) {
    await tauri.event.listen("phone", (e) => onEvent(e.payload));
  }
  for (const ev of await invoke("phone_state")) onEvent(ev);
})();
