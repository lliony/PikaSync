use super::*;
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::net::SocketAddrV4;
#[derive(Clone, Serialize)]
pub struct Peer {
    pub address: String,
    pub name: String,
}

pub fn fingerprint(cert: &[u8]) -> String {
    format!("{:x}", Sha256::digest(cert))[..12].to_uppercase()
}

fn remote_ip(ip: Ipv4Addr, bound: Ipv4Addr, local: &[Ipv4Addr]) -> bool {
    ip.is_private() && ip != bound && !local.contains(&ip)
}

#[test]
fn nearby_excludes_bound_and_other_local_interfaces() {
    let bound = Ipv4Addr::new(192, 168, 1, 10);
    let wifi = Ipv4Addr::new(10, 0, 0, 8);
    assert!(!remote_ip(bound, bound, &[]));
    assert!(!remote_ip(wifi, bound, &[bound, wifi]));
    assert!(remote_ip(
        Ipv4Addr::new(192, 168, 1, 11),
        bound,
        &[bound, wifi]
    ));
    assert!(!remote_ip(Ipv4Addr::LOCALHOST, bound, &[]));
}

pub fn discover(core: &Shared, address: &str) -> Result<ServiceDaemon> {
    let addr: SocketAddrV4 = address.parse()?;
    let d = ServiceDaemon::new()?;
    let ty = core.options.mdns_service;
    let name = format!("Pika-{}", &id()[..6]);
    let info = ServiceInfo::new(
        ty,
        &name,
        &format!("{name}.local."),
        addr.ip().to_string(),
        addr.port(),
        HashMap::from([("name".into(), core.options.device_name.clone())]),
    )?;
    let own = info.get_fullname().to_owned();
    let rx = d.browse(ty)?;
    d.register(info)?;
    let weak = Arc::downgrade(core);
    std::thread::spawn(move || {
        while let Ok(event) = rx.recv() {
            let Some(c) = weak.upgrade() else { break };
            match event {
                ServiceEvent::ServiceResolved(i) if i.get_fullname() != own => {
                    let local = addresses();
                    let mut peers = c.peers.lock().unwrap();
                    peers.remove(i.get_fullname());
                    if let Some(ip) = i
                        .get_addresses_v4()
                        .into_iter()
                        .find(|a| remote_ip(*a, *addr.ip(), &local))
                        && i.get_port() != 0
                    {
                        let address = format!("{ip}:{}", i.get_port());
                        let name =
                            clean(i.get_property_val_str("name").unwrap_or_default(), &address);
                        peers.insert(i.get_fullname().to_owned(), Peer { address, name });
                    }
                }
                ServiceEvent::ServiceRemoved(_, name) => {
                    c.peers.lock().unwrap().remove(&name);
                }
                _ => {}
            }
        }
    });
    Ok(d)
}
use reqwest::Client;
use tokio::task::JoinSet;
fn client() -> reqwest::ClientBuilder {
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(6))
        .timeout(Duration::from_secs(180))
}

pub(super) struct Outgoing {
    cert: Vec<u8>,
    pair: Value,
    retry: Option<Retry>,
}

#[derive(Clone)]
struct Retry {
    fingerprint: [u8; 32],
    key: String,
    batch: Option<String>,
}

impl Service {
    pub fn send(&self, address: String, pin: String) -> Result<()> {
        let mut p = self.core.lock();
        let shares = p.shares.clone();
        self.launch(&mut p, address, pin, shares)
    }

    pub fn send_files(&self, address: String, pin: String, shares: Vec<Share>) -> Result<()> {
        let shares = snapshot(shares, self.core.options.policy)?;
        self.launch(&mut self.core.lock(), address, pin, shares)
    }

