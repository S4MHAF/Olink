//! Browsing the phone's storage from the PC ("phone files" in O+ Connect).
//!
//! The Windows app's file manager sends JSON requests on the same OPPO Share
//! win channel (`app:oshare.win.agent`) we already use for files:
//!
//! ```json
//! {"api": "file.path.list", "sessionId": "<uuid>",
//!  "header": {"clientVersion": "1.0.0", "apilevel": "1"},
//!  "body": {"filePath": "/storage/emulated/0", "pageNo": 1, "pageSize": 500, "needThumbnail": false}}
//! ```
//!
//! The phone answers on that channel (gzip'd, like its other win messages)
//! with the same `sessionId`: `{"statusCode": 0, "statusDesc": "SUCCESS",
//! "result": {"code": 200, "data": {"result": [...], "total": n}}}`
//! (confirmed 2026-11-23, ColorOS 16, Find X9). An entry is `{fileName,
//! filePath, fileSize, fileType, fileFormat, folderItem, dataModified (ms),
//! lastModifyDate}`; `fileType` "files" = a folder, otherwise a kind such as
//! "pdf", "image", "video", "doc", "apk", "other". `file.root` answers
//! `result.data` = categories `[{id, name, count, pkgName}]` (2049 all files,
//! 2048 recent, 1 photos, 4 videos, 2 audio, 3 documents, 16 APKs, 32
//! archives, 512+ per app such as WhatsApp). Other APIs seen in the Windows
//! app: `file.root`, `file.category.query` (`categoryId`), `file.operate`
//! (rename/delete/move/copy/mkdir), `file.recently.list`, `file.list.search`,
//! `album.list`, `app.permissions`. Status 1001 = the phone's file manager
//! app is missing.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};

/// The connected phone's win channel (set while it's up).
static TX: Mutex<Option<mpsc::UnboundedSender<String>>> = Mutex::new(None);
/// Requests waiting for the phone's answer, by sessionId.
static PENDING: Mutex<Option<HashMap<String, oneshot::Sender<Value>>>> = Mutex::new(None);

/// APIs we let through to the phone (read-only for now).
const ALLOWED: &[&str] = &[
    "file.root",
    "file.path.list",
    "file.category.query",
    "file.recently.list",
    "file.list.search",
    "file.info.search",
    "album.list",
    "album.set",
    "app.permissions",
];

fn set_sender(tx: Option<mpsc::UnboundedSender<String>>) {
    *TX.lock().unwrap_or_else(|p| p.into_inner()) = tx;
}

/// Makes `tx` the phone's win channel until dropped (end of that connection),
/// with the phone's storage mounted at ~/Phone meanwhile.
pub struct Registration(
    mpsc::UnboundedSender<String>,
    // Held only for its Drop, which unmounts ~/Phone.
    #[allow(dead_code)] Option<crate::phonemount::AutoMount>,
);

pub fn register(tx: mpsc::UnboundedSender<String>) -> Registration {
    set_sender(Some(tx.clone()));
    Registration(tx, crate::phonemount::start_auto())
}

impl Drop for Registration {
    fn drop(&mut self) {
        let mut cur = TX.lock().unwrap_or_else(|p| p.into_inner());
        // A newer connection may have registered meanwhile: leave that one alone.
        if cur.as_ref().is_some_and(|c| c.same_channel(&self.0)) {
            *cur = None;
            drop(cur);
            PENDING.lock().unwrap_or_else(|p| p.into_inner()).take();
        }
    }
}

/// The JSON the PC sends for one request.
pub fn request_json(api: &str, session_id: &str, body: &Value) -> String {
    json!({
        "api": api,
        "sessionId": session_id,
        "header": {"clientVersion": "1.0.0", "apilevel": "1"},
        "body": body,
    })
    .to_string()
}

/// Send one read-only request to the connected phone and wait for its answer.
pub async fn request(api: &str, body: Value, timeout: std::time::Duration) -> anyhow::Result<Value> {
    anyhow::ensure!(ALLOWED.contains(&api), "unsupported phone-file request {api:?}");
    anyhow::ensure!(body.is_object() || body.is_null(), "request body must be a JSON object");
    send(api, body, timeout).await
}

