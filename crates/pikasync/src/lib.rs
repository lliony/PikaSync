mod assets;
mod files;
mod peer;
mod storage;
mod transfer;
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, DefaultBodyLimit, Path, State},
    http::{HeaderMap, StatusCode},
    response::{
        Html, IntoResponse, Response,
        sse::{Event, Sse},
    },
    routing::{delete, get, post, put},
};
pub use files::{MAX_SIZE, Source, plain as is_plain, root as checked_directory};
use futures_util::StreamExt;
pub use peer::Peer;
use qrcode::{QrCode, render::svg};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener},
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
pub use storage::segment as valid_segment;
use storage::{BLOCK, Batch, Entry};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio_util::sync::CancellationToken;
use transfer::{cancel, cancel_key, chunk, complete, create, query};
type Shared = Arc<Core>;
type Api<T> = std::result::Result<T, (StatusCode, String)>;
fn bad(_: impl std::fmt::Display) -> (StatusCode, String) {
    (
        StatusCode::BAD_REQUEST,
        "请求失败，请检查文件、空间和连接".into(),
    )
}
fn forbidden() -> (StatusCode, String) {
    (StatusCode::FORBIDDEN, "请重新配对".into())
}
fn id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}
#[derive(Clone, Deserialize)]
pub struct Share {
    pub path: PathBuf,
    pub name: String,
    pub thumb: Option<PathBuf>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum FilePolicy {
    #[serde(rename = "media")]
    MediaOnly,
    #[serde(rename = "any")]
    AnyFile,
}

#[derive(Clone, Debug)]
pub struct ServiceOptions {
    pub policy: FilePolicy,
    pub device_name: String,
    pub inbox_dir: Option<String>,
    pub date_subdir: bool,
    pub dedup: bool,
    pub preferred_port: Option<u16>,
    pub pin_pairing: bool,
    pub mdns_service: &'static str,
}

impl Default for ServiceOptions {
    fn default() -> Self {
        Self {
            policy: FilePolicy::MediaOnly,
            device_name: "PikaFolio 电脑".into(),
            inbox_dir: Some("快传收件箱".into()),
            date_subdir: true,
            dedup: true,
            preferred_port: None,
            pin_pairing: false,
            mdns_service: "_pikafolio._tcp.local.",
        }
    }
}

fn clean(name: &str, fallback: &str) -> String {
    let mut result = String::new();
    for c in name.trim().chars().filter(|c| !c.is_control()) {
        if result.len() + c.len_utf8() > 60 {
            break;
        }
        result.push(c);
    }
    if result.trim().is_empty() {
        fallback.into()
    } else {
        result.trim().into()
    }
}

impl ServiceOptions {
    pub fn pikasync(device_name: impl AsRef<str>) -> Self {
        Self {
            policy: FilePolicy::AnyFile,
            device_name: clean(device_name.as_ref(), "PikaSync"),
            inbox_dir: None,
            date_subdir: false,
            dedup: false,
            preferred_port: Some(53317),
            pin_pairing: true,
            mdns_service: "_pikasync._tcp.local.",
        }
    }
    fn validate(&self) -> Result<()> {
        ensure!(
            self.inbox_dir.as_deref().is_none_or(storage::segment),
            "收件箱目录名无效"
        );
        Ok(())
    }
}

#[derive(Clone)]
struct Published {
    id: String,
    name: String,
    source: Source,
    thumb: Option<Source>,
}

fn snapshot(shares: Vec<Share>, policy: FilePolicy) -> Result<Vec<Published>> {
    ensure!(shares.len() <= 10000, "文件数量超过 10000");
    shares
        .into_iter()
        .map(|s| {
            ensure!(storage::valid(&s.name, policy), "文件名或类型不合法");
            Ok(Published {
                id: id(),
                name: s.name,
                source: Source::snapshot(s.path)?,
                thumb: s.thumb.map(Source::snapshot).transpose()?,
            })
        })
        .collect()
}

fn pin() -> String {
    format!("{:06}", uuid::Uuid::new_v4().as_fields().0 % 1_000_000)
}

struct Invite {
    secret: String,
    pin: String,
    created: Instant,
}
impl Default for Invite {
    fn default() -> Self {
        Self {
            secret: id(),
            pin: pin(),
            created: Instant::now(),
        }
    }
}
impl Invite {
    fn seconds(&self) -> u64 {
        if self.secret.is_empty() {
            return 0;
        }
        120u64.saturating_sub(self.created.elapsed().as_secs())
    }
    fn qr(&self, address: &str) -> Result<String> {
        Ok(QrCode::new(format!("http://{address}/#{}", self.secret))?
            .render::<svg::Color>()
            .build())
    }
}

struct Ticket {
    session: u64,
    secure: bool,
    version: u64,
    key: String,
    created: Instant,
}

#[derive(Default)]
struct Pair {
    invite: Invite,
    session_id: u64,
    token: String,
    name: String,
    code: String,
    approved: bool,
    upload: bool,
    download: bool,
    secure: bool,
    pending: Option<Instant>,
    attempts: Vec<(IpAddr, Instant)>,
    target: Option<PathBuf>,
    transfers: transfer::Transfers,
    shares: Vec<Published>,
    shares_version: u64,
    tickets: HashMap<String, Ticket>,
    cancel: CancellationToken,
    shares_cancel: CancellationToken,
    sending: Option<tokio::task::AbortHandle>,
    outgoing: Option<peer::Outgoing>,
}

impl Pair {
    fn revoke(&mut self) {
        self.session_id += 1;
        self.cancel.cancel();
        self.shares_cancel.cancel();
        self.cancel = CancellationToken::new();
        self.shares_cancel = self.cancel.child_token();
        self.transfers = Default::default();
        self.tickets.clear();
        self.token.clear();
        self.name.clear();
        self.code.clear();
        self.pending = None;
        self.approved = false;
        self.secure = false;
        self.download = false;
        self.upload = false;
        self.outgoing = None;
        if let Some(task) = self.sending.take() {
            task.abort();
        }
    }

