use crate::App;
use anyhow::{anyhow, ensure, Context, Result};
use bishare_protocol::crypto::Encryption;
use bytes::{Buf, Bytes, BytesMut};
use futures_util::stream;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    body::Incoming as HttpIncoming, header, server::conn::http1, service::service_fn, Method,
    Request, Response, StatusCode,
};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use tokio::{
    fs::{self, File, OpenOptions},
    io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt},
    net::TcpListener,
};
use uuid::Uuid;

const CHUNK: usize = 1024 * 1024;
const MAX_FRAME: usize = 2 * 1024 * 1024 + 28;
const SESSION_TTL: Duration = Duration::from_secs(120);
const MAX_SESSIONS: usize = 64;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Device {
    alias: String,
    fingerprint: String,
    port: u16,
    public_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    id: String,
    file_name: String,
    size: u64,
    sha256: Option<String>,
}

#[derive(Deserialize)]
struct Prepare {
    info: Device,
    files: HashMap<String, Metadata>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Prepared {
    session_id: String,
    files: HashMap<String, String>,
    public_key: Option<String>,
    resume_from: Option<HashMap<String, u64>>,
}

struct Session {
    token: String,
    remote: std::net::IpAddr,
    key: [u8; 32],
    transfer: String,
    part: PathBuf,
    size: u64,
    hash: Option<String>,
    active: AtomicBool,
    created: Instant,
}

struct State {
    app: Arc<App>,
    crypto: Encryption,
    sessions: Mutex<HashMap<(String, String), Arc<Session>>>,
}

// Release the reservation even if Hyper drops the request future on disconnect.
struct Lease<'a> {
    state: &'a State,
    key: (String, String),
    session: Arc<Session>,
    keep: bool,
    report_failure: bool,
}

impl Lease<'_> {
    fn keep(mut self) {
        self.keep = true;
        self.report_failure = false;
    }
    fn finish(mut self) {
        self.report_failure = false;
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if self.keep {
            self.session.active.store(false, Ordering::Release);
        } else {
            let mut sessions = self.state.sessions.lock().unwrap();
            if sessions
                .get(&self.key)
                .map(|s| Arc::ptr_eq(s, &self.session))
                .unwrap_or(false)
            {
                sessions.remove(&self.key);
            }
        }
        if self.report_failure {
            self.state
                .app
                .fail(&self.session.transfer, "Upload interrupted");
        }
    }
}

type Reply = Response<Full<Bytes>>;

fn reply(status: StatusCode, value: Value) -> Reply {
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Full::new(Bytes::from(value.to_string())))
        .unwrap()
}

fn error(status: StatusCode, message: &str) -> Reply {
    reply(status, json!({"message": message}))
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn id_hash(id: &str) -> Option<String> {
    id.rsplit_once('.')
        .map(|(_, hash)| hash)
        .filter(|h| valid_hash(h))
        .map(str::to_ascii_lowercase)
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 200
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_control() || c == '/' || c == '\\' || c == ':')
}

fn journal_path(part: &Path) -> PathBuf {
    part.with_extension("commit")
}

// Each journal record is written only after a complete authenticated plaintext
// chunk is synced. A torn trailing record is ignored during recovery.
async fn recover(part: &Path, size: u64) -> Result<u64> {
    let data = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(part)
        .await?;
    let len = data.metadata().await?.len();
    let mut journal = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(journal_path(part))
        .await?;
    let mut offset = 0u64;
    let mut records = 0u64;
    loop {
        let mut record = [0u8; 16];
        match journal.read_exact(&mut record).await {
            Ok(_) => (),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let n = u64::from_be_bytes(record[..8].try_into().unwrap());
        let complement = u64::from_be_bytes(record[8..].try_into().unwrap());
        if n <= offset || n > size || n > len || complement != !n {
            break;
        }
        offset = n;
        records += 1;
    }
    journal.set_len(records * 16).await?;
    data.set_len(offset).await?;
    Ok(offset)
}

async fn commit(journal: &mut File, offset: u64) -> Result<()> {
    let mut record = [0u8; 16];
    record[..8].copy_from_slice(&offset.to_be_bytes());
    record[8..].copy_from_slice(&(!offset).to_be_bytes());
    journal.write_all(&record).await?;
    journal.sync_data().await?;
    Ok(())
}

async fn verify_hash(part: &Path, expected: Option<&str>) -> Result<()> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let mut file = File::open(part).await?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    ensure!(actual.eq_ignore_ascii_case(expected), "SHA-256 mismatch");
    Ok(())
}

