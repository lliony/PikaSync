# 多端局域网快传应用设计文档

## 1. 意图与背景

基于当前仓库已有的局域网传输核心（`crates/pikasync`）与免安装网页端（`mobile-web`），快速构建一个简洁、可靠的多端局域网文件互传工具，覆盖 **Windows、macOS、手机（iOS/Android）与 iPad**，同时提供 **桌面原生客户端（PikaSync）** 和 **全平台 Web / 主屏快捷入口**。

用户明确要求：
- **不需要蓝牙**，专注局域网（Wi-Fi / 个人热点）直连。
- **支持多文件类型**（不限于照片和视频，可传文档、压缩包、安装包、音视频等任意文件）。
- **同时支持 Web 和原生 App**，且整体交互尽量简单直接。

---

## 2. 目标、非目标与反目标

### 目标（Goals）
1. **内核支持任意文件类型且严格向后兼容**：在 `crates/pikasync` 中提供两个固定配置预设（默认 `MediaOnly` 供主应用 `PikaFolio` 无缝兼容；`pikasync` 预设启用 `AnyFile` 任意文件模式），保留路径安全校验、SHA-256 分块断点续传、完整性校验与原子落盘。
2. **流畅且安全的一次配对、多次双向互传**：内核支持运行期动态更新共享列表（`set_shares`）、修改接收目录（`set_target`）、断开当前配对并刷新二维码/口令（`disconnect`），同时通过会话代次（epoch）与原子校验防止并发竞态与越权残留。
3. **升级版全平台 Web（支持扫码与固定地址重连）**：手机、iPad 与未安装客户端的电脑既可扫码免口令连接，也可直接访问局域网地址输入桌面端显示的 6 位数字连接口令配对；支持任意文件选择、拖拽上传、文件大小与类型展示、共享列表自动同步与主屏快捷入口。
4. **简洁的 Windows / macOS 桌面原生应用（PikaSync）**：基于 Tauri 2 封装 `pikasync`，单窗口直观交互——自动发现局域网电脑、展示本机二维码/地址/口令/指纹、一键审批或拒绝配对、拖拽分享多文件或文件夹、向另一台电脑 TLS 加密直连发送、查看进度与历史记录并一键打开所选收件目录。

### 非目标（Non-Goals）
- 不支持蓝牙发现或蓝牙传输。
- 本阶段不构建独立 iOS / iPadOS / Android 原生安装包（移动端通过内置 Web 使用；桌面端采用 Tauri 2，后续可在同一工程平滑扩展移动原生壳）。
- 不提供公网中继、云端同步、账号登录或跨网段穿透。
- 不提供相册图库管理、照片编辑或同步删除能力。
- 不支持单端同时并发配对多个设备（入站与出站统一为单活跃对端模型，保证安全边界与交互简单）。

### 反目标（Anti-Goals）
- **绝不能破坏现有 `PikaFolio` 主应用集成**：
  - `crates/pikasync/Cargo.toml` 版本必须保持 `0.1.0`（主应用固定依赖 `=0.1.0`）。
  - `Share` 保持原有三个公开字段（`path`、`name`、`thumb`），不破坏结构体字面量初始化。
  - 完整保留 `PikaFolio` 依赖的全部公开接口与行为：除原有 `Service::start`、`Service::{address, qr, fingerprint}`、`refresh_qr`、`approve`、`send`、`status` 外，同步纳入并保留主应用 `vendor/pikasync` 所需的 `Service::add_shares`（按顺序追加共享并在 `MediaOnly` 下同步更新可下载状态）、`/api/v1/status` 的 `count` 字段与 `MediaOnly` 动态刷新能力，确保执行 `scripts/vendor.sh` 不会覆盖或回退主应用能力及 vendor 测试。
  - `scripts/vendor.sh` 仅复制顶层 `crates/pikasync/src/*.rs`、`Cargo.toml` 和 `web/index.html`，内核新增的 Web/PWA 资源必须内嵌在顶层 `.rs` 模块中，不得引入外部零散资源文件。
  - `MediaOnly` 模式下 `mobile-web` 保留 `发给电脑`、唯一按钮 `发送照片`、`重试发送`、`接收照片`、`下载` 等精确文案，确保 `scripts/browser.py` 全部断言原样通过。
