use super::*;
use reqwest::Client;
use std::fs;
fn entry(name: &str, data: &[u8]) -> Entry {
    Entry {
        name: name.into(),
        size: data.len() as u64,
        hash: format!("{:x}", Sha256::digest(data)),
    }
}
#[test]
fn recovery() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let db = root.join("sync.db");
    for bad in [
        "../a.jpg",
        "/a.jpg",
        "a.exe",
        "C:/a.jpg",
        "sub/../a.jpg",
        "a\\b.jpg",
        "NUL.jpg",
    ] {
        assert!(Batch::create(root, &db, vec![entry(bad, b"x")]).is_err())
    }
    let mut data = vec![2; BLOCK as usize + 7];
    data[..3].copy_from_slice(&[255, 216, 255]);
    let entries = vec![entry("album/test.jpg", &data)];
    let mut b = Batch::create(root, &db, entries.clone()).unwrap();
    let f = b.files[0].id.clone();
    assert!(b.put(&f, 1, &[2; 7]).is_err());
    b.put(&f, 0, &data[..BLOCK as usize]).unwrap();
    assert!(b.finish().is_err());
    let mut b = Batch::create(root, &db, entries.clone()).unwrap();
    assert_eq!(b.files[0].offset, BLOCK);
    b.put(&b.files[0].id.clone(), 1, &[1; 7]).unwrap();
    assert!(b.finish().is_err());
    let mut b = Batch::create(root, &db, entries.clone()).unwrap();
    for (i, chunk) in data.chunks(BLOCK as usize).enumerate() {
        b.put(&b.files[0].id.clone(), i as u64, chunk).unwrap();
    }
    let p = b.finish().unwrap();
    assert_eq!(fs::read(&p[0]).unwrap(), data);
    assert!(Batch::create(root, &db, entries).unwrap().files[0].skip);
    let mut b = Batch::create(
        root,
        &db,
        vec![
            entry("album/test.jpg", b"\xff\xd8\xffhello"),
            entry("album/test.mov", b"0000ftyp"),
        ],
    )
    .unwrap();
    for (i, d) in [b"\xff\xd8\xffhello", b"0000ftyp"].iter().enumerate() {
        b.put(&b.files[i].id.clone(), 0, *d).unwrap();
    }
    let paths = b.finish().unwrap();
    assert_eq!(paths[0].file_stem(), paths[1].file_stem());
    assert_ne!(paths[0], p[0]);
    assert_eq!(fs::read(&p[0]).unwrap(), data);
}
async fn service(root: &std::path::Path) -> Service {
    let path = root.join("photo.jpg");
    fs::write(&path, b"\xff\xd8\xffabc").unwrap();
    Service::start(
        Ipv4Addr::LOCALHOST,
        Some(root.into()),
        root.join("sync.db"),
        vec![Share {
            name: "photo.jpg".into(),
            path,
            thumb: None,
        }],
        |_| {},
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn renew_expired_qr() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = service(dir.path()).await;
    let old_qr = s.qr.clone();
    let old = {
        let mut p = s.core.pair.lock().unwrap();
        p.invite.created -= std::time::Duration::from_secs(121);
        p.invite.secret.clone()
    };
    let api = format!("http://{}/api/v1/pair", s.address);
    let c = Client::builder().no_proxy().build().unwrap();
    let pair = |secret: &str| {
        c.post(&api)
            .json(&json!({"name":"phone","secret":secret}))
            .send()
    };
    assert_eq!(s.status()["seconds"], 0);
    assert_eq!(pair(&old).await.unwrap().status(), 403);
    s.refresh_qr().unwrap();
    assert_ne!(old_qr, s.qr);
    assert!(s.status()["seconds"].as_u64().unwrap() > 0);
    assert_eq!(s.status()["count"], 1);
    assert_eq!(pair(&old).await.unwrap().status(), 403);
    let fresh = s.core.pair.lock().unwrap().invite.secret.clone();
    assert!(pair(&fresh).await.unwrap().status().is_success());
    assert!(s.refresh_qr().is_err());
}
#[tokio::test]
async fn phone() {
    let dir = tempfile::tempdir().unwrap();
    let s = service(dir.path()).await;
    let api = format!("http://{}/api/v1", s.address);
    let c = Client::builder().no_proxy().build().unwrap();
    let pair = || {
        c.post(format!("{api}/pair"))
            .json(&json!({"name":"phone","secret":s.core.pair.lock().unwrap().invite.secret}))
            .send()
    };
    let r: Value = pair().await.unwrap().json().await.unwrap();
    assert_eq!(pair().await.unwrap().status(), 403);
    let token = r["token"].as_str().unwrap();
    let list = || {
        c.get(format!("{api}/shares/current"))
            .bearer_auth(token)
            .send()
    };
    assert_eq!(list().await.unwrap().status(), 403);
    s.approve(r["code"].as_str().unwrap(), false, true).unwrap();
    let items: Value = list().await.unwrap().json().await.unwrap();
    let url = format!(
        "{api}/shares/current/files/{}/original",
        items[0]["id"].as_str().unwrap()
    );
    let res = c
        .get(url)
        .header("range", "bytes=3-5")
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    assert_eq!(res.status(), 206);
    assert_eq!(res.text().await.unwrap(), "abc");
    assert_eq!(
        c.post(format!("{api}/transfers"))
            .bearer_auth(token)
            .json(&vec![entry("test.jpg", b"a")])
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
}
#[tokio::test]
async fn desktop() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = service(a.path()).await;
    let receiver = service(b.path()).await;
    sender
        .send(receiver.address.clone(), receiver.fingerprint.clone())
        .unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let state = receiver.status();
        if state["secure"] == true && state["approved"] == false {
            receiver
                .approve(state["code"].as_str().unwrap(), true, false)
                .unwrap()
        }
        if sender.status()["message"]
            .as_str()
            .unwrap()
            .contains("发送完成")
        {
            assert_eq!(
                fs::read(receiver.status()["paths"][0].as_str().unwrap()).unwrap(),
                b"\xff\xd8\xffabc"
            );
            return;
        }
    }
    panic!("{}", sender.status())
}

