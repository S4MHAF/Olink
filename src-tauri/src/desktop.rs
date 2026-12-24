//! The background process's presence on the desktop: the tray icon (always
//! there; the phone keeps working without a window) and the window, which
//! is a separate process (`--window`, see `ipc`): started when opened, gone
//! when closed, so the web view's memory is only used while it's on screen.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Wry};

struct TrayMenu {
    status: MenuItem<Wry>,
    open: MenuItem<Wry>,
    send_files: MenuItem<Wry>,
    send_folder: MenuItem<Wry>,
    received: MenuItem<Wry>,
    recent: Submenu<Wry>,
    no_notifs: MenuItem<Wry>,
    quit: MenuItem<Wry>,
}

static TRAY: OnceLock<TrayMenu> = OnceLock::new();
static PHONE_CONNECTED: AtomicBool = AtomicBool::new(false);
/// The window process's pid while it runs (0: none).
static WINDOW_PID: AtomicU32 = AtomicU32::new(0);

/// Whether the window is open (so events reach a page).
pub fn window_open() -> bool {
    crate::ipc::window_connected()
}

/// Open the window: focus it if it's running, else start the window process.
pub fn open_window() {
    if WINDOW_PID.load(Ordering::SeqCst) != 0 {
        crate::ipc::focus_window();
        return;
    }
    let exe = match crate::util::current_exe() {
        Ok(p) => p,
        Err(e) => {
            tracing::error!("can't find this program to open its window: {e}");
            return;
        }
    };
    let _guard = tauri::async_runtime::handle().inner().enter();
    match tokio::process::Command::new(exe).arg("--window").stdin(std::process::Stdio::null()).spawn() {
        Ok(mut child) => {
            WINDOW_PID.store(child.id().unwrap_or(0), Ordering::SeqCst);
            // Collect it as soon as it exits (no zombie), then trim our heap.
            tokio::spawn(async move {
                let _ = child.wait().await;
                WINDOW_PID.store(0, Ordering::SeqCst);
                crate::util::release_memory();
            });
        }
        Err(e) => tracing::error!("can't open the window: {e}"),
    }
}

/// Close the window process (when quitting).
pub fn close_window() {
    let pid = WINDOW_PID.swap(0, Ordering::SeqCst);
    if pid != 0 {
        // SAFETY: signalling our own child process by pid.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
}

/// Quit Olink entirely (tray "Quit Olink" or the window's Quit button):
/// the phone link, the tray and the window all stop.
pub fn quit() {
    match APP.get() {
        Some(app) => app.exit(0),
        None => std::process::exit(0),
    }
}

/// How many phone notifications the tray's "Recent notifications" lists.
const RECENT_MAX: usize = 6;

static RECENT: Mutex<Vec<String>> = Mutex::new(Vec::new());
static APP: OnceLock<AppHandle> = OnceLock::new();

/// Tray icon with the app's menu. On Linux the tray shows the menu on
/// click (AppIndicator has no separate click for the icon itself).
pub fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    use crate::i18n::t;
    let _ = APP.set(app.clone());
    let status = MenuItem::with_id(app, "status", t("tray.disconnected", &[]), false, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", t("tray.open", &[]), true, None::<&str>)?;
    let send_files = MenuItem::with_id(app, "send_files", t("files.send", &[]), true, None::<&str>)?;
    let send_folder = MenuItem::with_id(app, "send_folder", t("files.folder", &[]), true, None::<&str>)?;
    let received = MenuItem::with_id(app, "received", t("tray.received", &[]), true, None::<&str>)?;
    let empty = MenuItem::with_id(app, "notif_none", t("tray.no_notifs", &[]), false, None::<&str>)?;
    let recent = Submenu::with_id_and_items(app, "recent", t("notif.title", &[]), true, &[&empty])?;
    let quit = MenuItem::with_id(app, "quit", t("tray.quit", &[]), true, None::<&str>)?;
    let sep = || PredefinedMenuItem::separator(app);
    let menu = Menu::with_items(
        app,
        &[&status, &sep()?, &open, &sep()?, &send_files, &send_folder, &received, &sep()?, &recent, &sep()?, &quit],
    )?;
    let _ = TRAY.set(TrayMenu { status, open, send_files, send_folder, received, recent, no_notifs: empty, quit });
    TrayIconBuilder::with_id("olink")
        .icon(tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?)
        .tooltip("Olink")
        .menu(&menu)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => open_window(),
            "send_files" => send_from_tray(app.clone(), false),
            "send_folder" => send_from_tray(app.clone(), true),
            "received" => {
                if let Err(e) = crate::commands::open_received_folder() {
                    crate::util::desktop_notify("Olink", &e);
                }
            }
            id if id.starts_with("notif_") => open_window(),
            "quit" => self::quit(),
            _ => {}
        })
        .build(app)?;
    Ok(())
}

