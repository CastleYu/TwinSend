mod bi;
mod local;
mod queue;
use anyhow::{bail, Context, Result};
use queue::App;
use serde_json::{json, Value};
use std::{
    ffi::{CStr, CString},
    net::{Ipv4Addr, SocketAddrV4},
    os::raw::c_char,
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use tokio::runtime::Runtime;

static CORE: OnceLock<(Runtime, Arc<App>)> = OnceLock::new();
static INIT: Mutex<()> = Mutex::new(());

async fn discovery(app: Arc<App>) -> Result<()> {
    use socket2::{Domain, Protocol, Socket, Type};
    let port = 48318;
    let group = Ipv4Addr::new(239, 255, 48, 18);
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    socket.join_multicast_v4(&group, &Ipv4Addr::UNSPECIFIED)?;
    socket.set_multicast_ttl_v4(1)?;
    socket.set_nonblocking(true)?;
    let socket = tokio::net::UdpSocket::from_std(socket.into())?;
    let hello = serde_json::to_vec(
        &json!({"twinsend":1,"alias":app.alias,"id":app.fingerprint,"port":app.bi_port}),
    )?;
    let mut interval = tokio::time::interval(Duration::from_secs(5));
    let mut buf = [0u8; 768];
    loop {
        tokio::select! {
            _=interval.tick()=>{let _=socket.send_to(&hello,(group,port)).await;}
            msg=socket.recv_from(&mut buf)=>{
                let(n,addr)=msg?;
                if let Ok(v)=serde_json::from_slice::<Value>(&buf[..n]){
                    if let (Some(alias),Some(id),Some(p))=(v["alias"].as_str(),v["id"].as_str(),v["port"].as_u64()){
                        if v["twinsend"]==1 && (1..=65535).contains(&p) && uuid::Uuid::parse_str(id).is_ok(){
                            app.peer("bi",&format!("{}:{p}",addr.ip()),alias,id)
                        }
                    }
                }
            }
        }
    }
}

fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str> {
    v[key].as_str().with_context(|| format!("Missing {key}"))
}
fn request(v: Value) -> Result<Value> {
    let op = required(&v, "op")?;
    if op == "init" {
        let _lock = INIT.lock().unwrap();
        if CORE.get().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
            let app = App::open(
                required(&v, "data")?.into(),
                required(&v, "inbox")?.into(),
                required(&v, "alias")?.to_owned(),
                v["bi"].as_u64().unwrap_or(58317).try_into()?,
                v["ls"].as_u64().unwrap_or(53318).try_into()?,
            )?;
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(3)
                .enable_all()
                .build()?;
            for service in ["BIShare", "LocalSend", "发现"] {
                let a = app.clone();
                runtime.spawn(async move {
                    let result = match service {
                        "BIShare" => bi::serve(a.clone()).await,
                        "LocalSend" => local::serve(a.clone()).await,
                        _ => discovery(a.clone()).await,
                    };
                    if let Err(e) = result {
                        a.warning(format!("{service} · {e:#}"))
                    }
                });
            }
            if CORE.set((runtime, app)).is_err() {
                bail!("重复启动")
            }
        }
    }
    let (runtime, app) = CORE.get().context("引擎尚未启动")?;
    let _scope = runtime.enter();
    match op {
        "init" => {
            let mut s = app.snapshot();
            s["ips"] = json!(if_addrs::get_if_addrs()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|a| match a.ip() {
                    std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() =>
                        Some(ip.to_string()),
                    _ => None,
                })
                .collect::<Vec<_>>());
            Ok(s)
        }
        "state" => Ok(app.snapshot()),
        "send" => Ok(
            json!({"id":app.enqueue(required(&v,"protocol")?,required(&v,"addr")?.trim(),required(&v,"path")?.into())?}),
        ),
        _ => {
            app.action(op, required(&v, "id")?)?;
            Ok(json!({"ok":true}))
        }
    }
}
pub fn call(input: &[u8]) -> String {
    let response = std::panic::catch_unwind(|| {
        serde_json::from_slice(input)
            .map_err(anyhow::Error::from)
            .and_then(request)
    });
    match response {
        Ok(Ok(v)) => v.to_string(),
        Ok(Err(e)) => json!({"error":format!("{e:#}")}).to_string(),
        Err(_) => json!({"error":"引擎出现异常"}).to_string(),
    }
}
/// # Safety
/// The caller owns a NUL-terminated UTF-8 command and must free the returned pointer once.
#[no_mangle]
pub unsafe extern "C" fn twin_call(input: *const c_char) -> *mut c_char {
    if input.is_null() {
        return std::ptr::null_mut();
    }
    CString::new(call(CStr::from_ptr(input).to_bytes()))
        .unwrap()
        .into_raw()
}
/// # Safety
/// Only pass a pointer returned by twin_call, exactly once.
#[no_mangle]
pub unsafe extern "C" fn twin_free(p: *mut c_char) {
    if !p.is_null() {
        drop(CString::from_raw(p))
    }
}