- **绝不能因放开文件类型而放松路径安全**：路径穿越、符号链接/Windows 重解析点、绝对路径、控制字符、超长字节段、Windows 保留设备名仍必须严格拦截。
- **绝不能因部分失败或重试导致已交付文件被截断、文件夹漏传或重复落盘**。

---

## 3. 技术路线对比与最终选择

| 方案 | 形态 | 权衡 | 结论 |
|---|---|---|---|
| **方案 A（已选）**：Tauri 2 桌面原生（Win/Mac）+ 通用多文件 Web | Win/Mac 桌面客户端直连 Rust 内核；手机/iPad/任意浏览器扫码或输入地址即用 | 最轻快、零移动端签名上架成本；当前 macOS 环境可直接完整编译与端到端验证；同为 Tauri 2 底座，后续可平滑升级移动端原生 | **采用** |
| **方案 B**：Tauri 2 全端原生（Win/Mac/iOS/iPadOS/Android）+ 内置 Web | 四端均出原生包，手机与 iPad 间也可独立 mDNS 互传 | 本机缺少 `rustup`、完整 Xcode 与 Android SDK，无法本地编译验证移动原生包，且移动端文件系统适配复杂度高 | 暂缓，架构保留升级路径 |
| **已排除**：Flutter / Electron | 重写内核或引入 FFI / 重型 Chromium 运行时 | 浪费现有 Rust 内核或包体过重，违背“快速、简单” | 放弃 |

---

## 4. 约束条件

1. **构建与运行环境约束**：
   - 当前开发机为 macOS（Homebrew Rust 1.100，无 `rustup`，Node 26，仅安装 CommandLineTools）。本地可完整编译、运行和验证 Rust 内核、Web 前端及 macOS 原生 Tauri 应用；Windows 打包配置（NSIS/MSI）及跨平台 CI 工作流同步交付，Windows 安装包与实机验证通过 CI / Windows 环境完成。
   - 需在应用说明/文档中提示用户：macOS 首次使用需允许“本地网络”权限，Windows 首次启动需允许防火墙局域网入站，接收目录需位于支持硬链接的本地文件系统（APFS / NTFS / ext4，非 exFAT/FAT32）。
2. **仓库约定约束**：
   - `mobile-web` 修改后必须运行 `npm run build` 生成 `crates/pikasync/web/index.html`，禁止手改嵌入产物。
   - 在 `README.md` 与 `AGENTS.md` 中明确说明：`crates/pikasync` 继续作为被 `scripts/vendor.sh` 同步的核心库，而 `apps/pikasync` 是本仓库内独立的桌面应用例外目录。
3. **安全与传输限额**：
   - 仅绑定用户选择的私有 IPv4 地址（测试允许 loopback）。
   - 网页端走局域网 HTTP，界面明确提示“仅限私人 Wi-Fi 或个人热点”；明文 HTTP 下主屏入口作为独立 Web 快捷方式工作，不依赖 Service Worker。
   - 电脑直连走自签名 TLS + 屏幕核对 12 位十六进制证书指纹 + 6 位十六进制确认短码。
   - **按路由分级的 HTTP 请求体上限**（避免全局 4 MiB 拦截万文件大清单）：
     - `/api/v1/pair` 等小控制请求：64 KiB
     - `POST /api/v1/transfers`（最多 10,000 项文件清单）：16 MiB
     - `PUT /api/v1/transfers/{batch}/files/{file}/chunks/{i}`：4 MiB（`BLOCK`）
   - 单文件最大 64 GiB，单批最多 10,000 个文件；拒绝 0 字节空文件并清晰提示。
   - 浏览器单文件下载采用一次性短期票据直连流式下载（支持大文件）；多选浏览器内打包 ZIP 保持 128 MiB 原始总字节上限，下载前按清单原始总大小预检，并在 ZIP 内安全保留相对目录层级。

