use crate::App;
use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use futures_util::StreamExt;
use localsend::{
    crypto::cert::{fingerprint_from_cert_der, generate_self_signed},
    discovery::{self, DeviceIdentity, DiscoveryConfig, DiscoveryEvent},
    http::{
        client::LsHttpClientV2,
        dto_v2::{PrepareUploadRequestDtoV2, RegisterDtoV2},
        server::{
            common::save::FileUploadTarget,
            start_with_port,
            v2::{PrepareUploadDecisionV2, ServerEventV2, SessionEndReasonV2},
            web::WebConfig,
            ServerConfigV2, TlsConfig,
        },
        state::ClientInfo,
    },
    model::{
        discovery::{DeviceType, ProtocolType, PROTOCOL_VERSION_V2},
        transfer::{FileContent, FileDto},
    },
    multicast::{self, MulticastDevice},
    util::{
        filename::{sanitize, Rules},
        interface::InterfaceFilter,
    },
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex as StdMutex, OnceLock},
    time::Duration,
};
use tokio::{
    io::AsyncWriteExt,
    sync::{mpsc, oneshot, Mutex},
};
use tokio_util::sync::CancellationToken;

#[derive(Clone, Serialize, Deserialize)]
struct Identity {
    cert: String,
    key: String,
    fingerprint: String,
}

fn identity(app: &App) -> Result<Identity> {
    // Serialize initialization between the server and concurrent sends.
    static LOCK: OnceLock<StdMutex<()>> = OnceLock::new();
    let _guard = LOCK
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| anyhow!("Identity lock poisoned"))?;
    std::fs::create_dir_all(&app.data)?;
    let path = app.data.join("localsend-identity.json");
    if path.exists() {
        let id: Identity = serde_json::from_slice(&std::fs::read(&path)?)?;
        let der = id
            .cert
            .lines()
            .filter(|s| !s.starts_with("-----"))
            .collect::<String>();
        let actual = fingerprint_from_cert_der(&STANDARD.decode(der)?);
        if !actual.eq_ignore_ascii_case(&id.fingerprint) {
            bail!("LocalSend certificate fingerprint mismatch");
        }
        return Ok(id);
    }
    let cert = generate_self_signed()?;
    let id = Identity {
        cert: cert.certificate_pem,
        key: cert.private_key_pem,
        fingerprint: cert.fingerprint,
    };
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&path)?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec(&id)?)?;
    file.sync_all()?;
    Ok(id)
}

fn device_type() -> DeviceType {
    if cfg!(target_os = "android") {
        DeviceType::Mobile
    } else {
        DeviceType::Desktop
    }
}

fn info(app: &App, identity: &Identity) -> RegisterDtoV2 {
    RegisterDtoV2 {
        alias: app.alias.clone(),
        version: PROTOCOL_VERSION_V2.into(),
        device_model: None,
        device_type: Some(device_type()),
        fingerprint: identity.fingerprint.clone(),
        port: app.ls_port,
        protocol: ProtocolType::Https,
        download: false,
    }
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && sanitize(name, Rules::Universal) == name
        && !name.contains(['/', '\\', ':'])
        && !name.chars().any(char::is_control)
}

#[derive(Clone)]
struct Pending {
    id: String,
    part: PathBuf,
    size: u64,
    cancel: CancellationToken,
}

type Sessions = Arc<Mutex<HashMap<String, Pending>>>;

