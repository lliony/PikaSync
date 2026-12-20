use anyhow::{Context, Result};
use icu_normalizer::ComposingNormalizer;
use pikasync::{MAX_SIZE, Share, Source, checked_directory, is_plain, valid_segment};
use serde::Serialize;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

const LIMIT: usize = 10_000;
const LINK: &str = "符号链接或重解析点";
const READ: &str = "无法读取";
const INVALID: &str = "非法字符或保留名";
const DEPTH: &str = "超过 24 层";
const LENGTH: &str = "路径超过 1024 字节";
const SEGMENT: &str = "单段超过 240 字节";
const EMPTY: &str = "空文件";
const LARGE: &str = "超过 64 GiB";
const FULL: &str = "超出 10,000 个文件上限";
const CONFLICT: &str = "相对路径冲突";

#[derive(Clone, Serialize)]
pub struct Item {
    pub name: String,
    size: u64,
    #[serde(skip)]
    source: Source,
}

pub fn shares(items: &[Item]) -> Result<Vec<Share>> {
    items
        .iter()
        .map(|item| {
            // 重建列表时不能把已被替换的源文件当作用户新选的文件。
            item.source
                .open()
                .with_context(|| format!("{} 已更改或不可读，请移除后重新选择", item.name))?;
            Ok(Share {
                name: item.name.clone(),
                path: item.source.path.clone(),
                thumb: None,
            })
        })
        .collect()
}

#[derive(Default, Serialize)]
pub struct List {
    pub items: Vec<Item>,
    pub skipped: BTreeMap<&'static str, usize>,
}

fn key(name: &str) -> String {
    ComposingNormalizer::new_nfc()
        .normalize(&name.to_lowercase())
        .into_owned()
}

fn relative(prefix: &str, part: &str) -> Result<String, &'static str> {
    if part.len() > 240 {
        return Err(SEGMENT);
    }
    if !valid_segment(part) {
        return Err(INVALID);
    }
    let name = if prefix.is_empty() {
        part.into()
    } else {
        format!("{prefix}/{part}")
    };
    if name.len() > 1024 {
        return Err(LENGTH);
    }
    if name.split('/').count() > 24 {
        return Err(DEPTH);
    }
    Ok(name)
}

fn check_size(size: u64) -> Result<(), &'static str> {
    match size {
        0 => Err(EMPTY),
        size if size > MAX_SIZE => Err(LARGE),
        _ => Ok(()),
    }
}

#[derive(Default)]
struct Scan {
    list: List,
    files: HashSet<String>,
    folders: HashSet<String>,
}

impl Scan {
    fn remember(&mut self, name: String) {
        self.folders
            .extend(name.match_indices('/').map(|(i, _)| name[..i].to_owned()));
        self.files.insert(name);
    }

    fn visit(&mut self, path: &Path, prefix: &str) {
        if let Err(reason) = self.inspect(path, prefix) {
            *self.list.skipped.entry(reason).or_default() += 1;
        }
    }

    fn inspect(&mut self, path: &Path, prefix: &str) -> Result<(), &'static str> {
        if prefix.is_empty() {
            let parent = path
                .parent()
                .filter(|_| path.is_absolute())
                .ok_or(INVALID)?;
            checked_directory(parent).map_err(|error| {
                if error.is::<std::io::Error>() {
                    READ
                } else {
                    LINK
                }
            })?;
        }
        let meta = path.symlink_metadata().map_err(|_| READ)?;
        if !is_plain(&meta) {
            return Err(LINK);
        }
        let part = path.file_name().and_then(|s| s.to_str()).ok_or(INVALID)?;
        let name = relative(prefix, part)?;
        let folded = key(&name);
        if self.files.contains(&folded) || (meta.is_file() && self.folders.contains(&folded)) {
            return Err(CONFLICT);
        }
        if meta.is_dir() {
            checked_directory(path).map_err(|_| READ)?;
            for entry in fs::read_dir(path).map_err(|_| READ)? {
                match entry {
                    Ok(child) => self.visit(&child.path(), &name),
                    Err(_) => *self.list.skipped.entry(READ).or_default() += 1,
                }
            }
            return Ok(());
        }
        if !meta.is_file() {
            return Err("非常规文件");
        }
        check_size(meta.len())?;
        if self.files.len() >= LIMIT {
            return Err(FULL);
        }
        let source = Source::snapshot(path.to_owned()).map_err(|_| READ)?;
        self.remember(folded);
        self.list.items.push(Item {
            name,
            size: source.size,
            source,
        });
        Ok(())
    }
}