---

## 5. 架构与核心设计

### 5.1 仓库目录结构

```text
PikaSync/
├── Cargo.toml                          # 保持仅包含 crates/pikasync，确保根目录测试轻快
├── crates/pikasync/              # Rust 传输内核（版本保持 0.1.0，严格向后兼容）
│   └── src/
│       ├── lib.rs
│       ├── storage.rs
│       ├── peer.rs
│       ├── assets.rs                   # 新增顶层模块：内嵌 manifest/SVG/PNG，随 vendor.sh 自动复制
│       └── tests.rs
├── mobile-web/                         # 嵌入内核的 Web 前端（media / any 双模式）
├── apps/pikasync/                      # 新增：独立 Tauri 2 桌面应用（Win / Mac）
│   ├── package.json
│   ├── index.html
│   ├── src/                            # 桌面端 UI（Preact + TypeScript + Vite）
│   └── src-tauri/                      # 独立 Cargo workspace（独立 Cargo.lock），路径依赖 ../../../crates/pikasync
│       ├── Cargo.toml
│       ├── Cargo.lock
│       ├── tauri.conf.json
│       ├── capabilities/default.json
│       ├── icons/
│       └── src/
├── scripts/                            # 现有 vendor.sh 与 browser.py（保持兼容）
└── .github/workflows/build-desktop.yml # Win / Mac 跨平台构建工作流
```

### 5.2 内核扩展（`crates/pikasync`）

#### 1. 配置预设（`ServiceOptions`）
仅提供清晰的两个预设（避免零散组合爆炸）：
- `ServiceOptions::default()`（`MediaOnly` 预设，与现有 `PikaFolio` 行为 100% 一致）：
  - `policy = FilePolicy::MediaOnly`、`device_name = "PikaFolio 电脑"`、`inbox_dir = Some("快传收件箱")`、`date_subdir = true`、`dedup = true`、`preferred_port = None`、`pin_pairing = false`、`mdns_service = "_pikafolio._tcp.local."`。
- `ServiceOptions::pikasync(device_name)`（`AnyFile` 预设，供 `apps/pikasync` 使用）：
  - `policy = FilePolicy::AnyFile`、`device_name = <净化后的设备名>`、`inbox_dir = None`（直接落盘至用户所选接收目录）、`date_subdir = false`、`dedup = false`、`preferred_port = Some(53317)`、`pin_pairing = true`、`mdns_service = "_pikasync._tcp.local."`。

新增 `Service::start_with_options(ip, target, db, shares, options, imported)`；保留原 `Service::start(...)` 签名并委托默认预设。若配置了 `inbox_dir`，建服务与建批时对其执行单段安全名校验（禁止 `/`、`..`、控制字符、保留名等）。

#### 2. 存储、断点、原子落盘与路径安全（`storage.rs`）
- **统一路径与文件系统安全**：
  - 两种模式共用路径校验：总路径 ≤ 1024 字节、层级 ≤ 24 段、每段 1..=240 UTF-8 字节、禁止 `.` 开头、禁止空格或 `.` 结尾、禁止 `\ : * ? " < > |` 与控制字符、禁止 Windows 保留名（`CON`/`PRN`/`AUX`/`NUL`/`COM0-9`/`LPT0-9` 及上标数字变体 `COM¹`/`LPT²` 等）。
  - 接收根目录、中间子目录、`.pika-parts`、所有 `.part` 文件以及出站/下载读取的源文件均禁止跟随符号链接与 Windows 重解析点（Unix 使用 `O_NOFOLLOW`，Windows 打开前校验 `symlink_metadata()` 非符号链接/重解析点）；打开源文件后在同一文件句柄上校验常规文件且文件身份与共享/发送快照一致（Unix 比对 `(dev, ino)` 与大小，Windows 通过 `GetFileInformationByHandle` 比对卷序列号、文件索引与大小）；`.pika-parts` 以私有权限（Unix `0700`）创建；打开读写前校验目录与文件身份仍在规范化接收根边界内。
  - 预检覆盖 64 GiB 单文件上限、非空（> 0 字节）、10,000 文件数上限、路径深度/字节长度与保留名。
  - `MediaOnly` 维持影像后缀白名单与 `check_header()`；`AnyFile` 允许任意后缀及无后缀文件，跳过 `check_header()`。
