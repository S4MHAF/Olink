<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="src/assets/olink.svg">
    <img src="src/assets/olink-classic.svg" width="112" alt="Olink">
  </picture>
</p>

<h1 align="center">Olink</h1>

> [!NOTE]
> **This is an unofficial fork of [whozdgt/Olink](https://github.com/whozdgt/Olink).**
> Olink itself, including the protocol work, pairing, clipboard, file transfer
> and phone screen, was made by [whozdgt](https://github.com/whozdgt) and its
> contributors. For the original app, its releases and support, go there.
> This fork is not affiliated with or endorsed by whozdgt or OPPO.

https://github.com/user-attachments/assets/59d5810a-d88b-4b9e-a548-f37677c3362c

<p align="center"><sub>What Olink does, in 66 s, with sound (<a href="docs/demo/olink-demo.mp4">video file</a>).<br>The window runs on sample data, the Spotify window is an illustration, and the voice is AI.</sub></p>

## What this fork changes

Based on Olink 0.1.3.

- **Phone storage**: browse, open, rename, move and delete the phone's files,
  in the window, with `olink files …`, or as a folder at `~/Phone`.
- **O-link Pad** ([android/](android/README.md)): clipboard sync between the
  phone and an Android tablet.
- **Transfer notifications** with a live progress bar, and a short
  notification when the clipboard is sent or received.
- **Notification filter**: choose which phone apps show up on the desktop.
- **A new window**: a sidebar with your phone, its battery and one page at a
  time, in dark or light slate glass, down to a narrow tile.
- **Your phone's back** beside its name: your own photo, or else a still
  drawing of the model.
- **USB tethering**: connect over the cable, and move between cable and Wi-Fi
  without scanning again.
- **Quit** button in the window and a new icon.

## About Olink

**Your OPPO, OnePlus or realme phone on Linux.** Olink speaks the phone's own
PC-connection protocol ("O+ Connect" / Device connect → PC in ColorOS), so the
phone connects **directly to Linux** over Wi-Fi: no OPPO PC app, no cloud, no
account.

**ColorOS 17 compatible** (and still works on ColorOS 16). Built and tested on
an OPPO Find X9 Ultra with Arch / CachyOS and Hyprland.

- Pair by scanning a QR code, then allow the phone on the PC; afterwards the
  phone reconnects by itself.
- Clipboard both ways (password-manager copies are never sent).
- Files and folders both ways: **Send files…**, **Send folder…**, drag and
  drop, or share to the PC from the phone.
- **Phone storage** in the window: browse the phone, double-click to open,
  drag files out to Files, a browser upload, a cloud folder, anywhere.
- The phone's storage as a folder: while the phone is connected it's
  mounted at `~/Phone`, so Nautilus can browse it, open files, rename, move
  and delete them (no copying new files in yet; use **Send files…**). Or from
  a terminal: `olink files ls <folder>`, `olink files get <file>…`,
  `olink files rename|mkdir|cp|mv|rm …`.
- Phone notifications as desktop pop-ups, battery level.
- The phone screen in a window you control with mouse, trackpad and keyboard,
  or just one app while the phone stays free to use.
- Runs in the tray and starts with your login, using ~35 MB in the
  background: the window (a web view) only exists while it's open.

## Screenshots

<p align="center">
  <img src="docs/screenshots/apps.png" width="99%" alt="Apps page: the phone and its battery in the sidebar, its apps in a grid">
</p>
<p align="center">
  <img src="docs/screenshots/pairing.png" width="49%" alt="Pairing page with a QR code and three steps">
  <img src="docs/screenshots/files.png" width="49%" alt="Files page with one file received and one being sent">
  <img src="docs/screenshots/storage.png" width="49%" alt="Phone storage page listing folders and files">
  <img src="docs/screenshots/notifications.png" width="49%" alt="Notifications page">
  <img src="docs/screenshots/settings.png" width="49%" alt="Settings, with the phone picture choices">
  <img src="docs/screenshots/light.png" width="49%" alt="The light theme">
</p>
<p align="center">
  <img src="docs/screenshots/narrow.png" width="30%" alt="Narrow window: the sidebar becomes a rail of icons">
  <img src="docs/screenshots/phones.png" width="66%" alt="Drawings of sixteen OPPO, OnePlus and realme phone backs">
</p>

<sub>All names, files, messages and the QR code in these pictures are made up.
The phones are drawings made for Olink, not the makers' pictures.</sub>

## Install

### Arch / CachyOS

```bash
git clone https://github.com/S4MHAF/Olink && cd Olink/packaging/arch
makepkg -si
```

Uninstall with `sudo pacman -R olink`.

### Fedora, Debian, Ubuntu and others

This fork has no ready-made downloads: you build it on your own computer.
First install what it needs.

Fedora:

```bash
sudo dnf install git gcc gcc-c++ cmake rust cargo webkit2gtk4.1-devel gtk3-devel \
  libsoup3-devel libayatana-appindicator-gtk3-devel dbus-devel \
  gstreamer1-devel gstreamer1-plugins-base-devel gstreamer1-plugins-bad-free-devel \
  gstreamer1-plugins-good gstreamer1-plugins-good-gtk gstreamer1-plugin-libav \
  libnice-gstreamer1 libnotify xdg-desktop-portal fuse3 wl-clipboard xclip
```

Debian 13+ or Ubuntu 24.04+, with a current Rust from [rustup.rs](https://rustup.rs):

```bash
sudo apt install git build-essential cmake pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev \
  libsoup-3.0-dev libayatana-appindicator3-dev libdbus-1-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev libgstreamer-plugins-bad1.0-dev \
  gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-gtk3 gstreamer1.0-libav \
  gstreamer1.0-nice libnotify-bin xdg-desktop-portal fuse3 wl-clipboard xclip
```

Then build Olink and install it for your user:

```bash
git clone https://github.com/S4MHAF/Olink && cd Olink
cargo build --release --locked --features tauri/custom-protocol --manifest-path src-tauri/Cargo.toml
install -Dm755 src-tauri/target/release/olink ~/.local/bin/olink
install -Dm644 packaging/olink.desktop ~/.local/share/applications/olink.desktop
install -Dm644 src-tauri/icons/128x128.png ~/.local/share/icons/hicolor/128x128/apps/olink.png
```

`~/.local/bin` has to be on your `PATH`. To update, run `git pull` in the
folder, then build and install again. To uninstall, quit Olink and delete the
three installed files.

Runtime needs: WebKitGTK 4.1, GTK 3, libayatana-appindicator, GStreamer with
the good/bad plugins, libnice and gst-libav (phone screen), wl-clipboard and
xclip, libnotify, xdg-desktop-portal, fuse3 (`fusermount3`, for `~/Phone`).

Clipboard sharing needs both clipboard tools:

```bash
sudo apt install wl-clipboard xclip      # Debian, Ubuntu, Mint, Pop!_OS
sudo dnf install wl-clipboard xclip      # Fedora
sudo pacman -S wl-clipboard xclip        # Arch, CachyOS, Manjaro
sudo zypper install wl-clipboard xclip   # openSUSE
```

GNOME, and KDE Plasma 6.5+ with most distributions' wl-clipboard, don't let
apps watch the Wayland clipboard, so there Olink notices what you copy through
xclip. If clipboard sharing can't work, Olink says what's missing in a
notification.

### Firewall

The phone connects in to TCP 10150-10152, 46888, 46890 and 46892, and UDP 10150, and the
phone screen uses UDP 46900-46999 ([what each port is for](ARCHITECTURE.md#ports)).
With ufw (the package installs a profile):

```bash
sudo ufw allow Olink
```

## Using it

Open **Olink**, then on the phone go to **Settings → Device connect → PC**
and scan the QR code. Olink asks whether to allow the phone; only allow it if
you just scanned the code.

Closing the window keeps Olink in the tray (the phone stays connected);
**Quit** in the tray menu ends it. Settings (⚙): screen quality, swipe or
scroll for the touchpad, notifications, clipboard sharing, start on login.

## Themes

Olink follows your desktop's light or dark setting. The sun or moon button at
the top of the window, or Settings → Look, keeps one of them. The window is
translucent: a compositor that blurs (Hyprland, KWin) shows the desktop softly
through it.

## Your phone's picture

**Settings → Phone picture → Choose a photo…** puts a real photo of your phone
beside its name. A PNG with a clear background looks best. The photo is copied
to `~/.config/olink` and stays on your computer.

Without a photo, Olink draws the back of the phone from its name, for example
"OPPO Find X9" or "OnePlus 13". If you renamed the phone, or its colour is
different, choose both in the same place. A model without its own drawing gets
a plain one. The makers' product photos are theirs, so they don't come with
Olink.

## Security

The QR code carries no secret, so pairing always needs your OK on the PC.
After that the link uses the phone's own encryption (UKey2 pairing, AES-GCM),
replays are refused, and nothing the phone sends is ever run or shown as
HTML. See the security notes in [PROGRESS.md](PROGRESS.md) for what was
reviewed, what was fixed and the protocol's own limits.

## Development

```bash
npm install
npm run tauri dev                  # run from source
cd src-tauri && cargo test         # unit tests
cargo test -- --ignored live_      # rogue-pairing test against the running app
OPLUS_DEBUG=1 npm run tauri dev    # also log raw protocol dumps
```

`olink net-probe pair` runs the phone server in a terminal (the QR is written
to `$XDG_RUNTIME_DIR/olink/pairing-qr.svg`). UI work: see [UI.md](UI.md).

## Docs

- **[ARCHITECTURE.md](ARCHITECTURE.md)**: how a connection comes up, the code map, the ports.
- **[PROGRESS.md](PROGRESS.md)**: what works, how, and the security review.
- **[SCP.md](SCP.md)** and **[CRYPTO.md](CRYPTO.md)**: pairing, the secure channel and its crypto.
- **[CAST.md](CAST.md)**: the phone screen (ODMF signalling, WebRTC, UIBC input).
- **[PROTOCOL.md](PROTOCOL.md)**: file transfer.
- **[PAIRING.md](PAIRING.md)**: the research log, from the Windows app's logs to the phone's own code.
- **[UI.md](UI.md)**: the window's page, commands and events.

## Licence

MIT, see [LICENSE](LICENSE).

## Legal

Reverse-engineering for interoperability is broadly permitted (EU Software
Directive; UK CDPA s.50B; US DMCA §1201(f)). This is a clean-room re-implementation
from observed behaviour and public standards. Do not redistribute OPPO's binaries,
code, bundled certificate, or trademarks/assets. Olink implements Google's open
UKey2 protocol itself, in Rust; it doesn't include Google's code. Not legal advice.

OPPO, OnePlus, realme, ColorOS and O+ Connect are trademarks of their owners.
Olink is an independent project and isn't affiliated with or endorsed by them.
