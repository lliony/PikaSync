use crate::preflight::{List, shares};
use anyhow::{Context, Result, bail, ensure};
use pikasync::{Service, ServiceOptions, addresses, checked_directory};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

#[derive(Clone, Serialize, Deserialize)]
struct Config {
    device_name: String,
    receive_dir: PathBuf,
    last_ip: Option<Ipv4Addr>,
}

fn hostname() -> String {
    #[cfg(windows)]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    #[cfg(not(windows))]
    let name = std::process::Command::new("/bin/hostname")
        .output()
        .map(|out| String::from_utf8_lossy(&out.stdout).into_owned())
        .unwrap_or_default();
    ServiceOptions::pikasync(name).device_name
}

fn validate_dir(path: &Path) -> Result<()> {
    ensure!(
        path.is_absolute() && path.to_str().is_some(),
        "接收目录路径无效"
    );
    checked_directory(path).context("接收目录不存在或包含链接，请更改目录")?;
    Ok(())
}

impl Config {
    fn read(file: &Path, default_dir: PathBuf) -> Result<Self> {
        match fs::read(file) {
            Ok(data) => {
                let mut saved: Self = serde_json::from_slice(&data)
                    .with_context(|| format!("配置损坏，请检查 {}", file.display()))?;
                saved.device_name = ServiceOptions::pikasync(&saved.device_name).device_name;
                Ok(saved)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                device_name: hostname(),
                receive_dir: default_dir,
                last_ip: None,
            }),
            Err(err) => Err(err).context("无法读取 PikaSync 配置"),
        }
    }

    fn save(&self, file: &Path) -> Result<()> {
        let mut tmp = NamedTempFile::new_in(file.parent().context("配置目录无效")?)?;
        serde_json::to_writer_pretty(tmp.as_file_mut(), self)?;
        tmp.as_file().sync_all()?;
        tmp.persist(file).context("无法保存 PikaSync 配置")?;
        Ok(())
    }
}

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Destination {
    Phone,
    Computer,
}

pub struct Desktop {
    config: Config,
    file: PathBuf,
    db: PathBuf,
    default_dir: PathBuf,
    interfaces: Vec<Ipv4Addr>,
    service: Option<Service>,
    issue: Option<String>,
    outgoing_address: Option<String>,
    phone: List,
    computer: List,
    pub revision: u64,
}

impl Desktop {
    pub fn new(
        config_dir: PathBuf,
        data: PathBuf,
        downloads: PathBuf,
        interfaces: Vec<Ipv4Addr>,
    ) -> Result<Self> {
        fs::create_dir_all(&config_dir)?;
        fs::create_dir_all(&data)?;
        let file = config_dir.join("config.json");
        let default_dir = downloads.join("PikaSync");
        let config = Config::read(&file, default_dir.clone())?;
        let mut desktop = Self {
            config,
            file,
            db: data.join("transfers.sqlite3"),
            default_dir,
            interfaces: vec![],
            service: None,
            issue: None,
            outgoing_address: None,
            phone: List::default(),
            computer: List::default(),
            revision: 0,
        };
        desktop.bind(interfaces)?;
        Ok(desktop)
    }

    pub fn refresh(&mut self) -> Result<()> {
        self.bind(addresses())
    }

    fn bind(&mut self, interfaces: Vec<Ipv4Addr>) -> Result<()> {
        self.interfaces = interfaces;
        let selected = self
            .config
            .last_ip
            .filter(|ip| self.interfaces.contains(ip))
            .or_else(|| self.interfaces.first().copied());
        if self.service.is_some() && selected == self.config.last_ip {
            return Ok(());
        }
        let mut next = self.config.clone();
        if selected.is_some() {
            next.last_ip = selected;
        }
        self.restart(next, selected)
    }

