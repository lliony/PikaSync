use super::*;

#[derive(Default)]
pub(super) struct Transfers {
    active: Option<Active>,
    keys: HashMap<String, Receipt>,
    completed: HashMap<String, usize>,
    pub paths: Option<Vec<PathBuf>>,
}

enum Receipt {
    Cancelled,
    Expired([u8; 32]),
    Completed { fingerprint: [u8; 32], id: String },
}

struct Active {
    session: u64,
    key: String,
    fingerprint: [u8; 32],
    id: String,
    activity: Instant,
    ready: CancellationToken,
    batch: Option<Arc<Mutex<Batch>>>,
    // 建批扫描与完成校验期间不算空闲，避免被 600 秒超时误判取消。
    working: bool,
}

impl Drop for Active {
    fn drop(&mut self) {
        self.ready.cancel();
    }
}

impl Transfers {
    pub fn busy(&self) -> bool {
        self.active.is_some()
    }

    pub fn expire(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|a| !a.working && a.activity.elapsed().as_secs() >= 600)
        {
            let a = self.active.take().unwrap();
            self.keys
                .insert(a.key.clone(), Receipt::Expired(a.fingerprint));
        }
    }

    fn current(&self, session: u64, id: &str) -> bool {
        self.active
            .as_ref()
            .is_some_and(|a| a.session == session && a.id == id)
    }

    /// 测试辅助：把当前活动批次标为正在校验并回拨活动时间。
    #[cfg(test)]
    pub(super) fn force_stale_working(&mut self) {
        let active = self.active.as_mut().unwrap();
        active.working = true;
        active.activity = Instant::now() - Duration::from_secs(601);
    }

    fn cancel(&mut self, key: String) -> bool {
        if matches!(self.keys.get(&key), Some(Receipt::Completed { .. })) {
            return false;
        }
        let removed = self.active.as_ref().is_some_and(|a| a.key == key);
        if removed {
            self.active = None;
        }
        self.keys.insert(key, Receipt::Cancelled);
        removed
    }

    fn done(&self, id: &str) -> Option<Json<Value>> {
        self.completed
            .get(id)
            .map(|count| Json(json!({"id":id,"done":true,"count":count,"files":[]})))
    }
}

fn conflict() -> (StatusCode, String) {
    (
        StatusCode::CONFLICT,
        "已有传输任务、批次已取消或清单不一致".into(),
    )
}

fn missing() -> (StatusCode, String) {
    (StatusCode::NOT_FOUND, "未找到传输任务".into())
}

fn key(value: &str) -> Api<String> {
    if !(1..=128).contains(&value.len())
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
    {
        return Err(bad("无效批次键"));
    }
    Ok(value.to_owned())
}

struct Preparing {
    core: Shared,
    session: u64,
    id: String,
    target: PathBuf,
}

impl Drop for Preparing {
    fn drop(&mut self) {
        let mut p = self.core.lock();
        if p.transfers.current(self.session, &self.id)
            && p.transfers
                .active
                .as_ref()
                .is_some_and(|a| a.batch.is_none())
        {
            p.transfers.active = None;
        }
    }
}

impl Preparing {
    fn install(self, entries: Vec<Entry>) -> Api<Json<Value>> {
        let c = &self.core;
        let _io = c.storage.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut p = c.lock();
            let active = p
                .transfers
                .active
                .as_mut()
                .filter(|a| a.session == self.session && a.id == self.id)
                .ok_or_else(conflict)?;
            active.working = true;
        }
        *c.message.lock().unwrap() = "正在检查文件".into();
        let prepared = Batch::prepare(&self.target, &c.db, entries, &c.options);
        if let Some(active) = c.lock().transfers.active.as_mut() {
            active.working = false;
        }
        let mut b = prepared.map_err(invalid)?;
        b.id.clone_from(&self.id);
        let response = serde_json::to_value(&b).map_err(bad)?;
        let mut p = c.lock();
        if !p.transfers.current(self.session, &self.id) {
            return Err(conflict());
        }
        let active = p.transfers.active.as_mut().unwrap();
        *c.progress.lock().unwrap() = (b.received, b.files.iter().map(|s| s.entry.size).sum());
        active.activity = Instant::now();
        active.batch = Some(Arc::new(Mutex::new(b)));
        active.working = false;
        active.ready.cancel();
        *c.message.lock().unwrap() = "等待传输".into();
        Ok(Json(response))
    }
}

