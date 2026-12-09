//! The phone connection, clipboard only.
//!
//! The desktop loop (`src-tauri/src/discovery/qr_probe.rs`) with files,
//! screen, notifications and battery taken out. Same order of events:
//!
//! 1. Show the `oconn` QR with this tablet's address.
//! 2. SCP on TCP 10152 (`scp::server`): UKey2 → KSC. A new phone needs the
//!    user's OK on the tablet; only then is its key saved.
//! 3. Data channel on TCP 46888 (`scp::epi`): offer, KSC proof, CapEx.
//! 4. DataBus HELLO + topic sync, then the clipboard handshakes:
//!    phone → tablet `IcdfStatus=Init` → our `Ready` → `copyToClip` to us;
//!    tablet → phone our `Init` → their `Ready` → we call `copyToClip`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::{mpsc, oneshot};

use crate::scp::{self, dbr, epi, icdf, pcclip};
use crate::{emit, log, settings};

pub const ONET_PORT: u16 = 46888;
const MODEL: &str = "B5339A";

/// Build the QR URL exactly as the Windows app does (raw JSON in `param`).
fn qr_url(ip: &str) -> String {
    let bt_mac = "00:00:00:00:00:00";
    let oconn = json!({ "oconn": {
        "bm": bt_mac,
        "dvd": settings::pc_id(),
        "name": settings::pc_name(),
        "model": MODEL,
        "addr": format!("{ip}:{ONET_PORT}"),
        "d_type": 6,
        "ver": 2,
        "acc": "",
        "pm": bt_mac,
        "cp": "win",
        "lang": "en-GB",
    }});
    format!("https://pc-assistant-eu.allawnofs.com/h5/index.html?param={oconn}")
}

/// The QR as rows of '1' (dark) and '0', for the Java side to draw.
fn qr_event(ip: &str) -> Option<serde_json::Value> {
    let code = qrcode::QrCode::new(qr_url(ip).as_bytes()).ok()?;
    let width = code.width();
    let bits: String = code.to_colors().iter().map(|c| if *c == qrcode::Color::Dark { '1' } else { '0' }).collect();
    Some(json!({ "t": "qr", "size": width, "bits": bits, "addr": format!("{ip}:{ONET_PORT}") }))
}

pub static LAST_QR: Mutex<Option<String>> = Mutex::new(None);

fn show_qr(ip: &str) {
    if let Some(ev) = qr_event(ip) {
        *LAST_QR.lock().unwrap_or_else(|p| p.into_inner()) = Some(ev.to_string());
        emit(ev);
    }
}

/// The IPv4 address of the default-route interface.
fn local_ip() -> anyhow::Result<String> {
    let s = std::net::UdpSocket::bind("0.0.0.0:0")?;
    s.connect("192.0.2.1:9")?; // TEST-NET; no packet is sent for UDP connect
    let ip = s.local_addr()?.ip();
    anyhow::ensure!(!ip.is_unspecified(), "no address");
    Ok(ip.to_string())
}

// ---- state shared with the Java side ---------------------------------------

static CONNECTED: AtomicBool = AtomicBool::new(false);
pub static PHONE: Mutex<String> = Mutex::new(String::new());
static OUT_TX: Mutex<Option<mpsc::UnboundedSender<String>>> = Mutex::new(None);

pub fn connected() -> bool {
    CONNECTED.load(Ordering::SeqCst)
}

pub fn status_json() -> String {
    json!({ "t": "status", "connected": connected(), "phone": *PHONE.lock().unwrap_or_else(|p| p.into_inner()) }).to_string()
}

/// Tablet → phone. False when no phone is connected.
pub fn send_clip(text: String) -> bool {
    match OUT_TX.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        Some(tx) => tx.send(text).is_ok(),
        None => false,
    }
}

// ---- "Allow this phone?" ----------------------------------------------------

