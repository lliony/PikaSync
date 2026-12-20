use anyhow::{Result, ensure};
use std::{
    fs::{self, File, Metadata},
    path::{Path, PathBuf},
};

pub const MAX_SIZE: u64 = 64 << 30;

pub fn check_size(len: u64) -> Result<()> {
    ensure!(len != 0, "不支持空文件");
    ensure!(len <= MAX_SIZE, "单个文件不能超过 64 GiB");
    Ok(())
}

pub fn plain(m: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return false;
        }
    }
    !m.is_symlink()
}

pub fn root(path: &Path) -> Result<PathBuf> {
    let mut prefix = PathBuf::new();
    for component in path.components() {
        prefix.push(component);
        let p = prefix.as_path();
        // macOS 的系统临时目录由这两个受保护的入口指向 /private。
        #[cfg(target_os = "macos")]
        if p != path && (p == Path::new("/var") || p == Path::new("/tmp")) {
            continue;
        }
        #[cfg(windows)]
        if p.components().count() == 1
            && (matches!(component, std::path::Component::Prefix(_)) || !p.has_root())
        {
            continue;
        }
        let m = p.symlink_metadata()?;
        ensure!(plain(&m) && m.is_dir(), "目录无效或包含链接");
    }
    Ok(path.canonicalize()?)
}

pub fn inside(base: &Path, dir: &Path) -> Result<()> {
    ensure!(dir.starts_with(base) && root(dir)? == dir, "非法目录");
    Ok(())
}

pub fn open(path: &Path, write: bool, create: bool) -> Result<File> {
    if !create {
        let m = path.symlink_metadata()?;
        ensure!(plain(&m) && m.is_file(), "文件无效或为链接");
    }
    let mut options = File::options();
    options.read(true).write(write).create_new(create);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = options.open(path)?;
    let m = file.metadata()?;
    ensure!(plain(&m) && m.is_file(), "文件无效或为链接");
    Ok(file)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Identity(u64, u64);

#[cfg(unix)]
pub fn identity(file: &File) -> Result<(Identity, u64)> {
    use std::os::unix::fs::MetadataExt;
    let m = file.metadata()?;
    Ok((Identity(m.dev(), m.ino()), m.nlink()))
}

#[cfg(windows)]
pub fn identity(file: &File) -> Result<(Identity, u64)> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle,
    };
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // 句柄在调用期间由 file 持有，输出缓冲区独占且仅在调用成功后读取。
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    Ok((
        Identity(info.dwVolumeSerialNumber.into(), index),
        info.nNumberOfLinks.into(),
    ))
}

pub fn same(base: &Path, path: &Path, expected: Identity) -> bool {
    path.parent()
        .is_some_and(|parent| inside(base, parent).is_ok())
        && open(path, false, false)
            .and_then(|f| identity(&f))
            .is_ok_and(|(actual, _)| actual == expected)
}

pub fn remove_owned(base: &Path, path: &Path, expected: Identity) {
    if same(base, path, expected) {
        let _ = fs::remove_file(path);
    }
}

#[derive(Clone)]
pub struct Source {
    pub path: PathBuf,
    pub size: u64,
    identity: Identity,
}

impl Source {
    pub fn snapshot(path: PathBuf) -> Result<Self> {
        let file = Self::read(&path)?;
        let size = file.metadata()?.len();
        check_size(size)?;
        Ok(Self {
            path,
            size,
            identity: identity(&file)?.0,
        })
    }

    fn read(path: &Path) -> Result<File> {
        if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            root(dir)?;
        }
        open(path, false, false)
    }

    fn checked(&self) -> Result<(File, u64)> {
        let file = Self::read(&self.path)?;
        let size = file.metadata()?.len();
        check_size(size)?;
        ensure!(
            identity(&file)?.0 == self.identity,
            "源文件已替换，请重新选择"
        );
        Ok((file, size))
    }

    pub fn current_size(&self) -> Result<u64> {
        Ok(self.checked()?.1)
    }

    pub fn open(&self) -> Result<File> {
        let (file, size) = self.checked()?;
        ensure!(size == self.size, "源文件已更改，请重新选择");
        Ok(file)
    }
}
