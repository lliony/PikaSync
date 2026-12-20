use super::{
    FilePolicy, ServiceOptions,
    files::{self, Identity},
    id,
};
use anyhow::{Context, Result, ensure};
use icu_normalizer::ComposingNormalizer;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs::{self, File},
    io::{self, Read, Seek, Write},
    path::{Path, PathBuf},
};
pub const BLOCK: u64 = 4 * 1024 * 1024;

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Entry {
    pub name: String,
    pub size: u64,
    pub hash: String,
}
#[derive(Serialize, Clone)]
pub struct Slot {
    pub id: String,
    pub offset: u64,
    pub skip: bool,
    #[serde(skip)]
    pub entry: Entry,
    #[serde(skip)]
    part: PathBuf,
    #[serde(skip)]
    key: String,
    #[serde(skip)]
    identity: Option<Identity>,
}

#[derive(Serialize)]
pub struct Batch {
    pub id: String,
    pub files: Vec<Slot>,
    #[serde(skip)]
    pub received: u64,
    #[serde(skip)]
    pub paths: Vec<PathBuf>,
    pub done: bool,
    #[serde(skip)]
    root: PathBuf,
    #[serde(skip)]
    db: PathBuf,
    #[serde(skip)]
    options: ServiceOptions,
    #[serde(skip)]
    slots: HashMap<String, usize>,
    #[serde(skip)]
    outputs: Vec<PathBuf>,
}

pub fn hash_file(file: &mut File) -> Result<String> {
    hash_while(file, || true)
}

pub fn hash_while(file: &mut File, active: impl Fn() -> bool) -> Result<String> {
    let mut h = Sha256::new();
    let mut buf = vec![0; 128 * 1024];
    loop {
        ensure!(active(), "发送已取消");
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(format!("{:x}", h.finalize()))
}

#[cfg(test)]
pub fn digest(path: &Path) -> Result<String> {
    hash_file(&mut files::open(path, false, false)?)
}

pub fn segment(p: &str) -> bool {
    let base = p.split('.').next().unwrap().trim().to_ascii_uppercase();
    !p.is_empty()
        && p.len() <= 240
        && !p.starts_with('.')
        && !p.ends_with([' ', '.'])
        && !p.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !p.chars().any(char::is_control)
        && !matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|n| {
                n.chars().count() == 1
                    && n.ends_with(|c: char| c.is_ascii_digit() || "¹²³⁰⁴⁵⁶⁷⁸⁹".contains(c))
            })
}

pub fn media(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    let extensions = "jpg jpeg png webp heic heif gif bmp avif jxl tif tiff dng arw raf nef nrw cr2 cr3 crw orf rw2 pef srw raw rwl 3fr iiq erf mos mef mrw dcr kdc x3f srf sr2 ptx r3d kick mov mp4";
    extensions
        .split_whitespace()
        .any(|x| x.eq_ignore_ascii_case(ext))
}

pub fn valid(name: &str, policy: FilePolicy) -> bool {
    name.len() <= 1024
        && name.split('/').count() <= 24
        && name.split('/').all(segment)
        && (policy == FilePolicy::AnyFile || media(name))
}

fn nfc(s: &str) -> String {
    ComposingNormalizer::new_nfc().normalize(s).into_owned()
}

fn folded(s: &str) -> String {
    nfc(&s.to_lowercase())
}

pub fn check_header(file: &mut File, name: &str) -> Result<()> {
    let mut bytes = [0u8; 32];
    let n = file.read(&mut bytes)?;
    let b = &bytes[..n];
    let tiff = b.starts_with(b"II") || b.starts_with(b"MM");
    let iso = b.get(4..8) == Some(b"ftyp");
    let matched = match name
        .rsplit('.')
        .next()
        .unwrap()
        .to_ascii_lowercase()
        .as_str()
    {
        "jpeg" | "jpg" => b.starts_with(&[255, 216, 255]),
        "png" => b.starts_with(b"\x89PNG\r\n\x1a\n"),
        "webp" => b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP"),
        "bmp" => b.starts_with(b"BM"),
        "gif" => b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a"),
        "jxl" => b.starts_with(&[255, 10]) || b.get(4..8) == Some(b"JXL "),
        "tiff" | "tif" | "dng" | "cr2" | "arw" | "nef" | "orf" | "rw2" => tiff,
        "raf" => b.starts_with(b"FUJIFILMCCD-RAW"),
        "mov" | "mp4" => iso || matches!(b.get(4..8), Some(b"moov" | b"wide" | b"mdat")),
        "heic" | "heif" | "avif" | "cr3" => iso,
        _ => {
            tiff || iso
                || b.starts_with(b"FOVb")
                || b.starts_with(b"\0MRM")
                || b.get(4..8) == Some(b"RED1")
        }
    };
    ensure!(matched, "文件头与扩展名不符");
    Ok(())
}

