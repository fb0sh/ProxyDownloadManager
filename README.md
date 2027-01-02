# ProxyDownloadManager

> 多代理下载管理器 — 基于纯 Rust + [CPUI](https://cpui.io/) 原生 CPU 渲染桌面 UI 与 Winc 浅色视觉风格构建。

**[在线主页 / GitHub Pages](https://fb0sh.github.io/ProxyDownloadManager/)** · **[下载 Releases](https://github.com/fb0sh/ProxyDownloadManager/releases/latest)** · **[Edge 商店扩展](https://microsoftedge.microsoft.com/addons/detail/proxy-download-manager/pkonhldjchblpjnibhickhkjfbbomgpo)** · **[更新日志](./CHANGELOG.md)**

ProxyDownloadManager 是一款开源的轻量多代理下载工具：零 WebView、零 Electron 运行时，单文件可执行程序约 7 MB，采用 Winc 浅色浮岛卡片界面。每个下载任务可独立选择 HTTP / SOCKS5 代理，内置浏览器扩展一键拦截，支持多线程动态尾块窃取、Range 断点续传、HLS 流媒体合并以及应用内一键自更新。

## 特性

- **每下载独立选代理** — 每个任务可选择直连或已配置的 HTTP / SOCKS5 代理（含认证）；直连模式显式隔离系统代理环境变量，探测 3 秒无响应自动回退默认代理
- **多线程并发与动态尾块窃取** — 支持 Range 的文件按分块并行下载，连接数可选吞吐自适应 Auto 或手动（最高 64）；基于 `SpanLease` 区间租约在运行中切分慢速尾块（1 MiB 粒度），消除长尾拖速
- **断点续传与崩溃恢复** — 由 `ProgressLedger` 进度账本统一维护进度；服务器返回合法 `Content-Range` 时精确续传，异常退出重启后无空洞恢复；不支持 Range 的任务暂停后从头开始
- **HLS 流媒体** — 支持未加密 `.m3u8` 主/子播放列表、多清晰度选择与 `#EXT-X-MAP` fMP4 初始化头，8 路滑动窗口并发拉取后合并为可播放的 `.mp4` / `.ts`（加密与 DRM 播放列表会明确拒绝）
- **内置嵌入式浏览器扩展** — Chrome / Edge（MV3）与 Firefox（MV2）扩展直接编译内嵌在可执行文件中，启动或打开「浏览器」弹窗时按版本自动同步到应用数据目录；捕获真实请求头（Cookie / Referer / Origin / Authorization 等）与 DOM 媒体嗅探浮窗
- **Winc 风格自动更新与状态栏胶囊** — 启动后台静默检查更新，有新版时在状态栏右下角显示柔和蓝底「↓ 更新」胶囊，点击可选择**直连下载**或**任一已配置代理下载**，原地显示环形进度，完成后一键原地替换重启（与「关于」弹窗状态实时同步）
- **智能重试与重复检测** — 网络错误、超时和 408/429/5xx 按退避自动重试，耗尽后保留已下载进度；文件已存在按冲突策略处理，缺失时支持一键重下
- **下载日志与系统集成** — 应用内实时日志（敏感凭据自动脱敏）、系统托盘后台运行、全局快捷键、开机自启、系统通知与原生文件图标
- **原生轻量界面** — 纯 Rust + CPUI 0.5 CPU 渲染，Winc 浅色无边框浮岛卡片风格，支持中英双语
- **跨平台免安装** — Windows、macOS（Apple Silicon / Intel）、Linux 便携可执行文件

## 演示

![主窗口](docs/screenshots/main-window.png)

![新建下载](docs/screenshots/new-download.png)

![下载详情与分片进度](docs/screenshots/details.png)

![设置与代理管理](docs/screenshots/settings.png)

## 下载

从 [在线主页](https://fb0sh.github.io/ProxyDownloadManager/#downloads) 或 [GitHub Releases](https://github.com/fb0sh/ProxyDownloadManager/releases/latest) 下载对应平台的免安装便携产物：

| 平台 | 产物 | 说明 |
|------|------|------|
| Windows (x64) | `proxydm.exe` | 单文件直接运行，已内嵌浏览器扩展 |
| macOS (Apple Silicon) | `proxydm-<ver>-macos-aarch64.app.zip` | 解压直接运行 `ProxyDM.app` |
| macOS (Intel) | `proxydm-<ver>-macos-x86_64.app.zip` | 解压直接运行 `ProxyDM.app` |
| Linux (x64) | `proxydm-<ver>-linux-x64.tar.gz` | 便携压缩包，解压得到 `proxydm/`（含可执行文件与 `extensions/`） |
| Microsoft Edge 扩展（官方商店） | [Microsoft Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/proxy-download-manager/pkonhldjchblpjnibhickhkjfbbomgpo) | 推荐：Edge 用户直接一键安装并自动更新 |
| 浏览器扩展（可选独立包） | `proxydm-extension-{chrome,edge,firefox}-<ver>.zip` | 桌面端已内置并自动释放，通常无需单独下载 |

## 浏览器扩展

### Microsoft Edge 官方商店（推荐）

Edge 用户可直接前往官方商店一键安装，随发版自动同步更新，无需开启开发者模式：

- **[Proxy Download Manager — Microsoft Edge Add-ons](https://microsoftedge.microsoft.com/addons/detail/proxy-download-manager/pkonhldjchblpjnibhickhkjfbbomgpo)**

### 本地内置扩展手动加载（Chrome / Edge / Firefox）

Chrome / Edge / Firefox 浏览器扩展已编译内嵌于桌面端可执行文件中，包括 Windows 单文件便携 `.exe`。应用启动或打开工具栏 **Browsers / 浏览器** 弹窗时，会按版本号自动将扩展同步释放到应用数据目录：

- **Windows**：`%LOCALAPPDATA%\com.fb0sh.proxydownloadmanager\extensions\`（若可执行文件同级存在 `extensions/` 则优先使用）
- **macOS**：`~/Library/Application Support/com.fb0sh.proxydownloadmanager/extensions/`
- **Linux**：`~/.local/share/com.fb0sh.proxydownloadmanager/extensions/`（若可执行文件同级存在 `extensions/` 则优先使用）

> 每次升级应用并启动后，上述目录会自动同步为当前版本；Chrome / Edge 只需在扩展管理页点击「重新加载」即可生效。

### 快速加载步骤（全平台通用）

1. 打开应用，点击顶部工具栏 **浏览器 / Browsers** 图标
2. 点击 **打开扩展目录 / Open Extensions Folder**，直接定位到已同步好的 `chrome` / `edge` / `firefox` 文件夹
   - macOS 如需手动浏览，可在 Finder 按 <kbd>⌘⇧G</kbd> 输入 `~/Library/Application Support/com.fb0sh.proxydownloadmanager/extensions`

#### Chrome / Edge

1. 访问 `chrome://extensions` 或 `edge://extensions`
2. 开启右上角 **开发者模式**
3. 点击 **加载已解压的扩展**，选择 `extensions` 目录下的 `chrome` 或 `edge` 文件夹
4. 启用扩展，点击工具栏图标可开关下载拦截与媒体嗅探浮窗

#### Firefox

1. 访问 `about:debugging#/runtime/this-firefox`
2. 点击 **加载临时附加组件**，选择 `firefox` 目录下的 `manifest.json`
3. 扩展为临时加载，重启浏览器后需重新加载

## 开发环境

### 依赖

- [Rust](https://www.rust-lang.org/) (1.89+)
- Linux 桌面开发库：`pkg-config libdbus-1-dev libfontconfig1-dev libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev`（中文显示建议安装系统 CJK 字体如 `fonts-noto-cjk`）

### 启动

```bash
cargo run -p pdm-app
```

### 项目结构

```
├── Cargo.toml                        # Cargo Workspace 根配置
├── crates/
│   ├── pdm-core/                     # 无 GUI 依赖的核心下载引擎库
│   │   └── src/
│   │       ├── types/                # 类型定义（error/download/config/event）
│   │       ├── engine/               # ConcurrentDownloader（含 SpanLease 尾块窃取）、SingleDownloader、HlsDownloader
│   │       ├── worker.rs             # WorkerPool（排队、取消、限速、连接数）
│   │       ├── network/              # HTTP 客户端池、MultiLimiter 速率限制
│   │       ├── services/             # 设置与网络服务
│   │       ├── state/                # ledger.rs（进度账本）、gob.rs、db.rs（SQLite）
│   │       ├── probe.rs / filename.rs / headers.rs / update.rs / ws/
│   │       ├── event_bus.rs          # 强类型 CoreEvent 回调总线
│   │       └── download_manager.rs   # 下载编排（探测、建任务、暂停/恢复/完成）
│   └── pdm-app/                      # 纯 Rust + CPUI 原生桌面应用
│       ├── build.rs                  # 编译期打包嵌入式浏览器扩展与 Windows 资源
│       └── src/
│           ├── main.rs / app.rs / bridge.rs / desktop.rs / self_update.rs
│           ├── file_icon/            # 原生系统文件图标提取与缓存
│           ├── i18n/                 # 中英文翻译
│           ├── model/                # 过滤、格式化、速度/ETA、分片进度、多选等纯逻辑视图模型
│           └── ui/                   # Winc 风格主窗口、新建下载窗、下载详情窗与模态弹窗
├── tools/pdm-coretest/               # 核心引擎压测与基准测试套件
├── browsers-extension/               # 浏览器扩展（Chrome/Edge MV3、Firefox MV2）
├── docs/
│   ├── site/                         # 零构建纯静态 GitHub Pages 展示页
│   ├── screenshots/                  # CPUI 渲染截图
│   └── architecture.md               # 架构说明
└── public/privacy.html               # 隐私政策页（随 GitHub Pages 一并发布）
```

## 构建

```bash
cargo build --release -p pdm-app
```

构建产物位于 `target/release/proxydm`（Windows 为 `proxydm.exe`）。

## 技术栈

| 层        | 技术 |
|-----------|------|
| 原生 GUI   | [CPUI 0.5](https://cpui.io/)（`cpui`、`cpui-desktop`、`cpui-icons`，纯 CPU 渲染，无 WebView / GPU 上下文依赖） |
| 异步与网络 | [Rust](https://www.rust-lang.org/)、[tokio](https://tokio.rs/)、[reqwest 0.12](https://docs.rs/reqwest/) |
| 桌面集成   | `cpui-desktop`（托盘、全局快捷键、单实例）、`rfd`、`notify-rust`、`open`、`auto-launch` |
| 存储      | SQLite via [rusqlite](https://github.com/rusqlite/rusqlite) |
| 日志      | [log](https://docs.rs/log/) crate（`log::info!` / `log::error!`，输出到 `~/.ProxyDM/logs/proxydm.log`） |
| 代理      | HTTP / SOCKS5 via `reqwest` |
| 扩展      | Chrome / Edge（MV3）、Firefox（MV2），本地 WebSocket `ws://127.0.0.1:18999` |
| 在线主页  | 纯静态 HTML / CSS / JS（`docs/site/`，GitHub Pages 直接部署，零前端构建依赖） |

## 贡献指南

详见 [CONTRIBUTING.md](./CONTRIBUTING.md)。

### 报告问题

- **Bug 报告** — 注明应用版本、操作系统、复现步骤，附上日志（应用内 Log 查看或 `~/.ProxyDM/logs/proxydm.log`）
- **功能建议** — 描述使用场景

### Pull Request

1. Fork 仓库，从 `main` 创建分支
2. 功能型 PR 请先开 issue 讨论设计
3. 确保格式化、类型检查和测试全部通过：
   ```bash
   cargo fmt --all -- --check
   cargo check --workspace --locked
   cargo test --workspace --locked
   cargo check --manifest-path tools/pdm-coretest/Cargo.toml --tests
   ```
4. 如有用户可见改动，同步更新 `README.md` 与 `CHANGELOG.md`
5. PR 标题遵循 [Conventional Commits](https://www.conventionalcommits.org/)：`feat:`、`fix:`、`docs:`、`refactor:` 等

### 开发约定

- **分层边界** — `crates/pdm-core` 保持零 GUI 依赖，可在 headless 环境独立测试；界面与平台桌面集成放在 `crates/pdm-app`
- **浏览器扩展** — Chrome/Edge MV3，Firefox Manifest V2，WebSocket（`ws://127.0.0.1:18999`）通信

### 添加语言

1. 在 `crates/pdm-app/src/i18n/` 新增语言模块并在 `mod.rs` 注册 `Lang` 变体
2. 在设置弹窗语言下拉框中添加选项

## 许可

[MIT](./LICENSE) © fb0sh