pub async fn serve(app: Arc<App>) -> Result<()> {
    let identity = identity(&app)?;
    let (event_tx, mut event_rx) = mpsc::channel(32);
    let (_stop_tx, stop_rx) = oneshot::channel();
    let server = start_with_port(
        app.ls_port,
        Some(TlsConfig {
            cert: identity.cert.clone(),
            private_key: identity.key.clone(),
        }),
        ClientInfo {
            alias: app.alias.clone(),
            version: PROTOCOL_VERSION_V2.into(),
            device_model: None,
            device_type: Some(device_type()),
            token: identity.fingerprint.clone(),
        },
        None,
        Some(ServerConfigV2 {
            pin: None,
            verify_checksums: true,
            event_tx,
        }),
        WebConfig::default(),
        stop_rx,
    )
    .await?;
    let (discovery_tx, mut discovery_rx) = mpsc::channel(64);
    let (discovery_stop, discovery_stop_rx) = oneshot::channel();
    let device = MulticastDevice {
        alias: app.alias.clone(),
        version: PROTOCOL_VERSION_V2.into(),
        device_model: None,
        device_type: Some(device_type()),
        fingerprint: identity.fingerprint.clone(),
        port: app.ls_port,
        protocol: ProtocolType::Https,
        download: false,
    };
    let discovery = Arc::new(
        discovery::start(
            DiscoveryConfig {
                group: multicast::DEFAULT_MULTICAST_GROUP,
                group_v6: Some(multicast::DEFAULT_MULTICAST_GROUP_V6),
                port: multicast::DEFAULT_PORT,
                interface_filter: InterfaceFilter::default(),
                device,
                identity: DeviceIdentity {
                    cert_pem: identity.cert,
                    private_key_pem: identity.key,
                },
                timeout: discovery::DEFAULT_DISCOVERY_TIMEOUT,
                event_tx: Some(discovery_tx),
            },
            discovery_stop_rx,
        )
        .await,
    );
    let discovery_task = tokio::spawn({
        let app = app.clone();
        let discovery = discovery.clone();
        async move {
            discovery.announce().await;
            while let Some(event) = discovery_rx.recv().await {
                if let DiscoveryEvent::Discovered { device } | DiscoveryEvent::Updated { device } =
                    event
                {
                    if let Some(channel) = device.channel.http() {
                        if channel.protocol == ProtocolType::Https {
                            let addr = SocketAddr::new(
                                channel.host.parse().unwrap_or(std::net::IpAddr::V4(
                                    std::net::Ipv4Addr::UNSPECIFIED,
                                )),
                                channel.port,
                            );
                            if !addr.ip().is_unspecified() {
                                app.peer(
                                    "ls",
                                    &addr.to_string(),
                                    &device.alias,
                                    &device.fingerprint,
                                );
                            }
                        }
                    }
                }
            }
        }
    });
    let sessions: Sessions = Arc::new(Mutex::new(HashMap::new()));
    while let Some(event) = event_rx.recv().await {
        match event {
            ServerEventV2::Register { ip, info } => {
                if info.protocol == ProtocolType::Https {
                    let addr = SocketAddr::new(ip.ip, info.port);
                    app.peer("ls", &addr.to_string(), &info.alias, &info.fingerprint);
                }
            }
            ServerEventV2::PrepareUpload {
                session_id,
                ip,
                info,
                sender_fingerprint,
                files,
                decision_tx,
            } => {
                let app = app.clone();
                let sessions = sessions.clone();
                tokio::spawn(async move {
                    if files.len() != 1 || sender_fingerprint.is_none() {
                        let _ = decision_tx.send(PrepareUploadDecisionV2::Decline);
                        return;
                    }
                    let (file_id, file) = files.into_iter().next().unwrap();
                    if file.id != file_id || !safe_name(&file.file_name) {
                        let _ = decision_tx.send(PrepareUploadDecisionV2::Decline);
                        return;
                    }
                    let fingerprint = sender_fingerprint.unwrap();
                    let peer = format!("{} ({})", info.alias, ip);
                    let incoming = app
                        .incoming(
                            "ls",
                            &fingerprint,
                            &peer,
                            &file.file_name,
                            file.size,
                            &file_id,
                        )
                        .await;
                    let Ok(incoming) = incoming else {
                        let _ = decision_tx.send(PrepareUploadDecisionV2::Decline);
                        return;
                    };
                    let pending = Pending {
                        id: incoming.id.clone(),
                        part: incoming.part,
                        size: file.size,
                        cancel: CancellationToken::new(),
                    };
                    sessions
                        .lock()
                        .await
                        .insert(session_id.clone(), pending.clone());
                    if decision_tx
                        .send(PrepareUploadDecisionV2::Accept(
                            [file_id].into_iter().collect(),
                        ))
                        .is_err()
                    {
                        sessions.lock().await.remove(&session_id);
                        app.fail(&pending.id, "Sender disconnected");
                    }
                });
            }
            ServerEventV2::FileUpload {
                session_id,
                file,
                target_tx,
                ..
            } => {
                let app = app.clone();
                let sessions = sessions.clone();
                tokio::spawn(async move {
                    let pending = sessions.lock().await.get(&session_id).cloned();
                    let Some(pending) = pending else {
                        return;
                    };
                    let (binary_tx, mut binary_rx) = mpsc::channel(16);
                    let (result_tx, result_rx) = oneshot::channel();
                    if target_tx
                        .send(FileUploadTarget::Stream {
                            binary_tx,
                            result_rx,
                        })
                        .is_err()
                    {
                        sessions.lock().await.remove(&session_id);
                        app.fail(&pending.id, "Upload disconnected");
                        return;
                    }
                    let result: Result<()> = async {
                        if let Some(parent) = pending.part.parent() {
                            tokio::fs::create_dir_all(parent).await?;
                        }
                        let mut output = tokio::fs::File::create(&pending.part).await?;
                        let mut count = 0u64;
                        let mut hash = Sha256::new();
                        loop {
                            let chunk = tokio::select! {
                                _ = pending.cancel.cancelled() => bail!("Transfer cancelled"),
                                chunk = binary_rx.recv() => chunk,
                            };
                            let Some(chunk) = chunk else {
                                break;
                            };
                            count = count
                                .checked_add(chunk.len() as u64)
                                .context("File size overflow")?;
                            if count > pending.size || app.cancelled(&pending.id) {
                                bail!("Transfer cancelled or size exceeded");
                            }
                            if file.sha256.is_some() {
                                hash.update(&chunk);
                            }
                            output.write_all(&chunk).await?;
                            app.progress(&pending.id, count);
                        }
                        output.flush().await?;
                        output.sync_data().await?;
                        drop(output);
                        if count != pending.size {
                            bail!("Expected {} bytes, received {count}", pending.size);
                        }
                        if let Some(expected) = &file.sha256 {
                            let actual: String =
                                hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
                            if !actual.eq_ignore_ascii_case(expected) {
                                bail!("Checksum mismatch");
                            }
                        }
                        app.complete(&pending.id)?;
                        Ok(())
                    }
                    .await;
                    sessions.lock().await.remove(&session_id);
                    match result {
                        Ok(()) => {
                            let _ = result_tx.send(Ok(()));
                        }
                        Err(e) => {
                            let msg = format!("{e:#}");
                            app.fail(&pending.id, &msg);
                            let _ = result_tx.send(Err(msg));
                        }
                    }
                });
            }
            ServerEventV2::SessionEnd {
                session_id,
                reason: SessionEndReasonV2::Cancelled,
            } => {
                if let Some(p) = sessions.lock().await.remove(&session_id) {
                    p.cancel.cancel();
                    app.fail(&p.id, "Sender cancelled");
                }
            }
            ServerEventV2::ListenerFailed { error } => bail!("LocalSend listener failed: {error}"),
            _ => {}
        }
    }
    drop(discovery_stop);
    discovery_task.abort();
    drop(server);
    Ok(())
}