- **稳定文件槽位与断点键隔离**：
  - `MediaOnly` 维持原 `stage:hash` 断点键与全局哈希去重。
  - `AnyFile`（`dedup == false`）关闭全局扫描去重；每个输入条目按确定性的逻辑文件标识 `(stage, 规范相对路径, size, hash, 批内重复序号)` 生成独立断点键，避免同批中两个同名同内容或不同路径同内容文件共享同一 `.part`；计划 `files` 严格保持输入顺序。
  - 共享列表使用有序结构保存（而非无序 `HashMap` 遍历），确保下载列表与电脑出站顺序稳定一致。
- **无后缀文件与重名分配**：
  - `MediaOnly` 保持按 `stem` 分组，使 `IMG_001.JPG` 与 `IMG_001.MOV` 获得相同重名编号。
  - `AnyFile` 按完整相对路径**逐项独立分配**目标路径（不跨后缀联动改名 `foo`/`foo.txt`/`foo.pdf`）：有后缀生成 `foo (1).pdf`，无后缀生成 `Makefile (1)`（绝不产生尾点）；预检目标路径与已有文件/目录的冲突，同时按大小写不敏感与 Unicode 规范化等价（NFC）做同批与磁盘冲突判重。
- **同卷硬链接预检、整批回滚与同句柄防截断保护**：
  - 建批时预检目标目录与 `.pika-parts` 处于同一文件系统且支持硬链接（如建临时探测文件并硬链接后清理），不支持时立即返回清晰错误（如“接收目录所在磁盘不支持硬链接，请改用本地 NTFS/APFS 磁盘”）。
  - `Batch::finish()` 实行**身份绑定的整批原子回滚**：记录整批已创建的每个目标路径及其对应的文件身份（Unix `(dev, ino)`、Windows `GetFileInformationByHandle` 的卷序列号与文件索引，与源 `.part` 一致），若任意文件在哈希校验、文件头校验或硬链接创建阶段失败，仅在确认目标路径非符号链接/重解析点且文件身份仍匹配本批创建项时删除回滚，防止误删并发替换的无关文件；整批全部成功后统一删除 `.part` 并清除 SQLite `resume` 记录。
  - 打开 `.part` 文件（禁止跟随符号链接）后，**在同一已打开文件句柄上**校验 `metadata()`（常规文件、期望长度、硬链接数必须为 `1`：Unix 检查 `nlink() == 1`，Windows 通过 `GetFileInformationByHandle` 检查 `nNumberOfLinks == 1`）后再执行 `set_len` 或 `write_all`：若链接数 `> 1`，拒绝写入/截断并直接分配新 `.part` 文件，杜绝基于路径的 TOCTOU 与截断已交付成品的风险。
- **关闭去重时的全链路幂等重试与按键取消（防首包与 `/complete` 回执丢失重复落盘）**：
  - 客户端在**首次 `POST /api/v1/transfers` 之前**即为本次发送生成稳定的 `client_batch_id`（通过可选请求头 `X-Batch-Key` 传入，老客户端不传时自动兼容）。
  - 服务端在当前会话内记录该 `client_batch_id` 对应的清单指纹与批次状态（`Preparing` / `Active` / `Completed { count }` / `Cancelled`）；若首次 `POST /transfers` 回执丢失，客户端携带**同一 `X-Batch-Key` 与同一清单**重放时，服务端校验清单一致后直接返回已建批次或已完成结果（若同键不同清单或该键已取消返回 `409 Conflict`），绝不重复建批或重复落盘。
  - 已有 `batch_id` 的重试先查 `GET /api/v1/transfers/{id}`：仅明确返回 `404` 才按原 `X-Batch-Key` 重放建批；若返回 `done: true` 直接视为成功；超时/5xx 不盲目重建。
  - 新增按会话与键幂等取消接口 `DELETE /api/v1/transfers/by-key/{key}`：即使首次 `POST /transfers` 回执丢失、客户端尚未拿到服务端 `batch_id`，用户重选文件、点击“清除”或取消传输时仍可按当前 `client_batch_id` 幂等取消 `Preparing` 或 `Active` 批次，并将该键标记为 `Cancelled` 以阻止迟到/在途的建批请求复活该批次；随后客户端清空当前键，再次主动发送时生成新键允许正常新增重名文件。

