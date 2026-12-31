# ProxyDownloadManager

> 多代理下载管理器 — 基于纯 Rust + [CPUI](https://cpui.io/) 原生 CPU 渲染桌面 UI 构建。

ProxyDownloadManager 是一款开源的轻量多代理下载工具，无需 WebView 与前端运行时。每个下载任务可独立选择 HTTP / SOCKS5 代理，浏览器扩展一键拦截，多线程并发加速，支持 Range 的任务可以断点续传。

## 特性

- **每下载独立选代理** — 每个任务可选择直连或一个已配置的 HTTP / SOCKS5 代理
- **多线程并发下载** — 支持 Range 的文件按分块并行下载，连接数可选 Auto 或手动（最高 64）
- **断点续传** — 服务器返回合法 `Content-Range` 时从已写入的字节继续；不支持 Range 的任务暂停后从头开始
- **HLS** — 普通（未加密）m3u8 按分片下载后合并；加密和 DRM 播放列表会拒绝
- **浏览器扩展联动** — Chrome / Edge / Firefox 扩展，点击下载拦截或右键交给桌面端
- **重试** — 网络错误、超时和 408/429/5xx 会按退避重试（多连接分块、单连接下载和 HLS 分片都一样），次数用尽后任务失败并保留已下载部分
- **重复检测** — 文件已存在时提示，缺失时自动重新下载
- **下载日志** — 应用内可查看实时日志
- **系统托盘** — 后台下载、开机自启、通知推送
- **国际化** — 中英文界面
- **跨平台** — macOS、Windows、Linux

## 演示

<img width="1120" height="687" alt="image" src="https://github.com/user-attachments/assets/1aba9885-f2a4-471f-abe4-b3cf724c29c1" />

<img width="700" height="590" alt="image" src="https://github.com/user-attachments/assets/55858220-79f5-48b0-8ee8-0b73470a25a4" />

<img width="1570" height="949" alt="image" src="https://github.com/user-attachments/assets/404b5667-7b06-4441-ae21-be7be473890f" />

<img width="1570" height="949" alt="image" src="https://github.com/user-attachments/assets/5b5e34bc-8367-45cc-85e2-bbe479cdead2" />

## 下载

从 [Releases 页面](https://github.com/fb0sh/ProxyDownloadManager/releases) 下载对应平台的可执行文件（免安装）：

| 平台 | 产物 |
|------|------|
| macOS (Apple Silicon / Intel) | `.app.zip`（解压直接运行 `ProxyDownloadManager.app`） |
| Windows | `.exe`（单文件直接运行） |
| Linux | `.tar.gz`（含可执行文件与 `extensions/`） |
| 浏览器扩展 | `proxydm-extension-{chrome,edge,firefox}-*.zip` |

## 浏览器扩展

ProxyDownloadManager 附带浏览器扩展，Chrome / Edge / Firefox 均可使用。

### macOS — 安装步骤

> 扩展文件位于 `~/Library/Application Support/com.fb0sh.proxydownloadmanager/extensions/`，需先显示 `~/Library` 文件夹。每次升级应用并启动后，该目录会同步为当前版本；Chrome / Edge 需在扩展页点击「重新加载」。

1. 打开 **Finder** → 菜单栏 **前往**
2. 按住 <kbd>Option</kbd> 键 → **资源库** 出现，点击进入
   > 或按 <kbd>⌘⇧G</kbd>，输入 `~/Library` 回车
3. 进入 `Application Support` → `com.fb0sh.proxydownloadmanager` → `extensions`

#### Chrome / Edge

1. 打开浏览器，访问 `chrome://extensions` 或 `edge://extensions`
2. 开启 **开发者模式**（右上角开关）
3. 点击 **加载已解压的扩展**，选择 `extensions` 目录下的 `chrome` 或 `edge` 文件夹
4. 启用扩展，点击工具栏图标可开关下载拦截

#### Firefox

1. 打开 Firefox，访问 `about:debugging#/runtime/this-firefox`
2. 点击 **加载临时附加组件**，选择 `firefox` 目录下的 `manifest.json`
3. 扩展为临时加载，重启后需重新加载

### Windows / Linux — 安装步骤

1. 打开应用，点击工具栏 **Browsers** / **浏览器**
2. 点击 **Open Extensions Folder** / **打开扩展目录**（若使用单文件便携 `.exe`，可从 Releases 下载对应扩展 zip 解压加载）
3. 同上 Chrome / Edge / Firefox 的加载步骤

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
│   │       ├── engine/               # ConcurrentDownloader、SingleDownloader、HlsDownloader
│   │       ├── worker.rs             # WorkerPool（排队、取消、限速、连接数）
│   │       ├── network/              # HTTP 客户端池、MultiLimiter 速率限制
│   │       ├── services/             # 设置与网络服务
│   │       ├── state/                # ledger.rs（进度账本）、gob.rs、db.rs（SQLite）
│   │       ├── probe.rs / filename.rs / headers.rs / update.rs / ws/
│   │       ├── event_bus.rs          # 强类型 CoreEvent 回调总线
│   │       └── download_manager.rs   # 下载编排（探测、建任务、暂停/恢复/完成）
│   └── pdm-app/                      # 纯 Rust + CPUI 原生桌面应用
│       └── src/
│           ├── main.rs / app.rs / bridge.rs / desktop.rs
│           ├── file_icon/            # 原生系统文件图标提取与缓存
│           ├── i18n/                 # 中英文翻译
│           ├── model/                # 过滤、格式化、速度/ETA、分片进度、多选等纯逻辑视图模型
│           └── ui/                   # 主窗口、新建下载窗、下载详情窗、5 个模态弹窗
├── tools/pdm-coretest/               # 核心引擎压测与基准测试套件
├── browsers-extension/               # 浏览器扩展（Chrome/Edge/Firefox）
└── docs/                             # 设计文档
```

## 构建

```bash
cargo build --release -p pdm-app
```

构建产物在 `target/release/proxydownloadmanager`（Windows 为 `proxydownloadmanager.exe`）。

## 技术栈

| 层        | 技术 |
|-----------|------|
| 原生 GUI   | [CPUI 0.5](https://cpui.io/)（`cpui`、`cpui-desktop`、`cpui-icons`，纯 CPU 渲染，无 WebView / GPU 上下文依赖） |
| 异步与网络 | [Rust](https://www.rust-lang.org/)、[tokio](https://tokio.rs/)、[reqwest 0.12](https://docs.rs/reqwest/) |
| 桌面集成   | `cpui-desktop`（托盘、全局快捷键、单实例）、`rfd`、`notify-rust`、`open`、`auto-launch` |
| 存储      | SQLite via [rusqlite](https://github.com/rusqlite/rusqlite) |
| 日志      | [log](https://docs.rs/log/) crate（`log::info!` / `log::error!`，输出到 `~/.ProxyDM/logs/proxydm.log`）|
| 代理      | HTTP / SOCKS5 via `reqwest` |
| 扩展      | Chrome / Edge / Firefox MV3（WebSocket `ws://127.0.0.1:18999`） |

## 贡献指南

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
4. 更新 README 与 CHANGELOG 如果改动影响用户可见功能
5. PR 标题和描述清晰

### 开发约定

- **分层边界** — `crates/pdm-core` 保持零 GUI 依赖，可在 headless 环境独立测试；界面与平台桌面集成放在 `crates/pdm-app`
- **浏览器扩展** — Chrome/Edge MV3，Firefox Manifest V2，WebSocket（`ws://127.0.0.1:18999`）通信
- **提交格式** — [Conventional Commits](https://www.conventionalcommits.org/)：`feat:`、`fix:`、`docs:`、`refactor:` 等

### 添加语言

1. 在 `crates/pdm-app/src/i18n/` 新增语言模块并在 `mod.rs` 注册 `Lang` 变体
2. 在设置弹窗语言下拉框中添加选项

## 许可

[MIT](./LICENSE) © fb0sh