fn invalid(e: anyhow::Error) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, e.to_string())
}

enum Creation {
    Start(Preparing),
    Wait(CancellationToken),
    Existing(String),
    Done(Json<Value>),
}

fn reserve(w: &Web, h: &HeaderMap, key: &str, fingerprint: [u8; 32]) -> Api<Creation> {
    let mut p = w.auth(h, true)?;
    let session = p.session_id;
    let t = &p.transfers;
    if let Some(receipt) = t.keys.get(key) {
        match receipt {
            Receipt::Completed {
                fingerprint: original,
                id,
            } if *original == fingerprint => return Ok(Creation::Done(t.done(id).unwrap())),
            Receipt::Expired(original) if *original == fingerprint => (),
            _ => return Err(conflict()),
        };
    }
    if let Some(a) = &t.active {
        if a.key != key || a.fingerprint != fingerprint {
            return Err(conflict());
        }
        return Ok(if a.batch.is_some() {
            Creation::Existing(a.id.clone())
        } else {
            Creation::Wait(a.ready.clone())
        });
    }
    let target = p
        .target
        .clone()
        .ok_or((StatusCode::BAD_REQUEST, "未选择接收目录".into()))?;
    let id = id();
    p.transfers.active = Some(Active {
        session,
        key: key.to_owned(),
        fingerprint,
        id: id.clone(),
        activity: Instant::now(),
        ready: CancellationToken::new(),
        batch: None,
        working: true,
    });
    p.transfers.paths = None;
    Ok(Creation::Start(Preparing {
        core: w.core.clone(),
        session,
        id,
        target,
    }))
}

pub(super) async fn create(
    State(w): State<Web>,
    h: HeaderMap,
    Json(entries): Json<Vec<Entry>>,
) -> Api<Json<Value>> {
    let key = match h.get("x-batch-key") {
        Some(value) => key(value.to_str().map_err(bad)?)?,
        None => id(),
    };
    let fingerprint = Sha256::digest(serde_json::to_vec(&entries).map_err(bad)?).into();
    loop {
        match reserve(&w, &h, &key, fingerprint)? {
            Creation::Done(result) => return Ok(result),
            Creation::Existing(id) => return query(State(w), h, Path(id)).await,
            Creation::Wait(ready) => ready.cancelled().await,
            Creation::Start(guard) => {
                return tokio::task::spawn_blocking(move || guard.install(entries))
                    .await
                    .map_err(bad)?;
            }
        }
    }
}

