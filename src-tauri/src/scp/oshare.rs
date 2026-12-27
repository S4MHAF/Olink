//! OPPO Share phone → PC file receive.
//!
//! On the `app:oshare.win.agent` channel (gzip'd JSON text) the phone sends:
//! * `init.connected`: its IP, a CA cert and a **client cert + private key**
//!   the PC uses for mutual TLS.
//! * `websocket.request {method: "serverstart", ip, port}`: when the user picks
//!   the PC in the share sheet. The phone runs a TLS WebSocket server; the PC
//!   connects to `wss://ip:port/websocket` (mirror: `clientstart`).
//!
//! On that WebSocket (PROTOCOL.md): `<action|ack>:<id>:<task>?<json>` frames.
//! The phone offers files with `downloadRequest` (or a `/bigmessage` pointer);
//! we ack, `GET /download?taskId=…&fileId=…` each file over the same TLS
//! identity, then report `status` type 1 (success).

use std::sync::{Arc, Mutex};

use futures_util::{SinkExt, StreamExt};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio_tungstenite::tungstenite::Message;

use crate::protocol::messages::{DownloadFileInfo, Envelope, EnvelopeKind, TaskName};

#[derive(Clone, Debug)]
pub struct OshareInfo {
    pub ip: String,
    pub port: u16,
    pub ca_pem: String,
    pub cert_pem: String,
    pub key_pem: String,
}

static INFO: Mutex<Option<OshareInfo>> = Mutex::new(None);
/// A `pull_files` waiting for the phone's `serverstart` (its answer to our `clientstart`).
static PULL_WAIT: Mutex<Option<tokio::sync::oneshot::Sender<(String, u16)>>> = Mutex::new(None);

/// Handle one decoded win-channel message from the phone at `peer` (the
/// address of the authenticated data channel).
pub fn on_win_message(text: &str, peer: std::net::IpAddr) {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return };
    match v["api"].as_str() {
        Some("init.connected") => {
            let r = &v["result"];
            let says = r["ip"].as_str().unwrap_or_default();
            let info = OshareInfo {
                // The share server can't be authenticated (see PhonePinVerifier), so
                // only ever talk to the phone we're connected to, whatever it says.
                // Over USB tethering it names another of its addresses.
                ip: peer.to_string(),
                port: r["port"].as_u64().unwrap_or(0) as u16,
                ca_pem: r["caCert"].as_str().unwrap_or_default().to_string(),
                cert_pem: r["clientCert"].as_str().unwrap_or_default().to_string(),
                key_pem: r["clientPriKey"].as_str().unwrap_or_default().to_string(),
            };
            if says != info.ip {
                println!("  OPPO Share says the phone is at {says:?}; using {peer}, where it's connected from");
            }
            println!("  ★ OPPO Share identity received (phone {}:{}, client cert {} chars)", info.ip, info.port, info.cert_pem.len());
            dump_cert("ca.pem", info.ca_pem.as_bytes());
            dump_cert("client.pem", info.cert_pem.as_bytes());
            *INFO.lock().unwrap() = Some(info);
        }
        Some("websocket.request") if v["body"]["method"] == "serverstart" => {
            let says = v["body"]["ip"].as_str().unwrap_or_default();
            let port = v["body"]["port"].as_u64().unwrap_or(0) as u16;
            let Some(info) = INFO.lock().unwrap().clone() else {
                println!("  ! serverstart before init.connected; can't connect");
                return;
            };
            // The server cert can't be verified (see PhonePinVerifier), so never
            // follow a serverstart to anywhere but the phone's own address.
            let ip = peer.to_string();
            if says != ip {
                println!("  serverstart says {says:?}; using the phone's address {ip}");
            }
            // Our own download (pull_files) asked for this server: hand it over.
            if let Some(w) = PULL_WAIT.lock().unwrap().take() {
                let _ = w.send((ip, port));
                return;
            }
            static ACTIVE: Mutex<Option<(String, u16)>> = Mutex::new(None);
            {
                let mut a = ACTIVE.lock().unwrap();
                if a.as_ref() == Some(&(ip.clone(), port)) {
                    return; // the phone repeats serverstart; one connection is enough
                }
                *a = Some((ip.clone(), port));
            }
            println!("  ★ phone started its share server at {ip}:{port} → connecting");
            tokio::spawn(async move {
                if let Err(e) = receive_session(&info, &ip, port).await {
                    println!("  ! OPPO Share receive: {e:#}");
                }
                *ACTIVE.lock().unwrap() = None;
                if let Some(p) = PINS.lock().unwrap().as_mut() {
                    p.remove(&(ip.clone(), port));
                }
            });
        }
        _ => {}
    }
}

/// Debug aid: with OPLUS_DUMP_CERTS=<dir>, save the certificates we see
/// (public material only; the client private key is never written).
fn dump_cert(name: &str, bytes: &[u8]) {
    if let Some(dir) = std::env::var_os("OPLUS_DUMP_CERTS") {
        let dir = std::path::PathBuf::from(dir);
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join(name), bytes);
    }
}

