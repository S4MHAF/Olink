# O-link Pad (Android)

Clipboard sync between a ColorOS phone (OPPO, OnePlus, realme) and an Android
tablet, over the phone's own "Connect to PC" link. The tablet plays the PC,
exactly as the Linux app does; only the clipboard is offered.

Tested on a Xiaomi Pad 6 (HyperOS 2, Android 14) with an OPPO Find X9:
pairing, reconnecting, and copy/paste both ways.

## How it works

- `core/`: Rust, built with cargo-ndk. It is the desktop app's own
  `src-tauri/src/scp` module (compiled with `cfg(olink_core)`, which leaves
  out files and the screen), plus `conn.rs`, a clipboard-only copy of the
  desktop connection loop, and a small JNI layer.
- `app/`: plain Java, no Gradle and no libraries. A foreground service
  (`connectedDevice`) holds the link; the screen shows the QR and the
  permission checklist.
- Phone → tablet: the core hands the text to the service, which puts it on
  the clipboard.
- Tablet → phone: Android lets only the focused app read the clipboard.
  With `READ_LOGS` the service sees the system's
  `Denying clipboard access to dev.olink.pad` line that every new copy
  causes, then a 1-pixel overlay takes focus for a moment, reads the clip
  and sends it. Clips marked sensitive (password managers) are skipped.
  The notification also has a "Kirim clipboard ke HP" button.

## Build and install

```bash
android/build.sh            # → android/build/olink-pad.apk
android/build.sh install    # also adb install
```

The signing key is kept at `~/.android/olink-pad.keystore`. Keep it:
updates must be signed with the same key.

## Permissions (once, over adb)

```bash
P=dev.olink.pad
adb shell pm grant $P android.permission.READ_LOGS
adb shell pm grant $P android.permission.POST_NOTIFICATIONS
adb shell appops set $P SYSTEM_ALERT_WINDOW allow
adb shell dumpsys deviceidle whitelist +$P
adb shell cmd appops set $P RUN_ANY_IN_BACKGROUND allow
adb shell appops set --uid $P READ_CLIPBOARD allow
adb shell appops set --uid $P WRITE_CLIPBOARD allow
```

HyperOS's own switches (Autostart, battery saver "No restrictions") are set
in the app's list under "Izin dan daya tahan".

## Known limits

- Android 13+ asks "Allow access to all device logs?" once per app start,
  and only while the app is on screen. After the tablet restarts, open
  O-link Pad once and tap "Allow one-time access"; until then, copies made
  on the tablet go to the phone only through the notification button.
- Each read shows HyperOS's "displaying over other apps" notice for a moment.
- The phone keeps one PC connection at a time: while the tablet is
  connected, the Linux app is not, and the other way round.
- Text only; no files or images.