pub(super) async fn query(
    State(w): State<Web>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> Api<Json<Value>> {
    tokio::task::spawn_blocking(move || {
        let batch = {
            let p = w.auth(&h, true)?;
            if let Some(result) = p.transfers.done(&id) {
                return Ok(result);
            }
            active(&p, &id)?
        };
        let b = batch.lock().unwrap();
        let p = w.auth(&h, true)?;
        if let Some(result) = p.transfers.done(&id) {
            return Ok(result);
        }
        active(&p, &id)?;
        drop(p);
        Ok(Json(serde_json::to_value(&*b).map_err(bad)?))
    })
    .await
    .map_err(bad)?
}

fn active(p: &Pair, id: &str) -> Api<Arc<Mutex<Batch>>> {
    p.transfers
        .active
        .as_ref()
        .filter(|a| a.session == p.session_id && a.id == id)
        .and_then(|a| a.batch.clone())
        .ok_or_else(missing)
}

pub(super) async fn chunk(
    State(w): State<Web>,
    h: HeaderMap,
    Path((id, file, i)): Path<(String, String, u64)>,
    data: Bytes,
) -> Api<Json<u64>> {
    tokio::task::spawn_blocking(move || {
        let c = &w.core;
        let _io = c.storage.lock().unwrap_or_else(|e| e.into_inner());
        let batch = active(&*w.auth(&h, true)?, &id)?;
        let mut b = batch.lock().unwrap();
        let n = b.put(&file, i, &data).map_err(invalid)?;
        let mut p = w.auth(&h, true)?;
        active(&p, &id)?;
        p.transfers.active.as_mut().unwrap().activity = Instant::now();
        *c.message.lock().unwrap() = "正在接收".into();
        c.progress.lock().unwrap().0 = b.received;
        Ok(Json(n))
    })
    .await
    .map_err(bad)?
}

pub(super) async fn complete(
    State(w): State<Web>,
    h: HeaderMap,
    Path(id): Path<String>,
    _: Bytes,
) -> Api<Json<usize>> {
    tokio::task::spawn_blocking(move || {
        let c = &w.core;
        let io = c.storage.lock().unwrap_or_else(|e| e.into_inner());
        let (session, batch) = {
            let p = w.auth(&h, true)?;
            if let Some(count) = p.transfers.completed.get(&id) {
                return Ok(Json(*count));
            }
            (p.session_id, active(&p, &id)?)
        };
        let mut b = batch.lock().unwrap();
        {
            let p = w.auth(&h, true)?;
            if let Some(count) = p.transfers.completed.get(&id) {
                return Ok(Json(*count));
            }
        }
        *c.message.lock().unwrap() = "正在校验".into();
        {
            let mut p = c.lock();
            let active = p.transfers.active.as_mut().ok_or_else(conflict)?;
            if active.session != session || active.id != id {
                return Err((StatusCode::CONFLICT, "传输已取消".into()));
            }
            active.working = true;
        }
        let finished = b.finish_with(|| {
            let p = c.lock();
            ensure!(
                p.session_id == session && p.transfers.current(session, &id),
                "传输已取消"
            );
            Ok(p)
        });
        let mut p = match finished {
            Ok(mut p) => {
                p.transfers.active.as_mut().unwrap().working = false;
                p
            }
            Err(e) => {
                if let Some(active) = c.lock().transfers.active.as_mut() {
                    active.working = false;
                }
                c.record(e.to_string());
                return Err(invalid(e));
            }
        };
        let paths = b.paths.clone();
        let count = paths.len();
        let a = p.transfers.active.take().unwrap();
        p.transfers.keys.insert(
            a.key.clone(),
            Receipt::Completed {
                fingerprint: a.fingerprint,
                id: id.clone(),
            },
        );
        p.transfers.completed.insert(id, count);
        p.transfers.paths = Some(paths.clone());
        c.record(format!("接收完成 · 新增 {count} 个文件"));
        drop(p);
        drop(b);
        drop(io);
        if count != 0 {
            (c.imported)(paths);
        }
        Ok(Json(count))
    })
    .await
    .map_err(bad)?
}

pub(super) async fn cancel(
    State(w): State<Web>,
    h: HeaderMap,
    Path(id): Path<String>,
    _: Bytes,
) -> Api<Json<bool>> {
    let mut p = w.auth(&h, true)?;
    if p.transfers.completed.contains_key(&id) {
        return Ok(Json(true));
    }
    let key = p
        .transfers
        .active
        .as_ref()
        .filter(|a| a.id == id)
        .ok_or_else(missing)?
        .key
        .clone();
    p.transfers.cancel(key);
    *w.core.progress.lock().unwrap() = (0, 0);
    Ok(Json(true))
}

pub(super) async fn cancel_key(
    State(w): State<Web>,
    h: HeaderMap,
    Path(value): Path<String>,
    _: Bytes,
) -> Api<Json<bool>> {
    let mut p = w.auth(&h, true)?;
    if p.transfers.cancel(key(&value)?) {
        *w.core.progress.lock().unwrap() = (0, 0);
    }
    Ok(Json(true))
}

#[cfg(test)]
#[test]
fn expired_preparation_releases_waiters_and_preserves_manifest() {
    let ready = CancellationToken::new();
    let mut transfers = Transfers {
        active: Some(Active {
            session: 1,
            key: "key".into(),
            fingerprint: [7; 32],
            id: id(),
            activity: Instant::now() - Duration::from_secs(601),
            ready: ready.clone(),
            batch: None,
            working: false,
        }),
        ..Default::default()
    };
    transfers.expire();
    assert!(ready.is_cancelled());
    assert!(!transfers.busy());
    assert!(matches!(transfers.keys.get("key"),Some(Receipt::Expired(fp)) if fp==&[7;32]));
}