#### 3. 端口、双轨配对、限流与单对端隔离（`lib.rs` & `peer.rs`）
- **固定优先端口与回退提示**：`preferred_port = Some(53317)` 优先绑定该端口，冲突时回退系统随机端口 `0`，并在 `Service::status()` 返回 `port_fallback: bool` 供桌面端提示用户（如“53317 端口被占用，已改用临时端口，如曾添加主屏快捷方式需更新”）。
- **三种验证码清晰区分**：
  - **6 位数字连接口令（PIN）**：仅 `pin_pairing == true` 时启用，用于浏览器访问裸 URL `http://ip:port` 时手动输入，有效期 120 秒，绝不通过任何公开接口下发。
  - **6 位十六进制确认短码**：配对申请发出后由两端对照，防止连错设备。
  - **12 位十六进制设备指纹**：电脑间 TLS 直连时从对方屏幕抄录核对证书身份。
- **双轨 HTTP 配对与跨轮换限流**：
  - `POST /api/v1/pair` 接收 `{ name, secret?, pin? }`（`secret` 与 `pin` 均带 `#[serde(default)]`，兼容仅传 `secret` 的旧请求与仅传 `pin` 的裸 URL 请求）。HTTP 通道强制要求 `secret` 与 `pin` **恰有一个非空**（两者皆空或皆非空直接拒绝；未启用 `pin_pairing` 时传入 `pin` 直接拒绝），并校验对应凭证有效未过期。
  - 实施**按来源 IP 与全局双维度跨轮换滑动窗口限流**（例如单 IP 每 60 秒最多 5 次、全局每 60 秒最多 15 次）：HTTP 失败尝试计入限流并在达阈值时轮换 PIN（限流计数不随轮换清零）；**TLS `/pair` 申请本身同样直接计入限流**（防止局域网节点反复抢占待审批名额）。
  - 一旦任一合法请求进入待审批态，**原子消耗并作废当前 `secret` 与 `pin`**。
  - **待审批超时与显式拒绝**：未审批的配对请求超过 120 秒自动过期释放名额；桌面端同时提供“拒绝”与“断开”按钮即时释放。
  - **TLS 通道配对**：受上述限流与 120 秒待批超时保护，且 TLS 通道严格仅允许授权 `upload`（绝不开放 `download`）。
- **已发布共享与电脑待发严格分离、单对端占用与出站快照**：
  - **严格区分两套文件列表**：`set_shares` / `add_shares` 维护“发布给已连接手机/Web 下载的共享列表”（仅暴露给 `/shares/current`）；新增 `Service::send_files(address, pin, shares)` 用于电脑直连发送，接收独立的电脑待发文件列表，**绝不写入 `/shares/current`**，彻底避免已连接手机误读发往另一台电脑的文件（原有 `Service::send(address, pin)` 保留供 `PikaFolio` 兼容，并在调用瞬间快照当前 `shares`）。
  - **统一单对端占用与出站冻结**：存在活跃入站配对时发起出站发送，界面提示先断开当前连接（支持一键断开并发送）；发起电脑出站发送瞬间即快照冻结目标 `(address, fingerprint)`、文件列表及各源文件身份（Unix `(dev, ino)` / Windows 卷序列号与文件索引、文件大小），实际打开读取源文件时按同一句柄再次校验无符号链接、常规文件、64 GiB 限额与身份一致。
  - `disconnect()` 同步中止活跃出站任务、清空 `outgoing` 证书配对缓存；若出站请求收到对端 401/403（对端已拒绝或断开），自动淘汰对应证书的缓存 token，允许下次重新配对。