async fn cancellable<T>(
    app: &App,
    id: &str,
    future: impl std::future::Future<Output = T>,
) -> Result<T> {
    tokio::pin!(future);
    let mut tick = tokio::time::interval(Duration::from_millis(150));
    loop {
        tokio::select! {
            result = &mut future => return Ok(result),
            _ = tick.tick() => if app.cancelled(id) { bail!("Transfer cancelled"); },
        }
    }
}

pub async fn send(app: Arc<App>, id: &str, addr: &str, path: &Path) -> Result<()> {
    let addr: SocketAddr = addr.parse().context("Expected an IP address and port")?;
    let host = addr.ip().to_string();
    let meta = tokio::fs::metadata(path).await?;
    if !meta.is_file() {
        bail!("Source is not a file");
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .context("Invalid file name")?;
    if !safe_name(name) {
        bail!("Invalid file name");
    }
    let identity = identity(&app)?;
    let registration = LsHttpClientV2::try_new(
        &identity.key,
        &identity.cert,
        None,
        Some(Duration::from_secs(5)),
    )?;
    let response = cancellable(
        &app,
        id,
        registration.register(
            ProtocolType::Https,
            &host,
            addr.port(),
            info(&app, &identity),
        ),
    )
    .await??;
    let fingerprint = response
        .cert_fingerprint
        .context("Peer did not provide a TLS certificate")?;
    app.peer("ls", &addr.to_string(), &response.body.alias, &fingerprint);
    let client = LsHttpClientV2::try_new(&identity.key, &identity.cert, Some(fingerprint), None)?;
    let file_id = uuid::Uuid::new_v4().to_string();
    let file = FileDto {
        id: file_id.clone(),
        file_name: name.into(),
        size: meta.len(),
        file_type: "application/octet-stream".into(),
        sha256: None,
        preview: None,
        metadata: None,
    };
    let request = PrepareUploadRequestDtoV2 {
        info: info(&app, &identity),
        files: [(file_id.clone(), file)].into_iter().collect(),
    };
    let prepared = cancellable(
        &app,
        id,
        client.prepare_upload(
            ProtocolType::Https,
            &host,
            addr.port(),
            None,
            request,
            None,
            CancellationToken::new(),
        ),
    )
    .await??;
    let session = prepared.response.context("Peer did not accept the file")?;
    let token = session
        .files
        .get(&file_id)
        .context("Peer did not accept the file")?;
    let app_stream = app.clone();
    let transfer_id = id.to_owned();
    let mut done = 0u64;
    let stream = FileContent::Path(path.to_owned())
        .into_stream()
        .map(move |chunk| {
            if let Ok(bytes) = &chunk {
                done += bytes.len() as u64;
                app_stream.progress(&transfer_id, done);
            }
            chunk
        });
    let body = localsend::reqwest::Body::wrap_stream(stream);
    let result = cancellable(
        &app,
        id,
        client.upload(
            ProtocolType::Https,
            &host,
            addr.port(),
            None,
            &session.session_id,
            &file_id,
            token,
            body,
            CancellationToken::new(),
        ),
    )
    .await;
    match result {
        Ok(result) => {
            result?;
            Ok(())
        }
        Err(err) => {
            let _ = tokio::time::timeout(
                Duration::from_secs(2),
                client.cancel(ProtocolType::Https, &host, addr.port(), &session.session_id),
            )
            .await;
            Err(err)
        }
    }
}