static NEXT_ASK: AtomicU32 = AtomicU32::new(1);
static PENDING: Mutex<Option<(u32, oneshot::Sender<bool>)>> = Mutex::new(None);
static REFUSED: Mutex<Vec<(IpAddr, Instant)>> = Mutex::new(Vec::new());

pub fn answer_pair(id: u32, allow: bool) {
    let mut p = PENDING.lock().unwrap_or_else(|p| p.into_inner());
    if p.as_ref().is_some_and(|(i, _)| *i == id) {
        if let Some((_, tx)) = p.take() {
            let _ = tx.send(allow);
        }
    }
}

/// Ask the user on the tablet. One request at a time; a refused address
/// waits two minutes before it may ask again; no answer in 60 s is a no.
async fn ask_pairing(name: &str, model: &str, ip: IpAddr) -> bool {
    {
        let mut r = REFUSED.lock().unwrap_or_else(|p| p.into_inner());
        r.retain(|(_, t)| t.elapsed() < Duration::from_secs(120));
        if r.iter().any(|(a, _)| *a == ip) {
            return false;
        }
    }
    let id = NEXT_ASK.fetch_add(1, Ordering::SeqCst);
    let rx = {
        let mut p = PENDING.lock().unwrap_or_else(|p| p.into_inner());
        if p.is_some() || connected() {
            return false;
        }
        let (tx, rx) = oneshot::channel();
        *p = Some((id, tx));
        rx
    };
    emit(json!({ "t": "pair", "id": id, "name": name, "model": model, "ip": ip.to_string() }));
    let allow = matches!(tokio::time::timeout(Duration::from_secs(60), rx).await, Ok(Ok(true)));
    PENDING.lock().unwrap_or_else(|p| p.into_inner()).take();
    emit(json!({ "t": "pair_done", "id": id, "allowed": allow }));
    if !allow {
        REFUSED.lock().unwrap_or_else(|p| p.into_inner()).push((ip, Instant::now()));
    }
    allow
}

// ---- saved pairings ----------------------------------------------------------

fn pairing_dir() -> anyhow::Result<std::path::PathBuf> {
    let c = crate::CONFIG.get().ok_or_else(|| anyhow::anyhow!("not started"))?;
    Ok(c.data_dir.join("pairings"))
}

fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_known_phone(p: &scp::server::Paired) -> bool {
    let id = &p.peer_device_id;
    if !valid_id(id) {
        return false;
    }
    let Ok(dir) = pairing_dir() else { return false };
    let Ok(text) = std::fs::read_to_string(dir.join(format!("pairing-{id}.json"))) else { return false };
    let Ok(saved) = serde_json::from_str::<serde_json::Value>(&text) else { return false };
    saved["peer_device_id"] == id.as_str()
        && saved["peer_name"] == p.peer_sync.device_name.as_str()
        && saved["peer_model"] == p.peer_sync.model_id.as_str()
}

fn save_pairing(p: &scp::server::Paired) -> anyhow::Result<()> {
    use std::io::Write;
    anyhow::ensure!(valid_id(&p.peer_device_id), "peer device id is not hex; not saving");
    let dir = pairing_dir()?;
    std::fs::create_dir_all(&dir)?;
    let rec = json!({
        "peer_device_id": p.peer_device_id,
        "peer_name": p.peer_sync.device_name,
        "peer_model": p.peer_sync.model_id,
        "ksc": hex::encode(&p.ksc),
        "ksc_alias": hex::encode(&p.ksc_alias),
        "paired_at": std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_secs(),
    });
    let tmp = dir.join(format!(".pairing-{}.json.tmp", p.peer_device_id));
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(serde_json::to_string_pretty(&rec)?.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&tmp, dir.join(format!("pairing-{}.json", p.peer_device_id)))?;
    Ok(())
}

fn saved_phone_name(dev: &str) -> String {
    pairing_dir()
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join(format!("pairing-{dev}.json"))).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v["peer_name"].as_str().map(str::to_string))
        .unwrap_or_else(|| "Phone".into())
}

// ---- server ------------------------------------------------------------------