#[tokio::test]
#[ignore = "需要 2 GB 可用磁盘"]
async fn large_transfer() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut shares = vec![];
    for i in 0..1000 {
        let name = format!("test-{i}.jpg");
        let path = a.path().join(&name);
        fs::write(
            &path,
            [&[0xff, 0xd8, 0xff, 0xe0][..], i.to_string().as_bytes()].concat(),
        )
        .unwrap();
        if i == 0 {
            fs::OpenOptions::new()
                .write(true)
                .open(&path)
                .unwrap()
                .set_len(2 << 30)
                .unwrap()
        }
        shares.push(Share {
            path,
            name,
            thumb: None,
        });
    }
    let sender = Service::start(
        Ipv4Addr::LOCALHOST,
        None,
        a.path().join("db"),
        shares,
        |_| {},
    )
    .await
    .unwrap();
    let receiver = service(b.path()).await;
    sender
        .send(receiver.address.clone(), receiver.fingerprint.clone())
        .unwrap();
    for _ in 0..3000 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let s = receiver.status();
        if s["secure"] == true && s["approved"] == false {
            receiver
                .approve(s["code"].as_str().unwrap(), true, false)
                .unwrap()
        }
        let message = sender.status()["message"].to_string();
        assert!(!message.contains("失败"), "{message}");
        if message.contains("发送完成") {
            let paths = s["paths"].as_array().unwrap();
            assert_eq!(paths.len(), 1000);
            for path in paths {
                let p = std::path::Path::new(path.as_str().unwrap());
                assert_eq!(
                    storage::digest(&a.path().join(p.file_name().unwrap())).unwrap(),
                    storage::digest(p).unwrap()
                );
            }
            return;
        }
    }
    panic!("传输超时")
}

#[tokio::test]
#[ignore = "本机浏览器集成测试"]
async fn mobile_browser() {
    let dir = tempfile::tempdir().unwrap();
    let s = service(dir.path()).await;
    let url = format!(
        "http://{}/#{}",
        s.address,
        s.core.pair.lock().unwrap().invite.secret
    );
    let mut child =
        tokio::process::Command::new(std::env::var("PYTHON").unwrap_or("python3".into()))
            .arg("../../scripts/browser.py")
            .env("TEST_URL", url)
            .kill_on_drop(true)
            .spawn()
            .unwrap();
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let state = s.status();
        if state["approved"] == false && state["code"] != "" {
            s.approve(state["code"].as_str().unwrap(), true, true)
                .unwrap();
        }
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            return;
        }
    }
    panic!("浏览器测试超时")
}