    fn limited(&self, ip: IpAddr) -> bool {
        self.attempts.len() >= 15
            || self.attempts.iter().filter(|(addr, _)| *addr == ip).count() >= 5
    }
}

struct Core {
    options: ServiceOptions,
    port_fallback: bool,
    history: Mutex<Vec<String>>,
    db: PathBuf,
    pair: Mutex<Pair>,
    cert: Vec<u8>,
    tls: u16,
    storage: Mutex<()>,
    peers: Mutex<HashMap<String, peer::Peer>>,
    message: Mutex<String>,
    imported: Box<dyn Fn(Vec<PathBuf>) + Send + Sync>,
    progress: Mutex<(u64, u64)>,
}
impl Core {
    fn lock(&self) -> MutexGuard<'_, Pair> {
        let mut p = self.pair.lock().unwrap();
        if p.pending
            .is_some_and(|start| start.elapsed().as_secs() >= 120)
        {
            p.revoke();
        }
        p.transfers.expire();
        p
    }
    fn record(&self, message: String) {
        let now = chrono::Local::now().format("%H:%M:%S");
        let mut log = self.history.lock().unwrap();
        log.insert(0, format!("{now} · {message}"));
        log.truncate(30);
        drop(log);
        *self.message.lock().unwrap() = message;
    }
}
#[derive(Clone)]
struct Web {
    core: Shared,
    secure: bool,
}
impl Web {
    fn session(&self, h: &HeaderMap) -> Api<MutexGuard<'_, Pair>> {
        let p = self.core.lock();
        if !p.token.is_empty()
            && p.secure == self.secure
            && h.get("authorization")
                .is_some_and(|v| v == format!("Bearer {}", p.token).as_str())
        {
            Ok(p)
        } else {
            Err(forbidden())
        }
    }

    fn auth(&self, h: &HeaderMap, upload: bool) -> Api<MutexGuard<'_, Pair>> {
        let p = self.session(h)?;
        if p.approved
            && if upload {
                p.upload
            } else {
                p.download && !self.secure
            }
        {
            Ok(p)
        } else {
            Err(forbidden())
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Request {
    name: String,
    #[serde(default)]
    secret: String,
    #[serde(default)]
    pin: String,
}

async fn pair(
    State(w): State<Web>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    request: Result<Json<Request>, axum::extract::rejection::JsonRejection>,
) -> Api<Json<Value>> {
    let ip = addr.ip();
    let mut p = w.core.lock();
    p.attempts.retain(|(_, time)| time.elapsed().as_secs() < 60);
    if p.limited(ip) {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "请求过于频繁，请稍后再试".into(),
        ));
    }
    let allowed = p.token.is_empty()
        && p.sending.is_none()
        && p.outgoing.is_none()
        && request.as_ref().is_ok_and(|Json(r)| {
            w.secure
                || (p.invite.seconds() > 0
                    && match (r.secret.is_empty(), r.pin.is_empty()) {
                        (false, true) => r.secret == p.invite.secret,
                        (true, false) => w.core.options.pin_pairing && r.pin == p.invite.pin,
                        _ => false,
                    })
        });
    if w.secure || !allowed {
        p.attempts.push((ip, Instant::now()));
        if p.limited(ip) && !p.invite.pin.is_empty() {
            p.invite.pin = pin();
        }
    }
    let Json(r) = request.map_err(|e| (e.status(), "配对请求格式或大小不正确".into()))?;
    if !allowed {
        return Err(forbidden());
    }
    p.invite.secret.clear();
    p.invite.pin.clear();
    p.session_id += 1;
    p.token = id();
    p.pending = Some(Instant::now());
    p.name = clean(&r.name, &addr.to_string());
    p.secure = w.secure;
    p.code = id()[..6].to_uppercase();
    Ok(Json(json!({"token":p.token,"code":p.code})))
}