/// Bounds how many connections we serve at once.
struct ConnSlot;
static OPEN_CONNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl ConnSlot {
    fn take() -> Option<Self> {
        if OPEN_CONNS.fetch_add(1, Ordering::SeqCst) >= 64 {
            OPEN_CONNS.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(ConnSlot)
    }
}

impl Drop for ConnSlot {
    fn drop(&mut self) {
        OPEN_CONNS.fetch_sub(1, Ordering::SeqCst);
    }
}

pub async fn run() -> anyhow::Result<()> {
    let ip = loop {
        match local_ip() {
            Ok(ip) => break ip,
            Err(_) => {
                emit(json!({ "t": "net", "up": false }));
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
        }
    };
    show_qr(&ip);

    // A new Wi-Fi means a new address, and the QR carries it.
    tokio::spawn(async move {
        let mut last = ip;
        loop {
            tokio::time::sleep(Duration::from_secs(5)).await;
            let Ok(now) = local_ip() else { continue };
            if now != last {
                log(&format!("address changed {last} → {now}; new QR"));
                show_qr(&now);
                last = now;
            }
        }
    });

    let udp = UdpSocket::bind(("0.0.0.0", ONET_PORT)).await?;
    let scp_listener = TcpListener::bind(("0.0.0.0", scp::SCP_PORT)).await?;
    let me = scp::server::LocalIdentity {
        device_id: settings::pc_id().to_string(),
        device_name: settings::pc_name(),
        model_id: MODEL.into(),
    };
    tokio::spawn(async move {
        loop {
            let Ok((mut s, peer)) = scp_listener.accept().await else { break };
            let Some(slot) = ConnSlot::take() else { continue };
            let me = me.clone();
            tokio::spawn(async move {
                let _slot = slot;
                log(&format!("SCP connection from {peer}"));
                match scp::server::accept(&mut s, &me).await {
                    Ok(p) => {
                        let cipher = Some(scp::ukey2::SessionCipher::new(&p.ukey2));
                        let known = !connected() && is_known_phone(&p);
                        if !known && !ask_pairing(&p.peer_sync.device_name, &p.peer_sync.model_id, peer.ip()).await {
                            log("pairing not allowed");
                            scp::server::observe(&mut s, cipher, None, 25, false).await;
                            return;
                        }
                        // Every handshake brings a new key: keep the latest.
                        if let Err(e) = save_pairing(&p) {
                            log(&format!("could not save key: {e:#}"));
                        }
                        log(&format!("paired with {:?}", p.peer_sync.device_name));
                        scp::server::observe(&mut s, cipher, Some(peer.ip()), 120, true).await;
                    }
                    Err(e) => log(&format!("SCP handshake failed: {e:#}")),
                }
            });
        }
    });

    for port in [ONET_PORT, 10150, 10151] {
        let tcp = TcpListener::bind(("0.0.0.0", port)).await?;
        tokio::spawn(async move {
            loop {
                let Ok((s, peer)) = tcp.accept().await else { break };
                let Some(slot) = ConnSlot::take() else { continue };
                tokio::spawn(async move {
                    let _slot = slot;
                    if port == ONET_PORT {
                        if let Err(e) = data_channel(s, peer.ip()).await {
                            log(&format!("data channel from {peer} ended: {e:#}"));
                        }
                    } else {
                        probe_port(s, port).await;
                    }
                });
            }
        });
    }
    log("listening; scan the QR on the phone");
    emit(json!({ "t": "net", "up": true }));

    let mut buf = vec![0u8; 2048];
    loop {
        // Nothing to answer on UDP; only keep the port ours.
        let _ = udp.recv_from(&mut buf).await?;
    }
}

/// TCP 10150/10151: answer the phone's SDP probe like its own probe server.
async fn probe_port(mut s: tokio::net::TcpStream, port: u16) {
    let mut buf = vec![0u8; 8192];
    loop {
        let Ok(Ok(n)) = tokio::time::timeout(Duration::from_secs(30), s.read(&mut buf)).await else { return };
        if n == 0 {
            return;
        }
        if port == 10150 && buf[..n].starts_with(b"QUERY * HTTP/1.1") {
            let reply = sdp_announce(&String::from_utf8_lossy(&buf[..n]), &local_ip().unwrap_or_default());
            if s.write_all(reply.as_bytes()).await.is_err() {
                return;
            }
        }
    }
}

fn sdp_announce(query: &str, ip: &str) -> String {
    let header = |k: &str| query.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().to_string())).unwrap_or_default();
    let name: String = settings::pc_name().chars().filter(|c| !c.is_control()).collect();
    format!(
        "ANNOUNCE * HTTP/1.1\r\nMAN: \"sdp/1\"\r\nNS: scp.device\r\nDSP: 10151\r\nCSP: 10152\r\nDMS: 0\r\n\
         PDID: {}\r\nAD: {}\r\nDT: 6\r\nDN: {name}\r\nVIRTUAL_IP: {ip}\r\nNSDATA: \r\n\r\n",
        settings::pc_id(),
        header("AD:"),
    )
}