async fn send(api: &str, body: Value, timeout: std::time::Duration) -> anyhow::Result<Value> {
    let body = if body.is_null() { json!({}) } else { body };
    let tx = TX
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone()
        .ok_or_else(|| anyhow::anyhow!("no phone connected (or its OPPO Share channel isn't up yet)"))?;
    let sid = uuid::Uuid::new_v4().to_string();
    let (done_tx, done_rx) = oneshot::channel();
    PENDING.lock().unwrap_or_else(|p| p.into_inner()).get_or_insert_with(HashMap::new).insert(sid.clone(), done_tx);
    let forget = || {
        if let Some(m) = PENDING.lock().unwrap_or_else(|p| p.into_inner()).as_mut() {
            m.remove(&sid);
        }
    };
    if tx.send(request_json(api, &sid, &body)).is_err() {
        forget();
        anyhow::bail!("phone connection closed");
    }
    match tokio::time::timeout(timeout, done_rx).await {
        Ok(Ok(v)) => Ok(v),
        Ok(Err(_)) => anyhow::bail!("phone connection closed"),
        Err(_) => {
            forget();
            anyhow::bail!("the phone didn't answer {api} within {}s", timeout.as_secs())
        }
    }
}

/// Send a raw JSON message on the phone's win channel (no answer expected here).
pub fn send_raw(msg: String) -> anyhow::Result<()> {
    let tx = TX.lock().unwrap_or_else(|p| p.into_inner()).clone().ok_or_else(|| anyhow::anyhow!("no phone connected"))?;
    tx.send(msg).map_err(|_| anyhow::anyhow!("phone connection closed"))
}

/// A win-channel message from the phone. True if it answered one of our requests.
pub fn on_message(v: &Value) -> bool {
    let Some(sid) = v["sessionId"].as_str() else { return false };
    let waiter = PENDING.lock().unwrap_or_else(|p| p.into_inner()).as_mut().and_then(|m| m.remove(sid));
    match waiter {
        Some(w) => {
            let _ = w.send(v.clone());
            true
        }
        None => false,
    }
}

/// A change to the phone's files (`file.operate`, shapes from O+ Connect's
/// fileOperationCom: operateType 1 rename, 2 new folder, 3 copy, 4 move,
/// 5 delete with option 2 — the Windows app's normal delete, into the
/// phone's "Recently deleted").
pub enum Op {
    Rename { path: String, new_name: String },
    Mkdir { parent: String, name: String },
    Copy { paths: Vec<String>, dest: String },
    Move { paths: Vec<String>, dest: String },
    Delete { paths: Vec<String> },
}

fn valid_name(n: &str) -> bool {
    !n.is_empty() && n != "." && n != ".." && !n.contains('/') && !n.chars().any(char::is_control) && n.len() <= 255
}

pub async fn operate(op: Op) -> anyhow::Result<Value> {
    let check = |p: &String| -> anyhow::Result<()> {
        anyhow::ensure!(valid_phone_path(p), "not a phone path under /storage: {p:?}");
        Ok(())
    };
    let src = |paths: &[String]| -> Vec<Value> {
        paths.iter().map(|p| json!({"data": p, "displayName": p.rsplit('/').next().unwrap_or_default()})).collect()
    };
    let body = match &op {
        Op::Rename { path, new_name } => {
            check(path)?;
            anyhow::ensure!(valid_name(new_name), "not a valid name: {new_name:?}");
            json!({"operateType": 1, "sourceFileInfo": [{"data": path}], "targetFileInfo": {"displayName": new_name}})
        }
        Op::Mkdir { parent, name } => {
            check(parent)?;
            anyhow::ensure!(valid_name(name), "not a valid name: {name:?}");
            json!({"operateType": 2, "sourceFileInfo": [{"data": parent}], "targetFileInfo": {"displayName": name}})
        }
        Op::Copy { paths, dest } | Op::Move { paths, dest } => {
            anyhow::ensure!(!paths.is_empty(), "nothing to copy or move");
            paths.iter().try_for_each(check)?;
            check(dest)?;
            let (kind, policy) = if matches!(op, Op::Copy { .. }) { (3, 3) } else { (4, 1) };
            json!({"operateType": kind, "sourceFileInfo": src(paths), "targetFileInfo": {"data": dest}, "conflictPolicy": policy})
        }
        Op::Delete { paths } => {
            anyhow::ensure!(!paths.is_empty(), "nothing to delete");
            paths.iter().try_for_each(check)?;
            // Never the storage roots themselves.
            anyhow::ensure!(paths.iter().all(|p| p.trim_end_matches('/').matches('/').count() > 3), "refusing to delete a storage root");
            json!({"operateType": 5, "sourceFileInfo": paths.iter().map(|p| json!({"data": p})).collect::<Vec<_>>(), "option": 2})
        }
    };
    let v = send("file.operate", body, std::time::Duration::from_secs(120)).await?;
    let code = v["result"]["code"].as_i64().unwrap_or(-1);
    anyhow::ensure!(code == 200, "the phone refused it (code {code}): {}", crate::util::clean(&v["result"].to_string().chars().take(300).collect::<String>()));
    Ok(v)
}