async fn info(State(w): State<Web>) -> Json<Value> {
    let o = &w.core.options;
    Json(json!({"policy":o.policy,"device_name":o.device_name,"pin_pairing":o.pin_pairing}))
}

async fn status(State(w): State<Web>, h: HeaderMap) -> Api<Json<Value>> {
    let p = w.session(&h)?;
    let o = &w.core.options;
    Ok(Json(
        json!({"approved":p.approved,"upload":p.upload,"download":p.download,
        "count":if p.download {p.shares.len()} else {0},
        "policy":o.policy,"shares_version":p.shares_version,"device_name":o.device_name}),
    ))
}

async fn listing(State(w): State<Web>, h: HeaderMap) -> Api<Json<Value>> {
    let (shares, token) = {
        let p = w.auth(&h, false)?;
        (p.shares.clone(), p.shares_cancel.clone())
    };
    tokio::task::spawn_blocking(move || {
        let mut items = Vec::with_capacity(shares.len());
        for s in shares {
            if token.is_cancelled() {
                return Err(forbidden());
            }
            // 网页首屏使用发布时大小，读取时仍逐项校验文件身份和长度。
            let size = if h.contains_key("x-share-snapshot") {
                s.source.size
            } else {
                let Ok(size) = s.source.current_size() else {
                    continue;
                };
                size
            };
            items.push(json!({"id":s.id,"name":s.name,"thumb":s.thumb.is_some(),"size":size}));
        }
        Ok(Json(Value::Array(items)))
    })
    .await
    .map_err(bad)?
}

async fn ticket(
    State(w): State<Web>,
    h: HeaderMap,
    Path(key): Path<String>,
    _: Bytes,
) -> Api<Json<String>> {
    let mut p = w.auth(&h, false)?;
    let version = p.shares_version;
    p.tickets
        .retain(|_, t| t.version == version && t.created.elapsed().as_secs() < 60);
    if p.tickets.len() >= 32 {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "请先确认浏览器中等待下载的文件".into(),
        ));
    }
    if !p.shares.iter().any(|s| s.id == key) {
        return Err(forbidden());
    }
    let tag = id();
    let t = Ticket {
        session: p.session_id,
        secure: w.secure,
        version: p.shares_version,
        key,
        created: Instant::now(),
    };
    p.tickets.insert(tag.clone(), t);
    Ok(Json(tag))
}

