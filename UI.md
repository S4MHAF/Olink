# The app's UI: what to know before changing it

The window is a plain web page in Tauri's web view (WebKitGTK on Linux). No
framework, no build step, no bundler: what's in `src/` is what runs.

| File | What it is |
|---|---|
| `src/index.html` | The page: header (name, Send files, light/dark, Settings, Quit), sidebar (photo of the phone, battery and status, Show phone screen, navigation) and one panel at a time: pairing (QR), apps, files, phone storage, notifications; then the dialogs, drop overlay and toast. Static text is marked with `data-i18n` |
| `src/main.js` | All behaviour (ES module) |
| `src/phones.js` | Drawings of phone backs (SVG, made for Olink, no logos): `SHAPES` holds each model's camera layout, `COLORS` the bodies, `NAMES` the rules that pick a model from the phone's name, since the phone only reports the generic id `2B1488`. To add a model, add it to `SHAPES` and `NAMES`, the list in `index.html`, `PhoneModel` in `settings.rs`, and the count in its test |
| `src/i18n.js` | Loads `src/locales/<lang>.json` and fills the page. `t(key, vars)` for text built in script |
| `src/locales/` | i18next JSON catalogs (`en`, `zh-CN`). The Rust backend embeds the same files. See `src/locales/README.md` |
| `src/styles.css` | All styling: CSS variables on `:root` are the dark theme (setting value `midnight`), and `prefers-color-scheme: light` swaps in the light one (`classic`). The style is called Slate: large light type, thin rules for lists and the app grid, square corners, blue-greys; its rules are at the top of the file. Text uses the desktop's interface font |
| `src/assets/` | The icon: `olink.svg` (dark) and `olink-classic.svg` (light). The header draws the same mark as an outline, like the other icons |
| `src/assets/phone-photo.png` | Optional photo of the phone's back for the sidebar (transparent PNG, upright). Kept out of git because product photos belong to their maker; without it the page shows the drawing from `phones.js`. The user's own photo, or a model or colour chosen in Settings, wins over this one |
| `src/assets/phone-spin-sheet.webp` | Optional sheet of the phone turning once: 300 views of 152x334 with transparency, 26 per row, the first matching the photo (`SPIN` in `main.js` holds these figures). A canvas blends neighbouring views at 30 draws per second. Keep that limit: in WebKitGTK 60 draws cost about two and a half times as much CPU. Shown while the phone is connected and the window is visible; not with reduced motion. Kept out of git like the photo |
| `src/fonts/` | Not used at the moment |

Preview it in any browser without the app: serve `src/` (for example
`python3 -m http.server -d src`) and open `index.html#demo`, which fills the
page with sample data (connected phone, apps, transfers, a notification).
Without `#demo` it shows the "Connect your phone" state. In the browser,
Follow system uses the browser's language; in the app it uses the locale
the backend resolved.

## Rules the page must keep

- **No inline scripts, no external resources.** The Content-Security-Policy
  (`src-tauri/tauri.conf.json`) allows scripts and styles only from the app
  itself, images from itself and `data:`. So: no `<script>` blocks or
  `onclick=` attributes, no CDNs, no web fonts from the internet, no
  remote images. Inline `style=` attributes are allowed.
- **Phone text is shown as text, never as HTML.** Notification text, app
  names, file names and the phone's name come from the phone (and partly
  from anyone who can message the phone). Use `textContent` / the `el()`
  helper, never `innerHTML`. The only `innerHTML` is the QR SVG, which the
  app generates itself. Translated strings follow the same rule: `t()`
  returns text. A catalog string may contain `<b>…</b>` only; `i18n.js`
  turns that into an element and puts the words in with `textContent`.
- **Language.** Settings → Language is Follow system, English, or 简体中文.
  The page sets `<html lang>` to the catalog in use (`en` or `zh-CN`).
  Adding a language is described in `src/locales/README.md`.
- **The page never handles this computer's file paths.** "Send files…" and
  drag and drop are done by the app's Rust side; the page only asks for the
  picker. The Phone storage panel passes *phone* paths
  (`/storage/emulated/0/...`), which Rust checks and maps to `~/Phone`.
