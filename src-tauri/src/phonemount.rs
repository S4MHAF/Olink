//! `olink mount [folder]`: the phone's storage as a folder, so Nautilus (or
//! any app) can browse it, open files, and rename, move or delete them.
//! Writing file contents isn't supported (open for writing → EROFS).
//!
//! A separate process that talks to the running Olink over its socket
//! (`ipc::cli_request_timeout`): folder listings come from `file.path.list`
//! (`scp::phonefiles`), and a file is fetched whole the first time it's
//! opened (`phone_files_get`, `oshare::pull_files`) into
//! `~/.cache/olink/phone/`, then read from there. Cached copies are keyed by
//! path, size and modification time, so a changed phone file is fetched anew.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use fuser::{FileAttr, FileType, Filesystem, MountOption, ReplyAttr, ReplyData, ReplyDirectory, ReplyEmpty, ReplyEntry, ReplyOpen, Request};
use serde_json::{json, Value};

/// The phone folder shown at the mount's root.
pub const PHONE_ROOT: &str = "/storage/emulated/0";
/// Above this size, the file manager's own peeks don't fetch a file.
const SNIFF_FETCH_LIMIT: u64 = 16 << 20;
const FILE_MANAGERS: &[&str] = &["nautilus", "gio", "gvfsd", "nemo", "thunar", "dolphin", "pcmanfm"];
/// A fetch of this file is under way (e.g. started by dragging it out of
/// Olink's window): then the file manager may wait for it too.
fn fetch_running(path: &str) -> bool {
    let m = FETCHING.lock().unwrap_or_else(|p| p.into_inner());
    m.as_ref().and_then(|m| m.get(path)).is_some_and(|l| l.try_lock().is_err())
}

/// Files being fetched (see `PhoneFs::cached`).
static FETCHING: std::sync::Mutex<Option<HashMap<String, std::sync::Arc<std::sync::Mutex<()>>>>> = std::sync::Mutex::new(None);
/// Process names (`/proc/<pid>/comm`, 15 chars max) that never trigger a download.
const BACKGROUND_READERS: &[&str] = &["gnome-thumbnail", "glycin", "bwrap", "totem-video-thu", "ffmpegthumbnail", "evince-thumbnai", "tracker", "localsearch", "baloo", "gst-discoverer"];
const TTL: Duration = Duration::from_secs(5);
/// How long a folder listing is trusted before asking the phone again.
const LIST_FRESH: Duration = Duration::from_secs(15);

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| ".".into()).join(".cache"));
    base.join("olink").join("phone")
}

/// Whether an Olink mount is up at `mp`.
pub fn is_mounted(mp: &std::path::Path) -> bool {
    let want = mp.to_string_lossy().replace(' ', "\\040");
    std::fs::read_to_string("/proc/self/mounts")
        .map(|m| m.lines().any(|l| {
            let mut f = l.split(' ');
            let (_, at, kind) = (f.next(), f.next(), f.next());
            at == Some(want.as_str()) && kind == Some("fuse.olink")
        }))
        .unwrap_or(false)
}

pub fn default_mountpoint() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| ".".into()).join("Phone")
}

#[derive(Clone)]
struct Node {
    path: String,
    dir: bool,
    size: u64,
    mtime: SystemTime,
}

struct PhoneFs {
    nodes: HashMap<u64, Node>,
    by_path: HashMap<String, u64>,
    /// Folder ino → (children inos, when listed).
    lists: HashMap<u64, (Vec<u64>, Instant)>,
    next_ino: u64,
    /// Folders changed by us recently: the phone's listing can lag a moment.
    changed: HashMap<u64, Instant>,
    uid: u32,
    gid: u32,
}

impl PhoneFs {
    fn new() -> Self {
        let mut fs = PhoneFs {
            nodes: HashMap::new(),
            by_path: HashMap::new(),
            lists: HashMap::new(),
            next_ino: 2,
            changed: HashMap::new(),
            uid: unsafe { libc::getuid() },
            gid: unsafe { libc::getgid() },
        };
        fs.nodes.insert(1, Node { path: PHONE_ROOT.into(), dir: true, size: 0, mtime: SystemTime::now() });
        fs.by_path.insert(PHONE_ROOT.into(), 1);
        fs
    }

    fn attr(&self, ino: u64, n: &Node) -> FileAttr {
        FileAttr {
            ino,
            size: n.size,
            blocks: n.size.div_ceil(512),
            atime: n.mtime,
            mtime: n.mtime,
            ctime: n.mtime,
            crtime: n.mtime,
            kind: if n.dir { FileType::Directory } else { FileType::RegularFile },
            perm: if n.dir { 0o755 } else { 0o644 },
            nlink: if n.dir { 2 } else { 1 },
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 512,
            flags: 0,
        }
    }