/// "Send files…" / "Send folder…" from the tray: the picker, then the phone.
fn send_from_tray(app: AppHandle, folders: bool) {
    if !crate::events::connected() {
        crate::util::desktop_notify("Olink", &crate::i18n::t("error.connect_first", &[]));
        return;
    }
    tauri::async_runtime::spawn(async move {
        let paths = match crate::commands::pick_paths(&app, folders).await {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!("tray picker: {e}");
                return;
            }
        };
        if paths.is_empty() || !crate::commands::confirm_if_big(&app, &paths).await {
            return;
        }
        let n = paths.len();
        match tauri::async_runtime::spawn_blocking(move || crate::scp::pcsend::send_paths(&paths)).await {
            Ok(Ok(_)) => crate::util::desktop_notify(
                "Olink",
                &crate::i18n::t(if n == 1 { "tray.sending_one" } else { "tray.sending_other" }, &[("count", &n.to_string())]),
            ),
            Ok(Err(e)) => crate::util::desktop_notify("Olink", &e.to_string()),
            Err(e) => tracing::warn!("tray send: {e}"),
        }
    });
}

/// Add a phone notification to the tray's "Recent notifications" (newest first).
pub fn note_notification(app_name: &str, title: &str) {
    let mut line = if title.is_empty() { app_name.to_string() } else { format!("{app_name}: {title}") };
    // One short line: menus don't wrap, and phone text can be long.
    line = line.chars().filter(|c| !c.is_control()).collect();
    if line.chars().count() > 60 {
        line = line.chars().take(59).collect::<String>() + "…";
    }
    let lines = {
        let mut recent = RECENT.lock().unwrap_or_else(|p| p.into_inner());
        recent.insert(0, line);
        recent.truncate(RECENT_MAX);
        recent.clone()
    };
    let Some(app) = APP.get() else { return };
    let app2 = app.clone();
    // Menus belong to GTK's main thread.
    let _ = app.run_on_main_thread(move || {
        let Some(menu) = TRAY.get().map(|t| &t.recent) else { return };
        while let Ok(Some(_)) = menu.remove_at(0) {}
        for (i, text) in lines.iter().enumerate() {
            // Labels are plain text; "_" and "&" would be read as mnemonics.
            if let Ok(item) = MenuItem::with_id(&app2, format!("notif_{i}"), text.replace('_', "__").replace('&', "&&"), true, None::<&str>) {
                let _ = menu.append(&item);
            }
        }
    });
}

/// Phone link up or down. Refreshes the status line in the current language.
pub fn set_phone_connected(on: bool) {
    PHONE_CONNECTED.store(on, Ordering::SeqCst);
    refresh_tray();
}

/// Rewrite the tray labels from the active catalog (language change, or status).
pub fn refresh_tray() {
    let Some(tray) = TRAY.get() else { return };
    let status = if PHONE_CONNECTED.load(Ordering::SeqCst) {
        crate::i18n::t("tray.connected", &[])
    } else {
        crate::i18n::t("tray.disconnected", &[])
    };
    let _ = tray.status.set_text(status);
    let _ = tray.open.set_text(crate::i18n::t("tray.open", &[]));
    let _ = tray.send_files.set_text(crate::i18n::t("files.send", &[]));
    let _ = tray.send_folder.set_text(crate::i18n::t("files.folder", &[]));
    let _ = tray.received.set_text(crate::i18n::t("tray.received", &[]));
    let _ = tray.recent.set_text(crate::i18n::t("notif.title", &[]));
    let _ = tray.no_notifs.set_text(crate::i18n::t("tray.no_notifs", &[]));
    let _ = tray.quit.set_text(crate::i18n::t("tray.quit", &[]));
}
