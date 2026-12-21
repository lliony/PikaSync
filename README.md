# PikaSync

本仓库维护 Rust 传输核心 `crates/pikasync`、免安装手机网页 `mobile-web` 和独立的 Windows / macOS 快传客户端 [PikaSync](apps/pikasync/)。PikaFolio 的桌面入口、图库扫描和成片渲染仍由主应用提供。[多端快传设计](docs/superpowers/specs/2026-12-18-multi-device-lan-transfer-design.md) 说明了两种模式和验收范围。

## 使用 PikaSync

- 两端接入同一私人 Wi-Fi 或个人热点。macOS 首次使用时允许“本地网络”和所选文件夹访问，Windows 防火墙仅放行专用网络入站。启动后检查私有 IPv4 网卡，网卡变化或没有可用地址时点击网卡旁的刷新按钮。
- 手机、iPad 或浏览器通过明文 HTTP 连接。可直接扫码，或打开界面中的地址输入 6 位数字口令。二维码和口令有效期 120 秒，申请即失效。核对两端的 6 位确认短码后选择“允许双向互传”或“仅接收”。端口 53317 被占用时会改用临时端口，请更新主屏快捷方式。
- 右上区的文件发布给已获双向授权的网页。右下区的电脑待发清单独立，只有点击发送后才通过 TLS 传给目标电脑。拖入电脑区域之外的文件默认进入手机共享区。目录会递归展开，保留相对路径。移除或清空只影响清单。
- 电脑直连可点附近电脑或手填对方的 IPv4 地址和端口。按对方屏幕输入 12 位十六进制指纹（界面按 `ABCD-EF12-3456` 分组显示，输入可忽略空格、短横线与大小写），再核对 6 位确认短码。一次只与一台设备配对，切换对端前先断开。重启或更改设备名、网卡后需重新核对指纹。
- 默认收件位置为系统下载目录下的 `PikaSync`。请选择支持硬链接的本地 APFS 或 NTFS 目录，避开 exFAT、FAT32、符号链接或重解析点。文件直接保存到所选目录下，遇到重名自动编号。单批上限 10,000 个文件，单文件大于 0 字节且不超过 64 GiB。
- 手机端点按图片可预览。多选后可逐个下载原文件，也可选择“打包下载 ZIP”。浏览器可能逐个要求确认，ZIP 只发起一次下载，解压后保留相对目录。打包上限为原文件合计 128 MiB。
- 小文件由网页授权读取，大于 16 MiB 的原文件使用短期一次性链接。补下载时，128 MiB 以内的文件改由网页读取。待保存的文件较多时，请核对后再继续。“待核对”表示网页已请求下载。请按浏览器提示确认保存，在下载目录核对文件，缺少的文件可单独补下载。
- 设备名、接收目录和上次网卡保存在应用配置目录的 `config.json`，断点数据保存在应用数据目录的 `transfers.sqlite3`。

## 开发与打包

使用支持 2024 edition 的 Rust 稳定版和 Node.js 22.12+。macOS 需 Xcode Command Line Tools，Windows 需 MSVC C++ 构建工具、Windows SDK 和 WebView2。PikaSync 使用独立 Cargo 工作区和锁文件。以下命令从仓库根目录开始。

```sh
cd apps/pikasync
npm ci
npm run tauri -- dev
```

结束开发服务后，在 `apps/pikasync` 验证桌面端。直接用 Cargo 构建时先生成 `dist/`。

```sh
npm run build
cd src-tauri
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build
```

在 `apps/pikasync` 执行对应平台的打包命令，产物位于 `src-tauri/target/release/bundle/`。本地调试包未配置发布证书或公证。[桌面构建工作流](.github/workflows/build-desktop.yml) 先验证内核，再分平台测试、打包并上传产物。

| 平台 | 命令 | 产物 |
| --- | --- | --- |
| macOS | `npm run tauri -- build --bundles "app,dmg"` | `.app`、`.dmg` |
| Windows | `npm run tauri -- build --bundles "nsis,msi"` | NSIS `.exe`、`.msi` |

## 版本与在线更新

桌面端版本号在 `apps/pikasync/package.json`、`apps/pikasync/package-lock.json`、`apps/pikasync/src-tauri/Cargo.toml` 和 `apps/pikasync/src-tauri/tauri.conf.json` 保持一致；变更记录同时维护于根目录 `CHANGELOG.md` 与 `apps/pikasync/src/changelog.ts`。

在线更新清单地址为 `https://gitee.com/llliony/pika-sync/raw/main/pikasync-update.json`。当前已配置 minisign 签名公钥并开启 `createUpdaterArtifacts`，应用启动后自动检查更新，发现新版本时提示下载并安装。发布新版本按以下顺序执行：

1. 同步提升版本号：`apps/pikasync/package.json`、`apps/pikasync/package-lock.json`、`apps/pikasync/src-tauri/Cargo.toml`、`apps/pikasync/src-tauri/Cargo.lock`、`apps/pikasync/src-tauri/tauri.conf.json`，并更新 `CHANGELOG.md` 与 `apps/pikasync/src/changelog.ts`。
2. 在 `apps/pikasync` 执行签名构建：`TAURI_SIGNING_PRIVATE_KEY="$HOME/.tauri/pikasync.key" npm run tauri -- build --bundles "app,dmg"`（私钥与密码仅存本机或 CI Secret，禁止入库）。
3. 在仓库根目录运行 `node scripts/make-update-manifest.mjs <版本号>` 生成被忽略的 `updates/pikasync-update.json`。
4. 在 Gitee 与 GitHub 创建对应版本的 Release，上传 `dmg` 与 `PikaSync.app.tar.gz` 附件，核验 URL 可访问后，将 `updates/pikasync-update.json` 同步到根目录 `pikasync-update.json` 并提交。

GitHub 发布示例：`gh release create v<版本号> <dmg路径> --repo lliony/PikaSync --target main`。

## 内核与网页验证

网页随 Rust 库嵌入，修改网页后在仓库根目录执行以下验证。

```sh
(cd mobile-web && npm ci && npm run build)
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

扩展测试需要 Chrome、Python Playwright 和至少 2 GiB 剩余空间。可用环境变量 `PYTHON` 指定已安装 Playwright 的解释器。

```sh
cargo test -- --include-ignored
```

测试通过回环地址启动临时服务，使用合成文件，不接触用户图库。千文件用例包含 2 GiB 稀疏源文件，验证传输字节。实际速度和兼容性仍需真机验证。

## 集成到主应用

主应用继续使用 `pikasync` 0.1.0 的源码副本和默认影像模式。确认要更新主应用后，运行 `sh scripts/vendor.sh "../PikaFolio"`。脚本仅复制核心库的 `src/*.rs`、`Cargo.toml` 和 `web/index.html` 到主应用的 `src-tauri/vendor/pikasync`。独立应用 `apps/pikasync` 及其依赖不参与同步。更新后在主应用检查差异、构建、前后端测试和文档门禁。

默认影像模式只接收照片和视频，先在快传收件箱的 `.pika-parts` 分块暂存，校验后按日期和相对目录保存。断点依赖 SHA-256 和临时文件长度，过期分块在对应目录下次建批时清理。文件头只做基本格式筛查，最终解码交给图库。原图和编辑数据库不会同步删除。