    pub fn configure(&mut self, device_name: Option<String>, ip: Option<Ipv4Addr>) -> Result<()> {
        let mut next = self.config.clone();
        if let Some(name) = device_name {
            ensure!(
                name.chars().any(|c| !c.is_control() && !c.is_whitespace()),
                "请输入设备名"
            );
            next.device_name = ServiceOptions::pikasync(name).device_name;
        }
        if let Some(ip) = ip {
            ensure!(
                ip.is_private() && addresses().contains(&ip),
                "网卡不可用，请刷新网卡"
            );
            next.last_ip = Some(ip);
        }
        if let Some(service) = &self.service {
            let s = service.status();
            ensure!(
                s["code"] == "" && s["sending"] == false && s["outgoing"] == false,
                "请先断开当前连接，再修改设备名或网卡"
            );
        }
        let selected = next.last_ip.filter(|ip| self.interfaces.contains(ip));
        self.restart(next, selected)
    }

    fn restart(&mut self, next: Config, selected: Option<Ipv4Addr>) -> Result<()> {
        next.save(&self.file)?;
        self.config = next;
        self.service = None;
        self.outgoing_address = None;
        self.issue = None;
        match self.start(selected) {
            Ok(service) => self.service = Some(service),
            Err(error) => self.issue = Some(format!("{error:#}")),
        }
        Ok(())
    }

