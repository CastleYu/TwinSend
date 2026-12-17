use crate::{bi, local};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub protocol: String,
    pub send: bool,
    pub peer: String,
    pub name: String,
    pub size: u64,
    pub done: u64,
    pub resumed: u64,
    pub state: String,
    pub error: String,
    pub path: PathBuf,
    pub created: u64,
    wire: String,
    modified: u64,
    #[serde(skip)]
    stop: bool,
}
pub struct Incoming {
    pub id: String,
    pub part: PathBuf,
}
pub struct App {
    pub data: PathBuf,
    pub inbox: PathBuf,
    pub alias: String,
    pub fingerprint: String,
    pub ls_port: u16,
    pub bi_port: u16,
    jobs: Mutex<HashMap<String, Job>>,
    peers: Mutex<HashMap<String, (Instant, Value)>>,
    pub warnings: Mutex<Vec<String>>,
}
fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn uuid() -> String {
    Uuid::new_v4().to_string()
}
fn modified(path: &Path) -> Result<u64> {
    Ok(path
        .metadata()?
        .modified()?
        .duration_since(UNIX_EPOCH)?
        .as_nanos() as u64)
}
fn safe_name(n: &str) -> Result<()> {
    let stem = n
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    ensure!(
        !n.trim().is_empty()
            && n.len() <= 230
            && !n.ends_with(['.', ' '])
            && !n.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
            && !n
                .chars()
                .any(|c| c.is_control()
                    || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
            && !matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            && !(stem.len() == 4
                && (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.as_bytes()[3].is_ascii_digit()),
        "不支持此文件名"
    );
    Ok(())
}
fn persist(path: &Path, buf: &[u8]) -> Result<()> {
    let tmp = path.with_extension("new");
    let mut f = File::create(&tmp)?;
    f.write_all(buf)?;
    f.sync_all()?;
    drop(f);
    fs::rename(tmp, path)?;
    #[cfg(unix)]
    File::open(path.parent().unwrap())?.sync_all()?;
    Ok(())
}
fn hash_file(path: &Path, stop: impl Fn() -> bool) -> Result<String> {
    let mut f = File::open(path)?;
    let mut buf = vec![0; 512 * 1024];
    let mut hash = Sha256::new();
    loop {
        ensure!(!stop(), "已暂停");
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(format!("{:x}", hash.finalize()))
}
fn publish(part: &Path, inbox: &Path, name: &str) -> Result<PathBuf> {
    let original = Path::new(name);
    for i in 0..10000 {
        let dest = if i == 0 {
            inbox.join(name)
        } else {
            let stem = original.file_stem().unwrap().to_string_lossy();
            let ext = original
                .extension()
                .map(|s| format!(".{}", s.to_string_lossy()))
                .unwrap_or_default();
            inbox.join(format!("{stem} ({i}){ext}"))
        };
        #[cfg(target_os = "android")]
        {
            // Only this application can write its private inbox. Reserve the name
            // without clobbering an earlier download, then atomically swap it.
            match File::create_new(&dest) {
                Ok(reservation) => {
                    drop(reservation);
                    if let Err(e) = fs::rename(part, &dest) {
                        let _ = fs::remove_file(&dest);
                        return Err(e.into());
                    }
                    return Ok(dest);
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e.into()),
            }
        }
        #[cfg(not(target_os = "android"))]
        match fs::hard_link(part, &dest) {
            Ok(()) => return Ok(dest),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("收件目录需要支持硬链接，例如 NTFS"),
        }
    }
    bail!("同名文件过多")
}
impl App {
    pub fn open(
        data: PathBuf,
        inbox: PathBuf,
        alias: String,
        bi_port: u16,
        ls_port: u16,
    ) -> Result<Arc<Self>> {
        ensure!(
            data.is_absolute()
                && inbox.is_absolute()
                && bi_port > 0
                && ls_port > 0
                && bi_port != ls_port,
            "无效配置"
        );
        fs::create_dir_all(data.join("queue"))?;
        fs::create_dir_all(inbox.join(".partial"))?;
        let identity = data.join("device-id");
        if !identity.exists() {
            persist(&identity, uuid().as_bytes())?
        }
        let fingerprint = fs::read_to_string(identity)?;
        Uuid::parse_str(&fingerprint)?;
        let mut jobs = HashMap::new();
        for entry in fs::read_dir(data.join("queue"))? {
            let path = entry?.path();
            if !path.extension().is_some_and(|x| x == "json") {
                continue;
            }
            let mut j: Job = serde_json::from_slice(&fs::read(&path)?).context("任务记录损坏")?;
            ensure!(
                j.id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
                    && path.file_stem().unwrap() == j.id.as_str(),
                "任务编号不匹配"
            );
            if j.state != "done" {
                j.state = "paused".into();
                if !j.send {
                    j.done = inbox
                        .join(".partial")
                        .join(format!("{}.part", j.id))
                        .metadata()
                        .map(|m| m.len())
                        .unwrap_or(0);
                }
            }
            jobs.insert(j.id.clone(), j);
        }
        Ok(Arc::new(Self {
            data,
            inbox,
            alias,
            fingerprint,
            bi_port,
            ls_port,
            jobs: Mutex::new(jobs),
            peers: Mutex::default(),
            warnings: Mutex::default(),
        }))
    }
    fn record(&self, j: &Job) -> Result<()> {
        persist(
            &self.data.join("queue").join(format!("{}.json", j.id)),
            &serde_json::to_vec(j)?,
        )
    }
    fn part(&self, id: &str) -> PathBuf {
        self.inbox.join(".partial").join(format!("{id}.part"))
    }
    pub fn warning(&self, msg: String) {
        let mut w = self.warnings.lock().unwrap();
        if w.len() < 8 {
            w.push(msg)
        }
    }
    pub fn peer(&self, protocol: &str, addr: &str, alias: &str, fingerprint: &str) {
        if fingerprint == self.fingerprint || addr.parse::<SocketAddr>().is_err() {
            return;
        }
        let mut peers = self.peers.lock().unwrap();
        let k = format!("{protocol}/{addr}");
        if peers.len() < 128 || peers.contains_key(&k) {
            peers.insert(k,(Instant::now(),json!({"protocol":protocol,"addr":addr,"alias":alias.chars().filter(|c|!c.is_control()).take(48).collect::<String>()})));
        }
    }
    pub fn snapshot(&self) -> Value {
        let mut peers = self.peers.lock().unwrap();
        peers.retain(|_, (t, _)| t.elapsed().as_secs() < 65);
        let mut devices: Vec<_> = peers.values().map(|(_, v)| v).collect();
        devices.sort_by_key(|v| v["addr"].as_str().unwrap_or_default());
        let jobs = self.jobs.lock().unwrap();
        let mut queue: Vec<_> = jobs.values().collect();
        queue.sort_by_key(|j| {
            (
                j.state != "pending",
                j.state == "done",
                std::cmp::Reverse(j.created),
            )
        });
        json!({"alias":self.alias,"inbox":self.inbox,"bi":self.bi_port,"ls":self.ls_port,"peers":devices,"jobs":queue,"warnings":*self.warnings.lock().unwrap()})
    }
    pub fn file_id(&self, id: &str) -> Result<String> {
        Ok(self
            .jobs
            .lock()
            .unwrap()
            .get(id)
            .context("任务不存在")?
            .wire
            .clone())
    }
    pub fn progress(&self, id: &str, n: u64) {
        if let Some(j) = self.jobs.lock().unwrap().get_mut(id) {
            j.done = n.min(j.size);
        }
    }
    pub fn resumed(&self, id: &str, n: u64) {
        if let Some(j) = self.jobs.lock().unwrap().get_mut(id) {
            j.resumed = n;
            j.done = n;
        }
    }
    pub fn cancelled(&self, id: &str) -> bool {
        self.jobs
            .lock()
            .unwrap()
            .get(id)
            .is_none_or(|j| j.stop || j.state == "paused")
    }
    pub fn fail(&self, id: &str, msg: &str) {
        if let Some(j) = self.jobs.lock().unwrap().get_mut(id) {
            if j.state == "done" {
                return;
            }
            j.state = "paused".into();
            j.error = if j.stop {
                String::new()
            } else {
                msg.chars().take(260).collect()
            };
            j.stop = false;
            if let Err(e) = self.record(j) {
                self.warning(e.to_string())
            }
        }
    }
    pub async fn incoming(
        &self,
        protocol: &str,
        fingerprint: &str,
        peer: &str,
        name: &str,
        size: u64,
        file_id: &str,
    ) -> Result<Incoming> {
        safe_name(name)?;
        ensure!(
            !fingerprint.is_empty()
                && fingerprint.len() <= 256
                && file_id.len() <= 256
                && peer.len() <= 256
                && size <= i64::MAX as u64,
            "无效的文件信息"
        );
        let id = if protocol == "bi" {
            format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(
                    protocol,
                    fingerprint,
                    name,
                    size,
                    file_id
                ))?)
            )
        } else {
            uuid()
        };
        let part = self.part(&id);
        let offset = if protocol == "bi" {
            part.metadata().map(|m| m.len()).unwrap_or(0)
        } else {
            0
        };
        ensure!(offset <= size, "断点超出文件大小");
        {
            let mut jobs = self.jobs.lock().unwrap();
            ensure!(
                jobs.values().filter(|j| j.state == "pending").count() < 8,
                "等待确认的请求过多"
            );
            if let Some(old) = jobs.get(&id) {
                ensure!(old.state == "paused", "任务已完成或正在接收")
            }
            let j = Job {
                id: id.clone(),
                protocol: protocol.into(),
                send: false,
                peer: peer.into(),
                name: name.into(),
                size,
                done: offset,
                resumed: 0,
                state: "pending".into(),
                error: String::new(),
                path: PathBuf::new(),
                created: now_ms(),
                wire: file_id.into(),
                modified: 0,
                stop: false,
            };
            jobs.insert(id.clone(), j);
        }
        let start = Instant::now();
        loop {
            tokio::time::sleep(Duration::from_millis(75)).await;
            let mut jobs = self.jobs.lock().unwrap();
            let j = jobs.get_mut(&id).context("已拒绝")?;
            if j.state == "receiving" {
                return Ok(Incoming { id, part });
            }
            if j.stop || start.elapsed().as_secs() > 90 {
                if offset > 0 {
                    j.state = "paused".into();
                    j.stop = false;
                } else {
                    jobs.remove(&id);
                }
                bail!("已拒绝或确认超时")
            }
        }
    }
    pub fn complete(&self, id: &str) -> Result<()> {
        let part = self.part(id);
        let j = {
            let mut jobs = self.jobs.lock().unwrap();
            let j = jobs.get_mut(id).context("任务不存在")?;
            ensure!(!j.stop && j.state == "receiving", "传输已暂停");
            j.state = "verifying".into();
            j.clone()
        };
        ensure!(part.metadata()?.len() == j.size, "文件长度不符");
        if j.protocol == "bi" {
            if let Some((prefix, digest)) = j.wire.split_once('.') {
                if !prefix.is_empty()
                    && digest.len() == 64
                    && digest.bytes().all(|b| b.is_ascii_hexdigit())
                    && !hash_file(&part, || false)?.eq_ignore_ascii_case(digest)
                {
                    File::options().write(true).open(&part)?.set_len(0)?;
                    bail!("SHA-256 校验失败，已清除无效断点")
                }
            }
        }
        let dest = publish(&part, &self.inbox, &j.name)?;
        let mut jobs = self.jobs.lock().unwrap();
        let j = jobs.get_mut(id).unwrap();
        j.state = "done".into();
        j.done = j.size;
        j.path = dest;
        self.record(j)?;
        #[cfg(not(target_os = "android"))]
        if let Err(e) = fs::remove_file(part) {
            self.warning(e.to_string());
        }
        Ok(())
    }
    pub fn action(self: &Arc<Self>, op: &str, id: &str) -> Result<()> {
        let mut jobs = self.jobs.lock().unwrap();
        let j = jobs.get_mut(id).context("任务不存在")?;
        match op {
            "accept" if j.state == "pending" => {
                j.state = "receiving".into();
                if let Err(e) = self.record(j) {
                    j.state = "pending".into();
                    return Err(e);
                }
            }
            "reject" if j.state == "pending" => j.stop = true,
            "pause" if matches!(&*j.state, "sending" | "receiving" | "hashing") => j.stop = true,
            "retry" if j.send && j.state == "paused" => {
                j.state = "hashing".into();
                j.error.clear();
                j.stop = false;
                j.resumed = 0;
                j.done = 0;
                drop(jobs);
                self.start(id.to_owned());
            }
            "forget" if matches!(&*j.state, "done" | "paused") => {
                let part = self.part(id);
                for p in [
                    part.with_extension("commit"),
                    part,
                    self.data.join("queue").join(format!("{id}.json")),
                ] {
                    if p.try_exists()? {
                        fs::remove_file(p)?
                    }
                }
                jobs.remove(id);
            }
            _ => bail!("任务状态已改变"),
        }
        Ok(())
    }
    pub fn enqueue(self: &Arc<Self>, protocol: &str, addr: &str, path: PathBuf) -> Result<String> {
        ensure!(matches!(protocol, "ls" | "bi"), "请选择协议");
        let addr = if addr.parse::<std::net::IpAddr>().is_ok() {
            SocketAddr::new(addr.parse()?, if protocol == "ls" { 53317 } else { 58317 })
        } else {
            addr.parse::<SocketAddr>().context("请输入 IP 或 IP:端口")?
        };
        ensure!(
            addr.port() > 0 && !addr.ip().is_unspecified() && !addr.ip().is_multicast(),
            "无效的目标地址"
        );
        ensure!(path.is_file(), "请选择文件");
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .context("无效文件名")?
            .to_string();
        safe_name(&name)?;
        let id = uuid();
        let j = Job {
            id: id.clone(),
            protocol: protocol.into(),
            send: true,
            peer: addr.to_string(),
            name,
            size: path.metadata()?.len(),
            done: 0,
            resumed: 0,
            state: "hashing".into(),
            error: String::new(),
            modified: modified(&path)?,
            path,
            created: now_ms(),
            wire: id.clone(),
            stop: false,
        };
        self.record(&j)?;
        self.jobs.lock().unwrap().insert(id.clone(), j);
        self.start(id.clone());
        Ok(id)
    }
    fn start(self: &Arc<Self>, id: String) {
        let app = self.clone();
        tokio::spawn(async move {
            if let Err(e) = app.transfer(&id).await {
                app.fail(&id, &format!("{e:#}"));
            }
        });
    }
    async fn transfer(self: &Arc<Self>, id: &str) -> Result<()> {
        let j = self.jobs.lock().unwrap()[id].clone();
        let path = j.path.clone();
        ensure!(
            path.metadata()?.len() == j.size && modified(&path)? == j.modified,
            "源文件已改变，请重新添加"
        );
        let mut wire = j.wire;
        if j.protocol == "bi" && wire == id {
            let (app, p, key) = (self.clone(), path.clone(), id.to_owned());
            let hash = tokio::task::spawn_blocking(move || hash_file(&p, || app.cancelled(&key)))
                .await??;
            ensure!(modified(&path)? == j.modified, "读取期间文件已变更");
            wire = format!("{id}.{hash}");
        }
        {
            let mut jobs = self.jobs.lock().unwrap();
            let j = jobs.get_mut(id).unwrap();
            ensure!(!j.stop, "已暂停");
            j.wire = wire;
            j.state = "sending".into();
            self.record(j)?;
        }
        if j.protocol == "ls" {
            local::send(self.clone(), id, &j.peer, &path).await?
        } else {
            bi::send(self.clone(), id, &j.peer, &path).await?
        }
        let mut jobs = self.jobs.lock().unwrap();
        let j = jobs.get_mut(id).unwrap();
        j.done = j.size;
        j.state = "done".into();
        self.record(j)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_names() {
        for n in [
            "..",
            "../a",
            "A\\f",
            "foo:bar",
            "Lpt1.txt",
            "a. ",
            "NUL",
            "a\u{202e}txt",
        ] {
            assert!(safe_name(n).is_err(), "{n}");
        }
        assert!(safe_name("旅行 2026.jpg").is_ok());
    }
}