fn expire(state: &State) {
    let expired: Vec<_> = {
        let mut sessions = state.sessions.lock().unwrap();
        let keys: Vec<_> = sessions
            .iter()
            .filter(|(_, s)| {
                !s.active.load(Ordering::Acquire) && s.created.elapsed() >= SESSION_TTL
            })
            .map(|(k, _)| k.clone())
            .collect();
        keys.iter().filter_map(|k| sessions.remove(k)).collect()
    };
    for s in expired {
        state.app.fail(&s.transfer, "Upload session expired");
    }
}

async fn prepare(
    state: &Arc<State>,
    remote: SocketAddr,
    req: Request<HttpIncoming>,
) -> Result<Reply> {
    let body = Limited::new(req.into_body(), 128 * 1024)
        .collect()
        .await
        .map_err(|_| anyhow!("invalid or oversized prepare body"))?
        .to_bytes();
    let p: Prepare = serde_json::from_slice(&body).context("invalid prepare")?;
    ensure!(
        !p.files.is_empty() && p.files.len() <= 32,
        "invalid file count"
    );
    ensure!(
        !p.info.fingerprint.is_empty()
            && p.info.fingerprint.len() <= 128
            && !p.info.fingerprint.chars().any(char::is_control)
            && p.info.alias.len() <= 256
            && p.info.port != 0,
        "invalid sender"
    );
    let public = p
        .info
        .public_key
        .as_deref()
        .ok_or_else(|| anyhow!("encryption required"))?;
    let key = state
        .crypto
        .derive_shared_key(public)
        .ok_or_else(|| anyhow!("invalid public key"))?;
    for (id, f) in &p.files {
        ensure!(
            valid_id(id) && f.id == *id && valid_name(&f.file_name),
            "invalid file metadata"
        );
        ensure!(
            f.sha256.as_deref().map(valid_hash).unwrap_or(true),
            "invalid SHA-256"
        );
        if let (Some(a), Some(b)) = (id_hash(id), &f.sha256) {
            ensure!(a.eq_ignore_ascii_case(b), "conflicting SHA-256");
        }
    }
    let peer_addr = SocketAddr::new(remote.ip(), p.info.port).to_string();
    state
        .app
        .peer("bi", &peer_addr, &p.info.alias, &p.info.fingerprint);
    let sid = Uuid::new_v4().to_string();
    expire(state);
    let mut tokens = HashMap::new();
    let mut offsets = HashMap::new();
    let mut registered: Vec<(String, String)> = Vec::new();
    let result: Result<()> = async {
        for (file_id, meta) in p.files {
            let incoming = state
                .app
                .incoming(
                    "bi",
                    &p.info.fingerprint,
                    &format!("{} ({})", p.info.alias, remote.ip()),
                    &meta.file_name,
                    meta.size,
                    &file_id,
                )
                .await?;
            let token = Uuid::new_v4().to_string();
            let session = Arc::new(Session {
                token: token.clone(),
                remote: remote.ip(),
                key,
                transfer: incoming.id.clone(),
                part: incoming.part.clone(),
                size: meta.size,
                // The app verifies UUID.SHA256 IDs on completion. Verify the
                // optional legacy BIShare metadata hash only for other IDs.
                hash: if id_hash(&file_id).is_none() {
                    meta.sha256.clone()
                } else {
                    None
                },
                active: AtomicBool::new(true),
                created: Instant::now(),
            });
            let sk = (sid.clone(), file_id.clone());
            {
                let mut sessions = state.sessions.lock().unwrap();
                ensure!(
                    !sessions
                        .values()
                        .any(|s| s.part == session.part && s.active.load(Ordering::Acquire)),
                    "file already receiving"
                );
                sessions.retain(|_, s| s.part != session.part);
                ensure!(sessions.len() < MAX_SESSIONS, "too many sessions");
                sessions.insert(sk.clone(), session.clone());
            }
            registered.push(sk);
            let lease = Lease {
                state,
                key: (sid.clone(), file_id.clone()),
                session: session.clone(),
                keep: false,
                report_failure: true,
            };
            let offset = recover(&session.part, session.size).await?;
            if offset > 0 {
                state.app.resumed(&session.transfer, offset);
            }
            // A crash may have happened after the last chunk but before rename.
            if offset == session.size && offset > 0 {
                if let Err(e) = verify_hash(&session.part, session.hash.as_deref()).await {
                    reset_partial(&session.part).await;
                    return Err(e);
                }
                state.app.complete(&session.transfer)?;
                let _ = fs::remove_file(journal_path(&session.part)).await;
                lease.finish();
            } else {
                lease.keep();
            }
            tokens.insert(file_id.clone(), token);
            offsets.insert(file_id, offset);
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        let removed: Vec<_> = {
            let mut sessions = state.sessions.lock().unwrap();
            registered
                .iter()
                .filter_map(|k| sessions.remove(k))
                .collect()
        };
        for s in removed {
            state.app.fail(&s.transfer, &e.to_string());
        }
        return Err(e);
    }
    Ok(reply(
        StatusCode::OK,
        json!({"sessionId": sid, "files": tokens,
        "publicKey": state.crypto.public_key_base64(), "chunkSize": CHUNK, "maxConcurrent": 1,
        "keepAlive": true, "resumeFrom": offsets}),
    ))
}

async fn reset_partial(part: &Path) {
    if let Ok(file) = OpenOptions::new().write(true).open(part).await {
        let _ = file.set_len(0).await;
    }
    let _ = fs::remove_file(journal_path(part)).await;
}

fn query(uri: &hyper::Uri) -> HashMap<String, String> {
    let raw = format!(
        "http://localhost{}",
        uri.path_and_query().map(|p| p.as_str()).unwrap_or("/")
    );
    reqwest::Url::parse(&raw)
        .map(|u| {
            u.query_pairs()
                .map(|(k, v)| (k.into_owned(), v.into_owned()))
                .collect()
        })
        .unwrap_or_default()
}

fn authorized(
    state: &State,
    remote: SocketAddr,
    uri: &hyper::Uri,
) -> Option<((String, String), Arc<Session>)> {
    let q = query(uri);
    let k = (q.get("sessionId")?.clone(), q.get("fileId")?.clone());
    let sessions = state.sessions.lock().unwrap();
    let s = sessions.get(&k)?;
    if s.remote != remote.ip()
        || Some(&s.token) != q.get("token")
        || s.created.elapsed() >= SESSION_TTL
    {
        return None;
    }
    Some((k, s.clone()))
}

async fn upload(
    state: &Arc<State>,
    remote: SocketAddr,
    req: Request<HttpIncoming>,
) -> Result<Reply> {
    let Some((sk, session)) = authorized(state, remote, req.uri()) else {
        return Ok(error(StatusCode::FORBIDDEN, "Invalid upload token"));
    };
    if req
        .headers()
        .get("x-encrypted")
        .and_then(|v| v.to_str().ok())
        != Some("chunked")
    {
        return Ok(error(StatusCode::BAD_REQUEST, "Encrypted upload required"));
    }
    let offset = match req.headers().get("x-resume-offset") {
        None => 0,
        Some(v) => match v.to_str().ok().and_then(|v| v.parse::<u64>().ok()) {
            Some(n) => n,
            None => return Ok(error(StatusCode::BAD_REQUEST, "Invalid offset")),
        },
    };
    // Claim under the map lock so a new prepare cannot replace this session
    // between authorization and the start of disk writes.
    {
        let sessions = state.sessions.lock().unwrap();
        if !sessions
            .get(&sk)
            .map(|s| Arc::ptr_eq(s, &session))
            .unwrap_or(false)
            || session.active.swap(true, Ordering::AcqRel)
        {
            return Ok(error(StatusCode::CONFLICT, "Upload already active"));
        }
    }
    let lease = Lease {
        state,
        key: sk,
        session: session.clone(),
        keep: false,
        report_failure: true,
    };
    let outcome = receive_body(state, &session, offset, req.into_body()).await;
    lease.finish();
    match outcome {
        Ok(()) => Ok(reply(
            StatusCode::OK,
            json!({"success": true, "verified": true, "encrypted": true}),
        )),
        Err(e) => {
            state.app.fail(&session.transfer, &e.to_string());
            Ok(error(StatusCode::BAD_REQUEST, &e.to_string()))
        }
    }
}

async fn receive_body(
    state: &State,
    session: &Session,
    requested: u64,
    mut body: HttpIncoming,
) -> Result<()> {
    let mut offset = recover(&session.part, session.size).await?;
    ensure!(
        requested == offset && requested <= session.size,
        "Resume offset mismatch"
    );
    if offset > 0 {
        state.app.resumed(&session.transfer, offset);
    }
    let mut file = OpenOptions::new().write(true).open(&session.part).await?;
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let mut journal = OpenOptions::new()
        .append(true)
        .open(journal_path(&session.part))
        .await?;
    let mut pending = BytesMut::new();
    let mut base: Option<[u8; 12]> = None;
    let mut index = 0u64;
    let mut committed = offset;
    let mut last_commit = Instant::now();
    let result: Result<()> = async {
        loop {
            ensure!(
                !state.app.cancelled(&session.transfer),
                "Transfer cancelled"
            );
            let frame = tokio::select! {
                frame = body.frame() => frame,
                _ = tokio::time::sleep(Duration::from_secs(1)) => {
                    if offset > committed {
                        file.sync_data().await?;
                        commit(&mut journal, offset).await?;
                        committed = offset;
                        last_commit = Instant::now();
                    }
                    continue;
                }
            };
            let Some(frame) = frame else {
                break;
            };
            let frame = frame.map_err(|_| anyhow!("Upload interrupted"))?;
            let Ok(data) = frame.into_data() else {
                continue;
            };
            pending.extend_from_slice(&data);
            loop {
                if pending.len() < 4 {
                    break;
                }
                let n = u32::from_be_bytes(pending[..4].try_into().unwrap()) as usize;
                ensure!(
                    (29..=MAX_FRAME).contains(&n),
                    "Invalid encrypted frame length"
                );
                if pending.len() < n + 4 {
                    break;
                }
                pending.advance(4);
                let encrypted = pending.split_to(n);
                let nonce = *base.get_or_insert_with(|| encrypted[..12].try_into().unwrap());
                let plain = Encryption::decrypt_chunk(&encrypted, &session.key, index, &nonce)
                    .ok_or_else(|| anyhow!("Encrypted frame authentication failed"))?;
                let next = offset
                    .checked_add(plain.len() as u64)
                    .ok_or_else(|| anyhow!("Size overflow"))?;
                ensure!(next <= session.size, "Upload exceeds declared size");
                file.write_all(&plain).await?;
                offset = next;
                index = index
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("Frame index overflow"))?;
                state.app.progress(&session.transfer, offset);
                if offset - committed >= 4 * 1024 * 1024
                    || last_commit.elapsed() >= Duration::from_secs(1)
                {
                    file.sync_data().await?;
                    commit(&mut journal, offset).await?;
                    committed = offset;
                    last_commit = Instant::now();
                }
                tokio::task::yield_now().await;
            }
        }
        Ok(())
    }
    .await;
    // Preserve complete authenticated chunks on a normal disconnect. An
    // interrupted write is truncated back to the last complete chunk.
    if offset > committed {
        file.set_len(offset).await?;
        file.sync_data().await?;
        commit(&mut journal, offset).await?;
    }
    result?;
    ensure!(
        pending.is_empty() && offset == session.size,
        "Upload ended early"
    );
    drop(file);
    drop(journal);
    if let Err(e) = verify_hash(&session.part, session.hash.as_deref()).await {
        reset_partial(&session.part).await;
        return Err(e);
    }
    state.app.complete(&session.transfer)?;
    let _ = fs::remove_file(journal_path(&session.part)).await;
    Ok(())
}