    /// The folder's children, asking the phone when the listing is stale.
    fn list(&mut self, ino: u64) -> Result<Vec<u64>, i32> {
        if let Some((kids, at)) = self.lists.get(&ino) {
            if at.elapsed() < LIST_FRESH {
                return Ok(kids.clone());
            }
        }
        let node = self.nodes.get(&ino).cloned().ok_or(libc::ENOENT)?;
        if !node.dir {
            return Err(libc::ENOTDIR);
        }
        let body = json!({"filePath": node.path, "pageNo": 1, "pageSize": 25000, "sortOrder": 0, "needThumbnail": false});
        let v = match crate::ipc::cli_request_timeout("phone_files", json!({"api": "file.path.list", "body": body}), Duration::from_secs(40)) {
            Some(Ok(v)) => v,
            Some(Err(e)) => {
                eprintln!("listing {}: {e}", node.path);
                return Err(libc::EIO);
            }
            None => {
                eprintln!("Olink isn't running");
                return Err(libc::EIO);
            }
        };
        let mut kids = vec![];
        for e in v["result"]["data"]["result"].as_array().into_iter().flatten() {
            // fileName comes without its extension (that's fileFormat); the
            // full name is the last part of filePath.
            let name = match e["filePath"].as_str().and_then(|p| p.rsplit('/').next()) {
                Some(n) if !n.is_empty() => n.to_string(),
                _ => match (e["fileName"].as_str(), e["fileFormat"].as_str()) {
                    (Some(n), Some(f)) if !f.is_empty() && e["fileType"] != "files" => format!("{n}.{f}"),
                    (Some(n), _) => n.to_string(),
                    _ => continue,
                },
            };
            if name.is_empty() || name.contains('/') || name == "." || name == ".." {
                continue;
            }
            let path = format!("{}/{name}", node.path);
            let child = Node {
                path: path.clone(),
                dir: e["fileType"] == "files",
                size: e["fileSize"].as_u64().unwrap_or(0),
                mtime: e["dataModified"].as_u64().map(|ms| UNIX_EPOCH + Duration::from_millis(ms)).unwrap_or(UNIX_EPOCH),
            };
            let cino = match self.by_path.get(&path) {
                Some(&i) => i,
                None => {
                    let i = self.next_ino;
                    self.next_ino += 1;
                    self.by_path.insert(path, i);
                    i
                }
            };
            // A folder's own "size" from the phone isn't a byte count.
            let child = if child.dir { Node { size: 0, ..child } } else { child };
            self.nodes.insert(cino, child);
            kids.push(cino);
        }
        self.lists.insert(ino, (kids.clone(), Instant::now()));
        Ok(kids)
    }

    fn cache_path(n: &Node) -> PathBuf {
        use sha2::Digest;
        let stamp = n.mtime.duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        cache_dir().join(hex::encode(sha2::Sha256::digest(format!("{}\0{}\0{stamp}", n.path, n.size))))
    }

    fn is_cached(n: &Node) -> bool {
        Self::cache_path(n).metadata().map(|m| m.len() == n.size).unwrap_or(false)
    }