pub fn scan(existing: Vec<Item>, paths: Vec<PathBuf>) -> List {
    let mut scan = Scan::default();
    for item in &existing {
        scan.remember(key(&item.name));
    }
    scan.list.items = existing;
    for path in paths {
        scan.visit(&path, "");
    }
    scan.list
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn nested_files_preserve_relative_names_and_classify_skips() -> Result<()> {
        let root = tempdir()?;
        let nested = root.path().join("资料").join("附件");
        fs::create_dir_all(&nested)?;
        fs::write(nested.join("Makefile"), b"x")?;
        fs::write(nested.join("空.txt"), [])?;
        fs::write(nested.join(".hidden"), b"x")?;
        let list = scan(
            vec![],
            vec![root.path().join("资料"), root.path().join("missing")],
        );
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].name, "资料/附件/Makefile");
        assert_eq!(list.items[0].size, 1);
        for reason in [EMPTY, INVALID, READ] {
            assert_eq!(list.skipped[reason], 1);
        }
        Ok(())
    }

    #[test]
    fn size_boundaries() {
        assert_eq!(check_size(0), Err(EMPTY));
        assert_eq!(check_size(1), Ok(()));
        assert_eq!(check_size(64 << 30), Ok(()));
        assert_eq!(check_size((64 << 30) + 1), Err(LARGE));
    }

    #[test]
    fn portable_names_and_utf8_boundaries() {
        for part in [
            "",
            ".",
            "..",
            ".dir",
            "a/b",
            "a\\b",
            "x.",
            "x ",
            "x\n",
            "a:b",
            "a*",
            "a|",
            "a?",
            "COM0.txt",
            "LpT9",
            "conin$",
            "nul",
            "AUX.log",
            "prn",
            "COM¹",
            "lpt².pdf",
            "COM⁹",
            "LPT⁰",
        ] {
            assert_eq!(relative("", part), Err(INVALID), "{part:?}");
        }
        assert!(relative("", &"文".repeat(80)).is_ok());
        assert_eq!(relative("", &"文".repeat(81)), Err(SEGMENT));
        let prefix = vec!["x"; 23].join("/");
        assert!(relative(&prefix, "file").is_ok());
        assert_eq!(relative(&format!("{prefix}/d"), "file"), Err(DEPTH));
        let prefix = vec!["x".repeat(240); 4].join("/");
        assert!(relative(&prefix, &"x".repeat(60)).is_ok());
        assert_eq!(relative(&prefix, &"x".repeat(61)), Err(LENGTH));
    }

    #[test]
    fn conflicts_are_case_and_unicode_insensitive_across_selections() -> Result<()> {
        let a = tempdir()?;
        let b = tempdir()?;
        let first = a.path().join("Café");
        let second = b.path().join("CAFE\u{301}");
        fs::write(&first, b"A")?;
        fs::write(&second, b"B")?;
        let list = scan(scan(vec![], vec![first]).items, vec![second]);
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.skipped[CONFLICT], 1);
        Ok(())
    }

    #[test]
    fn count_limit_includes_existing_files() -> Result<()> {
        let root = tempdir()?;
        let file = root.path().join("one");
        fs::write(&file, b"A")?;
        let template = scan(vec![], vec![file.clone()]).items.remove(0);
        let existing = (1..=LIMIT)
            .map(|i| Item {
                name: i.to_string(),
                ..template.clone()
            })
            .collect();
        let list = scan(existing, vec![file]);
        assert_eq!(list.items.len(), LIMIT);
        assert_eq!(list.skipped[FULL], 1);
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn links_and_unreadable_files_are_never_shared() -> Result<()> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempdir()?;
        let data = root.path().join("private");
        fs::create_dir(&data)?;
        let file = data.join("file");
        fs::write(&file, b"A")?;
        let link = root.path().join("link");
        symlink(&data, &link)?;
        let alias = root.path().join("alias");
        symlink(&file, &alias)?;
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000))?;
        let list = scan(vec![], vec![alias, link.join("file"), link, file]);
        assert!(list.items.is_empty());
        assert_eq!(list.skipped[LINK], 3);
        assert_eq!(list.skipped[READ], 1);
        Ok(())
    }

    #[cfg(windows)]
    #[test]
    fn directory_junctions_are_rejected() -> Result<()> {
        let root = tempdir()?;
        let dir = root.path().join("source");
        fs::create_dir(&dir)?;
        let link = root.path().join("junction");
        assert!(
            std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link)
                .arg(&dir)
                .status()?
                .success()
        );
        let list = scan(vec![], vec![link.clone(), link.join("file")]);
        assert_eq!(list.skipped[LINK], 2);
        Ok(())
    }
}