- **会话代次（epoch）、原子预占与撤销/发布互斥**：
  - `Pair` 维护单调递增的 `session_id: u64`，每次新配对或 `disconnect()` 递增；每个会话关联 `CancellationToken`（`set_shares` / `add_shares` 另关联 `shares_cancel` 令牌，仅 `set_shares` 替换/移除旧项时触发取消，`add_shares` 仅追加不中断进行中的旧下载）。
  - **鉴权时原子预占批次**：`POST /api/v1/transfers` 在锁内完成鉴权、读取 `(session_id, target_snapshot)` 的同时，校验该 `client_batch_id` 未被标记为 `Cancelled`，并**原子将批次状态从 `Idle` 转为 `Preparing { session_id, client_batch_id }`** 后再进入 `spawn_blocking`（若阻塞建批完成时检测到该键已被 `DELETE /transfers/by-key/{key}` 取消，或发生失败/panic，通过 RAII 守卫清理临时状态并回退 `Idle`，绝不复活已取消批次）；存在 `Preparing` / `Active` 批次时拒绝冲突建批（`409`）与 `set_target`；`target == None` 时返回明确错误（绝不 `.unwrap()`）；取消、断开或 10 分钟无分块活动自动释放预建批次。
  - **撤销与发布严格互斥**：`Batch::finish()` 的最终 `session_id` 复核与硬链接落盘步骤，与 `disconnect()` 共享同一互斥锁串行化执行——要么发布在断开前完整落盘，要么断开先生效并令发布在创建任何成品前中止，绝不交错。
  - 下载票据绑定 `(session_id, secure, shares_version, key, created_at)`，签发与兑换在同一锁内原子校验；`disconnect()` 立即触发会话取消令牌，中断进行中的文件下载流与 SSE 流；`set_shares()` 递增 `shares_version`、清空旧票据并取消旧下载流。
- **mDNS 与 TLS 策略核对（兼容旧端 404）**：
  - `apps/pikasync` 使用 `_pikasync._tcp.local.`，TXT 附带净化后的 `name`；mDNS 与明文 `/identity` 均仅作展示提示（限制私有 IPv4、非零端口、剔除控制字符且 UTF-8 ≤ 60 字节，异常则回退显示 `ip:port`）。
  - 电脑直连保留严格的 12 位十六进制证书指纹核对、自签名证书限定信任根与私有/回环 IP 校验；**仅在证书校验通过后的 TLS 通道内**请求 `GET /api/v1/info` 核对对方 `policy`：若返回 `404`（旧版 `pikasync` 无 `/info` 接口），兼容按 `MediaOnly` 处理；当对方为 `MediaOnly` 且待发清单含非影像文件时，传输前立即中止并提示“对方仅支持接收照片和视频”。
- **公开与增量接口（向后兼容）**：
  - `GET /api/v1/info`：返回 `{ policy, device_name, pin_pairing }`（不含任何口令/密钥）。
  - `GET /api/v1/status`：返回 `{ approved, upload, download, count, policy, shares_version, device_name }`（保留 `count` 供 `MediaOnly` 与 `PikaFolio` 动态刷新，新增字段均向后兼容）。
  - `GET /api/v1/shares/current`：每项通过元数据动态读取 `size` 字段（不改动 `Share` 结构体定义），返回 `[{ id, name, size, thumb }]`。
  - `GET /manifest.webmanifest`、`GET /icon.svg`、`GET /apple-touch-icon.png`：由 `crates/pikasync/src/assets.rs` 内嵌提供。

### 5.3 升级版全平台 Web（`mobile-web/`）

