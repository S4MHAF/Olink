//! Olink for Android tablets: the native core.
//!
//! The tablet plays the PC: the phone scans its QR in Settings → Device
//! connect → PC, and from then on the clipboard goes both ways. The protocol
//! is the desktop app's own `scp` module; `conn` is a clipboard-only version
//! of the desktop connection loop; the Java side (`dev.olink.pad.Native`)
//! owns the Android clipboard, the foreground service and the screen.
//!
//! Java ↔ Rust is a small queue of JSON events (`next_event`) plus a few
//! calls (`start`, `send_clip`, `answer_pair`).

#[path = "../../../src-tauri/src/scp/mod.rs"]
#[allow(dead_code)]
pub mod scp;

mod conn;
mod jni_api;
mod logcat;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, OnceLock};

/// What the shared `scp` code expects at `crate::util`.
pub mod util {
    pub fn debug() -> bool {
        false
    }
}

/// What the shared `scp` code expects at `crate::settings`.
pub mod settings {
    pub struct Settings {
        pub share_clipboard: bool,
    }

    /// Sharing on/off lives on the Java side (it decides what to send and
    /// what to put on the clipboard), so the core always shares.
    pub fn get() -> Settings {
        Settings { share_clipboard: true }
    }

    /// This tablet's id (12 hex digits), chosen once by the app and kept.
    pub fn pc_id() -> &'static str {
        super::CONFIG.get().map(|c| c.pc_id.as_str()).unwrap_or("4F4C4E4B5031")
    }

    /// The name the phone shows for this tablet.
    pub fn pc_name() -> String {
        super::CONFIG.get().map(|c| c.name.clone()).unwrap_or_else(|| "Tablet".into())
    }
}

pub struct Config {
    pub data_dir: PathBuf,
    pub name: String,
    pub pc_id: String,
}

pub static CONFIG: OnceLock<Config> = OnceLock::new();

/// Events for the Java side, as JSON lines.
static EVENTS: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static EVENTS_CV: Condvar = Condvar::new();

pub fn emit(ev: serde_json::Value) {
    let mut q = EVENTS.lock().unwrap_or_else(|p| p.into_inner());
    // Nobody reading (the app is starting or gone): keep the newest only.
    if q.len() > 256 {
        q.pop_front();
    }
    q.push_back(ev.to_string());
    EVENTS_CV.notify_all();
}

pub fn next_event(timeout_ms: u64) -> Option<String> {
    let q = EVENTS.lock().unwrap_or_else(|p| p.into_inner());
    let (mut q, _) = EVENTS_CV
        .wait_timeout_while(q, std::time::Duration::from_millis(timeout_ms), |q| q.is_empty())
        .unwrap_or_else(|p| p.into_inner());
    q.pop_front()
}

/// Log to Android's logcat (tag "olink").
pub fn log(msg: &str) {
    logcat::write(msg);
}