fn lookup(p: &Pair, key: &str) -> Api<(Published, CancellationToken)> {
    let s = p
        .shares
        .iter()
        .find(|s| s.id == key)
        .ok_or_else(forbidden)?;
    Ok((s.clone(), p.shares_cancel.clone()))
}

async fn download(state: State<Web>, h: HeaderMap, tag: Path<String>) -> Api<Response> {
    ticket_stream(state, h, tag, true).await
}

// 下载器可能先探测大小，只有实际 GET 才消耗一次性票据。
async fn probe(state: State<Web>, h: HeaderMap, tag: Path<String>) -> Api<Response> {
    ticket_stream(state, h, tag, false).await
}

async fn ticket_stream(
    State(w): State<Web>,
    h: HeaderMap,
    Path(tag): Path<String>,
    consume: bool,
) -> Api<Response> {
    let (s, cancel) = {
        let mut p = w.core.lock();
        let t = p.tickets.get(&tag).ok_or_else(forbidden)?;
        if t.session != p.session_id
            || t.secure != w.secure
            || t.version != p.shares_version
            || t.created.elapsed().as_secs() >= 60
            || !p.approved
            || !p.download
            || w.secure
        {
            return Err(forbidden());
        }
        let result = lookup(&p, &t.key)?;
        if consume {
            p.tickets.remove(&tag);
        }
        result
    };
    stream(s, cancel, h, "original".into()).await
}

async fn file(
    State(w): State<Web>,
    h: HeaderMap,
    Path((key, kind)): Path<(String, String)>,
) -> Api<Response> {
    let (s, cancel) = {
        let p = w.auth(&h, false)?;
        lookup(&p, &key)?
    };
    stream(s, cancel, h, kind).await
}