fn directory(root: &Path, name: &str) -> Result<PathBuf> {
    files::inside(root, root)?;
    let dir = root.join(name);
    #[cfg(unix)]
    let private = name == ".pika-parts";
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    if let Err(e) = builder.create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    files::inside(root, &dir)?;
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(&dir)?
            .set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}

fn probe(stage: &Path, root: &Path) -> Result<()> {
    let temp = tempfile::NamedTempFile::new_in(stage)?;
    let link = root.join(format!(".pika-probe-{}", id()));
    fs::hard_link(temp.path(), &link)
        .context("接收目录所在磁盘不支持硬链接，请改用本地 NTFS/APFS 磁盘")?;
    fs::remove_file(link)?;
    Ok(())
}

fn cached(db: &Connection, p: &Path) -> Result<String> {
    let mut file = files::open(p, false, false)?;
    let m = file.metadata()?;
    let key = format!(
        "{}:{}:{:?}:{:?}",
        p.display(),
        m.len(),
        m.modified()?,
        files::identity(&file)?.0
    );
    if let Some(hash) = db
        .query_row("SELECT hash FROM cache WHERE key=?", [&key], |r| r.get(0))
        .optional()?
    {
        return Ok(hash);
    }
    let hash = hash_file(&mut file)?;
    db.execute("INSERT OR REPLACE INTO cache VALUES (?,?)", (&key, &hash))?;
    Ok(hash)
}

#[derive(Default)]
struct Names {
    used: HashMap<String, String>,
    next: HashMap<String, usize>,
}

impl Names {
    fn read(dir: &Path) -> Result<Self> {
        let mut names = Self::default();
        for item in fs::read_dir(dir)? {
            let name = item?.file_name().to_string_lossy().into_owned();
            names.used.insert(folded(&name), name);
        }
        Ok(names)
    }

    fn reserve(&mut self, dir: &Path, name: &str, min: usize) -> Result<PathBuf> {
        let (base, ext) = name.rfind('.').map_or((name, ""), |i| name.split_at(i));
        let next = self.next.entry(folded(name)).or_default();
        let mut n = min.max(*next);
        loop {
            let candidate = if n == 0 {
                name.to_owned()
            } else {
                format!("{base} ({n}){ext}")
            };
            let key = folded(&candidate);
            if let std::collections::hash_map::Entry::Vacant(e) = self.used.entry(key) {
                e.insert(candidate.clone());
                *next = n + 1;
                return Ok(dir.join(candidate));
            }
            n += 1;
            ensure!(n <= 100000, "同名文件过多");
        }
    }
}