    fn launch(
        &self,
        p: &mut Pair,
        address: String,
        pin: String,
        shares: Vec<Published>,
    ) -> Result<()> {
        let address: SocketAddrV4 = address.parse()?;
        ensure!(
            address.port() != 0 && (address.ip().is_private() || address.ip().is_loopback()),
            "请输入局域网地址"
        );
        let pin = pin.trim().to_ascii_uppercase();
        ensure!(
            pin.len() == 12 && pin.bytes().all(|b| b.is_ascii_hexdigit()),
            "请输入 12 位设备指纹"
        );
        ensure!(!shares.is_empty(), "请先选择文件");
        ensure!(p.token.is_empty(), "请先断开当前连接");
        ensure!(p.sending.is_none(), "已有发送任务");
        ensure!(
            p.outgoing
                .as_ref()
                .is_none_or(|o| fingerprint(&o.cert) == pin),
            "请先断开当前连接"
        );
        let c = self.core.clone();
        let session = p.session_id;
        *c.message.lock().unwrap() = "正在连接".into();
        p.sending = Some(
            tokio::spawn(async move {
                let result = send(&c, session, address, pin, shares).await;
                let mut p = c.lock();
                if p.session_id != session {
                    return;
                }
                p.sending = None;
                c.record(match result {
                    Ok(n) => {
                        if let Some(o) = &mut p.outgoing {
                            o.retry = None;
                        }
                        format!("发送完成 · 对方新增 {n} 个文件")
                    }
                    Err(e) => {
                        if e.downcast_ref::<reqwest::Error>().is_some_and(|err| {
                            matches!(
                                err.status(),
                                Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
                            )
                        }) {
                            p.outgoing = None;
                        }
                        format!("发送失败 · {e}")
                    }
                });
            })
            .abort_handle(),
        );
        Ok(())
    }
}

fn current(c: &Core, session: u64) -> Result<MutexGuard<'_, Pair>> {
    let p = c.lock();
    ensure!(p.session_id == session && p.sending.is_some(), "发送已取消");
    Ok(p)
}

pub(super) async fn policy(client: &Client, api: &str) -> Result<FilePolicy> {
    let uri = reqwest::Url::parse(api)?;
    ensure!(uri.scheme() == "https", "必须通过 TLS 核对文件策略");
    let response = client.get(format!("{api}/info")).send().await?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(FilePolicy::MediaOnly);
    }
    #[derive(Deserialize)]
    struct Info {
        policy: FilePolicy,
    }
    Ok(response.error_for_status()?.json::<Info>().await?.policy)
}