async fn stream(
    s: Published,
    cancel: CancellationToken,
    h: HeaderMap,
    kind: String,
) -> Api<Response> {
    let source = match kind.as_str() {
        "thumb" => s.thumb.ok_or_else(forbidden)?,
        "original" => s.source,
        _ => return Err(forbidden()),
    };
    let len = source.size;
    let (file, modified) = tokio::task::spawn_blocking(move || {
        let file = source.open()?;
        let modified = file
            .metadata()?
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
        Ok::<_, anyhow::Error>((file, modified))
    })
    .await
    .map_err(bad)?
    .map_err(|_| {
        (
            StatusCode::BAD_REQUEST,
            "源文件不可用或已更改，请在电脑上重新共享".into(),
        )
    })?;
    if cancel.is_cancelled() {
        return Err(forbidden());
    }
    let mut f = tokio::fs::File::from_std(file);
    let mut res = Response::builder()
        .header("accept-ranges", "bytes")
        .header("content-type", "application/octet-stream")
        .header(
            "content-disposition",
            format!(
                "attachment; filename*=UTF-8''{}",
                percent_encoding::utf8_percent_encode(
                    s.name.rsplit('/').next().unwrap(),
                    percent_encoding::NON_ALPHANUMERIC
                )
            ),
        );
    // 只有当前授权、共享快照和文件身份均通过校验后，才允许复用原图。
    if kind == "original"
        && !h.contains_key("range")
        && let Some(modified) = modified
    {
        let tag = format!(r#"W/"{}-{}-{}""#, s.id, len, modified.as_nanos());
        if h.get("if-none-match").is_some_and(|v| v == tag.as_str()) {
            return Response::builder()
                .status(StatusCode::NOT_MODIFIED)
                .header("etag", tag)
                .body(Body::empty())
                .map_err(bad);
        }
        res = res.header("etag", tag);
    }
    let mut count = len;
    if let Some(r) = h.get("range") {
        let err = || (StatusCode::RANGE_NOT_SATISFIABLE, "范围无效".into());
        let (a, b) = r
            .to_str()
            .ok()
            .and_then(|v| v.strip_prefix("bytes="))
            .and_then(|v| v.split_once('-'))
            .ok_or_else(err)?;
        let start = a.parse::<u64>().map_err(|_| err())?;
        let end = if b.is_empty() {
            len.saturating_sub(1)
        } else {
            b.parse::<u64>()
                .map_err(|_| err())?
                .min(len.saturating_sub(1))
        };
        if start > end || start >= len {
            return Err(err());
        }
        f.seek(std::io::SeekFrom::Start(start)).await.map_err(bad)?;
        count = end - start + 1;
        res = res
            .status(206)
            .header("content-range", format!("bytes {start}-{end}/{len}"));
    }

    let body = tokio_util::io::ReaderStream::with_capacity(
        f.take(count),
        count.clamp(1, 128 * 1024) as usize,
    )
    .take_until(cancel.cancelled_owned());
    res.header("content-length", count)
        .body(Body::from_stream(body))
        .map_err(bad)
}
async fn events(State(w): State<Web>, h: HeaderMap) -> Api<Response> {
    let cancel = w.auth(&h, true)?.cancel.clone();
    Ok(Sse::new(
        tokio_stream::wrappers::IntervalStream::new(tokio::time::interval(Duration::from_secs(1)))
            .map(move |_| {
                Ok::<_, std::convert::Infallible>(
                    Event::default().data(json!(*w.core.progress.lock().unwrap()).to_string()),
                )
            })
            .take_until(cancel.cancelled_owned()),
    )
    .into_response())
}
fn router(core: Shared, secure: bool) -> Router {
    let api = Router::new()
        .route("/info", get(info))
        .route("/pair", post(pair))
        .route("/status", get(status))
        .route(
            "/transfers",
            post(create).layer(DefaultBodyLimit::max(16 << 20)),
        )
        .route("/transfers/by-key/{key}", delete(cancel_key))
        .route("/transfers/{batch}", get(query).delete(cancel))
        .route(
            "/transfers/{batch}/files/{file}/chunks/{i}",
            put(chunk).layer(DefaultBodyLimit::max(BLOCK as usize)),
        )
        .route("/transfers/{batch}/complete", post(complete))
        .route("/shares/current", get(listing))
        .route("/shares/current/files/{key}/{kind}", get(file))
        .route("/shares/current/ticket/{key}", post(ticket))
        .route("/download/{tag}", get(download).head(probe))
        .route("/events", get(events));
    Router::new()
        .nest("/api/v1", api)
        .route(
            "/",
            get(|| async { Html(include_str!("../web/index.html")) }),
        )
        .route("/manifest.webmanifest", get(assets::manifest))
        .route("/icon.svg", get(assets::icon))
        .route("/apple-touch-icon.png", get(assets::apple))
        .route(
            "/identity",
            get(|State(w): State<Web>| async move {
                Json(
                    json!({"cert":w.core.cert,"port":w.core.tls,"name":w.core.options.device_name}),
                )
            }),
        )
        .layer(DefaultBodyLimit::max(64 << 10))
        .layer(axum::middleware::map_response(
            |mut r: Response| async move {
                r.headers_mut()
                    .insert("cache-control", "no-store".parse().unwrap());
                r.headers_mut()
                    .insert("x-frame-options", "DENY".parse().unwrap());
                r
            },
        ))
        .with_state(Web { core, secure })
}
pub fn addresses() -> Vec<Ipv4Addr> {
    let mut ips = vec![];
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if let std::net::IpAddr::V4(ip) = i.ip()
            && ip.is_private()
            && !ips.contains(&ip)
        {
            ips.push(ip)
        }
    }
    ips
}
pub struct Service {
    core: Shared,
    handles: [axum_server::Handle<std::net::SocketAddr>; 2],
    mdns: Option<mdns_sd::ServiceDaemon>,
    pub address: String,
    pub qr: String,
    pub fingerprint: String,
}
impl Drop for Service {
    fn drop(&mut self) {
        self.core.lock().revoke();
        for h in &self.handles {
            h.shutdown()
        }
        if let Some(d) = &self.mdns {
            let _ = d.shutdown();
        }
    }
}
impl Service {
    pub async fn start(
        ip: Ipv4Addr,
        target: Option<PathBuf>,
        db: PathBuf,
        shares: Vec<Share>,
        imported: impl Fn(Vec<PathBuf>) + Send + Sync + 'static,
    ) -> Result<Self> {
        Self::start_with_options(ip, target, db, shares, ServiceOptions::default(), imported).await
    }