fn allocate(root: &Path, files: &[Slot], options: &ServiceOptions) -> Result<Vec<PathBuf>> {
    let base = if options.date_subdir {
        directory(root, &chrono::Local::now().format("%Y-%m-%d").to_string())?
    } else {
        root.to_owned()
    };
    let mut dirs = HashMap::from([(base.clone(), Names::read(&base)?)]);
    let mut paths = Vec::new();
    // 先保留所有目录，再分配文件，避免 foo 与 foo/bar 依赖输入顺序。
    for slot in files.iter().filter(|s| !s.skip) {
        let mut dir = base.clone();
        let mut parts = slot.entry.name.split('/');
        let name = parts.next_back().unwrap();
        for part in parts {
            let actual = dirs
                .get_mut(&dir)
                .unwrap()
                .used
                .entry(folded(part))
                .or_insert_with(|| part.to_owned());
            let actual = actual.clone();
            let sub = dir.join(&actual);
            if !dirs.contains_key(&sub) {
                let sub = directory(&dir, &actual)?;
                dirs.insert(sub.clone(), Names::read(&sub)?);
            }
            dir = sub;
        }
        paths.push((dir, name));
    }
    let mut suffixes = HashMap::new();
    if options.policy == FilePolicy::MediaOnly {
        let mut groups: HashMap<_, HashSet<_>> = HashMap::new();
        for (dir, name) in &paths {
            let (stem, ext) = name.rsplit_once('.').unwrap();
            groups.entry((dir, stem)).or_default().insert(ext);
        }
        for ((dir, stem), extensions) in groups {
            let used = &dirs[dir].used;
            let mut n = 0;
            while extensions.iter().any(|ext| {
                let name = if n == 0 {
                    format!("{stem}.{ext}")
                } else {
                    format!("{stem} ({n}).{ext}")
                };
                used.contains_key(&folded(&name))
            }) {
                n += 1;
            }
            suffixes.insert((dir.clone(), stem), n);
        }
    }
    paths
        .into_iter()
        .map(|(dir, name)| {
            let n = name
                .rsplit_once('.')
                .and_then(|(stem, _)| suffixes.get(&(dir.clone(), stem)))
                .copied()
                .unwrap_or(0);
            dirs.get_mut(&dir).unwrap().reserve(&dir, name, n)
        })
        .collect()
}

fn remember(db: &Connection, key: &str, part: &Path) -> Result<()> {
    db.execute(
        "INSERT OR REPLACE INTO resume VALUES(?,?,?)",
        (key, part.to_string_lossy(), chrono::Utc::now().timestamp()),
    )?;
    Ok(())
}

fn fresh(stage: &Path) -> PathBuf {
    stage.join(format!("{}.part", id()))
}