- **双模式自适应与共用安全规则**：
  - 启动先请求 `/api/v1/info`（并在配对后以 `/api/v1/status` 为准）。
  - **两种模式共用的图片预览内存保护**：无论 `media` 还是 `any` 模式，图片在有独立缩略图（`item.thumb === true`）时正常延迟加载缩略图；当无缩略图（`item.thumb === false`，含主应用成片未带缩略图场景）时，仅在 `size <= 8 MiB` 时自动拉取原图作预览（超过 8 MiB 直接展示类型徽章与文件大小，避免移动端内存溢出）；点击查看原图大图同样对超过 16 MiB 的原图提示直接下载。
  - `policy === "media"`：界面文案与交互 100% 保持原样（`PikaFolio 快传`、`发给电脑`、唯一按钮 `发送照片`、`重试发送`、`接收照片`、`下载`），同时保留通过 `/status` 的 `count` / `shares_version` 动态刷新可接收列表的能力，保证主应用与 `scripts/browser.py` 原样通过。
  - `policy === "any"`：
    - 无有效 token 且无 `#secret` 时，展示简洁的“6 位连接口令 + 可选设备名 + 连接”表单（记住设备名于 `localStorage`）。
    - Tab 为 `发送文件` / `接收文件`；上传区提供无 `accept` 限制的多文件选择与拖拽区，显示文件清单与大小。
    - 接收区：图片遵循上述共用预览限额规则；非图片显示扩展名徽章与文件大小。
    - 下载：单文件用一次性票据直连下载；多选打包 ZIP 前先按清单 `size` 总和预检 ≤ 128 MiB，再下载并安全保留相对目录层级。
    - **单飞状态轮询与错误区分**：已连接状态下以单飞请求每 2 秒轮询 `/api/v1/status`（通过请求序号丢弃过期乱序响应）；检测到 `shares_version` 或 `count` 变化自动刷新 `/shares/current`；`/status` 返回 `403` 时清理 `sessionStorage.token`、清空勾选、中止旧传输并回到连接页提示“连接已断开”；单个资源/票据 `403` 则仅刷新文件列表并提示“文件列表已更新”，不误登出。
- **主屏快捷入口**：`mobile-web/index.html` 引入 `manifest.webmanifest`、`apple-touch-icon.png` 与 `apple-mobile-web-app-capable`；手机端单栏触控友好，iPad 与桌面浏览器自适应宽屏。

### 5.4 桌面原生客户端（`apps/pikasync/`，Tauri 2）

#### 界面草图（单窗口极简布局）

```text
+-----------------------------------------------------------------------+
|  PikaSync 局域网快传   设备名 [MacBook-Pro]   网卡 [192.168.1.8 v] ●   |
|  接收目录: ~/Downloads/PikaSync         [更改目录]  [打开目录]          |
+-----------------------------------+-----------------------------------+
|  手机 / iPad / 浏览器连接          |  共享文件 & 电脑直连              |
|                                   |                                   |
|   +-----------------+             |  [发布给手机/Web 下载的文件]       |
|   |   [ QR Code ]   |             |  [ 拖拽文件或文件夹到此处 / 选择 ] |
|   +-----------------+             |  · report.pdf (2.4 MB)       [×]  |
|   http://192.168.1.8:53317 [复制] |  共 1 个文件 · 2.4 MB    [清空]   |
|   连接口令(PIN): 482913 · 112s[刷]|                                   |
|   (端口回退时显示黄色提示条)       |  --- 电脑直连（独立待发列表）---   |
|  [有设备请求连接时弹出确认条]      |  本机地址: 192.168.1.8:53317 [复制]|
|  设备: iPhone · 确认短码: A7F9C2   |  本机指纹: 8F3A19C04E2B       [复制]|
|  [允许双向互传] [仅接收] [拒绝]     |  附近电脑:                         |
|  (已连接时显示状态 + [断开连接])    |   • Windows-PC (192.168.1.9:53317)|
|                                   |  目标地址 [________] 指纹 [______] |
|                                   |  待发文件: [选择/拖入] (0 个)      |
|                                   |  [发送待发文件到该电脑]            |
+-----------------------------------+-----------------------------------+
|  进度: [=========>       ] 62%  正在接收 (31.2 / 50.5 MB)              |
|  最近记录: 22:41 · 接收完成 · 新增 2 个文件              [打开目录]     |
+-----------------------------------------------------------------------+
```