    pub async fn start_with_options(
        ip: Ipv4Addr,
        target: Option<PathBuf>,
        db: PathBuf,
        shares: Vec<Share>,
        mut options: ServiceOptions,
        imported: impl Fn(Vec<PathBuf>) + Send + Sync + 'static,
    ) -> Result<Self> {
        ensure!(ip.is_private() || ip.is_loopback());
        options.validate()?;
        options.device_name = clean(&options.device_name, "PikaSync");
        let target = target.as_deref().map(files::root).transpose()?;
        let shares = snapshot(shares, options.policy)?;
        let port = options.preferred_port.unwrap_or_default();
        let (http, port_fallback) = match TcpListener::bind((ip, port)) {
            Ok(http) => (http, false),
            Err(e) if port != 0 && e.kind() == std::io::ErrorKind::AddrInUse => {
                (TcpListener::bind((ip, 0))?, true)
            }
            Err(e) => return Err(e.into()),
        };
        let tls = TcpListener::bind((ip, 0))?;
        http.set_nonblocking(true)?;
        tls.set_nonblocking(true)?;
        let address = http.local_addr()?.to_string();
        let key = rcgen::generate_simple_self_signed(vec![ip.to_string()])?;
        let cert = key.cert.der().to_vec();
        let fingerprint = peer::fingerprint(&cert);
        // 宿主工作区可能同时启用 ring 与 aws-lc-rs，启动 TLS 前显式安装默认提供方。
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let config = axum_server::tls_rustls::RustlsConfig::from_der(
            vec![cert.clone()],
            key.signing_key.serialize_der(),
        )
        .await?;

        let core = Arc::new(Core {
            options,
            port_fallback,
            db,
            cert,
            history: Default::default(),
            pair: Mutex::new(Pair {
                target,
                shares,
                ..Default::default()
            }),
            storage: Default::default(),
            tls: tls.local_addr()?.port(),
            peers: Default::default(),
            message: Default::default(),
            progress: Default::default(),
            imported: Box::new(imported),
        });
        let qr = core.pair.lock().unwrap().invite.qr(&address)?;
        let handles = [axum_server::Handle::new(), axum_server::Handle::new()];
        let plain = axum_server::from_tcp(http)?.handle(handles[0].clone());
        let encrypted = axum_server::from_tcp_rustls(tls, config)?.handle(handles[1].clone());
        let a = router(core.clone(), false);
        let b = router(core.clone(), true);
        tokio::spawn(async move {
            let _ = plain
                .serve(a.into_make_service_with_connect_info::<SocketAddr>())
                .await;
        });
        tokio::spawn(async move {
            let _ = encrypted
                .serve(b.into_make_service_with_connect_info::<SocketAddr>())
                .await;
        });
        let mdns = peer::discover(&core, &address).ok();
        Ok(Self {
            core,
            handles,
            mdns,
            address,
            qr,
            fingerprint,
        })
    }

    pub fn refresh_qr(&mut self) -> Result<()> {
        let mut pair = self.core.lock();
        ensure!(pair.token.is_empty(), "已有设备申请连接");
        let invite = Invite::default();
        self.qr = invite.qr(&self.address)?;
        pair.invite = invite;
        Ok(())
    }