fn resume(
    db: &Connection,
    stage: &Path,
    key: &str,
    size: u64,
) -> Result<(PathBuf, u64, Option<Identity>)> {
    let existing: Option<String> = db
        .query_row("SELECT part FROM resume WHERE key=?", [key], |r| r.get(0))
        .optional()?;
    if let Some(part) = existing.map(PathBuf::from)
        && part.parent() == Some(stage)
        && part.extension().is_some_and(|x| x == "part")
    {
        files::inside(stage, stage)?;
        let expected = match part.symlink_metadata() {
            Ok(m) if files::plain(&m) && m.is_file() => m.len(),
            Ok(_) => anyhow::bail!("临时文件无效或为链接"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((fresh(stage), 0, None)),
            Err(e) => return Err(e.into()),
        };
        let f = files::open(&part, true, false)?;
        let (identity, links) = files::identity(&f)?;
        let len = f.metadata()?.len();
        if links == 1 && len == expected && len <= size {
            let offset = if len == size {
                len
            } else {
                len / BLOCK * BLOCK
            };
            if offset != len {
                files::inside(stage, stage)?;
                f.set_len(offset)?;
            }
            return Ok((part, offset, Some(identity)));
        }
    }
    Ok((fresh(stage), 0, None))
}

impl Batch {
    #[cfg(test)]
    pub fn create(target: &Path, db: &Path, entries: Vec<Entry>) -> Result<Self> {
        Self::prepare(target, db, entries, &ServiceOptions::default())
    }

    pub fn prepare(
        target: &Path,
        db_path: &Path,
        mut entries: Vec<Entry>,
        options: &ServiceOptions,
    ) -> Result<Self> {
        options.validate()?;
        ensure!(
            !entries.is_empty() && entries.len() <= 10000,
            "文件数量不正确"
        );
        for e in &mut entries {
            files::check_size(e.size)?;
            ensure!(
                valid(&e.name, options.policy)
                    && e.hash.len() == 64
                    && e.hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "文件名、类型或摘要不合法"
            );
            e.name = nfc(&e.name);
            ensure!(valid(&e.name, options.policy), "文件名不合法");
            e.hash.make_ascii_lowercase();
        }
        let mut root = files::root(target)?;
        if let Some(inbox) = &options.inbox_dir {
            root = directory(&root, inbox)?;
        }
        let stage = directory(&root, ".pika-parts")?;
        probe(&stage, &root)?;
        let db = Connection::open(db_path)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS cache(key TEXT PRIMARY KEY,hash TEXT);
             CREATE TABLE IF NOT EXISTS resume(key TEXT PRIMARY KEY,part TEXT,updated INTEGER);",
        )?;
        let mut sizes: HashMap<u64, Vec<PathBuf>> = HashMap::new();
        if options.dedup {
            for item in walkdir::WalkDir::new(&root)
                .into_iter()
                .filter_entry(|e| {
                    e.path() != stage && e.path().symlink_metadata().is_ok_and(|m| files::plain(&m))
                })
                .flatten()
            {
                if item.file_type().is_file() {
                    sizes
                        .entry(item.metadata()?.len())
                        .or_default()
                        .push(item.into_path());
                }
            }
        }
        let db = db.unchecked_transaction()?;
        for row in db
            .prepare("SELECT key,part FROM resume WHERE updated<?")?
            .query_map([chrono::Utc::now().timestamp() - 86400], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
        {
            let (key, part) = row?;
            let p = PathBuf::from(part);
            if p.parent() == Some(&stage) && p.extension().is_some_and(|x| x == "part") {
                files::inside(&root, &stage)?;
                if let Ok(f) = files::open(&p, false, false) {
                    files::remove_owned(&stage, &p, files::identity(&f)?.0);
                }
                db.execute("DELETE FROM resume WHERE key=?", [key])?;
            }
        }
        let mut seen = HashSet::new();
        let mut occurrences = HashMap::<String, usize>::new();
        let mut need = 0;
        let mut files = Vec::with_capacity(entries.len());
        let mut slots = HashMap::with_capacity(entries.len());
        for entry in entries {
            if let Some(paths) = sizes.remove(&entry.size) {
                for p in paths {
                    if files::inside(&root, p.parent().unwrap()).is_ok()
                        && let Ok(hash) = cached(&db, &p)
                    {
                        seen.insert(hash);
                    }
                }
            }
            let skip = options.dedup && !seen.insert(entry.hash.clone());
            let key = if options.dedup {
                format!("{}:{}", stage.display(), entry.hash)
            } else {
                let logical = format!(
                    "{}:{}:{}:{}",
                    stage.display(),
                    entry.name,
                    entry.size,
                    entry.hash
                );
                let seq = occurrences.entry(logical.clone()).or_default();
                *seq += 1;
                format!("{logical}:{seq}")
            };
            let (part, offset, identity) = if skip {
                (PathBuf::new(), entry.size, None)
            } else {
                let resumed = resume(&db, &stage, &key, entry.size)?;
                remember(&db, &key, &resumed.0)?;
                resumed
            };
            need += entry.size - offset;
            let uid = id();
            slots.insert(uid.clone(), files.len());
            files.push(Slot {
                id: uid,
                offset,
                skip,
                entry,
                part,
                key,
                identity,
            });
        }
        ensure!(
            fs2::available_space(&stage)? > need + 16 * 1024 * 1024,
            "空间不足"
        );
        let outputs = if options.policy == FilePolicy::AnyFile {
            allocate(&root, &files, options)?
        } else {
            vec![]
        };
        db.commit()?;
        Ok(Self {
            id: id(),
            received: files.iter().map(|s| s.offset).sum(),
            files,
            slots,
            root,
            db: db_path.to_owned(),
            options: options.clone(),
            paths: vec![],
            outputs,
            done: false,
        })
    }

    pub fn put(&mut self, file: &str, index: u64, data: &[u8]) -> Result<u64> {
        ensure!(!self.done);
        let s = &mut self.files[*self.slots.get(file).context("未知文件")?];
        let start = index.checked_mul(BLOCK).context("块编号错误")?;
        ensure!(
            !s.skip
                && start < s.entry.size
                && start <= s.offset
                && data.len() as u64 == (s.entry.size - start).min(BLOCK),
            "分块大小或顺序错误"
        );
        if start == s.offset {
            let stage = self.root.join(".pika-parts");
            files::inside(&self.root, &stage)?;
            let mut f = files::open(&s.part, true, s.identity.is_none())?;
            files::inside(&self.root, &stage)?;
            let (identity, links) = files::identity(&f)?;
            if links != 1
                || s.identity.is_some_and(|old| old != identity)
                || f.metadata()?.len() != start
            {
                s.reset(&self.db, &mut self.received)?;
                anyhow::bail!("临时文件已改变，请重试发送")
            }
            s.identity = Some(identity);
            f.seek(io::SeekFrom::Start(start))?;
            f.write_all(data)?;
            s.offset += data.len() as u64;
            self.received += data.len() as u64;
        }
        Ok(s.offset)
    }

    #[cfg(test)]
    pub fn finish(&mut self) -> Result<Vec<PathBuf>> {
        if !self.done {
            self.finish_with(|| Ok(()))?;
        }
        Ok(self.paths.clone())
    }

    // 大文件校验期间允许断开，取得会话锁并复核后才开始发布。
    pub fn finish_with<G>(&mut self, authorize: impl FnOnce() -> Result<G>) -> Result<G> {
        ensure!(!self.done);
        let stage = self.root.join(".pika-parts");
        for s in self.files.iter_mut().filter(|s| !s.skip) {
            ensure!(s.offset == s.entry.size, "文件尚未传完");
            files::inside(&self.root, &stage)?;
            let mut f = files::open(&s.part, false, false)?;
            let (identity, links) = files::identity(&f)?;
            if links != 1 || Some(identity) != s.identity || f.metadata()?.len() != s.entry.size {
                s.reset(&self.db, &mut self.received)?;
                anyhow::bail!("临时文件已改变，请重试发送")
            }
            if hash_file(&mut f)? != s.entry.hash {
                files::remove_owned(&stage, &s.part, identity);
                s.reset(&self.db, &mut self.received)?;
                anyhow::bail!("校验失败，请重传")
            }
            if self.options.policy == FilePolicy::MediaOnly {
                f.rewind()?;
                check_header(&mut f, &s.entry.name)?;
            }
        }
        let guard = authorize()?;
        files::inside(&self.root, &stage)?;
        if self.outputs.is_empty() {
            self.outputs = allocate(&self.root, &self.files, &self.options)?;
        }
        let mut created = Vec::new();
        let result: Result<()> = (|| {
            let db = Connection::open(&self.db)?;
            let tx = db.unchecked_transaction()?;
            for (s, path) in self.files.iter().filter(|s| !s.skip).zip(&self.outputs) {
                let identity = s.identity.context("临时文件缺失")?;
                files::inside(&self.root, path.parent().unwrap())?;
                files::inside(&self.root, &stage)?;
                let file = files::open(&s.part, false, false)?;
                ensure!(
                    files::identity(&file)? == (identity, 1)
                        && file.metadata()?.len() == s.entry.size,
                    "临时文件已改变"
                );
                fs::hard_link(&s.part, path).context("无法创建文件，请检查同名冲突和硬链接支持")?;
                created.push((path, identity));
                ensure!(files::same(&self.root, path, identity), "文件已被替换");
                tx.execute(
                    "DELETE FROM resume WHERE key=? AND part=?",
                    (&s.key, s.part.to_string_lossy()),
                )?;
            }
            tx.commit()?;
            Ok(())
        })();
        if let Err(e) = result {
            for (path, identity) in created {
                files::remove_owned(&self.root, path, identity);
            }
            self.outputs.clear();
            return Err(e);
        }
        self.done = true;
        self.paths = std::mem::take(&mut self.outputs);
        for s in self.files.iter().filter(|s| !s.skip) {
            files::remove_owned(&stage, &s.part, s.identity.unwrap());
        }
        Ok(guard)
    }
}

impl Slot {
    fn reset(&mut self, db: &Path, received: &mut u64) -> Result<()> {
        self.part = fresh(self.part.parent().unwrap());
        self.identity = None;
        *received -= self.offset;
        self.offset = 0;
        remember(&Connection::open(db)?, &self.key, &self.part)
    }
}