fn enable_keepalive(s: &tokio::net::TcpStream) {
    use std::os::fd::AsRawFd;
    let fd = s.as_raw_fd();
    let set = |level: libc::c_int, opt: libc::c_int, v: libc::c_int| {
        // SAFETY: setsockopt on our own socket with a valid int option.
        unsafe { libc::setsockopt(fd, level, opt, (&v as *const libc::c_int).cast(), std::mem::size_of::<libc::c_int>() as libc::socklen_t) }
    };
    set(libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 60);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 15);
    set(libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 5);
    set(libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, 45_000);
}

/// Reports a lost connection when an authenticated data channel ends.
struct ConnGuard {
    up: bool,
}

impl Drop for ConnGuard {
    fn drop(&mut self) {
        if self.up {
            CONNECTED.store(false, Ordering::SeqCst);
            OUT_TX.lock().unwrap_or_else(|p| p.into_inner()).take();
            emit(serde_json::from_str(&status_json()).unwrap_or_default());
        }
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// The data channel (TCP 46888) for one phone.
async fn data_channel(s: tokio::net::TcpStream, peer: IpAddr) -> anyhow::Result<()> {
    let offer = epi::build_offer(&format!("{}-4c69-6e75-7800-000000000001", settings::pc_id()), &settings::pc_name());
    let mut s = s;
    epi::write_msg(&mut s, &offer).await?;
    enable_keepalive(&s);
    let (mut rd, mut s) = s.into_split();
    let (msg_tx, mut msg_rx) = mpsc::unbounded_channel::<anyhow::Result<Vec<u8>>>();
    tokio::spawn(async move {
        loop {
            let r = epi::read_msg(&mut rd).await;
            let stop = r.is_err();
            if msg_tx.send(r).is_err() || stop {
                break;
            }
        }
    });
    let (clip_tx, mut clip_rx) = mpsc::unbounded_channel::<String>();
    let mut clip_tx = Some(clip_tx);
    let mut guard = ConnGuard { up: false };
    let mut authed = false;
    let mut expected_confirm: Option<[u8; 8]> = None;
    let mut cipher: Option<epi::AppCipher> = None;
    let mut dbr_msg_id: u16 = 0;
    let mut svc: HashMap<u16, icdf::SessionState> = HashMap::new();
    let mut phone_id: [u8; 6] = [0; 6];
    let mut out = OutClip::default();

    loop {
        let deadline = out.deadline;
        tokio::select! {
            r = async {
                if authed { Ok(msg_rx.recv().await) }
                else { tokio::time::timeout(Duration::from_secs(30), msg_rx.recv()).await }
            } => {
                let m = match r {
                    Ok(Some(Ok(m))) => m,
                    Ok(Some(Err(e))) => return Err(e),
                    Ok(None) => return Ok(()),
                    Err(_) => anyhow::bail!("not authenticated within 30 s"),
                };
                if !authed && m.first() == Some(&epi::AUTH_REQUEST) {
                    let r = epi::parse_auth_request(&m)?;
                    phone_id = r.device_id;
                    let (c, confirm) = answer_auth(&mut s, &m).await?;
                    cipher = Some(c);
                    expected_confirm = Some(confirm);
                } else if !authed && m.first() == Some(&epi::AUTH_CONFIRM) {
                    let ok = match (expected_confirm, m.get(3..11)) {
                        (Some(want), Some(got)) => want.iter().zip(got).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0 && m.get(2) == Some(&0),
                        _ => false,
                    };
                    anyhow::ensure!(ok, "AUTH_CONFIRM without a valid key exchange");
                    authed = true;
                    guard.up = true;
                    *PHONE.lock().unwrap_or_else(|p| p.into_inner()) = saved_phone_name(&hex::encode_upper(phone_id));
                    CONNECTED.store(true, Ordering::SeqCst);
                    if let Some(tx) = clip_tx.take() {
                        *OUT_TX.lock().unwrap_or_else(|p| p.into_inner()) = Some(tx);
                    }
                    log(&format!("data channel authenticated ({peer})"));
                    emit(serde_json::from_str(&status_json()).unwrap_or_default());
                    let q = epi::session_frame(epi::CAPEX_SESSION, &epi::capex_sync_query(&[]));
                    epi::write_msg(&mut s, &q).await?;
                } else if authed {
                    let Some((sid, ctrl, _frag, body)) = epi::parse_session_frame(&m) else { continue };
                    if sid == epi::CAPEX_SESSION && body.first() == Some(&1) && body.len() >= 2 {
                        // Only the clipboard: offering files would make the phone list
                        // the tablet in its share sheet for a transfer we don't serve.
                        let agents: Vec<_> = epi::agents_for_query(body).into_iter().filter(|a| a.profile_id == pcclip::PROFILE).collect();
                        let r = epi::session_frame(sid, &epi::capex_response(body[1], epi::OUR_APP_NAME, epi::OUR_APP_NAME, &agents));
                        epi::write_msg(&mut s, &r).await?;
                    }
                    if sid == epi::CAPEX_SESSION && body.first() == Some(&2) {
                        for (_, id, profile, _) in pcclip::parse_capex_response(body) {
                            // The consumer is the one that connected to us; any other is the provider.
                            if profile == pcclip::PROFILE && Some(id) != out.phone_consumer {
                                out.phone_provider = Some(id);
                            }
                        }
                        if out.pending.is_some() && out.deadline.is_none() {
                            if let Some(c) = cipher.as_ref() {
                                out.advance(&mut s, c, &mut svc).await?;
                            }
                        }
                    }
                    if sid == epi::SERVICE_SESSION && body.first() == Some(&1) {
                        if let Ok(req) = epi::parse_service_conn_request(body) {
                            log(&format!("service connection from the phone: {req:?}"));
                            out.phone_consumer = Some(req.local_agent);
                            let r = epi::session_frame(sid, &epi::service_conn_response(&req, 0));
                            epi::write_msg(&mut s, &r).await?;
                        }
                    }
                    if sid == epi::SERVICE_SESSION && body.first() == Some(&5) {
                        if let Some(r) = epi::agent_auth_response(body) {
                            epi::write_msg(&mut s, &epi::session_frame(sid, &r)).await?;
                        }
                    }
                    if sid == epi::SERVICE_SESSION && body.first() == Some(&2) {
                        // The phone's answer to OUR service connection request.
                        let semi = body.iter().position(|&c| c == b';').unwrap_or(body.len().saturating_sub(1));
                        let status = body.get(semi + 1).copied().unwrap_or(0xff);
                        log(&format!("phone answered our service connection: status {status}"));
                        if status == 0 {
                            out.accepted = true;
                            if let Some(c) = cipher.as_ref() {
                                out.advance(&mut s, c, &mut svc).await?;
                            }
                        } else {
                            out.session = None;
                        }
                    }
                    if (32..1024).contains(&sid) && ctrl == 0 {
                        if let Some(c) = cipher.as_ref() {
                            let st = svc.entry(sid).or_insert_with(|| icdf::SessionState::new(c.fresh()));
                            if let Err(e) = service_frame(&mut s, sid, st, body).await {
                                log(&format!("session {sid}: {e:#}"));
                            }
                        }
                    }
                    if sid == dbr::DATABUS_SESSION {
                        if let Some(c) = cipher.as_mut() {
                            match databus(&mut s, c, &mut dbr_msg_id, body).await {
                                Ok(true) if out.pending.is_some() => {
                                    out.deadline = None;
                                    let fresh = c.fresh();
                                    out.advance(&mut s, &fresh, &mut svc).await?;
                                }
                                Ok(_) => {}
                                Err(e) => log(&format!("databus: {e:#}")),
                            }
                        }
                    }
                }
            }
            Some(text) = clip_rx.recv() => {
                log(&format!("tablet clipboard → phone ({} chars)", text.chars().count()));
                out.pending = Some(text);
                out.deadline = Some(tokio::time::Instant::now() + Duration::from_millis(1500));
                if let Some(c) = cipher.as_mut() {
                    let relay = pcclip::clipboard_init_relay(settings::pc_id());
                    let payload = dbr::topic_data("Oplus_HeySynergy_PadConnect_CastMaterial", &relay, now_ms());
                    send_dbr(&mut s, c, &mut dbr_msg_id, phone_id, 82, payload).await?;
                }
            }
            _ = async { tokio::time::sleep_until(deadline.unwrap()).await }, if deadline.is_some() => {
                out.deadline = None;
                if let Some(c) = cipher.as_ref() {
                    out.advance(&mut s, c, &mut svc).await?;
                }
            }
        }
    }
}

/// Answer the data channel's KSC AUTH_REQUEST using the key saved at pairing.
async fn answer_auth(s: &mut (impl tokio::io::AsyncWrite + Unpin), m: &[u8]) -> anyhow::Result<(epi::AppCipher, [u8; 8])> {
    let r = epi::parse_auth_request(m)?;
    let dev = hex::encode_upper(r.device_id);
    let path = pairing_dir()?.join(format!("pairing-{dev}.json"));
    let rec: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).map_err(|e| anyhow::anyhow!("phone {dev} is not paired with this tablet ({e})"))?)?;
    let ksc = hex::decode(rec["ksc"].as_str().unwrap_or_default())?;
    anyhow::ensure!(epi::check_auth_request(&ksc, &r), "phone's MAC does not match our key");
    let qs: [u8; 8] = rand::random();
    let (resp, confirm, _session) = epi::build_auth_response(&ksc, &r, qs, now_ms());
    epi::write_msg(s, &resp).await?;
    Ok((epi::AppCipher::new(&ksc, r.qc, qs), confirm))
}