#[test]
fn rejects_wrong_header_and_directory_link() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("sync.db");
    let mut b = Batch::create(dir.path(), &db, vec![entry("x.jpg", b"plain text")]).unwrap();
    b.put(&b.files[0].id.clone(), 0, b"plain text").unwrap();
    assert!(b.finish().is_err());
    #[cfg(unix)]
    {
        let outside = tempfile::tempdir().unwrap();
        let day = chrono::Local::now().format("%Y-%m-%d").to_string();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("快传收件箱").join(day))
            .unwrap();
        let mut b = Batch::create(dir.path(), &db, vec![entry("x.jpg", b"\xff\xd8\xff")]).unwrap();
        b.put(&b.files[0].id.clone(), 0, b"\xff\xd8\xff").unwrap();
        assert!(b.finish().is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn upload_only_phone_cannot_download_after_adding_or_replacing_shares() {
    let dir = tempfile::tempdir().unwrap();
    let photo = |name| share(dir.path(), name, b"\xff\xd8\xffphoto");
    let s = Service::start(
        Ipv4Addr::LOCALHOST,
        Some(dir.path().into()),
        dir.path().join("sync.db"),
        vec![photo("private.jpg")],
        |_| {},
    )
    .await
    .unwrap();
    let c = http_client();
    let secret = s.core.lock().invite.secret.clone();
    let pair: Value = c
        .post(format!("{}/pair", api(&s)))
        .json(&json!({"name":"phone","secret":secret}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    s.approve(pair["code"].as_str().unwrap(), true, false)
        .unwrap();
    let token = pair["token"].as_str().unwrap();
    assert!(
        s.approve(pair["code"].as_str().unwrap(), true, true)
            .is_err()
    );
    assert_upload_only(&s, &c, token).await;
    for (name, added) in [("private.jpg", 0), ("extra.jpg", 1)] {
        assert_eq!(s.add_shares(vec![photo(name)]).unwrap(), added);
        assert_upload_only(&s, &c, token).await;
    }
    s.set_shares(vec![photo("other.jpg")]).unwrap();
    assert_upload_only(&s, &c, token).await;
    s.set_shares(vec![]).unwrap();
    s.add_shares(vec![photo("new.jpg")]).unwrap();
    assert_upload_only(&s, &c, token).await;
}

#[tokio::test]
async fn add_shares_after_phone_connected() {
    let dir = tempfile::tempdir().unwrap();
    let s = Service::start(
        Ipv4Addr::LOCALHOST,
        Some(dir.path().into()),
        dir.path().join("sync.db"),
        vec![share(dir.path(), "original.jpg", b"\xff\xd8\xffold")],
        |_| {},
    )
    .await
    .unwrap();
    let api = format!("http://{}/api/v1", s.address);
    let c = Client::builder().no_proxy().build().unwrap();
    let pair: Value = c
        .post(format!("{api}/pair"))
        .json(&json!({"name":"phone","secret":s.core.pair.lock().unwrap().invite.secret}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let token = pair["token"].as_str().unwrap();
    s.approve(pair["code"].as_str().unwrap(), true, true)
        .unwrap();
    let key = s.core.lock().shares[0].id.clone();
    let tag: String = c
        .post(format!("{api}/shares/current/ticket/{key}"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    let old_url = format!("{api}/download/{tag}");
    assert_eq!(c.head(&old_url).send().await.unwrap().status(), 200);
    s.set_shares(vec![]).unwrap();
    let st: Value = c
        .get(format!("{api}/status"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["download"], true);
    assert_eq!(st["count"], 0);

    let p1 = dir.path().join("added-1.jpg");
    let p2 = dir.path().join("added-2.jpg");
    fs::write(&p1, b"\xff\xd8\xffone").unwrap();
    fs::write(&p2, b"\xff\xd8\xfftwo").unwrap();
    assert_eq!(
        s.add_shares(vec![Share {
            name: "added-1.jpg".into(),
            path: p1.clone(),
            thumb: None,
        }])
        .unwrap(),
        1
    );
    // 重复路径去重，新路径顺序追加。
    assert_eq!(
        s.add_shares(vec![
            Share {
                name: "added-1.jpg".into(),
                path: p1,
                thumb: None,
            },
            Share {
                name: "added-2.jpg".into(),
                path: p2,
                thumb: None,
            },
        ])
        .unwrap(),
        1
    );
    // 清单重新填充后，原来的下载授权仍有效，旧链接不能恢复。
    for request in [c.head(&old_url), c.get(&old_url)] {
        assert_eq!(request.send().await.unwrap().status(), 403);
    }
    let st: Value = c
        .get(format!("{api}/status"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(st["download"], true);
    assert_eq!(st["count"], 2);
    let items: Value = c
        .get(format!("{api}/shares/current"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let arr = items.as_array().unwrap();
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["name"], "added-1.jpg");
    assert_eq!(arr[1]["name"], "added-2.jpg");
    let body = c
        .get(format!(
            "{api}/shares/current/files/{}/original",
            arr[1]["id"].as_str().unwrap()
        ))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    assert_eq!(&body[..], b"\xff\xd8\xfftwo");
}

#[tokio::test]
async fn add_shares_after_desktop_send() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = service(a.path()).await;
    let receiver = service(b.path()).await;
    sender
        .send(receiver.address.clone(), receiver.fingerprint.clone())
        .unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let state = receiver.status();
        if state["secure"] == true && state["approved"] == false {
            receiver
                .approve(state["code"].as_str().unwrap(), true, false)
                .unwrap();
        }
        if sender.status()["message"]
            .as_str()
            .unwrap()
            .contains("发送完成")
        {
            break;
        }
    }
    let extra = a.path().join("second.jpg");
    fs::write(&extra, b"\xff\xd8\xffextra").unwrap();
    assert_eq!(
        sender
            .add_shares(vec![Share {
                name: "second.jpg".into(),
                path: extra,
                thumb: None,
            }])
            .unwrap(),
        1
    );
    assert_eq!(sender.status()["count"], 2);
    sender
        .send(receiver.address.clone(), receiver.fingerprint.clone())
        .unwrap();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if sender.status()["message"]
            .as_str()
            .unwrap()
            .contains("发送完成 · 对方新增 1 个文件")
        {
            let paths = receiver.status()["paths"].as_array().unwrap().clone();
            assert_eq!(paths.len(), 1);
            assert_eq!(
                fs::read(paths[0].as_str().unwrap()).unwrap(),
                b"\xff\xd8\xffextra"
            );
            return;
        }
    }
    panic!("{}", sender.status())
}

fn any_batch(dir: &std::path::Path, entries: Vec<Entry>) -> Result<Batch> {
    Batch::prepare(
        dir,
        &dir.join("sync.db"),
        entries,
        &ServiceOptions::pikasync("test"),
    )
}

fn put(b: &mut Batch, i: usize, bytes: &[u8]) {
    b.put(&b.files[i].id.clone(), 0, bytes).unwrap();
}

fn parts(dir: &std::path::Path) -> Vec<PathBuf> {
    fs::read_dir(dir.join(".pika-parts"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect()
}

#[test]
fn any_names_isolation_and_cleanup() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("Makefile"), "original").unwrap();
    fs::write(root.join("É.pdf"), "original").unwrap();
    fs::create_dir(root.join("folder")).unwrap();
    let names = [
        "Makefile",
        "Makefile",
        "makefile.txt",
        "a/Makefile",
        "b/Makefile",
        "e\u{301}.pdf",
        "Folder",
        "foo",
        "FOO/bar",
        "fake.jpg",
    ];
    let entries: Vec<_> = names.iter().map(|name| entry(name, b"same")).collect();
    let mut b = any_batch(root, entries.clone()).unwrap();
    put(&mut b, 0, b"same");
    put(&mut b, 3, b"same");
    let mut b = any_batch(root, entries.clone()).unwrap();
    for i in 0..names.len() {
        assert_eq!(b.files[i].offset, if i == 0 || i == 3 { 4 } else { 0 });
        assert!(!b.files[i].skip);
        put(&mut b, i, b"same");
    }
    assert_eq!(parts(root).len(), names.len());
    let files = b.finish().unwrap();
    for (file, expected) in files.iter().zip([
        "Makefile (1)",
        "Makefile (2)",
        "makefile.txt",
        "a/Makefile",
        "b/Makefile",
        "é (1).pdf",
        "Folder (1)",
        "foo (1)",
        "FOO/bar",
        "fake.jpg",
    ]) {
        assert!(file.ends_with(expected), "{file:?}");
        assert_eq!(fs::read(file).unwrap(), b"same");
    }
    assert_eq!(fs::read(root.join("Makefile")).unwrap(), b"original");
    assert!(parts(root).is_empty());
    let db = rusqlite::Connection::open(root.join("sync.db")).unwrap();
    assert_eq!(
        db.query_row("SELECT count(*) FROM resume", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        any_batch(root, entries)
            .unwrap()
            .files
            .iter()
            .all(|s| !s.skip && s.offset == 0)
    );
}

#[test]
fn common_limits_and_conflicts() {
    let dir = tempfile::tempdir().unwrap();
    for name in [
        "a//b",
        "../a",
        "/a",
        "a./b",
        "a ",
        "x\u{1}",
        "COM¹.pdf",
        "LPT²",
        "a/COn .txt",
        "a/.pika-parts",
        "C:/x",
        "a:b",
        "a\\b",
        &"中".repeat(81),
        &("a/".repeat(24) + "x"),
        &vec!["x".repeat(220); 5].join("/"),
    ] {
        assert!(
            any_batch(dir.path(), vec![entry(name, b"x")]).is_err(),
            "{name}"
        );
    }
    assert!(storage::valid(&"中".repeat(80), FilePolicy::AnyFile));
    assert!(storage::valid(
        &("a/".repeat(23) + "x"),
        FilePolicy::AnyFile
    ));
    for size in [0, files::MAX_SIZE + 1] {
        let mut e = entry("foo", b"x");
        e.size = size;
        assert!(any_batch(dir.path(), vec![e]).is_err());
    }
    assert!(any_batch(dir.path(), vec![entry("foo", b"x"); 10001]).is_err());
    fs::write(dir.path().join("existing"), b"file").unwrap();
    assert!(any_batch(dir.path(), vec![entry("Existing/k", b"x")]).is_err());
    let options = ServiceOptions {
        inbox_dir: Some("a/b".into()),
        ..Default::default()
    };
    assert!(
        Batch::prepare(
            dir.path(),
            &dir.path().join("db"),
            vec![entry("f.jpg", b"x")],
            &options
        )
        .is_err()
    );
}

#[test]
fn whole_batch_rollback_and_identity_bound_removal() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut b = any_batch(root, vec![entry("1", b"foo"), entry("2", b"bar")]).unwrap();
    put(&mut b, 0, b"foo");
    put(&mut b, 1, b"bar");
    fs::write(root.join("2"), b"concurrent").unwrap();
    assert!(b.finish().is_err());
    assert!(!root.join("1").exists());
    assert_eq!(fs::read(root.join("2")).unwrap(), b"concurrent");
    assert_eq!(parts(root).len(), 2);
    let paths = b.finish().unwrap();
    assert_eq!(paths.len(), 2);
    assert!(paths[1].ends_with("2 (1)"));
    let f = fs::File::open(&paths[0]).unwrap();
    let old = files::identity(&f).unwrap().0;
    fs::rename(&paths[0], root.join("old")).unwrap();
    fs::write(&paths[0], b"unrelated").unwrap();
    files::remove_owned(paths[0].parent().unwrap(), &paths[0], old);
    assert_eq!(fs::read(&paths[0]).unwrap(), b"unrelated");
}

#[test]
fn multiply_linked_part_is_never_truncated_or_appended() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let bytes = vec![b'x'; BLOCK as usize + 1];
    let entries = vec![entry("file", &bytes)];
    let mut b = any_batch(root, entries.clone()).unwrap();
    put(&mut b, 0, &bytes[..BLOCK as usize]);
    let delivered = root.join("delivered");
    fs::hard_link(&parts(root)[0], &delivered).unwrap();
    assert!(b.put(&b.files[0].id.clone(), 1, b"x").is_err());
    assert_eq!(b.files[0].offset, 0);
    put(&mut b, 0, &bytes[..BLOCK as usize]);
    assert_eq!(parts(root).len(), 2);
    assert_eq!(fs::read(&delivered).unwrap(), &bytes[..BLOCK as usize]);
    let other = root.join("other");
    let current: String = rusqlite::Connection::open(root.join("sync.db"))
        .unwrap()
        .query_row("SELECT part FROM resume", [], |r| r.get(0))
        .unwrap();
    fs::hard_link(current, &other).unwrap();
    fs::write(&other, b"already published").unwrap();
    let b = any_batch(root, entries).unwrap();
    assert_eq!(b.files[0].offset, 0);
    assert_eq!(fs::read(&other).unwrap(), b"already published");
}

#[cfg(unix)]
#[test]
fn private_stage_and_link_checks() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let outside = tempfile::tempdir().unwrap();
    let entries = vec![entry("file", b"x")];
    let stage = root.join(".pika-parts");
    symlink(outside.path(), &stage).unwrap();
    assert!(any_batch(root, entries.clone()).is_err());
    assert!(any_batch(&stage, entries.clone()).is_err());
    fs::remove_file(&stage).unwrap();
    let mut b = any_batch(root, entries.clone()).unwrap();
    assert_eq!(
        stage.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    put(&mut b, 0, b"x");
    let part = parts(root).pop().unwrap();
    fs::remove_file(&part).unwrap();
    let external = outside.path().join("external");
    fs::write(&external, b"x").unwrap();
    symlink(&external, &part).unwrap();
    assert!(b.finish().is_err());
    assert!(any_batch(root, entries).is_err());
    assert!(Source::snapshot(part).is_err());
    assert!(!root.join("file").exists());
}

fn share(dir: &std::path::Path, name: &str, bytes: &[u8]) -> Share {
    let path = dir.join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, bytes).unwrap();
    Share {
        path,
        name: name.into(),
        thumb: None,
    }
}

async fn drop_service(root: &std::path::Path, shares: Vec<Share>) -> Service {
    Service::start_with_options(
        Ipv4Addr::LOCALHOST,
        Some(root.into()),
        root.join("db"),
        shares,
        ServiceOptions::pikasync("电脑\n测试"),
        |_| {},
    )
    .await
    .unwrap()
}
fn http_client() -> Client {
    Client::builder().no_proxy().build().unwrap()
}
fn tls_client(s: &Service) -> Client {
    Client::builder()
        .no_proxy()
        .tls_certs_only([reqwest::Certificate::from_der(&s.core.cert).unwrap()])
        .build()
        .unwrap()
}
fn api(s: &Service) -> String {
    format!("http://{}/api/v1", s.address)
}

async fn connect(s: &Service, c: &Client) -> String {
    let r: Value = c
        .post(format!("{}/pair", api(s)))
        .json(&json!({"name":"phone","pin":s.status()["pin"]}))
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap()
        .json()
        .await
        .unwrap();
    s.approve(r["code"].as_str().unwrap(), true, true).unwrap();
    r["token"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn port_fallback_private_info_and_assets() {
    let dir = tempfile::tempdir().unwrap();
    let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let mut o = ServiceOptions::pikasync("test");
    assert_eq!(o.preferred_port, Some(53317));
    assert_eq!(o.mdns_service, "_pikasync._tcp.local.");
    o.preferred_port = Some(occupied.local_addr().unwrap().port());
    o.inbox_dir = Some("..".into());
    let start = |opts| {
        Service::start_with_options(
            Ipv4Addr::LOCALHOST,
            None,
            dir.path().join("db"),
            vec![],
            opts,
            |_| {},
        )
    };
    assert!(start(o.clone()).await.is_err());
    o.inbox_dir = None;
    let s = start(o).await.unwrap();
    assert_eq!(s.status()["port_fallback"], true);
    let c = http_client();
    let info: Value = c
        .get(format!("{}/info", api(&s)))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(
        info,
        json!({"policy":"any","pin_pairing":true,"device_name":"test"})
    );
    for (path, kind) in [
        ("icon.svg", "image/svg+xml"),
        ("apple-touch-icon.png", "image/png"),
        ("manifest.webmanifest", "application/manifest+json"),
    ] {
        let r = c
            .get(format!("http://{}/{path}", s.address))
            .send()
            .await
            .unwrap();
        assert_eq!(r.headers()["content-type"], kind);
        if kind == "image/png" {
            assert!(r.bytes().await.unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }
}

#[tokio::test]
async fn pin_is_exclusive_consumed_and_limited_across_rotation() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = drop_service(dir.path(), vec![]).await;
    let c = http_client();
    let url = format!("{}/pair", api(&s));
    let secret = s.core.lock().invite.secret.clone();
    let old = s.status()["pin"].clone();
    let post = |v: Value| c.post(&url).json(&v).send();
    for body in [
        json!({"name":"a"}),
        json!({"name":"a","pin":old,"secret":secret}),
    ] {
        assert_eq!(post(body).await.unwrap().status(), 403);
    }
    let token = connect(&s, &c).await;
    assert!(s.core.lock().invite.secret.is_empty());
    assert!(s.core.lock().invite.pin.is_empty());
    s.disconnect().unwrap();
    assert_eq!(
        c.get(format!("{}/status", api(&s)))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        403
    );
    for _ in 0..3 {
        assert_eq!(
            post(json!({"name":"a","pin":"invalid"}))
                .await
                .unwrap()
                .status(),
            403
        );
    }
    s.refresh_qr().unwrap();
    assert_eq!(
        post(json!({"name":"a","pin":s.status()["pin"]}))
            .await
            .unwrap()
            .status(),
        429
    );
    for (_, t) in &mut s.core.lock().attempts {
        *t -= Duration::from_secs(61);
    }
    let r: Value = post(json!({"name":"phone","pin":s.status()["pin"]}))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let code = r["code"].as_str().unwrap();
    s.reject(code).unwrap();
    assert!(s.approve(code, true, false).is_err());
    assert!(
        post(json!({"name":"a","pin":s.status()["pin"]}))
            .await
            .unwrap()
            .status()
            .is_success()
    );
    s.core.lock().pending = Some(Instant::now() - Duration::from_secs(121));
    assert_eq!(s.status()["code"], "");
    s.refresh_qr().unwrap();
    assert!(!connect(&s, &c).await.is_empty());
}

#[tokio::test]
async fn idempotent_post_completion_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let s = drop_service(dir.path(), vec![]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    let url = format!("{}/transfers", api(&s));
    let post = |key: &str, name: &str| {
        c.post(&url)
            .bearer_auth(&token)
            .header("X-Batch-Key", key)
            .json(&[entry(name, b"same")])
            .send()
    };
    let cancel = |key: &str| {
        c.delete(format!("{url}/by-key/{key}"))
            .bearer_auth(&token)
            .send()
    };
    let (a, b) = tokio::join!(post("one", "Makefile"), post("one", "Makefile"));
    let first: Value = a.unwrap().json().await.unwrap();
    assert_eq!(first, b.unwrap().json::<Value>().await.unwrap());
    assert_eq!(post("two", "Makefile").await.unwrap().status(), 409);
    assert_eq!(post("one", "different").await.unwrap().status(), 409);
    assert!(s.set_target(None).is_err());
    let batch = format!("{url}/{}", first["id"].as_str().unwrap());
    let file = first["files"][0]["id"].as_str().unwrap();
    c.put(format!("{batch}/files/{file}/chunks/0"))
        .bearer_auth(&token)
        .body("same")
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    for _ in 0..2 {
        let r = c
            .post(format!("{batch}/complete"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(r.json::<usize>().await.unwrap(), 1);
    }
    let done: Value = c
        .get(&batch)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(done["done"], true);
    assert_eq!(done["count"], 1);
    assert_eq!(
        post("one", "Makefile")
            .await
            .unwrap()
            .json::<Value>()
            .await
            .unwrap(),
        done
    );
    assert!(!dir.path().join("Makefile (1)").exists());
    assert_eq!(post("one", "different").await.unwrap().status(), 409);
    assert_eq!(post("two", "Makefile").await.unwrap().status(), 200);
    for key in ["two", "two", "late"] {
        assert_eq!(cancel(key).await.unwrap().status(), 200);
        assert_eq!(post(key, "Makefile").await.unwrap().status(), 409);
    }
    assert_eq!(post("three", "../bad").await.unwrap().status(), 400);
    s.set_target(None).unwrap();
    assert_eq!(post("three", "ok").await.unwrap().status(), 400);
    s.set_target(Some(dir.path().into())).unwrap();
    assert_eq!(post("three", "ok").await.unwrap().status(), 200);
}

fn hold_storage(s: &Service) -> std::sync::mpsc::Sender<()> {
    let core = s.core.clone();
    let (locked, wait) = std::sync::mpsc::channel();
    let (release, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _guard = core.storage.lock().unwrap();
        locked.send(()).unwrap();
        let _ = rx.recv_timeout(Duration::from_secs(10));
    });
    wait.recv().unwrap();
    release
}

#[tokio::test]
async fn cancel_preparing_disconnect_before_publish() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = drop_service(dir.path(), vec![]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    let url = format!("{}/transfers", api(&s));
    let post = |key: &str| {
        c.post(&url)
            .bearer_auth(&token)
            .header("X-Batch-Key", key)
            .json(&[entry("foo", b"x")])
            .send()
    };
    let release = hold_storage(&s);
    let creating = tokio::spawn(post("cancel"));
    for _ in 0..100 {
        if s.core.lock().transfers.busy() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(s.set_target(None).is_err());
    assert_eq!(post("other").await.unwrap().status(), 409);
    c.delete(format!("{url}/by-key/cancel"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .error_for_status()
        .unwrap();
    release.send(()).unwrap();
    assert_eq!(creating.await.unwrap().unwrap().status(), 409);
    assert_eq!(post("cancel").await.unwrap().status(), 409);
    let plan: Value = post("other").await.unwrap().json().await.unwrap();
    let batch = format!("{url}/{}", plan["id"].as_str().unwrap());
    c.put(format!(
        "{batch}/files/{}/chunks/0",
        plan["files"][0]["id"].as_str().unwrap()
    ))
    .bearer_auth(&token)
    .body("x")
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    let release = hold_storage(&s);
    let completing = tokio::spawn(
        c.post(format!("{batch}/complete"))
            .bearer_auth(&token)
            .send(),
    );
    tokio::time::sleep(Duration::from_millis(40)).await;
    let old = s.core.lock().session_id;
    s.disconnect().unwrap();
    assert!(s.core.lock().session_id > old);
    release.send(()).unwrap();
    assert_eq!(completing.await.unwrap().unwrap().status(), 403);
    assert!(!dir.path().join("foo").exists());
    let second = connect(&s, &c).await;
    assert_eq!(
        c.get(batch)
            .bearer_auth(second)
            .send()
            .await
            .unwrap()
            .status(),
        404
    );
}

#[tokio::test]
async fn route_limits() {
    let dir = tempfile::tempdir().unwrap();
    let s = drop_service(dir.path(), vec![]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    let api = api(&s);
    let json = |path: &str, n: usize| {
        c.post(format!("{api}/{path}"))
            .header("content-type", "application/json")
            .bearer_auth(&token)
            .body(vec![b' '; n])
            .send()
    };
    assert_eq!(json("pair", (64 << 10) + 1).await.unwrap().status(), 413);
    assert_eq!(
        json("transfers", (16 << 20) + 1).await.unwrap().status(),
        413
    );
    let mut manifest = serde_json::to_vec(&vec![entry("a", b"x")]).unwrap();
    manifest.resize((4 << 20) + 1, b' ');
    let plan: Value = c
        .post(format!("{api}/transfers"))
        .bearer_auth(&token)
        .header("content-type", "application/json")
        .body(manifest)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let url = format!(
        "{api}/transfers/{}/files/{}/chunks/0",
        plan["id"].as_str().unwrap(),
        plan["files"][0]["id"].as_str().unwrap()
    );
    assert_eq!(
        c.put(url)
            .bearer_auth(&token)
            .body(vec![0; BLOCK as usize + 1])
            .send()
            .await
            .unwrap()
            .status(),
        413
    );
}

#[tokio::test]
async fn streams_tickets_and_snapshot_revocation() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = drop_service(root, vec![share(root, "a", b"first")]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    let mut h = HeaderMap::new();
    h.insert("authorization", format!("Bearer {token}").parse().unwrap());
    let w = Web {
        core: s.core.clone(),
        secure: false,
    };
    let tls = Web {
        core: s.core.clone(),
        secure: true,
    };
    let key = s.core.lock().shares[0].id.clone();
    let issue = || ticket(State(w.clone()), h.clone(), Path(key.clone()), Bytes::new());
    let read = || {
        file(
            State(w.clone()),
            h.clone(),
            Path((key.clone(), "original".to_owned())),
        )
    };
    let tag = issue().await.unwrap().0;
    let url = format!("{}/download/{tag}", api(&s));
    let probe = c.head(&url).send().await.unwrap();
    assert_eq!(probe.status(), 200);
    assert_eq!(probe.headers()["content-length"], "5");
    for _ in 1..32 {
        let _ = issue().await.unwrap();
    }
    assert_eq!(issue().await.unwrap_err().0, StatusCode::TOO_MANY_REQUESTS);
    assert!(
        download(State(tls), HeaderMap::new(), Path(tag.clone()))
            .await
            .is_err()
    );
    assert!(
        download(State(w.clone()), HeaderMap::new(), Path(tag.clone()))
            .await
            .is_ok()
    );
    assert!(
        download(State(w.clone()), HeaderMap::new(), Path(tag))
            .await
            .is_err()
    );
    let body = read().await.unwrap().into_body();
    s.add_shares(vec![share(root, "b", b"two")]).unwrap();
    assert_eq!(axum::body::to_bytes(body, 10).await.unwrap(), "first");
    let tag = issue().await.unwrap().0;
    let body = read().await.unwrap().into_body();
    s.set_shares(vec![share(root, "new", b"third")]).unwrap();
    assert!(axum::body::to_bytes(body, 10).await.unwrap().is_empty());
    assert!(
        download(State(w.clone()), HeaderMap::new(), Path(tag))
            .await
            .is_err()
    );
    let events = events(State(w.clone()), h.clone())
        .await
        .unwrap()
        .into_body();
    let body = file(
        State(w.clone()),
        h.clone(),
        Path((s.core.lock().shares[0].id.clone(), "original".into())),
    );
    let body = body.await.unwrap().into_body();
    fs::rename(root.join("new"), root.join("old")).unwrap();
    fs::write(root.join("new"), b"other").unwrap();
    let id = s.core.lock().shares[0].id.clone();
    assert!(
        file(State(w.clone()), h, Path((id, "original".into())))
            .await
            .is_err()
    );
    s.disconnect().unwrap();
    for stream in [events, body] {
        assert!(
            tokio::time::timeout(Duration::from_secs(1), axum::body::to_bytes(stream, 100))
                .await
                .unwrap()
                .unwrap()
                .is_empty()
        );
    }
}

#[tokio::test]
async fn tls_legacy_policy_and_pair_limits() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = drop_service(dir.path(), vec![share(dir.path(), "test", b"x")]).await;
    let client = tls_client(&s);
    let tls = format!("https://127.0.0.1:{}/api/v1", s.core.tls);
    assert_eq!(
        peer::policy(&client, &tls).await.unwrap(),
        FilePolicy::AnyFile
    );
    assert_eq!(
        peer::policy(&client, &format!("{tls}/legacy"))
            .await
            .unwrap(),
        FilePolicy::MediaOnly
    );
    assert!(peer::policy(&client, &api(&s)).await.is_err());
    assert!(peer::policy(&http_client(), &tls).await.is_err());
    for _ in 0..5 {
        let r: Value = client
            .post(format!("{tls}/pair"))
            .json(&json!({"name":"sender"}))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        s.approve(r["code"].as_str().unwrap(), true, true).unwrap();
        assert!(!s.core.lock().download);
        s.disconnect().unwrap();
    }
    assert_eq!(
        client
            .post(format!("{tls}/pair"))
            .json(&json!({"name":"sender"}))
            .send()
            .await
            .unwrap()
            .status(),
        429
    );
    let w = Web {
        core: s.core.clone(),
        secure: false,
    };
    for n in 0..11 {
        let ip = SocketAddr::from(([192, 168, 5, n + 1], 5000));
        let e = pair(
            State(w.clone()),
            ConnectInfo(ip),
            Ok(Json(Request {
                name: "fail".into(),
                pin: "invalid".into(),
                secret: String::new(),
            })),
        )
        .await
        .unwrap_err();
        assert_eq!(
            e.0,
            if n < 10 {
                StatusCode::FORBIDDEN
            } else {
                StatusCode::TOO_MANY_REQUESTS
            }
        );
    }
}

async fn wait_sender(s: &Service) -> String {
    for _ in 0..200 {
        if s.status()["sending"] == false {
            return s.status()["message"].as_str().unwrap().into();
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("等待发送超时")
}

#[tokio::test]
async fn outgoing_isolated_policy_and_expired_token() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let sender = drop_service(a.path(), vec![]).await;
    let media = service(b.path()).await;
    let shares = vec![share(a.path(), "docs/note.txt", b"data")];
    let send =
        |s: &Service| sender.send_files(s.address.clone(), s.fingerprint.clone(), shares.clone());
    send(&media).unwrap();
    assert!(
        wait_sender(&sender)
            .await
            .contains("对方仅支持接收照片和视频")
    );
    assert_eq!(media.status()["code"], "");
    let mut receiver = drop_service(b.path(), vec![]).await;
    send(&receiver).unwrap();
    for _ in 0..100 {
        let state = receiver.status();
        if state["code"] != "" {
            receiver
                .approve(state["code"].as_str().unwrap(), true, true)
                .unwrap();
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(wait_sender(&sender).await.contains("发送完成"));
    assert_eq!(fs::read(b.path().join("docs/note.txt")).unwrap(), b"data");
    assert_eq!(sender.status()["count"], 0);
    receiver.disconnect().unwrap();
    send(&receiver).unwrap();
    assert!(wait_sender(&sender).await.contains("403"));
    assert!(sender.core.lock().outgoing.is_none());
    connect(&sender, &http_client()).await;
    assert!(send(&receiver).is_err());
}

#[tokio::test]
#[ignore = "本机浏览器通用文件集成测试"]
async fn any_file_browser() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut s = drop_service(root, vec![]).await;
    let mut child =
        tokio::process::Command::new(std::env::var("PYTHON").unwrap_or("python3".into()))
            .arg("../../scripts/browser.py")
            .env("TEST_URL", format!("http://{}/", s.address))
            .env("TEST_ROOT", root)
            .env("TEST_PIN", s.status()["pin"].as_str().unwrap())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
    let mut shared = vec![];
    for _ in 0..600 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let state = s.status();
        if state["approved"] == false && state["code"] != "" {
            s.approve(state["code"].as_str().unwrap(), true, true)
                .unwrap();
        }
        if fs::remove_file(root.join("publish")).is_ok() {
            let large = share(root, "large.jpg", b"x");
            fs::OpenOptions::new()
                .write(true)
                .open(&large.path)
                .unwrap()
                .set_len(129 << 20)
                .unwrap();
            shared = vec![
                share(root, "docs/提示词.txt", b"hello"),
                share(root, "src/Makefile", b"test"),
                large,
            ];
            s.set_shares(shared.clone()).unwrap();
        }
        if fs::remove_file(root.join("replace")).is_ok() {
            shared[1] = share(root, "src/changed.jpg", b"new");
            s.set_shares(shared.clone()).unwrap();
        }
        if fs::remove_file(root.join("disconnect")).is_ok() {
            s.disconnect().unwrap();
        }
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            return;
        }
    }
    panic!("通用文件浏览器测试超时")
}

#[tokio::test]
async fn changed_share_reports_size_but_refuses_stale_download() {
    let dir = tempfile::tempdir().unwrap();
    let shared = share(dir.path(), "notes", b"old");
    let s = drop_service(dir.path(), vec![shared.clone()]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    fs::write(&shared.path, b"updated").unwrap();
    let url = format!("{}/shares/current", api(&s));
    let items: Value = c
        .get(&url)
        .bearer_auth(&token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(items[0]["size"], 7);
    let key = items[0]["id"].as_str().unwrap();
    assert_eq!(
        c.get(format!("{url}/files/{key}/original"))
            .bearer_auth(token)
            .send()
            .await
            .unwrap()
            .status(),
        400
    );
}

#[tokio::test]
async fn disconnect_stops_outbound_and_clears_approval_cache() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let mut sender = drop_service(a.path(), vec![]).await;
    let receiver = drop_service(b.path(), vec![]).await;
    sender
        .send_files(
            receiver.address.clone(),
            receiver.fingerprint.clone(),
            vec![share(a.path(), "note", b"x")],
        )
        .unwrap();
    for _ in 0..200 {
        if sender.core.lock().outgoing.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(sender.core.lock().outgoing.is_some());
    sender.disconnect().unwrap();
    assert!(sender.core.lock().outgoing.is_none());
    assert_eq!(sender.status()["sending"], false);
    receiver
        .approve(receiver.status()["code"].as_str().unwrap(), true, false)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(650)).await;
    assert!(!b.path().join("note").exists());
    assert_eq!(sender.status()["message"], "已断开连接");
    connect(&sender, &http_client()).await;
}

#[tokio::test]
async fn receiving_only_never_grants_any_file_download() {
    let dir = tempfile::tempdir().unwrap();
    let s = drop_service(dir.path(), vec![]).await;
    let c = http_client();
    let api = api(&s);
    let pair: Value = c
        .post(format!("{api}/pair"))
        .json(&json!({"name":"phone","pin":s.status()["pin"]}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    s.approve(pair["code"].as_str().unwrap(), true, false)
        .unwrap();
    let token = pair["token"].as_str().unwrap();
    s.set_shares(vec![share(dir.path(), "a", b"one")]).unwrap();
    assert_upload_only(&s, &c, token).await;
    s.add_shares(vec![share(dir.path(), "b", b"two")]).unwrap();
    assert_upload_only(&s, &c, token).await;
}

async fn assert_upload_only(s: &Service, c: &Client, token: &str) {
    let api = api(s);
    let status: Value = c
        .get(format!("{api}/status"))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(status["upload"], true);
    assert_eq!(status["download"], false);
    assert_eq!(status["count"], 0);
    assert_eq!(status["shares_version"], 0);
    let key = s.core.lock().shares.last().unwrap().id.clone();
    let url = format!("{api}/shares/current");
    for request in [
        c.get(&url),
        c.get(&url).header("x-share-snapshot", "1"),
        c.get(format!("{url}/files/{key}/original")),
        c.post(format!("{url}/ticket/{key}")),
    ] {
        assert_eq!(
            request.bearer_auth(token).send().await.unwrap().status(),
            403
        );
    }
}

#[tokio::test]
async fn slow_verification_is_not_expired_and_complete_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let s = drop_service(dir.path(), vec![]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    let url = format!("{}/transfers", api(&s));
    let plan: Value = c
        .post(&url)
        .bearer_auth(&token)
        .header("X-Batch-Key", "slow")
        .json(&[entry("Makefile", b"data")])
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let batch = format!("{url}/{}", plan["id"].as_str().unwrap());
    c.put(format!(
        "{batch}/files/{}/chunks/0",
        plan["files"][0]["id"].as_str().unwrap()
    ))
    .bearer_auth(&token)
    .body("data")
    .send()
    .await
    .unwrap()
    .error_for_status()
    .unwrap();
    // 模拟校验超过 600 秒：working 期间状态轮询不得把活动批次判为过期。
    s.core.lock().transfers.force_stale_working();
    assert_eq!(s.status()["sending"], false);
    assert!(s.core.lock().transfers.busy());
    let done = tokio::spawn(
        c.post(format!("{batch}/complete"))
            .bearer_auth(&token)
            .send(),
    );
    let nomutex_sleep = || async { tokio::time::sleep(Duration::from_millis(50)).await };
    nomutex_sleep().await;
    let second = c
        .post(format!("{batch}/complete"))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    let first = done.await.unwrap().unwrap();
    assert_eq!(first.status(), 200);
    assert_eq!(second.status(), 200);
    assert_eq!(first.text().await.unwrap(), second.text().await.unwrap());
    assert_eq!(fs::read(dir.path().join("Makefile")).unwrap(), b"data");
}

#[tokio::test]
async fn missing_file_does_not_block_other_shares() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let missing = share(root, "missing", b"gone");
    let s = drop_service(root, vec![missing.clone(), share(root, "ok", b"ok")]).await;
    let c = http_client();
    let token = connect(&s, &c).await;
    fs::remove_file(missing.path).unwrap();
    let url = format!("{}/shares/current", api(&s));
    let list = || c.get(&url).bearer_auth(&token);
    let live: Value = list().send().await.unwrap().json().await.unwrap();
    assert_eq!(live[0]["name"], "ok");
    let snapshot: Value = list()
        .header("x-share-snapshot", "1")
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    for (index, status) in [(0, 400), (1, 200)] {
        let key = snapshot[index]["id"].as_str().unwrap();
        let res = c
            .get(format!("{url}/files/{key}/original"))
            .bearer_auth(&token)
            .send()
            .await
            .unwrap();
        assert_eq!(res.status(), status);
    }
}