/// The phone's share server uses a throwaway self-signed `CN=localhost` cert
/// (Netty SelfSignedCertificate, regenerated each time the server starts); the
/// `caCert` from `init.connected` signs only *client* certs. So the phone gives
/// us nothing to verify its server against. What we can do:
/// * connect only to the ip:port it announced over the KSC-authenticated,
///   encrypted win channel (see `on_win_message`);
/// * pin the cert per share server: every connection of one transfer
///   (WebSocket + each download) must present the same cert as the first;
/// * the TLS handshake still proves possession of that cert's key.
#[derive(Debug)]
struct PhonePinVerifier {
    provider: Arc<rustls::crypto::CryptoProvider>,
    pin_key: (String, u16),
}

/// SHA-256 of the first cert seen per phone share server (ip, port).
static PINS: Mutex<Option<std::collections::HashMap<(String, u16), [u8; 32]>>> = Mutex::new(None);

impl PhonePinVerifier {
    fn new(ip: &str, port: u16, provider: Arc<rustls::crypto::CryptoProvider>) -> Self {
        Self { provider, pin_key: (ip.to_string(), port) }
    }
}

impl rustls::client::danger::ServerCertVerifier for PhonePinVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        dump_cert("server-0.der", end_entity.as_ref());
        for (i, c) in intermediates.iter().enumerate() {
            dump_cert(&format!("server-{}.der", i + 1), c.as_ref());
        }
        let fp: [u8; 32] = sha2::Sha256::digest(end_entity.as_ref()).into();
        let mut g = PINS.lock().unwrap();
        let pins = g.get_or_insert_with(Default::default);
        match pins.get(&self.pin_key) {
            Some(p) if *p != fp => {
                println!("  ! phone share server {}:{} changed certificate mid-session; refusing", self.pin_key.0, self.pin_key.1);
                Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
            }
            Some(_) => Ok(rustls::client::danger::ServerCertVerified::assertion()),
            None => {
                pins.insert(self.pin_key.clone(), fp);
                Ok(rustls::client::danger::ServerCertVerified::assertion())
            }
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

fn connector(info: &OshareInfo, ip: &str, port: u16, alpn_http1: bool) -> anyhow::Result<tokio_rustls::TlsConnector> {
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(info.cert_pem.as_bytes()).collect::<Result<_, _>>()?;
    let key = PrivateKeyDer::from_pem_slice(info.key_pem.as_bytes())?;
    let verifier = PhonePinVerifier::new(ip, port, provider.clone());
    let mut cfg = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_client_auth_cert(certs, key)?;
    if alpn_http1 {
        cfg.alpn_protocols = vec![b"http/1.1".to_vec()];
    }
    Ok(tokio_rustls::TlsConnector::from(Arc::new(cfg)))
}

async fn tls(info: &OshareInfo, ip: &str, port: u16) -> anyhow::Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>> {
    let tcp = tokio::net::TcpStream::connect((ip, port)).await?;
    let name = ServerName::try_from("localhost")?.to_owned();
    Ok(connector(info, ip, port, false)?.connect(name, tcp).await?)
}

async fn receive_session(info: &OshareInfo, ip: &str, port: u16) -> anyhow::Result<()> {
    let stream = tls(info, ip, port).await?;
    let url = format!("wss://{ip}:{port}/websocket");
    let (mut ws, resp) = tokio_tungstenite::client_async(url.as_str(), stream).await?;
    println!("  ★ OPPO Share WebSocket connected ({})", resp.status());
    let version = Envelope::new(EnvelopeKind::Action, 0, TaskName::VersionNegotiation, json!({"version": 2, "protocolVersion": 4}));
    ws.send(Message::Text(version.encode().into())).await?;
    println!("  → ws {}", version.encode());

    while let Some(msg) = ws.next().await {
        let msg = msg?;
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Binary(b) => String::from_utf8_lossy(&b).to_string(),
            Message::Ping(p) => {
                ws.send(Message::Pong(p)).await?;
                continue;
            }
            Message::Close(c) => {
                println!("  ← ws close {c:?}");
                break;
            }
            _ => continue,
        };
        if crate::util::debug() {
            println!("  ← ws {}", text.chars().take(1500).collect::<String>());
        }
        let Ok(env) = Envelope::parse(&text) else { continue };
        match (env.kind, env.task) {
            (EnvelopeKind::Action, TaskName::VersionNegotiation) => {
                let ack = Envelope::new(EnvelopeKind::Ack, env.id, TaskName::VersionNegotiation, json!({"version": 2, "protocolVersion": 4}));
                ws.send(Message::Text(ack.encode().into())).await?;
                println!("  → ws {}", ack.encode());
            }
            (EnvelopeKind::Action, TaskName::DownloadRequest) | (EnvelopeKind::Action, TaskName::SendRequest) => {
                let task_id = env.body["taskId"].as_str().unwrap_or_default().to_string();
                let ack = Envelope::new(EnvelopeKind::Ack, env.id, env.task, json!({"taskId": task_id}));
                ws.send(Message::Text(ack.encode().into())).await?;
                println!("  → ws {}", ack.encode());
                let offer: DownloadFileInfo = if env.body["isMessageSend"] == "true" {
                    let mid = env.body["messageId"].as_str().unwrap_or_default();
                    let path = format!("/bigmessage?taskId={task_id}&messageId={mid}");
                    let body = https_get_bytes(info, ip, port, &path).await?;
                    serde_json::from_slice(&body)?
                } else {
                    serde_json::from_value(env.body.clone())?
                };
                println!("  ★ OFFER task {} from {:?}: {} file(s), {} bytes", offer.task_id, offer.sender_name, offer.files.len(), offer.total_size);
                let dir = super::icdf::download_dir();
                tokio::fs::create_dir_all(&dir).await?;
                let mut ok = true;
                let mut saved_names: Vec<String> = vec![];
                let mut got: u64 = 0;
                let offered: Vec<String> = offer.files.iter().filter(|f| !f.is_folder).map(|f| f.name.clone()).collect();
                let transfer = |state, files: Vec<String>, done| crate::events::Event::Transfer {
                    id: format!("in-{}", offer.task_id),
                    outgoing: false,
                    state,
                    files,
                    bytes: offer.total_size.max(0) as u64,
                    done,
                };
                crate::events::emit(transfer(crate::events::TransferState::Receiving, offered.clone(), 0));
                for f in &offer.files {
                    if f.is_folder {
                        continue;
                    }
                    let path = format!("/download?taskId={}&fileId={}", offer.task_id, urlencoding::encode(&f.file_id));
                    // taskId comes from the phone: never let it shape the path.
                    let safe_id: String = offer.task_id.chars().filter(|c| c.is_ascii_alphanumeric()).take(64).collect();
                    let part = dir.join(format!(".{safe_id}.part"));
                    let res = async {
                        let (n, is_zip) = https_get_to_file(info, ip, port, &path, &part).await?;
                        if is_zip {
                            let saved = extract_zip(&part, &dir)?;
                            let _ = std::fs::remove_file(&part);
                            anyhow::Ok(saved)
                        } else {
                            let target = super::icdf::target_path(&dir, &f.name);
                            std::fs::rename(&part, &target)?;
                            anyhow::Ok(vec![(target, n)])
                        }
                    }
                    .await;
                    match res {
                        Ok(saved) => {
                            for (p, n) in saved {
                                println!("  ★ FILE saved: {} ({n} bytes)", p.display());
                                got += n;
                                saved_names.push(p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                            }
                            crate::events::emit(transfer(crate::events::TransferState::Receiving, offered.clone(), got));
                        }
                        Err(e) => {
                            ok = false;
                            println!("  ! download {} failed: {e:#}", f.name);
                        }
                    }
                }
                let status = Envelope::new(
                    EnvelopeKind::Action,
                    0,
                    TaskName::Status,
                    json!({"taskId": offer.task_id, "type": if ok { 1 } else { 2 }}),
                );
                // The desktop notification ("Received from …") comes from
                // this Done event, replacing the transfer's progress one.
                let (state, files) = if ok { (crate::events::TransferState::Done, saved_names) } else { (crate::events::TransferState::Failed, offered) };
                crate::events::emit(transfer(state, files, got));
                ws.send(Message::Text(status.encode().into())).await?;
                println!("  → ws {}", status.encode());
            }
            _ => {}
        }
    }
    Ok(())
}

/// One phone file to fetch (see `pull_files`).
#[derive(Clone, Debug)]
pub struct PullFile {
    /// Absolute path on the phone, e.g. `/storage/emulated/0/Download/a.pdf`.
    pub path: String,
    pub size: i64,
}

/// Fetch files from the phone's storage (O+ Connect's file-manager download,
/// `OShareTransferSDK` `queueDownload`): connect to the phone's OPPO Share
/// server from `init.connected` as its WebSocket client, negotiate the
/// version, send `downloadRequest {files: [{fileId, url: <phone path>, name,
/// size, isfolder}], senderId, senderName, taskId}`; the phone acks
/// (inline or via `/bigmessage`), then each file comes from
/// `GET /download?taskId&fileId` and we report `status` type 1.
pub async fn pull_files(files: &[PullFile], dir: &std::path::Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    anyhow::ensure!(!files.is_empty(), "no files to fetch");
    let info = INFO.lock().unwrap().clone().ok_or_else(|| anyhow::anyhow!("the phone hasn't sent its OPPO Share identity yet (reconnect it)"))?;
    // Ask the phone to start its share server for us ("clientstart"); it
    // answers with websocket.request {method: serverstart, ip, port}.
    let (wait_tx, wait_rx) = tokio::sync::oneshot::channel();
    *PULL_WAIT.lock().unwrap() = Some(wait_tx);
    let clientstart = json!({
        "api": "websocket.request",
        "sessionId": format!("{}", rand::random::<u32>()),
        "header": {"clientVersion": "1.0.0", "apilevel": "1"},
        "body": {"method": "clientstart"}
    })
    .to_string();
    super::phonefiles::send_raw(clientstart)?;
    let (ip, port) = match tokio::time::timeout(std::time::Duration::from_secs(15), wait_rx).await {
        Ok(Ok(ep)) => ep,
        _ => {
            PULL_WAIT.lock().unwrap().take();
            anyhow::bail!("the phone didn't start its OPPO Share server for the download");
        }
    };
    println!("  ★ phone share server for our download at {ip}:{port}");
    let stream = tls(&info, &ip, port).await?;
    let url = format!("wss://{ip}:{port}/websocket");
    let (mut ws, _) = tokio_tungstenite::client_async(url.as_str(), stream).await?;

    let task_id = uuid::Uuid::new_v4().to_string();
    let wanted: Vec<(String, &PullFile)> = files.iter().map(|f| (uuid::Uuid::new_v4().to_string(), f)).collect();
    let request = json!({
        "files": wanted.iter().map(|(id, f)| json!({
            "fileId": id,
            "url": f.path,
            "filePath": f.path,
            "name": f.path.rsplit('/').next().unwrap_or_default(),
            "size": f.size,
            "isfolder": false,
        })).collect::<Vec<_>>(),
        "senderId": format!("{}i1Tx", crate::settings::pc_id()),
        "senderName": crate::settings::pc_name(),
        "taskId": task_id,
    });
    let mut sent = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
    let ack = loop {
        // The phone opens with its own versionNegotiation (like the Windows
        // client, we wait for it); if it stays quiet, send the request anyway.
        let wait = if sent { deadline } else { (tokio::time::Instant::now() + std::time::Duration::from_secs(5)).min(deadline) };
        let msg = match tokio::time::timeout_at(wait, ws.next()).await {
            Ok(m) => m.ok_or_else(|| anyhow::anyhow!("the phone closed the connection"))??,
            Err(_) if !sent => {
                let req = Envelope::new(EnvelopeKind::Action, 2, TaskName::DownloadRequest, request.clone());
                ws.send(Message::Text(req.encode().into())).await?;
                println!("  → ws downloadRequest task {task_id}: {} file(s) (phone sent no version)", wanted.len());
                sent = true;
                continue;
            }
            Err(_) => anyhow::bail!("the phone didn't answer the download request"),
        };
        let text = match msg {
            Message::Text(t) => t.to_string(),
            Message::Binary(b) => String::from_utf8_lossy(&b).to_string(),
            Message::Ping(p) => {
                ws.send(Message::Pong(p)).await?;
                continue;
            }
            Message::Close(c) => anyhow::bail!("the phone closed the connection ({c:?})"),
            _ => continue,
        };
        if crate::util::debug() {
            println!("  ← ws {}", crate::util::clean(&text.chars().take(1500).collect::<String>()));
        }
        let Ok(env) = Envelope::parse(&text) else { continue };
        match (env.kind, env.task) {
            (EnvelopeKind::Action, TaskName::VersionNegotiation) => {
                let ack = Envelope::new(EnvelopeKind::Ack, env.id, TaskName::VersionNegotiation, json!({"version": 2, "protocolVersion": 4}));
                ws.send(Message::Text(ack.encode().into())).await?;
            }
            (EnvelopeKind::Ack, TaskName::DownloadRequest) => break env.body,
            (EnvelopeKind::Action, TaskName::Status) => {
                anyhow::bail!("the phone refused the download: {}", crate::util::clean(&env.body.to_string()));
            }
            _ => continue,
        }
        if !sent {
            // After the phone's version (id 2, as in WebSocketClient.sendDownloadRequest).
            let req = Envelope::new(EnvelopeKind::Action, 2, TaskName::DownloadRequest, request.clone());
            ws.send(Message::Text(req.encode().into())).await?;
            println!("  → ws downloadRequest task {task_id}: {} file(s)", wanted.len());
            sent = true;
        }
    };

    // The ack carries the phone's own offer (its taskId and fileIds), inline
    // or behind /bigmessage; the Windows client downloads with those
    // (WebSocketClientHandler.StartSaveFiles → FileTransfer.downloadAllFile).
    let ack = if ack["isMessageSend"] == "true" {
        let tid = ack["taskId"].as_str().unwrap_or_default();
        let mid = ack["messageId"].as_str().unwrap_or_default();
        let path = format!("/bigmessage?taskId={}&messageId={}", urlencoding::encode(tid), urlencoding::encode(mid));
        serde_json::from_slice::<Value>(&https_get_bytes(&info, &ip, port, &path).await?)?
    } else {
        ack
    };
    // Paths of files the user asked for, not secrets: logged to see the phone's view.
    println!("  ★ phone download offer: {}", crate::util::clean(&ack.to_string().chars().take(1500).collect::<String>()));
    let offer: DownloadFileInfo = serde_json::from_value(ack.clone()).map_err(|e| anyhow::anyhow!("unexpected download ack from the phone: {e}"))?;
    println!("  ★ phone accepted the download: task {} with {} file(s)", crate::util::clean(&offer.task_id), offer.files.len());
    let task_id = if offer.task_id.is_empty() { task_id } else { offer.task_id.clone() };
    let phone_ids: Vec<(String, PullFile)> = if offer.files.is_empty() {
        wanted.iter().map(|(id, f)| (id.clone(), (*f).clone())).collect()
    } else {
        offer
            .files
            .iter()
            .filter(|f| !f.is_folder)
            .map(|f| (f.file_id.clone(), PullFile { path: if f.name.is_empty() { "phone-file".into() } else { f.name.clone() }, size: f.size }))
            .collect()
    };

    tokio::fs::create_dir_all(dir).await?;
    let mut saved: Vec<std::path::PathBuf> = vec![];
    let mut ok = true;
    for (id, f) in &phone_ids {
        let path = format!("/download?taskId={}&fileId={}", urlencoding::encode(&task_id), urlencoding::encode(id));
        let part = dir.join(format!(".{}.part", id.replace('-', "")));
        let res = async {
            let (n, is_zip) = https_get_to_file(&info, &ip, port, &path, &part).await?;
            if is_zip {
                match extract_zip(&part, dir) {
                    Ok(out) => {
                        let _ = std::fs::remove_file(&part);
                        anyhow::Ok(out)
                    }
                    Err(_) if !std::fs::read(&part).map(|b| b.starts_with(b"PK")).unwrap_or(true) => {
                        // Not a zip at all: the file itself (nd_zip: false, no header back).
                        let target = super::icdf::target_path(dir, &f.path);
                        std::fs::rename(&part, &target)?;
                        anyhow::Ok(vec![(target, n)])
                    }
                    Err(e) => {
                        // Keep what the phone sent so the format can be looked at.
                        let keep = dir.join(".olink-last-download.bin");
                        let _ = std::fs::rename(&part, &keep);
                        let head: Vec<u8> = std::fs::read(&keep).unwrap_or_default().into_iter().take(64).collect();
                        println!("  ! phone zip not understood ({e:#}); {n} bytes kept in {}; first bytes {}", keep.display(), hex::encode(&head));
                        Err(e)
                    }
                }
            } else {
                let target = super::icdf::target_path(dir, &f.path);
                std::fs::rename(&part, &target)?;
                anyhow::Ok(vec![(target, n)])
            }
        }
        .await;
        match res {
            Ok(out) => {
                for (p, n) in out {
                    println!("  ★ phone file saved: {} ({n} bytes)", p.display());
                    saved.push(p);
                }
            }
            Err(e) => {
                ok = false;
                let _ = std::fs::remove_file(&part);
                println!("  ! fetching a phone file failed: {e:#}");
            }
        }
    }
    let status = Envelope::new(EnvelopeKind::Action, 0, TaskName::Status, json!({"taskId": task_id, "type": if ok { 1 } else { 2 }}));
    let _ = ws.send(Message::Text(status.encode().into())).await;
    let _ = ws.close(None).await;
    anyhow::ensure!(!saved.is_empty(), "no file came back from the phone");
    Ok(saved)
}

/// Minimal HTTP/1.1 GET over the mutual-TLS identity. Returns (status, headers, reader).
async fn https_request(
    info: &OshareInfo,
    ip: &str,
    port: u16,
    path: &str,
) -> anyhow::Result<(u16, Vec<(String, String)>, BufReader<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>)> {
    let tcp = tokio::net::TcpStream::connect((ip, port)).await?;
    let name = ServerName::try_from("localhost")?.to_owned();
    let mut s = connector(info, ip, port, true)?.connect(name, tcp).await?;
    // The Windows client (HttpDownloadManager) sends these on /download; the
    // phone's file-manager download drops the connection without nd_zip.
    let extra = if path.starts_with("/download") {
        "nd_zip: false\r\nUser-Agent: Mozilla/4.0 (compatible; MSIE 6.0; Windows NT 5.2; SV1; .NET CLR 1.1.4322; .NET CLR 2.0.50727)\r\n"
    } else {
        ""
    };
    let req = format!("GET {path} HTTP/1.1\r\nHost: {ip}:{port}\r\nConnection: close\r\nAccept: */*\r\n{extra}\r\n");
    s.write_all(req.as_bytes()).await?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    read_line_limited(&mut r, &mut line).await?;
    let status: u16 = line.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let mut headers = vec![];
    loop {
        line.clear();
        if read_line_limited(&mut r, &mut line).await? == 0 || line == "\r\n" {
            break;
        }
        anyhow::ensure!(headers.len() < 100, "too many response headers");
        if let Some((k, v)) = line.trim_end().split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    println!("     GET {path} → {status} {:?}", headers.iter().filter(|(k, _)| matches!(k.as_str(), "content-length" | "transfer-encoding" | "content-type" | "nd_zip" | "oshare-transfer-type")).collect::<Vec<_>>());
    anyhow::ensure!(status == 200, "HTTP {status} for {path}");
    Ok((status, headers, r))
}

/// Largest single chunk we will buffer (a hostile length would otherwise OOM us).
const MAX_CHUNK: usize = 16 << 20;
/// Largest response we keep in memory (the `/bigmessage` offer JSON).
const MAX_IN_MEMORY: u64 = 16 << 20;

/// One header/chunk-size line, at most 8 KB (an endless line would OOM us).
async fn read_line_limited<R: tokio::io::AsyncBufRead + Unpin>(r: &mut R, line: &mut String) -> anyhow::Result<usize> {
    let n = (&mut *r).take(8192).read_line(line).await?;
    anyhow::ensure!(n < 8192 || line.ends_with('\n'), "response line too long");
    Ok(n)
}

/// Copy a response body to `w` (at most `max` bytes, if given).
async fn copy_body<R: tokio::io::AsyncBufRead + Unpin, W: tokio::io::AsyncWrite + Unpin>(
    r: &mut R,
    headers: &[(String, String)],
    w: &mut W,
    max: Option<u64>,
) -> anyhow::Result<u64> {
    let max = max.unwrap_or(u64::MAX);
    let h = |k: &str| headers.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
    let mut total = 0u64;
    if h("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
        let mut line = String::new();
        loop {
            line.clear();
            read_line_limited(r, &mut line).await?;
            let n = usize::from_str_radix(line.trim().split(';').next().unwrap_or("0"), 16)?;
            if n == 0 {
                break;
            }
            anyhow::ensure!(n <= MAX_CHUNK, "chunk of {n} bytes exceeds limit");
            anyhow::ensure!(total + n as u64 <= max, "response larger than {max} bytes");
            let mut buf = vec![0u8; n];
            r.read_exact(&mut buf).await?;
            w.write_all(&buf).await?;
            total += n as u64;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf).await?;
        }
    } else if let Some(len) = h("content-length").and_then(|v| v.parse::<u64>().ok()) {
        anyhow::ensure!(len <= max, "response of {len} bytes is larger than {max}");
        let mut limited = r.take(len);
        total = tokio::io::copy(&mut limited, w).await?;
        anyhow::ensure!(total == len, "short body: {total}/{len}");
    } else {
        let mut limited = r.take(max.saturating_add(1));
        total = tokio::io::copy(&mut limited, w).await?;
        anyhow::ensure!(total <= max, "response larger than {max} bytes");
    }
    w.flush().await?;
    Ok(total)
}

async fn https_get_bytes(info: &OshareInfo, ip: &str, port: u16, path: &str) -> anyhow::Result<Vec<u8>> {
    let (_, headers, mut r) = https_request(info, ip, port, path).await?;
    let mut out = vec![];
    copy_body(&mut r, &headers, &mut out, Some(MAX_IN_MEMORY)).await?;
    Ok(out)
}

/// Returns (bytes, served-as-zip). The phone serves /download as a zip archive.
async fn https_get_to_file(info: &OshareInfo, ip: &str, port: u16, path: &str, target: &std::path::Path) -> anyhow::Result<(u64, bool)> {
    let (_, headers, mut r) = https_request(info, ip, port, path).await?;
    // As the Windows client (HttpDownloadManager.chooseNeedZip): an `nd_zip`
    // header other than "true" means the body is the file itself (the phone
    // still says application/zip); folder streams aren't handled yet.
    anyhow::ensure!(
        !headers.iter().any(|(k, v)| k == "oshare-transfer-type" && v.eq_ignore_ascii_case("folder-stream")),
        "the phone sent a folder stream (folders aren't supported yet)"
    );
    let raw = headers.iter().any(|(k, v)| k == "nd_zip" && !v.eq_ignore_ascii_case("true"));
    let is_zip = !raw && headers.iter().any(|(k, v)| k == "content-type" && v.contains("zip"));
    let _ = tokio::fs::remove_file(target).await; // stale .part (or a planted symlink)
    let mut f = tokio::fs::OpenOptions::new().write(true).create_new(true).open(target).await?;
    let n = copy_body(&mut r, &headers, &mut f, None).await?;
    Ok((n, is_zip))
}

/// Unpack the phone's download zip: local-file entries, stored (0) or deflated
/// (8), sizes in the local header (no data descriptors seen). The extra field
/// carries JSON like {"fileId":"…"}, which strict zip readers reject, so we
/// parse the local headers ourselves. Returns the saved files.
pub fn extract_zip(zip: &std::path::Path, dir: &std::path::Path) -> anyhow::Result<Vec<(std::path::PathBuf, u64)>> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut f = std::fs::File::open(zip)?;
    let mut out = vec![];
    loop {
        let mut h = [0u8; 30];
        if f.read_exact(&mut h).is_err() || &h[..4] != b"PK\x03\x04" {
            if out.is_empty() {
                // Not a plain run of local entries from the start: try the central directory.
                drop(f);
                return extract_zip_central(zip, dir);
            }
            break;
        }
        let u16le = |o: usize| u16::from_le_bytes([h[o], h[o + 1]]) as u64;
        let u32le = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]) as u64;
        let (flags, method, csize, usize_, nl, el) = (u16le(6), u16le(8), u32le(18), u32le(22), u16le(26), u16le(28));
        if flags & 8 != 0 {
            // Sizes follow the data (streamed zip): read them from the central directory.
            drop(f);
            return extract_zip_central(zip, dir);
        }
        let mut name = vec![0u8; nl as usize];
        f.read_exact(&mut name)?;
        f.seek(SeekFrom::Current(el as i64))?;
        let name = String::from_utf8_lossy(&name).to_string();
        let data_start = f.stream_position()?;
        if name.ends_with('/') {
            f.seek(SeekFrom::Start(data_start + csize))?;
            continue;
        }
        let target = super::icdf::target_path(dir, &name);
        let mut w = std::fs::OpenOptions::new().write(true).create_new(true).open(&target)?;
        let limited = (&mut f).take(csize);
        let n = match method {
            0 => std::io::copy(&mut { limited }, &mut w)?,
            // Cap output at the declared size (+1 to detect overrun): no zip bombs.
            8 => std::io::copy(&mut flate2::read::DeflateDecoder::new(limited).take(usize_ + 1), &mut w)?,
            m => anyhow::bail!("zip method {m} unsupported"),
        };
        w.flush()?;
        anyhow::ensure!(n == usize_, "{name}: wrote {n} of {usize_} bytes");
        f.seek(SeekFrom::Start(data_start + csize))?;
        out.push((target, n));
    }
    anyhow::ensure!(!out.is_empty(), "no files in zip");
    Ok(out)
}