#### 核心交互与安全边界
1. **开箱即用**：启动自动选取私有 IPv4，默认设备名取主机名，默认接收目录为 `<系统下载目录>/PikaSync`（首次自动创建），立即以 `ServiceOptions::pikasync` 启动服务；修改的设备名和接收目录持久化到 Tauri 应用配置目录 `config.json`（打开/重建时均校验非符号链接目录）。
2. **文件/文件夹拖放与全项预检（手机共享区与电脑待发区严格隔离）**：
   - 使用 Tauri 2 原生拖放事件与 `tauri-plugin-dialog` 分别管理“手机/Web 共享列表”与“电脑直连待发列表”，两套列表互不共享数据。
   - 拖入文件夹时递归展开常规文件并保留规范化相对路径，严格禁止跟随符号链接/Windows 重解析点；预检 64 GiB 单文件上限、0 字节空文件、24 层深度、1024 字节总路径、240 UTF-8 字节段名、Windows 保留名、10,000 文件总数上限、读权限及同名相对路径冲突，并按类别向用户报告跳过数量（如“已跳过 1 个空文件、1 个符号链接、1 个超大文件”）。
3. **受限打开目录**：后端专门提供 `open_receive_dir` 命令，仅允许打开当前配置并校验通过的接收目录，不暴露任意路径打开接口。
4. **单对端清晰引导**：当有手机/iPad 在线时，如需直连发送到另一台电脑，界面提示先断开当前连接（支持一键断开并发送）。

---

## 6. 验证标准

交付前必须执行并确认通过以下验证：
1. `cd mobile-web && npm run build` 成功生成 `crates/pikasync/web/index.html`。
2. 仓库根目录：
   - `cargo fmt --check`
   - `cargo clippy --all-targets -- -D warnings`
   - `cargo test` 及 `cargo test -- --include-ignored`（覆盖既有 7 项测试 + 新增测试：`AnyFile` 多文件/无后缀/文件夹同名同内容隔离、整批回滚与多链接防截断、`/complete` 丢失幂等重试、固定端口回退、PIN 配对与跨轮换限流、待批超时与拒绝、会话代次并发撤销、票据绑定与流取消、路由分级请求体限额、跨模式 TLS 策略校验）。
3. 浏览器验证：
   - `scripts/browser.py`（`MediaOnly` 模式）原样全过；
   - 补充 `AnyFile` 模式 Playwright 回环验证（裸 URL 口令配对、非图片文件上传与断点重试、动态 `set_shares` 自动刷新与单文件/ZIP 下载、电脑断开后 403 状态清理）。
4. 桌面应用（`apps/pikasync`）：
   - 前端 `tsc --noEmit` 与 `vite build` 通过；
   - `apps/pikasync/src-tauri` 下 `cargo fmt --check`、`cargo clippy --all-targets -- -D warnings`、`cargo test`、`cargo build` 通过；
   - macOS 本地实际启动桌面应用并确认窗口渲染与内置服务正常工作；
   - 交付 Windows/macOS 打包配置与 GitHub Actions 构建工作流（Windows 实机打包/防火墙验证在 CI 或 Windows 机器执行）。
5. 主应用集成与规范门禁：
   - 验证 `scripts/vendor.sh` 仅复制 `crates/pikasync/{src/*.rs,Cargo.toml,web/index.html}` 且可在 `../PikaFolio`（若存在）兼容编译；
   - 如涉及项目治理文档变更，按 `AGENTS.md` 执行标准检查。

---

## 7. 留给实现者决定的细节

以下细节无需额外确认，由实现者在编码阶段按最佳实践决定：
- 桌面端与 Web 端的具体视觉配色（支持浅色/深色主题自适应）、字体与间距。
- 桌面端前端采用 Preact（与 `mobile-web` 一致）及 500ms 轮询同步服务端状态。
- Tauri 应用打包图标（PNG / ICNS / ICO）与 `src/assets.rs` 内置图标的基础视觉设计。
- `.github/workflows/build-desktop.yml` 的缓存策略与构建产物命名。