/// One frame on a service data session: ACK, decrypt, answer `copyToClip`.
async fn service_frame(s: &mut (impl tokio::io::AsyncWrite + Unpin), sid: u16, st: &mut icdf::SessionState, body: &[u8]) -> anyhow::Result<()> {
    anyhow::ensure!(body.len() >= 3, "short service frame");
    let tl_seq = u16::from_be_bytes([body[0], body[1]]);
    anyhow::ensure!(body[2] & 4 != 0, "unencrypted frame; dropped");
    epi::write_msg(s, &icdf::ack_frame(sid, tl_seq)).await?;
    let plain = st.cipher.decrypt(&body[3..])?.1;
    for f in st.feed(&plain) {
        let Some(ev) = icdf::parse_frame(&f) else { continue };
        match ev {
            icdf::Event::Head { stream, method } => {
                log(&format!("session {sid} stream {stream}: {method}"));
                st.methods.insert(stream, method);
            }
            icdf::Event::Data { stream, msg, .. } => {
                let method = st.methods.get(&stream).cloned().unwrap_or_default();
                if method.contains("copyToClip") || method.is_empty() {
                    let (data, _feature, _uris) = icdf::parse_clip_data(&msg);
                    let text = String::from_utf8_lossy(&data).to_string();
                    log(&format!("phone clipboard → tablet ({} chars)", text.chars().count()));
                    emit(json!({ "t": "clip", "text": text }));
                }
            }
            icdf::Event::HalfClose { stream } => {
                // Result { status: 0 } (empty proto3 message), then close OK.
                let d = st.wrap(sid, &icdf::data_frame(stream, icdf::CMD_SERVER_DATA_TO_CLIENT, 0, &[]))?;
                epi::write_msg(s, &d).await?;
                let c = st.wrap(sid, &icdf::frame(stream, icdf::CMD_CLOSE_TO_CLIENT, &[0, 0, 0, 0, 0]))?;
                epi::write_msg(s, &c).await?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// The DataBus message (`dbs_msg_payload`, a JSON string) inside a router payload.
fn databus_message(text: &str) -> Option<serde_json::Value> {
    let outer: serde_json::Value = serde_json::from_str(text).ok()?;
    match &outer["dbs_msg_payload"] {
        serde_json::Value::String(s) => serde_json::from_str(s).ok(),
        _ => None,
    }
}

fn icdf_status(m: &serde_json::Value) -> Option<String> {
    let pair = |p: &serde_json::Value| (p["key"] == "IcdfStatus").then(|| p["value"].as_str().map(str::to_string)).flatten();
    match m {
        serde_json::Value::Array(items) => items.iter().find_map(pair),
        _ => pair(m),
    }
}

/// A DataBus (session 8) message. True when the phone is Ready for our clipboard.
async fn databus(s: &mut (impl tokio::io::AsyncWrite + Unpin), c: &mut epi::AppCipher, next_id: &mut u16, body: &[u8]) -> anyhow::Result<bool> {
    anyhow::ensure!(body.len() > 3, "short databus frame");
    if body[0] & 4 == 0 {
        return Ok(false); // never act on plaintext DataBus frames
    }
    let plain = c.decrypt(&body[3..])?.1;
    let m = dbr::RouterMsg::parse(&plain)?;
    let text = String::from_utf8_lossy(&m.payload).to_string();
    let inner = databus_message(&text);
    let status = inner.as_ref().and_then(icdf_status);
    // What kind of message (never its content: notification text is in here).
    let v: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    log(&format!(
        "DataBus type {} {} {} {}",
        m.msg_type,
        v["dbs_msg_topic"]["dbs_topic_name"].as_str().or(v["dbs_msg_type"].as_str()).unwrap_or(""),
        inner.as_ref().and_then(|d| d["key"].as_str()).unwrap_or(""),
        status.as_deref().unwrap_or("")
    ));
    let me: [u8; 6] = hex::decode(settings::pc_id())?.try_into().map_err(|_| anyhow::anyhow!("bad id"))?;
    if status.as_deref() == Some("Init") {
        let now = now_ms();
        let relay = dbr::clipboard_ready_relay(settings::pc_id());
        let reply = dbr::RouterMsg {
            sender: me,
            seq: now,
            source: me,
            destination: m.source,
            route: vec![m.source],
            payload: dbr::topic_data("Oplus_HeySynergy_PadConnect_CastMaterial", &relay, now),
            ..m.clone()
        };
        write_dbr(s, c, next_id, &reply).await?;
    }
    if m.msg_type == dbr::MSG_HELLO {
        let now = now_ms();
        let reply = dbr::RouterMsg {
            sender: me,
            seq: now,
            source: me,
            destination: m.source,
            msg_type: dbr::MSG_HELLO,
            version: m.version,
            short: m.short,
            route: vec![m.source],
            extra: vec![],
            payload: dbr::hello_payload(settings::pc_id(), &settings::pc_name()),
        };
        write_dbr(s, c, next_id, &reply).await?;
        for ty in [82u8, 42u8] {
            let sync = dbr::RouterMsg { msg_type: ty, seq: now + ty as u64, payload: dbr::topic_sync_payload(settings::pc_id(), now), ..reply.clone() };
            write_dbr(s, c, next_id, &sync).await?;
        }
    }
    Ok(status.as_deref() == Some("Ready"))
}

async fn write_dbr(s: &mut (impl tokio::io::AsyncWrite + Unpin), c: &mut epi::AppCipher, next_id: &mut u16, msg: &dbr::RouterMsg) -> anyhow::Result<()> {
    *next_id = next_id.wrapping_add(1).max(1);
    let mut frame = dbr::databus_header(*next_id).to_vec();
    frame.extend_from_slice(&c.encrypt(&msg.encode())?);
    epi::write_msg(s, &epi::session_frame(dbr::DATABUS_SESSION, &frame)).await
}

async fn send_dbr(s: &mut (impl tokio::io::AsyncWrite + Unpin), c: &mut epi::AppCipher, next_id: &mut u16, phone: [u8; 6], msg_type: u8, payload: Vec<u8>) -> anyhow::Result<()> {
    let me: [u8; 6] = hex::decode(settings::pc_id())?.try_into().map_err(|_| anyhow::anyhow!("bad id"))?;
    let msg = dbr::RouterMsg {
        sender: me,
        seq: now_ms(),
        source: me,
        destination: phone,
        msg_type,
        version: 7,
        short: 0x0100,
        route: vec![phone],
        extra: vec![],
        payload,
    };
    write_dbr(s, c, next_id, &msg).await
}

/// An outgoing (tablet → phone) clipboard transfer.
#[derive(Default)]
struct OutClip {
    pending: Option<String>,
    deadline: Option<tokio::time::Instant>,
    phone_provider: Option<u16>,
    phone_consumer: Option<u16>,
    session: Option<u16>,
    accepted: bool,
    configured: bool,
    stream: u16,
}

impl OutClip {
    /// Move the transfer forward as far as currently possible.
    async fn advance(&mut self, s: &mut (impl tokio::io::AsyncWrite + Unpin), c: &epi::AppCipher, svc: &mut HashMap<u16, icdf::SessionState>) -> anyhow::Result<()> {
        let Some(text) = self.pending.clone() else { return Ok(()) };
        let Some(provider) = self.phone_provider else {
            let q = epi::session_frame(epi::CAPEX_SESSION, &pcclip::capex_query_for(&[pcclip::PROFILE]));
            return epi::write_msg(s, &q).await;
        };
        let Some(sid) = self.session else {
            let a = 700 + (rand::random::<u16>() % 300);
            let sessions = [a, a + 1];
            let req = pcclip::service_conn_request(provider, epi::CLIPBOARD_AGENT_ID, &sessions, &[104, 110]);
            self.session = Some(sessions[0]);
            self.accepted = false;
            self.configured = false;
            svc.insert(sessions[0], icdf::SessionState::new(c.fresh()));
            return epi::write_msg(s, &epi::session_frame(epi::SERVICE_SESSION, &req)).await;
        };
        if !self.accepted {
            return Ok(()); // wait for the phone's type-2 answer
        }
        let st = svc.entry(sid).or_insert_with(|| icdf::SessionState::new(c.fresh()));
        if !self.configured {
            let f = st.wrap(sid, &pcclip::icdf_config())?;
            epi::write_msg(s, &f).await?;
            self.configured = true;
        }
        self.stream = self.stream.wrapping_add(1).max(1);
        let stream = self.stream;
        for frame in [
            pcclip::icdf_head(stream),
            icdf::data_frame(stream, icdf::CMD_DATA_TO_SERVER, 0, &pcclip::clip_data_proto(&text)),
            icdf::frame(stream, icdf::CMD_HALF_CLOSE, &[]),
        ] {
            let f = st.wrap(sid, &frame)?;
            epi::write_msg(s, &f).await?;
        }
        log(&format!("sent clipboard to phone on session {sid}"));
        self.pending = None;
        Ok(())
    }
}