/// `extract_zip` for streamed zips (data descriptors): entry sizes and
/// offsets come from the central directory at the end.
fn extract_zip_central(zip: &std::path::Path, dir: &std::path::Path) -> anyhow::Result<Vec<(std::path::PathBuf, u64)>> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mut f = std::fs::File::open(zip)?;
    let len = f.metadata()?.len();
    // End of central directory: 22 bytes + comment (≤ 64 KiB).
    let tail_len = len.min(22 + 65535);
    f.seek(SeekFrom::Start(len - tail_len))?;
    let mut tail = vec![0u8; tail_len as usize];
    f.read_exact(&mut tail)?;
    let eocd = (0..tail.len().saturating_sub(21)).rev().find(|&i| &tail[i..i + 4] == b"PK\x05\x06").ok_or_else(|| anyhow::anyhow!("no zip end record"))?;
    let t = &tail[eocd..];
    let count = u16::from_le_bytes([t[10], t[11]]) as usize;
    let cd_size = u32::from_le_bytes([t[12], t[13], t[14], t[15]]) as u64;
    let cd_off = u32::from_le_bytes([t[16], t[17], t[18], t[19]]) as u64;
    anyhow::ensure!(cd_off + cd_size <= len && cd_size < 16 << 20 && count < 100_000, "bad zip central directory");
    f.seek(SeekFrom::Start(cd_off))?;
    let mut cd = vec![0u8; cd_size as usize];
    f.read_exact(&mut cd)?;
    let mut out = vec![];
    let mut i = 0usize;
    for _ in 0..count {
        anyhow::ensure!(i + 46 <= cd.len() && &cd[i..i + 4] == b"PK\x01\x02", "bad zip central entry");
        let h = &cd[i..];
        let u16le = |o: usize| u16::from_le_bytes([h[o], h[o + 1]]) as u64;
        let u32le = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]) as u64;
        let (method, csize, usize_, nl, el, cl, local) = (u16le(10), u32le(20), u32le(24), u16le(28) as usize, u16le(30) as usize, u16le(32) as usize, u32le(42));
        anyhow::ensure!(i + 46 + nl <= cd.len(), "bad zip entry name");
        let name = String::from_utf8_lossy(&h[46..46 + nl]).to_string();
        i += 46 + nl + el + cl;
        if name.ends_with('/') {
            continue;
        }
        // Local header: skip its own name/extra lengths to reach the data.
        f.seek(SeekFrom::Start(local))?;
        let mut lh = [0u8; 30];
        f.read_exact(&mut lh)?;
        anyhow::ensure!(&lh[..4] == b"PK\x03\x04", "bad zip local header");
        let skip = u16::from_le_bytes([lh[26], lh[27]]) as u64 + u16::from_le_bytes([lh[28], lh[29]]) as u64;
        let data = local + 30 + skip;
        anyhow::ensure!(data + csize <= len, "zip entry past end");
        f.seek(SeekFrom::Start(data))?;
        let target = super::icdf::target_path(dir, &name);
        let mut w = std::fs::OpenOptions::new().write(true).create_new(true).open(&target)?;
        let limited = (&mut f).take(csize);
        let n = match method {
            0 => std::io::copy(&mut { limited }, &mut w)?,
            8 => std::io::copy(&mut flate2::read::DeflateDecoder::new(limited).take(usize_ + 1), &mut w)?,
            m => anyhow::bail!("zip method {m} unsupported"),
        };
        w.flush()?;
        anyhow::ensure!(n == usize_, "{name}: wrote {n} of {usize_} bytes");
        out.push((target, n));
    }
    anyhow::ensure!(!out.is_empty(), "no files in zip");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STREAMED_ZIP: &[u8] = &[80,75,3,4,20,0,8,0,8,0,0,0,33,0,0,0,0,0,0,0,0,0,0,0,0,0,5,0,0,0,97,46,116,120,116,203,72,205,201,201,87,40,200,200,207,75,5,0,80,75,7,8,27,151,114,115,13,0,0,0,11,0,0,0,80,75,1,2,20,3,20,0,8,0,8,0,0,0,33,0,27,151,114,115,13,0,0,0,11,0,0,0,5,0,0,0,0,0,0,0,0,0,0,0,128,1,0,0,0,0,97,46,116,120,116,80,75,5,6,0,0,0,0,1,0,1,0,51,0,0,0,64,0,0,0,0,0];

    /// Whatever address the phone names (over USB it isn't the one it is
    /// connected from), only the connected phone's address is used.
    #[test]
    fn share_server_is_the_connected_phone() {
        let peer = "10.161.20.73".parse().unwrap();
        on_win_message(r#"{"api":"init.connected","result":{"ip":"192.168.1.20","port":1}}"#, peer);
        assert_eq!(INFO.lock().unwrap().as_ref().unwrap().ip, "10.161.20.73");
        let (tx, mut rx) = tokio::sync::oneshot::channel();
        *PULL_WAIT.lock().unwrap() = Some(tx);
        on_win_message(r#"{"api":"websocket.request","body":{"method":"serverstart","ip":"192.168.1.20","port":4242}}"#, peer);
        assert_eq!(rx.try_recv().unwrap(), ("10.161.20.73".to_string(), 4242));
    }

    #[test]
    fn extracts_streamed_zip() {
        // A real streamed zip (data descriptor) from Python's zipfile.
        let dir = std::env::temp_dir().join(format!("olink-zip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zip = dir.join("t.zip");
        std::fs::write(&zip, STREAMED_ZIP).unwrap();
        let out = extract_zip(&zip, &dir).unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(std::fs::read(&out[0].0).unwrap(), b"hello phone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extracts_phone_style_zip() {
        // One stored entry "a.txt" = "hi", extra field = {"fileId":"1"}.
        let extra = br#"{"fileId":"1"}"#;
        let mut z = b"PK\x03\x04\x0a\x00\x00\x08\x00\x00\x00\x00\x00\x00".to_vec();
        z.extend_from_slice(&0u32.to_le_bytes()); // crc (unchecked)
        z.extend_from_slice(&2u32.to_le_bytes());
        z.extend_from_slice(&2u32.to_le_bytes());
        z.extend_from_slice(&5u16.to_le_bytes());
        z.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        z.extend_from_slice(b"a.txt");
        z.extend_from_slice(extra);
        z.extend_from_slice(b"hi");
        z.extend_from_slice(b"PK\x01\x02");
        let dir = std::env::temp_dir().join(format!("oshare-zip-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let zp = dir.join("t.zip");
        std::fs::write(&zp, &z).unwrap();
        let saved = extract_zip(&zp, &dir).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(std::fs::read(&saved[0].0).unwrap(), b"hi");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn chunked_body() {
        let raw = b"5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let mut r = BufReader::new(&raw[..]);
        let mut out = vec![];
        let n = copy_body(&mut r, &[("transfer-encoding".into(), "chunked".into())], &mut out, None).await.unwrap();
        assert_eq!((n, out.as_slice()), (11, &b"hello world"[..]));
        // Over the in-memory cap: refused.
        let mut r = BufReader::new(&raw[..]);
        assert!(copy_body(&mut r, &[("transfer-encoding".into(), "chunked".into())], &mut vec![], Some(8)).await.is_err());
        // An endless header line: refused.
        let long = vec![b'a'; 20000];
        let mut r = BufReader::new(&long[..]);
        assert!(read_line_limited(&mut r, &mut String::new()).await.is_err());
    }
}