async fn handle(
    state: Arc<State>,
    remote: SocketAddr,
    req: Request<HttpIncoming>,
) -> Result<Reply> {
    match (req.method().clone(), req.uri().path()) {
        (Method::GET, "/api/v1/info") => Ok(reply(
            StatusCode::OK,
            json!({
                "alias": state.app.alias, "version": "2.4", "fingerprint": state.app.fingerprint,
                "port": state.app.bi_port, "protocol": "http", "download": false,
                "publicKey": state.crypto.public_key_base64(), "supportsResumeOffset": true,
                "supportsBinary": false, "supportsCompression": false
            }),
        )),
        (Method::POST, "/api/v1/prepare") => prepare(&state, remote, req).await,
        (Method::POST, "/api/v1/upload") => upload(&state, remote, req).await,
        (Method::GET, "/api/v1/upload-offset") => {
            let Some((sk, s)) = authorized(&state, remote, req.uri()) else {
                return Ok(error(StatusCode::FORBIDDEN, "Invalid upload token"));
            };
            {
                let sessions = state.sessions.lock().unwrap();
                if !sessions
                    .get(&sk)
                    .map(|current| Arc::ptr_eq(current, &s))
                    .unwrap_or(false)
                    || s.active.swap(true, Ordering::AcqRel)
                {
                    return Ok(error(StatusCode::CONFLICT, "Upload active"));
                }
            }
            let lease = Lease {
                state: &state,
                key: sk,
                session: s.clone(),
                keep: true,
                report_failure: false,
            };
            let offset = recover(&s.part, s.size).await;
            lease.keep();
            Ok(reply(StatusCode::OK, json!({"offset": offset?})))
        }
        _ => Ok(error(StatusCode::NOT_FOUND, "Not found")),
    }
}

