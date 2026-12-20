# 快传项目约定

- PikaFolio 的桌面入口、图库和渲染逻辑留在主应用。本仓库维护传输核心 `crates/pikasync` 与手机网页 `mobile-web`。独立桌面客户端 `apps/pikasync` 是例外，按[多端快传设计](docs/superpowers/specs/2026-12-18-multi-device-lan-transfer-design.md) 开发。
- `scripts/vendor.sh` 只同步核心库的顶层 Rust 源文件、清单和内嵌网页，保持 0.1.0 默认影像接口兼容。禁止将 PikaSync 的 Tauri 依赖或构建产物引入根工作区或主应用副本。
- 手机页面修改后在 `mobile-web` 运行 `npm run build`，禁止手改嵌入的网页产物。按 [README](README.md) 验证内核，涉及传输或权限时补跑回环和浏览器用例。
- 在 `apps/pikasync` 运行 `npm ci` 和 `npm run tauri -- dev`。先执行 `npm run build`，再在 `src-tauri` 执行格式、Clippy、测试和编译检查。回到应用目录后用 `npm run tauri -- build --bundles "app,dmg"` 打包 macOS，Windows 改用 `"nsis,msi"`。macOS 本地网络、Windows 专用网络防火墙和 APFS / NTFS 硬链接要求见 [README](README.md#使用-pikasync)。
- 手机共享区仅用 `set_shares` 发布，电脑待发区仅交给 `send_files`。打开接收目录必须重新校验，禁止提供任意路径打开命令。
- 项目治理任务交付前运行 `python3 ~/.agents/skills/ai-project-standards/scripts/validate-project-standards.py --root .`，退出码非 0 阻断交付。