    fn start(&self, selected: Option<Ipv4Addr>) -> Result<Service> {
        let dir = &self.config.receive_dir;
        if dir == &self.default_dir
            && dir
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            let downloads = dir.parent().context("系统下载目录不可用")?;
            if downloads
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
            {
                validate_dir(downloads.parent().context("无法创建下载目录")?)?;
                fs::create_dir(downloads)?;
            }
            validate_dir(downloads)?;
            fs::create_dir(dir).context("无法创建默认接收目录，请更改目录")?;
        }
        validate_dir(dir)?;
        let ip =
            selected.context("没有可用的私有 IPv4 网卡，请连接私人 Wi-Fi 或个人热点后刷新网卡")?;
        let shares = shares(&self.phone.items)?;
        tokio::runtime::Handle::current()
            .block_on(Service::start_with_options(
                ip,
                Some(dir.clone()),
                self.db.clone(),
                shares,
                ServiceOptions::pikasync(&self.config.device_name),
                |_| {},
            ))
            .context("快传服务启动失败，请检查网络后刷新网卡")
    }

    pub fn receive_dir(&self) -> Result<&Path> {
        validate_dir(&self.config.receive_dir)?;
        Ok(&self.config.receive_dir)
    }

    pub fn change_dir(&mut self, path: PathBuf) -> Result<()> {
        validate_dir(&path)?;
        let mut next = self.config.clone();
        next.receive_dir = path.clone();
        if let Some(service) = &self.service {
            service.set_target(Some(path))?;
            if let Err(err) = next.save(&self.file) {
                if service
                    .set_target(Some(self.config.receive_dir.clone()))
                    .is_err()
                {
                    self.service = None;
                    self.issue = Some("无法恢复接收目录，服务已停止，请刷新网卡".into());
                }
                return Err(err);
            }
            self.config = next;
            Ok(())
        } else {
            next.save(&self.file)?;
            self.config = next;
            self.refresh()
        }
    }

    pub fn service(&mut self) -> Result<&mut Service> {
        self.service.as_mut().context("快传服务未启动，请刷新网卡")
    }

    pub fn status(&self, revision: Option<u64>) -> Value {
        let service = self.service.as_ref().map(|s| {
            let mut status = s.status();
            if let Some(fields) = status.as_object_mut() {
                fields.remove("paths");
                fields.remove("peers");
            }
            status["address"] = json!(s.address);
            status["url"] = json!(format!("http://{}", s.address));
            status["fingerprint"] = json!(s.fingerprint);
            if status["outgoing"] == true || status["sending"] == true {
                status["outgoing_address"] = json!(self.outgoing_address);
            } else if status["seconds"] != 0 {
                status["qr"] = json!(s.qr);
            }
            status
        });
        let mut state = json!({
            "config": self.config, "interfaces": self.interfaces,
            "service": service, "issue": self.issue, "revision": self.revision,
            "counts": {"phone": self.phone.items.len(), "computer": self.computer.items.len()},
        });
        if revision != Some(self.revision) {
            state["lists"] = json!({"phone": self.phone, "computer": self.computer});
        }
        state
    }

    pub fn list(&self, destination: Destination) -> &List {
        match destination {
            Destination::Phone => &self.phone,
            Destination::Computer => &self.computer,
        }
    }

    pub fn replace(&mut self, destination: Destination, list: List, revision: u64) -> Result<()> {
        ensure!(self.revision == revision, "清单已更新，请重新选择");
        match destination {
            Destination::Phone => {
                if let Some(service) = &self.service {
                    let shared: Vec<_> = self
                        .phone
                        .items
                        .iter()
                        .map(|item| item.name.as_str())
                        .collect();
                    let next: Vec<_> = list.items.iter().map(|item| item.name.as_str()).collect();
                    if shared != next {
                        service.set_shares(shares(&list.items)?)?;
                    }
                }
                self.phone = list;
            }
            Destination::Computer => self.computer = list,
        }
        self.revision += 1;
        Ok(())
    }

    pub fn remove(&mut self, destination: Destination, name: Option<String>) -> Result<()> {
        let mut list = List::default();
        if let Some(name) = name {
            list.items = self
                .list(destination)
                .items
                .iter()
                .filter(|item| item.name != name)
                .cloned()
                .collect();
        }
        self.replace(destination, list, self.revision)
    }

    pub fn send(
        &mut self,
        address: String,
        fingerprint: String,
        disconnect_code: Option<String>,
    ) -> Result<()> {
        let target: SocketAddrV4 = address.parse().context("请输入目标 IPv4 地址和端口")?;
        ensure!(
            target.port() != 0
                && (target.ip().is_private() || cfg!(test) && target.ip().is_loopback()),
            "请输入私有 IPv4 地址和端口"
        );
        ensure!(
            fingerprint.len() == 12 && fingerprint.bytes().all(|b| b.is_ascii_hexdigit()),
            "请输入 12 位十六进制指纹"
        );
        ensure!(!self.computer.items.is_empty(), "请先添加电脑待发文件");
        let files = shares(&self.computer.items)?;
        let service = self.service()?;
        ensure!(address != service.address, "目标地址不能是本机");
        let status = service.status();
        if status["code"] != "" {
            if disconnect_code.as_deref() != status["code"].as_str() {
                bail!("已有设备连接或申请配对，请先断开当前连接");
            }
            service.disconnect()?;
        }
        service.send_files(address.clone(), fingerprint, files)?;
        self.outgoing_address = Some(address);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preflight::scan;
    use std::time::Duration;
    use tempfile::tempdir;

    fn desktop(root: &Path, ips: Vec<Ipv4Addr>) -> Result<Desktop> {
        Desktop::new(
            root.join("config"),
            root.join("data"),
            root.join("Downloads"),
            ips,
        )
    }

    #[test]
    fn offline_configuration_recovers_and_persists() -> Result<()> {
        let root = tempdir()?;
        let mut d = desktop(root.path(), vec![])?;
        assert!(d.status(None)["issue"].as_str().unwrap().contains("IPv4"));
        assert_eq!(d.receive_dir()?, root.path().join("Downloads/PikaSync"));
        assert!(!d.config.device_name.is_empty());
        d.configure(Some(format!(" 设备\n{}", "名".repeat(50))), None)?;
        assert!(d.config.device_name.len() <= 60);
        assert!(!d.config.device_name.contains('\n'));
        assert!(d.configure(None, Some(Ipv4Addr::new(8, 8, 8, 8))).is_err());
        let runtime = tokio::runtime::Runtime::new()?;
        let _guard = runtime.enter();
        d.bind(vec![Ipv4Addr::LOCALHOST])?;
        let dir = root.path().join("收件");
        fs::create_dir(&dir)?;
        d.change_dir(dir.clone())?;
        let reopened = desktop(root.path(), vec![])?;
        assert_eq!(reopened.receive_dir()?, dir);
        assert_eq!(reopened.config.last_ip, Some(Ipv4Addr::LOCALHOST));
        assert_eq!(reopened.config.device_name, d.config.device_name);
        fs::write(&d.file, "broken")?;
        assert!(desktop(root.path(), vec![]).is_err());
        assert_eq!(fs::read_to_string(&d.file)?, "broken");
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirected_receive_dir_at_open_and_restart() -> Result<()> {
        let root = tempdir()?;
        let d = desktop(root.path(), vec![])?;
        let dir = d.receive_dir()?.to_owned();
        fs::remove_dir(&dir)?;
        std::os::unix::fs::symlink(root.path(), &dir)?;
        assert!(d.receive_dir().is_err());
        let reopened = desktop(root.path(), vec![])?;
        assert!(reopened.receive_dir().is_err());
        assert!(reopened.issue.unwrap().contains("链接"));
        Ok(())
    }

    #[tokio::test]
    async fn only_phone_shares_are_visible_and_handoff_requires_consent() -> Result<()> {
        let root = tempdir()?;
        let base = root.path().to_owned();
        let mut sender =
            tokio::task::spawn_blocking(move || desktop(&base, vec![Ipv4Addr::LOCALHOST]))
                .await??;
        let web = root.path().join("phone.txt");
        let private = root.path().join("computer.txt");
        fs::write(&web, b"web")?;
        fs::write(&private, b"private")?;
        let phone = Destination::Phone;
        let pc = Destination::Computer;
        sender.replace(phone, scan(vec![], vec![web]), 0)?;
        sender.replace(pc, scan(vec![], vec![private]), 1)?;
        let state = sender.status(None);
        assert!(sender.status(Some(2)).get("lists").is_none());
        assert_eq!(state["counts"], json!({"phone":1, "computer":1}));
        let s = &state["service"];
        let api = format!("{}/api/v1", s["url"].as_str().unwrap());
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()?;
        let pair: Value = client
            .post(format!("{api}/pair"))
            .json(&json!({"name":"phone","pin":s["pin"]}))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        let code = pair["code"].as_str().unwrap();
        sender.service()?.approve(code, true, true)?;
        let listing = || {
            client
                .get(format!("{api}/shares/current"))
                .bearer_auth(pair["token"].as_str().unwrap())
                .send()
        };
        let files: Value = listing().await?.error_for_status()?.json().await?;
        assert_eq!(files.as_array().unwrap().len(), 1);
        assert_eq!(files[0]["name"], "phone.txt");
        sender.remove(phone, Some("phone.txt".into()))?;
        assert_eq!(listing().await?.json::<Value>().await?, json!([]));
        assert_eq!(sender.list(pc).items.len(), 1);
        let target = root.path().join("target");
        fs::create_dir(&target)?;
        let mut receiver = Service::start_with_options(
            Ipv4Addr::LOCALHOST,
            Some(target.clone()),
            root.path().join("db"),
            vec![],
            ServiceOptions::pikasync("receiver"),
            |_| {},
        )
        .await?;
        let mut handoff =
            |code| sender.send(receiver.address.clone(), receiver.fingerprint.clone(), code);
        assert!(handoff(None).is_err());
        assert!(handoff(Some("wrong".into())).is_err());
        assert_eq!(listing().await?.status(), 200);
        handoff(Some(code.into()))?;
        assert_eq!(listing().await?.status(), 403);
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                let state = receiver.status();
                if state["secure"] == true && state["approved"] == false {
                    receiver
                        .approve(state["code"].as_str().unwrap(), true, false)
                        .unwrap();
                }
                if sender.service().unwrap().status()["sending"] == false {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        })
        .await?;
        assert_eq!(fs::read(target.join("computer.txt"))?, b"private");
        assert!(!target.join("phone.txt").exists());
        assert_eq!(sender.service()?.status()["outgoing"], true);
        sender.service()?.disconnect()?;
        assert_eq!(sender.service()?.status()["outgoing"], false);
        receiver.disconnect()?;
        Ok(())
    }
}