pub async fn serve(app: Arc<App>) -> Result<()> {
    let listener = TcpListener::bind((std::net::Ipv4Addr::UNSPECIFIED, app.bi_port))
        .await
        .context("Bind BIShare TCP port")?;
    let state = Arc::new(State {
        app,
        crypto: Encryption::new(),
        sessions: Mutex::new(HashMap::new()),
    });
    let mut reaper = tokio::time::interval(Duration::from_secs(30));
    loop {
        let (socket, remote) = tokio::select! {
            connection = listener.accept() => connection?,
            _ = reaper.tick() => { expire(&state); continue; }
        };
        let state = state.clone();
        tokio::spawn(async move {
            let service = service_fn(move |req| {
                let state = state.clone();
                async move {
                    let response = handle(state, remote, req)
                        .await
                        .unwrap_or_else(|e| error(StatusCode::BAD_REQUEST, &e.to_string()));
                    Ok::<_, std::convert::Infallible>(response)
                }
            });
            let _ = http1::Builder::new()
                .serve_connection(TokioIo::new(socket), service)
                .await;
        });
    }
}

struct SendState {
    file: File,
    app: Arc<App>,
    id: String,
    offset: u64,
    size: u64,
    index: u64,
    base: [u8; 12],
    key: [u8; 32],
}

