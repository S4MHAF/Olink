//! File transfers as one live desktop notification each: "Sending to …"
//! with a progress bar (hint `value`, 0-100), updated in place, then
//! "Sent to …" (or "Received from …") when it ends.
//!
//! Updates go through one worker thread: it keeps each transfer's
//! notification id (from `notify-send --print-id`), drops updates that
//! don't change the percentage and sends at most about four a second.

use crate::events::{Event, TransferState};
use std::collections::HashMap;
use std::sync::{mpsc, LazyLock, Mutex};
use std::time::Duration;

struct Update {
    id: String,
    outgoing: bool,
    state: TransferState,
    files: Vec<String>,
    bytes: u64,
    done: u64,
}

static TX: LazyLock<Mutex<mpsc::Sender<Update>>> = LazyLock::new(|| {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new().name("transfer-notify".into()).spawn(move || worker(rx)).ok();
    Mutex::new(tx)
});

/// Show or update the notification for a transfer event.
pub fn on_event(ev: &Event) {
    let Event::Transfer { id, outgoing, state, files, bytes, done } = ev else { return };
    let u = Update { id: id.clone(), outgoing: *outgoing, state: *state, files: files.clone(), bytes: *bytes, done: *done };
    let _ = TX.lock().unwrap_or_else(|p| p.into_inner()).send(u);
}

fn worker(rx: mpsc::Receiver<Update>) {
    // Transfer id → (notification id, last percentage shown).
    let mut shown: HashMap<String, (u32, i32)> = HashMap::new();
    while let Ok(first) = rx.recv() {
        // Whatever queued meanwhile: only the newest update of each transfer.
        let mut latest: Vec<Update> = vec![first];
        while let Ok(u) = rx.try_recv() {
            match latest.iter_mut().find(|l| l.id == u.id) {
                Some(l) => *l = u,
                None => latest.push(u),
            }
        }
        for u in latest {
            show(&mut shown, u);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn show(shown: &mut HashMap<String, (u32, i32)>, u: Update) {
    let running = matches!(u.state, TransferState::Waiting | TransferState::Sending | TransferState::Receiving);
    let pct = percent(u.done, u.bytes);
    let prev = shown.get(&u.id).copied();
    if running && prev.is_some_and(|(_, p)| p == pct as i32) {
        return;
    }
    let (summary, body) = message(&u, &phone());
    // x-sela-transfer: Sela Island draws its transfer bar and badge from it.
    let phase = match (u.state, u.outgoing) {
        (TransferState::Done, _) => "done",
        (TransferState::Failed, _) => "failed",
        (_, true) => "up",
        (_, false) => "down",
    };
    let mut hints = vec!["--hint=string:category:transfer".to_string(), format!("--hint=string:x-sela-transfer:{phase}")];
    if running {
        hints.push(format!("--hint=int:value:{pct}"));
    }
    let new_id = crate::util::notify_replace(prev.map(|(n, _)| n), &hints, &summary, &body);
    if running {
        if let Some(n) = new_id.or(prev.map(|(n, _)| n)) {
            shown.insert(u.id, (n, pct as i32));
        }
    } else {
        shown.remove(&u.id);
    }
}

fn percent(done: u64, bytes: u64) -> u8 {
    if bytes == 0 { 0 } else { (done.saturating_mul(100) / bytes).min(100) as u8 }
}

/// The phone's name for the notification: one short line, or "your phone".
fn phone() -> String {
    let n: String = crate::status::phone_name().chars().filter(|c| !c.is_control()).take(40).collect();
    if n.trim().is_empty() { "your phone".into() } else { n.trim().to_string() }
}

fn message(u: &Update, phone: &str) -> (String, String) {
    let what = match u.files.as_slice() {
        [] => "Files".to_string(),
        [one] => one.clone(),
        many => format!("{} files", many.len()),
    };
    let amount = || {
        if u.bytes > 0 { format!("{what} · {} of {}", size(u.done), size(u.bytes)) } else { what.clone() }
    };
    match (u.state, u.outgoing) {
        (TransferState::Waiting, _) => (format!("Waiting for {phone}"), format!("{what} · accept it on the phone")),
        (TransferState::Sending | TransferState::Receiving, true) => (format!("Sending to {phone}"), amount()),
        (TransferState::Sending | TransferState::Receiving, false) => (format!("Receiving from {phone}"), amount()),
        (TransferState::Done, true) => (format!("Sent to {phone}"), what),
        (TransferState::Done, false) => (format!("Received from {phone}"), format!("{what}, saved in Downloads/Olink")),
        (TransferState::Failed, true) => (format!("Couldn't send to {phone}"), what),
        (TransferState::Failed, false) => (format!("Couldn't receive from {phone}"), what),
    }
}

/// 1.4 MB, 820 KB, 312 B.
fn size(b: u64) -> String {
    const K: f64 = 1024.0;
    let f = b as f64;
    if f >= K * K * K {
        format!("{:.1} GB", f / (K * K * K))
    } else if f >= K * K {
        format!("{:.1} MB", f / (K * K))
    } else if f >= K {
        format!("{:.0} KB", f / K)
    } else {
        format!("{b} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(state: TransferState, outgoing: bool, files: &[&str], bytes: u64, done: u64) -> Update {
        Update { id: "t".into(), outgoing, state, files: files.iter().map(|s| s.to_string()).collect(), bytes, done }
    }

    #[test]
    fn messages() {
        let m = message(&u(TransferState::Sending, true, &["photo.jpg"], 5 * 1024 * 1024, 1024 * 1024 + 400 * 1024), "Find X9");
        assert_eq!(m, ("Sending to Find X9".into(), "photo.jpg · 1.4 MB of 5.0 MB".into()));
        let m = message(&u(TransferState::Done, true, &["a.jpg", "b.jpg"], 10, 10), "Find X9");
        assert_eq!(m, ("Sent to Find X9".into(), "2 files".into()));
        let m = message(&u(TransferState::Done, false, &["a.pdf"], 10, 10), "Find X9");
        assert_eq!(m.0, "Received from Find X9");
    }

    #[test]
    fn percent_and_size() {
        assert_eq!(percent(0, 0), 0);
        assert_eq!(percent(50, 200), 25);
        assert_eq!(percent(300, 200), 100);
        assert_eq!(size(512), "512 B");
        assert_eq!(size(2048), "2 KB");
    }
}