    pub fn add_shares(&self, incoming: Vec<Share>) -> Result<usize> {
        let mut seen: HashSet<_> = self
            .core
            .lock()
            .shares
            .iter()
            .map(|s| s.source.path.clone())
            .collect();
        let fresh = incoming
            .into_iter()
            .filter(|s| seen.insert(s.path.clone()))
            .collect();
        let mut incoming = snapshot(fresh, self.core.options.policy)?;
        let mut p = self.core.lock();
        let existing: HashSet<_> = p.shares.iter().map(|s| &s.source.path).collect();
        incoming.retain(|s| !existing.contains(&s.source.path));
        let added = incoming.len();
        ensure!(added + p.shares.len() <= 10000, "文件数量超过 10000");
        if added > 0 {
            p.shares.extend(incoming);
            p.shares_version += 1;
            self.core.record(format!("已添加 {added} 个待传文件"));
        } else {
            self.core.record("所选文件已在待传列表中".into());
        }
        if self.core.options.policy == FilePolicy::MediaOnly
            && p.approved
            && !p.secure
            && !p.shares.is_empty()
        {
            p.download = true;
        }
        Ok(added)
    }

    pub fn set_shares(&self, shares: Vec<Share>) -> Result<()> {
        let shares = snapshot(shares, self.core.options.policy)?;
        let mut p = self.core.lock();
        p.shares_cancel.cancel();
        p.shares_cancel = p.cancel.child_token();
        p.tickets.clear();
        p.shares_version += 1;
        p.shares = shares;
        if self.core.options.policy == FilePolicy::MediaOnly && p.approved && !p.secure {
            p.download = !p.shares.is_empty();
        }
        Ok(())
    }

    pub fn set_target(&self, target: Option<PathBuf>) -> Result<()> {
        let target = target.as_deref().map(files::root).transpose()?;
        let mut p = self.core.lock();
        ensure!(!p.transfers.busy(), "正在传输，请稍后修改接收目录");
        p.target = target;
        Ok(())
    }

    pub fn disconnect(&mut self) -> Result<()> {
        self.reset(None)
    }

    pub fn reject(&mut self, code: &str) -> Result<()> {
        self.reset(Some(code))
    }

    fn reset(&mut self, code: Option<&str>) -> Result<()> {
        let invite = Invite::default();
        let qr = invite.qr(&self.address)?;
        let mut p = self.core.lock();
        if let Some(code) = code {
            ensure!(p.pending.is_some() && p.code == code, "配对申请已过期");
        }
        p.revoke();
        p.invite = invite;
        self.qr = qr;
        *self.core.progress.lock().unwrap() = (0, 0);
        self.core.record(
            if code.is_some() {
                "已拒绝连接"
            } else {
                "已断开连接"
            }
            .into(),
        );
        Ok(())
    }

    pub fn approve(&self, code: &str, upload: bool, download: bool) -> Result<()> {
        let mut p = self.core.lock();
        ensure!(
            p.pending.is_some() && code == p.code && !p.approved,
            "配对申请已过期"
        );
        p.upload = upload && p.target.is_some();
        p.download = download
            && !p.secure
            && (self.core.options.policy == FilePolicy::AnyFile || !p.shares.is_empty());
        ensure!(p.upload || p.download, "无可授权内容");
        p.approved = true;
        p.pending = None;
        Ok(())
    }

    pub fn peer_list(&self) -> Vec<Peer> {
        let mut peers: Vec<_> = self.core.peers.lock().unwrap().values().cloned().collect();
        peers.sort_by(|a, b| a.address.cmp(&b.address));
        peers
    }

    pub fn status(&self) -> Value {
        let c = &self.core;
        let p = c.lock();
        let peers: HashMap<_, _> = c
            .peers
            .lock()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.address.clone()))
            .collect();
        let seconds = p.invite.seconds();
        json!({"history":*c.history.lock().unwrap(),"name":p.name,"code":p.code,"secure":p.secure,"approved":p.approved,
            "seconds":seconds,"peers":peers,"peer_list":self.peer_list(),"message":*c.message.lock().unwrap(),
            "progress":*c.progress.lock().unwrap(),"paths":p.transfers.paths,"count":p.shares.len(),"receive":p.target.is_some(),
            "pin":if c.options.pin_pairing && seconds > 0 {p.invite.pin.as_str()} else {""},
            "outgoing":p.outgoing.is_some(),"download":p.download,
            "port_fallback":c.port_fallback,"sending":p.sending.is_some(),"policy":c.options.policy,"device_name":c.options.device_name})
    }
}
#[cfg(test)]
mod tests;