async fn json_response(mut response: reqwest::Response) -> Result<Value> {
    let mut body = BytesMut::new();
    while let Some(chunk) = response.chunk().await? {
        ensure!(body.len() + chunk.len() <= 128 * 1024, "Response too large");
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).context("Invalid BIShare response")
}

async fn send_once(
    app: Arc<App>,
    id: &str,
    file_id: &str,
    base: &str,
    path: &Path,
    size: u64,
) -> Result<()> {
    let client = reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(8))
        .build()?;
    let info_res = client
        .get(format!("{base}/api/v1/info"))
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .context("BIShare connection failed")?;
    ensure!(
        info_res.status().is_success(),
        "BIShare info returned {}",
        info_res.status()
    );
    let peer: Device = serde_json::from_value(json_response(info_res).await?)?;
    ensure!(
        !peer.fingerprint.is_empty()
            && peer.fingerprint.len() <= 128
            && peer.alias.len() <= 256
            && peer.port != 0,
        "Invalid BIShare device"
    );
    let peer_public = peer
        .public_key
        .as_deref()
        .ok_or_else(|| anyhow!("Peer does not support encrypted BIShare"))?;
    let crypto = Encryption::new();
    // Validate the advertised key before asking the receiver for permission.
    let key = crypto
        .derive_shared_key(peer_public)
        .ok_or_else(|| anyhow!("Invalid peer public key"))?;
    app.peer(
        "bi",
        &base.trim_start_matches("http://"),
        &peer.alias,
        &peer.fingerprint,
    );
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| anyhow!("Invalid file name"))?;
    ensure!(valid_name(name), "Invalid file name");
    let hash = id_hash(file_id);
    let mut metadata = json!({"id": file_id, "fileName": name, "size": size, "fileType": "application/octet-stream"});
    if let Some(hash) = &hash {
        metadata["sha256"] = json!(hash);
    }
    let body = json!({
        "info": {"alias": app.alias, "version": "2.4", "fingerprint": app.fingerprint,
            "port": app.bi_port, "protocol": "http", "download": false,
            "publicKey": crypto.public_key_base64(), "supportsResumeOffset": true},
        "files": {(file_id): metadata}, "tcpResume": true
    });
    let response = client
        .post(format!("{base}/api/v1/prepare"))
        .timeout(Duration::from_secs(110))
        .json(&body)
        .send()
        .await
        .context("BIShare prepare connection failed")?;
    let status = response.status();
    ensure!(
        status.is_success(),
        "BIShare prepare returned {status} (PIN or acceptance may be required)"
    );
    let prepared: Prepared = serde_json::from_value(json_response(response).await?)?;
    // Prevent a peer from changing its key between discovery and acceptance.
    ensure!(
        prepared.public_key.as_deref() == Some(peer_public),
        "Peer encryption key changed"
    );
    let token = prepared
        .files
        .get(file_id)
        .ok_or_else(|| anyhow!("Missing upload token"))?;
    ensure!(
        !prepared.session_id.is_empty() && !token.is_empty(),
        "Invalid upload authorization"
    );
    let offset = prepared
        .resume_from
        .as_ref()
        .and_then(|m| m.get(file_id))
        .copied()
        .unwrap_or(0);
    ensure!(offset <= size, "Invalid resume offset");
    if offset > 0 {
        app.resumed(id, offset);
    }
    if offset == size && size > 0 {
        return Ok(());
    }
    let mut file = File::open(path).await?;
    ensure!(
        file.metadata().await?.len() == size,
        "Source file size changed"
    );
    file.seek(std::io::SeekFrom::Start(offset)).await?;
    let state = SendState {
        file,
        app: app.clone(),
        id: id.to_string(),
        offset,
        size,
        index: 0,
        base: Encryption::generate_base_nonce(),
        key,
    };
    let frames = stream::try_unfold(state, |mut s| async move {
        if s.app.cancelled(&s.id) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "Transfer cancelled",
            ));
        }
        if s.offset == s.size {
            return Ok(None);
        }
        let count = (s.size - s.offset).min(CHUNK as u64) as usize;
        let mut plain = vec![0u8; count];
        s.file.read_exact(&mut plain).await?;
        let encrypted =
            Encryption::encrypt_chunk(&plain, &s.key, s.index, &s.base).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidData, "Encryption failed")
            })?;
        let mut frame = Vec::with_capacity(4 + encrypted.len());
        frame.extend_from_slice(&(encrypted.len() as u32).to_be_bytes());
        frame.extend_from_slice(&encrypted);
        s.offset += count as u64;
        s.index += 1;
        s.app.progress(&s.id, s.offset);
        Ok(Some((Bytes::from(frame), s)))
    });
    let rest = size - offset;
    let length = rest
        .checked_add(
            rest.div_ceil(CHUNK as u64)
                .checked_mul(32)
                .ok_or_else(|| anyhow!("File too large"))?,
        )
        .ok_or_else(|| anyhow!("File too large"))?;
    let mut upload_url = reqwest::Url::parse(&format!("{base}/api/v1/upload"))?;
    upload_url
        .query_pairs_mut()
        .append_pair("sessionId", &prepared.session_id)
        .append_pair("fileId", file_id)
        .append_pair("token", token);
    let mut request = client
        .post(upload_url)
        .header("X-Encrypted", "chunked")
        .header("Content-Type", "application/octet-stream")
        .header("Content-Length", length)
        .body(reqwest::Body::wrap_stream(frames));
    if offset > 0 {
        request = request.header("X-Resume-Offset", offset);
    }
    let response = request.send().await.map_err(|_| {
        if app.cancelled(id) {
            anyhow!("Transfer cancelled")
        } else {
            anyhow!("BIShare upload interrupted; retry to resume")
        }
    })?;
    let status = response.status();
    ensure!(status.is_success(), "BIShare upload returned {status}");
    let result = json_response(response).await?;
    ensure!(
        result.get("success").and_then(Value::as_bool) == Some(true),
        "Receiver rejected the file"
    );
    app.progress(id, size);
    Ok(())
}

pub async fn send(app: Arc<App>, id: &str, addr: &str, path: &Path) -> Result<()> {
    let address: SocketAddr = addr.parse().context("Invalid BIShare address")?;
    let file_id = app.file_id(id)?;
    ensure!(valid_id(&file_id), "Invalid file ID");
    let meta = fs::metadata(path).await?;
    ensure!(meta.is_file(), "Source is not a file");
    let base = format!("http://{address}");
    ensure!(!app.cancelled(id), "Transfer cancelled");
    send_once(app, id, &file_id, &base, path, meta.len()).await
}