    /// Local copy of a phone file, fetching it when there's none yet.
    fn cached(n: &Node) -> Result<PathBuf, i32> {
        let dir = cache_dir();
        let target = Self::cache_path(n);
        // One fetch per file: a second reader waits for the first one's copy.
        let lock = {
            let mut m = FETCHING.lock().unwrap_or_else(|p| p.into_inner());
            m.get_or_insert_with(HashMap::new).entry(n.path.clone()).or_insert_with(|| std::sync::Arc::new(std::sync::Mutex::new(()))).clone()
        };
        let _turn = lock.lock().unwrap_or_else(|p| p.into_inner());
        if Self::is_cached(n) {
            return Ok(target);
        }
        let tmp = dir.join(format!("dl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).map_err(|_| libc::EIO)?;
        let res = crate::ipc::cli_request_timeout("phone_files_get", json!({"paths": [n.path], "dir": tmp}), Duration::from_secs(3600));
        let got = match res {
            Some(Ok(Value::Array(a))) => a.first().and_then(|p| p.as_str()).map(PathBuf::from),
            Some(Err(e)) => {
                eprintln!("fetching {}: {e}", n.path);
                None
            }
            _ => None,
        };
        let out = match got {
            Some(p) if p.starts_with(&tmp) => std::fs::rename(&p, &target).map(|_| target.clone()).map_err(|_| libc::EIO),
            _ => Err(libc::EIO),
        };
        let _ = std::fs::remove_dir_all(&tmp);
        out
    }
}

impl PhoneFs {
    /// The child `name` of folder `parent` (listing it if needed).
    fn child(&mut self, parent: u64, name: &OsStr) -> Result<(u64, Node), i32> {
        let want = name.to_string_lossy().to_string();
        for attempt in 0..6 {
            for ino in self.list(parent)? {
                if let Some(n) = self.nodes.get(&ino) {
                    if n.path.rsplit('/').next() == Some(want.as_str()) {
                        return Ok((ino, n.clone()));
                    }
                }
            }
            // Just changed by us: the phone may not list it yet. Ask again
            // (only then, so probes for missing names stay cheap).
            if !self.changed.get(&parent).is_some_and(|t| t.elapsed() < Duration::from_secs(10)) {
                break;
            }
            self.lists.remove(&parent);
            std::thread::sleep(Duration::from_millis(500 * (attempt + 1)));
        }
        Err(libc::ENOENT)
    }

    fn folder_path(&self, ino: u64) -> Result<String, i32> {
        match self.nodes.get(&ino) {
            Some(n) if n.dir => Ok(n.path.clone()),
            Some(_) => Err(libc::ENOTDIR),
            None => Err(libc::ENOENT),
        }
    }

    /// Ask Olink to change something on the phone, then forget stale listings.
    fn op(&mut self, req: Value, touched: &[u64]) -> Result<(), i32> {
        println!("phone: {}", crate::util::clean(&req.to_string()));
        let r = crate::ipc::cli_request_timeout("phone_files_op", req, Duration::from_secs(150));
        for t in touched {
            self.lists.remove(t);
            self.changed.insert(*t, Instant::now());
        }
        match r {
            Some(Ok(_)) => Ok(()),
            Some(Err(e)) => {
                eprintln!("  refused: {e}");
                Err(libc::EIO)
            }
            None => Err(libc::EIO),
        }
    }

    fn forget(&mut self, ino: u64) {
        if let Some(n) = self.nodes.remove(&ino) {
            self.by_path.remove(&n.path);
        }
        self.lists.remove(&ino);
    }
}

impl Filesystem for PhoneFs {
    fn mkdir(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, _mode: u32, _umask: u32, reply: ReplyEntry) {
        let name_s = name.to_string_lossy().to_string();
        // Nautilus tries a .Trash-<uid> folder before deleting: no trash on the
        // phone (deleting already goes to its "Recently deleted").
        if name_s.starts_with(".Trash") {
            return reply.error(libc::EACCES);
        }
        let dir = match self.folder_path(parent) {
            Ok(d) => d,
            Err(e) => return reply.error(e),
        };
        if let Err(e) = self.op(json!({"op": "mkdir", "path": dir, "name": name_s}), &[parent]) {
            return reply.error(e);
        }
        match self.child(parent, name) {
            Ok((ino, n)) => reply.entry(&TTL, &self.attr(ino, &n), 0),
            Err(e) => reply.error(e),
        }
    }

    fn unlink(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEmpty) {
        match self.child(parent, name) {
            Ok((ino, n)) if !n.dir => match self.op(json!({"op": "delete", "paths": [n.path]}), &[parent]) {
                Ok(()) => {
                    self.forget(ino);
                    reply.ok()
                }
                Err(e) => reply.error(e),
            },
            Ok(_) => reply.error(libc::EISDIR),
            Err(e) => reply.error(e),
        }
    }

    fn rmdir(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEmpty) {
        match self.child(parent, name) {
            Ok((ino, n)) if n.dir => {
                // rmdir means "empty folder" (callers delete the contents first).
                match self.list(ino) {
                    Ok(k) if !k.is_empty() => return reply.error(libc::ENOTEMPTY),
                    Err(e) => return reply.error(e),
                    _ => {}
                }
                match self.op(json!({"op": "delete", "paths": [n.path]}), &[parent]) {
                    Ok(()) => {
                        self.forget(ino);
                        reply.ok()
                    }
                    Err(e) => reply.error(e),
                }
            }
            Ok(_) => reply.error(libc::ENOTDIR),
            Err(e) => reply.error(e),
        }
    }

    fn rename(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, newparent: u64, newname: &OsStr, flags: u32, reply: ReplyEmpty) {
        if flags != 0 {
            return reply.error(libc::EINVAL); // no RENAME_EXCHANGE / NOREPLACE semantics
        }
        let (ino, n) = match self.child(parent, name) {
            Ok(x) => x,
            Err(e) => return reply.error(e),
        };
        let new_name = newname.to_string_lossy().to_string();
        // Overwriting by rename isn't something the phone offers.
        if self.child(newparent, newname).is_ok() {
            return reply.error(libc::EEXIST);
        }
        let dest = match self.folder_path(newparent) {
            Ok(d) => d,
            Err(e) => return reply.error(e),
        };
        let res = if parent == newparent {
            self.op(json!({"op": "rename", "path": n.path, "name": new_name}), &[parent])
        } else {
            if new_name != name.to_string_lossy() {
                return reply.error(libc::EXDEV); // move + rename at once: let the caller copy
            }
            self.op(json!({"op": "move", "paths": [n.path], "dest": dest}), &[parent, newparent])
        };
        match res {
            Ok(()) => {
                // The kernel keeps this inode for the new name: move our record
                // with it (and everything below a moved folder).
                let old = n.path.clone();
                let new = format!("{dest}/{new_name}");
                let moved: Vec<(u64, String)> = self
                    .nodes
                    .iter()
                    .filter(|(_, x)| x.path == old || x.path.starts_with(&format!("{old}/")))
                    .map(|(i, x)| (*i, format!("{new}{}", &x.path[old.len()..])))
                    .collect();
                for (i, p) in moved {
                    if let Some(x) = self.nodes.get_mut(&i) {
                        self.by_path.remove(&x.path);
                        x.path = p.clone();
                        self.by_path.insert(p, i);
                    }
                    self.lists.remove(&i);
                }
                let _ = ino;
                reply.ok()
            }
            Err(e) => reply.error(e),
        }
    }

    fn lookup(&mut self, _req: &Request<'_>, parent: u64, name: &OsStr, reply: ReplyEntry) {
        match self.child(parent, name) {
            Ok((ino, n)) => reply.entry(&TTL, &self.attr(ino, &n), 0),
            Err(e) => reply.error(e),
        }
    }

    fn getattr(&mut self, _req: &Request<'_>, ino: u64, _fh: Option<u64>, reply: ReplyAttr) {
        match self.nodes.get(&ino) {
            Some(n) => reply.attr(&TTL, &self.attr(ino, n)),
            None => reply.error(libc::ENOENT),
        }
    }

    fn readdir(&mut self, _req: &Request<'_>, ino: u64, _fh: u64, offset: i64, mut reply: ReplyDirectory) {
        let kids = match self.list(ino) {
            Ok(k) => k,
            Err(e) => return reply.error(e),
        };
        let mut entries: Vec<(u64, FileType, String)> = vec![(ino, FileType::Directory, ".".into()), (1, FileType::Directory, "..".into())];
        for k in kids {
            if let Some(n) = self.nodes.get(&k) {
                let kind = if n.dir { FileType::Directory } else { FileType::RegularFile };
                entries.push((k, kind, n.path.rsplit('/').next().unwrap_or_default().to_string()));
            }
        }
        for (i, (ino, kind, name)) in entries.into_iter().enumerate().skip(offset.max(0) as usize) {
            if reply.add(ino, (i + 1) as i64, kind, name) {
                break;
            }
        }
        reply.ok()
    }

    fn open(&mut self, _req: &Request<'_>, ino: u64, flags: i32, reply: ReplyOpen) {
        if flags & libc::O_ACCMODE != libc::O_RDONLY {
            return reply.error(libc::EROFS);
        }
        match self.nodes.get(&ino) {
            Some(n) if !n.dir => reply.opened(0, 0),
            Some(_) => reply.error(libc::EISDIR),
            None => reply.error(libc::ENOENT),
        }
    }

    fn read(&mut self, req: &Request<'_>, ino: u64, _fh: u64, offset: i64, size: u32, _flags: i32, _lock: Option<u64>, reply: ReplyData) {
        let Some(n) = self.nodes.get(&ino).cloned() else { return reply.error(libc::ENOENT) };
        // FUSE reports the thread; name the process it belongs to.
        let tgid = std::fs::read_to_string(format!("/proc/{}/status", req.pid()))
            .ok()
            .and_then(|st| st.lines().find_map(|l| l.strip_prefix("Tgid:").map(|v| v.trim().to_string())))
            .unwrap_or_else(|| req.pid().to_string());
        let who = std::fs::read_to_string(format!("/proc/{tgid}/comm")).unwrap_or_default().trim().to_string();
        if !Self::is_cached(&n) {
            // Thumbnailers and indexers would fetch every photo in a folder
            // just by looking at it: only real opens and copies download.
            if BACKGROUND_READERS.iter().any(|b| who.starts_with(b)) {
                return reply.error(libc::EIO);
            }
            // The file manager itself peeks at files to guess their type; a
            // whole big file for that would stall everything. Apps that open
            // the file (double-click) still fetch it.
            if n.size > SNIFF_FETCH_LIMIT && FILE_MANAGERS.iter().any(|b| who.starts_with(b)) && !fetch_running(&n.path) {
                return reply.error(libc::EIO);
            }
            println!("fetching {} ({} bytes) for {who}", n.path, n.size);
        }
        // Off the FUSE thread: a long fetch mustn't freeze listings.
        std::thread::spawn(move || {
            let path = match Self::cached(&n) {
                Ok(p) => p,
                Err(e) => return reply.error(e),
            };
            read_at(&path, offset, size, reply)
        });
    }
}

fn read_at(path: &std::path::Path, offset: i64, size: u32, reply: ReplyData) {
    use std::io::{Read, Seek, SeekFrom};
    {
        let mut buf = vec![0u8; size as usize];
        let res = std::fs::File::open(path).and_then(|mut f| {
            f.seek(SeekFrom::Start(offset.max(0) as u64))?;
            let mut got = 0;
            while got < buf.len() {
                let k = f.read(&mut buf[got..])?;
                if k == 0 {
                    break;
                }
                got += k;
            }
            Ok(got)
        });
        match res {
            Ok(k) => reply.data(&buf[..k]),
            Err(_) => reply.error(libc::EIO),
        }
    }
}

/// The background app's automatic mount: `olink mount` as a child process
/// while the phone's file channel is up (see `scp::phonefiles::register`).
pub struct AutoMount(std::process::Child);

/// The pid of the newest automatic mount. A replaced connection's mount
/// closing late mustn't unmount the folder its successor has mounted.
static CURRENT_AUTO: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn start_auto() -> Option<AutoMount> {
    let mp = default_mountpoint();
    // A mount left behind by a crash answers nothing ("transport endpoint not connected").
    let _ = std::process::Command::new("fusermount3").arg("-u").arg("-z").arg(&mp).stderr(std::process::Stdio::null()).status();
    let exe = crate::util::current_exe().ok()?;
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("mount").arg("--with-parent").stdin(std::process::Stdio::null());
    match cmd.spawn() {
        Ok(c) => {
            println!("  ★ phone storage mounted at {}", mp.display());
            CURRENT_AUTO.store(c.id(), std::sync::atomic::Ordering::SeqCst);
            Some(AutoMount(c))
        }
        Err(e) => {
            println!("  ! couldn't mount the phone's storage: {e}");
            None
        }
    }
}

impl Drop for AutoMount {
    fn drop(&mut self) {
        let current = CURRENT_AUTO.compare_exchange(self.0.id(), 0, std::sync::atomic::Ordering::SeqCst, std::sync::atomic::Ordering::SeqCst).is_ok();
        if current {
            let mp = default_mountpoint();
            let _ = std::process::Command::new("fusermount3").arg("-u").arg("-z").arg(&mp).stderr(std::process::Stdio::null()).status();
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
        println!("  ★ phone storage unmounted");
    }
}

/// Mount and serve until unmounted (`fusermount3 -u <folder>`) or killed.
pub fn run(mountpoint: Option<PathBuf>, with_parent: bool) -> anyhow::Result<()> {
    let mp = mountpoint.unwrap_or_else(default_mountpoint);
    std::fs::create_dir_all(&mp)?;
    std::fs::create_dir_all(cache_dir())?;
    anyhow::ensure!(
        crate::ipc::cli_request("status", Value::Null).is_some(),
        "Olink isn't running: start it first"
    );
    println!("Phone storage ({PHONE_ROOT}) mounted at {} (browse, open, rename, move, delete; no new files yet)", mp.display());
    println!("Unmount with: fusermount3 -u {}", mp.display());
    if with_parent {
        // Started by the app: unmount cleanly when it goes away, even if killed.
        let parent = unsafe { libc::getppid() };
        let mp2 = mp.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(2));
            if unsafe { libc::getppid() } != parent {
                let _ = std::process::Command::new("fusermount3").arg("-u").arg("-z").arg(&mp2).status();
                std::process::exit(0);
            }
        });
    }
    let opts = [MountOption::RW, MountOption::FSName("olink".into()), MountOption::Subtype("olink".into()), MountOption::NoDev, MountOption::NoSuid, MountOption::NoExec];
    fuser::mount2(PhoneFs::new(), &mp, &opts)?;
    Ok(())
}