- Keep the element ids that `main.js` looks up (or change both together).

## Talking to the app

`window.__TAURI__.core.invoke(name, args)` (wrapped as `invoke()` in
`main.js`) calls these commands:

| Command | Args | Does |
|---|---|---|
| `phone_state` | – | Current state as a list of events (below), on page load |
| `phone_name` | – | The paired phone's name, or empty (shown beside the photo; comes from the phone, so text only) |
| `phone_photo` | – | The user's own photo of the phone as a `data:image/…` URL, or empty |
| `pick_phone_photo` | – | Open the file picker, keep a copy of the photo (PNG, JPEG or WebP, up to 10 MB) and return it like `phone_photo`; empty if cancelled |
| `remove_phone_photo` | – | Delete Olink's copy |
| `start_cast` | `{ app: null \| "com.package.name" }` | Show the phone screen, or one app |
| `pick_files_to_send` | `{ folders: bool }` | Open the file / folder picker and send what's picked |
| `cancel_transfer` | `{ id }` | Stop a transfer to the phone |
| `open_received_folder` | – | Open `~/Downloads/Olink` |
| `get_settings` / `set_settings` | `{ settings }` | `cast_quality` (`smooth`/`balanced`/`sharp`), `scroll_mode` (`swipe`/`scroll`), `desktop_notifications`, `share_clipboard`, `start_on_login` (booleans), `notification_apps` (list of app names or packages; empty = every app), `theme` (`system`/`midnight`/`classic`), `phone_model` and `phone_color` (`auto` or a key of `SHAPES` / `COLORS` in `phones.js`), `language` (`system`/`en`/`zh-CN`), `pc_name` (text, ≤ 40 characters, no control characters; empty = the computer's name), `setup_done` (the first-start language welcome was answered; send it back unchanged). `get_settings` also returns `computer_name` (the name field's placeholder) and `effective_language` (`en` or `zh-CN`, after resolving `system`) |
| `answer_pairing` | `{ id, allow }` | Answer "Allow this phone to connect?" |
| `ui_log` | `{ msg }` | Write a line to the app's log |
| `phone_list` | `{ path }` | Entries of a phone folder (`/storage/emulated/0/...`): `[{name, path, dir, size, modified, uri}]`, folders first; `uri` is the entry's `file://` URI under `~/Phone` (empty while it isn't mounted) |
| `phone_open` | `{ path }` | Open a phone file or folder through the `~/Phone` mount (default app / file manager) |
| `phone_prefetch` | `{ paths }` | A drag of these phone files out of the page started: fetch them now. The drag itself is the web view's own (`draggable` rows, `text/uri-list` = the entries' `uri`), since on Wayland only a drag started by the real mouse press works |

Events arrive on the `"phone"` channel as `{ kind, ... }`:

| `kind` | Fields | Meaning |
|---|---|---|
| `qr` | `svg`, `addr` | Pairing QR code |
| `connected` / `disconnected` | `peer`, `link` (`usb` or `wifi`; only when connected) | Phone connection |
| `battery` | `level`, `charging` | Phone battery |
| `casting` | `on` | Phone screen window open |
| `apps` | `apps: [{pkg, name, icon, recent}]` | Apps that can be shown alone; `icon` is a checked `data:image/…` URL or empty |
| `notification` | `app`, `title`, `text` | A phone notification |
| `transfer` | `id`, `outgoing`, `state`, `files`, `bytes`, `done` | File transfer; `state` is `waiting`, `sending`, `receiving`, `done` or `failed` |
| `pair_request` / `pair_request_done` | `id`, `name`, `model`, `addr` / `id`, `allowed` | Pairing question (answer within 20 s) |
| `error` | `msg` | Something to tell the user |
| `fatal` | `msg` | The phone connection can't run (shown as a banner) |

## Window and sizes

Default 960×640, minimum 340×360. Keep the
minimum small: a tiling compositor (Hyprland) gives the window whatever tile
it likes, and shrinks the picture when the tile is under the minimum, so the
layout never gets to adapt. Under 580 px the sidebar is an icon rail. The window only exists while it's open
(closing it ends its process; the app keeps running in the tray), so the
page always starts fresh and rebuilds itself from `phone_state`.