async fn send(
    c: &Shared,
    session: u64,
    address: SocketAddrV4,
    pin: String,
    shares: Vec<Published>,
) -> Result<usize> {
    #[derive(Deserialize)]
    struct Identity {
        cert: Vec<u8>,
        port: u16,
    }
    let mut response = client()
        .build()?
        .get(format!("http://{address}/identity"))
        .send()
        .await?
        .error_for_status()?;
    let mut buf = vec![];
    while let Some(chunk) = response.chunk().await? {
        ensure!(buf.len() + chunk.len() < 32768);
        buf.extend_from_slice(&chunk)
    }
    let identity: Identity = serde_json::from_slice(&buf)?;
    ensure!(
        identity.port != 0 && fingerprint(&identity.cert) == pin,
        "接收方指纹不匹配"
    );
    let client = client()
        .tls_certs_only([reqwest::Certificate::from_der(&identity.cert)?])
        .build()?;
    let api = format!("https://{}:{}/api/v1", address.ip(), identity.port);

    let remote = policy(&client, &api).await?;
    let shares = if remote == FilePolicy::MediaOnly && c.options.policy == FilePolicy::AnyFile {
        tokio::task::spawn_blocking(move || {
            for s in &shares {
                ensure!(
                    storage::media(&s.name)
                        && storage::check_header(&mut s.source.open()?, &s.name).is_ok(),
                    "对方仅支持接收照片和视频"
                );
            }
            Ok::<_, anyhow::Error>(shares)
        })
        .await??
    } else {
        shares
    };
    let existing = current(c, session)?
        .outgoing
        .as_ref()
        .filter(|o| o.cert == identity.cert)
        .map(|o| o.pair.clone());
    let r = if let Some(pair) = existing {
        pair
    } else {
        let pair: Value = client
            .post(format!("{api}/pair"))
            .json(&Request {
                name: c.options.device_name.clone(),
                secret: String::new(),
                pin: String::new(),
            })
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        current(c, session)?.outgoing = Some(Outgoing {
            cert: identity.cert,
            pair: pair.clone(),
            retry: None,
        });
        pair
    };
    let token = r["token"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("配对响应无效"))?;
    *c.message.lock().unwrap() = format!("请在接收端核对 {} 并允许接收", r["code"]);
    let start = Instant::now();
    loop {
        ensure!(start.elapsed().as_secs() < 120, "等待确认超时");
        tokio::time::sleep(Duration::from_millis(500)).await;
        let status: Value = client
            .get(format!("{api}/status"))
            .bearer_auth(token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        if status["upload"] == true {
            break;
        }
    }
    *c.message.lock().unwrap() = "计算文件摘要".into();
    let cancel = current(c, session)?.cancel.clone();
    let (entries, shares) = tokio::task::spawn_blocking(move || {
        let mut entries = Vec::with_capacity(shares.len());
        for s in &shares {
            ensure!(!cancel.is_cancelled(), "发送已取消");
            entries.push(Entry {
                name: s.name.clone(),
                size: s.source.size,
                hash: storage::hash_while(&mut s.source.open()?, || !cancel.is_cancelled())?,
            });
        }
        Ok::<_, anyhow::Error>((entries, shares))
    })
    .await??;
    let fingerprint = Sha256::digest(serde_json::to_vec(&entries)?).into();
    let previous = current(c, session)?
        .outgoing
        .as_ref()
        .unwrap()
        .retry
        .clone();
    let retry = if let Some(ref retry) = previous
        && retry.fingerprint == fingerprint
    {
        retry.clone()
    } else {
        if let Some(old) = previous {
            let response = client
                .delete(format!("{api}/transfers/by-key/{}", old.key))
                .bearer_auth(token)
                .send()
                .await?;
            if response.status() != StatusCode::NOT_FOUND {
                response.error_for_status()?;
            }
        }
        let retry = Retry {
            fingerprint,
            key: id(),
            batch: None,
        };
        current(c, session)?.outgoing.as_mut().unwrap().retry = Some(retry.clone());
        retry
    };

    #[derive(Deserialize)]
    struct Plan {
        id: String,
        files: Vec<Offset>,
        #[serde(default)]
        done: bool,
        #[serde(default)]
        count: usize,
    }
    #[derive(Deserialize)]
    struct Offset {
        id: String,
        offset: u64,
    }
    let mut active = None;
    if let Some(batch) = retry.batch {
        let response = client
            .get(format!("{api}/transfers/{batch}"))
            .bearer_auth(token)
            .send()
            .await?;
        if response.status() != StatusCode::NOT_FOUND {
            active = Some(response.error_for_status()?.json::<Plan>().await?);
        }
    }
    let plan = if let Some(plan) = active {
        plan
    } else {
        client
            .post(format!("{api}/transfers"))
            .bearer_auth(token)
            .header("X-Batch-Key", &retry.key)
            .json(&entries)
            .send()
            .await?
            .error_for_status()?
            .json::<Plan>()
            .await?
    };
    if plan.done {
        return Ok(plan.count);
    }
    current(c, session)?
        .outgoing
        .as_mut()
        .unwrap()
        .retry
        .as_mut()
        .unwrap()
        .batch = Some(plan.id.clone());
    ensure!(plan.files.len() == entries.len());
    ensure!(
        plan.files
            .iter()
            .zip(&entries)
            .all(|(slot, e)| slot.offset == e.size
                || (slot.offset < e.size && slot.offset.is_multiple_of(BLOCK))),
        "对方返回的断点无效"
    );
    let url = format!("{api}/transfers/{}", plan.id);
    *c.progress.lock().unwrap() = (
        plan.files.iter().map(|e| e.offset).sum(),
        entries.iter().map(|e| e.size).sum(),
    );
    *c.message.lock().unwrap() = "正在发送".into();
    let mut pool = JoinSet::new();
    for ((entry, share), slot) in entries.into_iter().zip(shares).zip(plan.files) {
        if slot.offset == entry.size {
            continue;
        }
        if pool.len() >= 4 {
            pool.join_next().await.unwrap()??;
        }
        let (c, client, token, url) = (c.clone(), client.clone(), token.to_string(), url.clone());
        pool.spawn(async move {
            let mut f = tokio::fs::File::from_std(share.source.open()?);
            let mut pos = slot.offset;
            f.seek(std::io::SeekFrom::Start(pos)).await?;
            while pos < entry.size {
                let mut data = vec![0; (entry.size - pos).min(BLOCK) as usize];
                f.read_exact(&mut data).await?;
                let bytes = Bytes::from(data);
                for attempt in 0..=3 {
                    let r = client
                        .put(format!("{url}/files/{}/chunks/{}", slot.id, pos / BLOCK))
                        .bearer_auth(&token)
                        .body(bytes.clone())
                        .send()
                        .await
                        .and_then(|r| r.error_for_status());
                    if r.is_ok() {
                        break;
                    }
                    if attempt == 3
                        || r.as_ref().is_err_and(|e| {
                            matches!(
                                e.status(),
                                Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
                            )
                        })
                    {
                        r?;
                    }
                    tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
                }
                pos += bytes.len() as u64;
                let _session = current(&c, session)?;
                c.progress.lock().unwrap().0 += bytes.len() as u64;
            }
            Ok::<_, anyhow::Error>(())
        });
    }
    while let Some(r) = pool.join_next().await {
        r??
    }
    Ok(client
        .post(format!("{url}/complete"))
        .bearer_auth(token)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?)
}