/// A phone path we're willing to ask for: absolute, under /storage, no `..`.
pub fn valid_phone_path(p: &str) -> bool {
    p.starts_with("/storage/") && !p.split('/').any(|c| c == ".." || c == ".") && !p.chars().any(char::is_control) && p.len() < 4096
}

/// Copy phone files to `dir` (default ~/Downloads/Olink). Looks each path up
/// in its folder listing first (size, and folders are refused for now).
pub async fn fetch(paths: &[String], dir: Option<std::path::PathBuf>) -> anyhow::Result<Vec<std::path::PathBuf>> {
    anyhow::ensure!(!paths.is_empty(), "no phone paths given");
    let mut files = vec![];
    for p in paths {
        anyhow::ensure!(valid_phone_path(p), "not a phone path under /storage: {p:?}");
        let (parent, name) = p.rsplit_once('/').unwrap_or(("", p));
        let listing = request(
            "file.path.list",
            json!({"filePath": parent, "pageNo": 1, "pageSize": 25000, "sortOrder": 0, "needThumbnail": false}),
            std::time::Duration::from_secs(30),
        )
        .await?;
        let entry = listing["result"]["data"]["result"]
            .as_array()
            .and_then(|a| a.iter().find(|e| e["filePath"] == p.as_str() || e["fileName"] == name))
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("not found on the phone: {p}"))?;
        anyhow::ensure!(entry["fileType"] != "files", "{p} is a folder (folders aren't supported yet)");
        files.push(super::oshare::PullFile { path: p.clone(), size: entry["fileSize"].as_i64().unwrap_or(0) });
    }
    let dir = dir.unwrap_or_else(super::icdf::download_dir);
    // One download at a time: each asks the phone for its own share server
    // (clientstart → serverstart), and those answers aren't told apart.
    static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _turn = ONE_AT_A_TIME.lock().await;
    super::oshare::pull_files(&files, &dir).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_windows_style_request() {
        let s = request_json("file.path.list", "abc", &json!({"filePath": "/storage/emulated/0"}));
        let v: Value = serde_json::from_str(&s).unwrap();
        assert_eq!(v["api"], "file.path.list");
        assert_eq!(v["sessionId"], "abc");
        assert_eq!(v["header"]["apilevel"], "1");
        assert_eq!(v["body"]["filePath"], "/storage/emulated/0");
    }

    #[test]
    fn phone_paths() {
        assert!(valid_phone_path("/storage/emulated/0/Download/a.pdf"));
        assert!(!valid_phone_path("/data/data/x"));
        assert!(!valid_phone_path("/storage/emulated/0/../../data"));
        assert!(!valid_phone_path("relative/a.pdf"));
    }

    #[test]
    fn unknown_session_is_not_consumed() {
        assert!(!on_message(&json!({"sessionId": "nobody-asked"})));
        assert!(!on_message(&json!({"api": "init.connected"})));
    }

    #[tokio::test]
    async fn refuses_writes_and_unknown_apis() {
        let e = request("file.operate", json!({}), std::time::Duration::from_secs(1)).await.unwrap_err();
        assert!(e.to_string().contains("unsupported"));
    }
}
