# ProxyDownloadManager 全面重构为 CPUI 原生应用 — 设计文档

## 1. 意图与背景

将 ProxyDownloadManager 从当前的 **Tauri 2 + React 19 + TypeScript + WebView** 架构全面重构为 **纯 Rust + CPUI (`0.5.0`)** 原生桌面应用：

- 彻底移除 Tauri、WebView、Node.js/pnpm/Vite/React 前端工程与跨进程 JSON IPC。
- 忠实保留现有全部布局、交互流程与桌面特性（主窗口、独立新建下载窗、独立下载详情窗、5 个模态弹窗、系统托盘、全局快捷键、单实例、浏览器扩展 WebSocket 接管与中英双语）。
- 延续已验证的核心下载引擎、进度账本（Progress Ledger）、SQLite 持久化、代理池、HLS 支持与原生文件图标提取，保证既有用户数据（配置、数据库、`.pdm` 断点文件、浏览器扩展协议）无缝兼容。

---

## 2. 目标、非目标与反目标

### 目标 (Goals)
1. **彻底移除 Tauri 与前端技术栈**：仓库不再依赖 `tauri`、`tauri-plugin-*`、`package.json`、`vite`、`react`、`typescript` 或系统 WebView。
2. **Cargo Workspace 清晰分层**：拆分为无 GUI/图形库依赖的 `crates/pdm-core` 与 CPUI 桌面壳 `crates/pdm-app`，核心逻辑与 UI 编译及测试边界彻底隔离（含原生文件图标模块 `file_icon/` 迁入 `pdm-app`，使 `pdm-core` 在三端均不引入 AppKit / Win32 GDI / `resvg`）。
3. **布局与功能 1:1 保留**：
   - 主窗口（`1020×587`）：顶部工具栏 + 状态/搜索/类型筛选栏 + 7 列下载表格（原生文件图标、多选、右键菜单、双击行为）+ 5 个弹窗（删除、设置与代理管理、关于与更新检查、浏览器扩展指引、日志查看）。
   - 独立新建下载窗（`640×560`）：自动探测、HTML 陷阱警告、HLS 清晰度选择、可折叠请求头编辑器（含 DevTools / `curl -H` 粘贴解析）、立即下载 / 稍后下载。
   - 独立下载详情窗（`560×320`，高级标签展开为 `560×470`）：概览 / 高级双标签、3×3 元数据网格 + 52px 文件图标、总进度条 + 分片比例进度条、运行时动态调整代理/连接数/限速、修改请求头并重试。
   - 桌面壳特性：系统托盘（关闭主窗隐藏至托盘、左键显示、托盘菜单、macOS 单色模板图标与隐藏 Dock）、`--silent` 静默启动、开机自启、全局快捷键唤起、单实例转发、系统通知、中英双语切换。
4. **数据、安装身份与扩展协议零破坏**（*设计者决策*）：
   - 继续读取/写入现有配置目录与 SQLite 数据库结构、TOML 配置、`gob` 恢复文件。
   - 保持既有操作系统级身份标识不变：二进制与产品名仍为 `proxydownloadmanager`（`[[bin]] name = "proxydownloadmanager"`，保持开机自启项连续）、macOS `.app` Bundle ID 仍为 `com.fb0sh.proxydownloadmanager`（保持 macOS `~/Library/Application Support/com.fb0sh.proxydownloadmanager/extensions` 路径与图标缓存路径不断裂）。
   - 浏览器扩展（`browsers-extension/{chrome,edge,firefox}`）及 `127.0.0.1:18999` WebSocket 协议保持完全兼容。
5. **极简跨平台原生分发（免安装包）**：不再制作任何安装程序（移除 NSIS / MSI / DMG / DEB / RPM / AppImage 及 `cargo-packager`），直接发布各平台原生可执行产物：
   - **Windows**：单文件便携 `proxydownloadmanager-<ver>-windows-x64.exe`（双击即用，内嵌图标资源）。
   - **macOS (arm64 & x64)**：`ProxyDownloadManager.app`（CI 用轻量脚本组装 `.app` bundle，内含二进制、`Info.plist`、`icon.icns` 与 `Contents/Resources/extensions/`，压缩为 `.app.zip` 上传 Release）。
   - **Linux (x64)**：便携归档 `proxydownloadmanager-<ver>-linux-x64.tar.gz`（含可执行文件 `proxydownloadmanager` 与 `extensions/`）。
   - 保留现有独立的 `proxydm-extension-{chrome,edge,firefox}-<ver>.zip`；`pdm-core/src/update.rs` 同步更新为按平台/架构推荐对应可执行产物。

### 非目标 (Non-Goals)
- 不重新设计核心下载引擎、进度账本规则或分片算法（保持 [CONTEXT.md](../../../CONTEXT.md) 既有语义）。
- 不重做交互布局或引入全新业务功能（例如不借机新增暗黑主题切换器、插件系统、侧边栏大改版）。
- 不继续维护基于 React 的交互式网页演示站 `src-present/`。

### 反目标 (Anti-Goals)
- **不要保留半吊子兼容层**：不要同时保留 Tauri 与 CPUI 两套前端，也不要为了 `src-present/` 在仓库里残留 `package.json` / Node 工具链。
- **不要在 UI 线程阻塞 I/O 或网络**：所有探测、下载、代理测试、更新检查、文件图标提取、日志读取必须运行在后台 Tokio / 工作线程中，通过通道 + `cpui::Waker` 驱动重绘。
- **不要在 `pdm-core` 中引入任何 GUI / 窗口系统依赖**：`cargo test -p pdm-core` 必须在无显示服务器的 headless 环境下通过。
- **不要为了“抽象整洁”过度包装 CPUI**：CPUI 本身是立即模式（immediate-mode）UI，直接用清晰的 Rust 状态结构体 + 视图函数组织界面，不模拟 React hooks / Redux / 虚拟 DOM。

---

## 3. 约束条件

- **Rust 工具链**：CPUI `0.5.0` 要求 Rust ≥ 1.89；本地已安装 Rust `1.97.1`，CI 沿用 `stable`。
- **CPUI 依赖版本**：`cpui = "0.5.0"`、`cpui-desktop = "0.5.0"`、`cpui-icons = "0.5.0"`（均已发布于 crates.io，Apache-2.0）。
- **开发期渲染性能**：CPUI 为 CPU 渲染，根 `Cargo.toml` 必须配置：
  ```toml
  [profile.dev.package."*"]
  opt-level = 2
  ```
  避免 debug 模式下滚动与重绘卡顿。
- **字体与 CJK**：CPUI 原生支持 CJK 排版与系统字体回退；中文界面下需按语言设置 `FontSet::cjk_language`（简体中文），Linux CI/文档需注明系统 CJK 字体（如 `fonts-noto-cjk`）。
- **版本同步清单更新**：迁移后 `AGENTS.md` 中的版本同步表需移除 `package.json`、`tauri.conf.json`、`src-present/*`，改为根 `Cargo.toml`（workspace version）、`Cargo.lock` 以及 `browsers-extension/{chrome,edge,firefox}/manifest.json`。

---

## 4. 方案对比与决策

### 考虑过的方案
1. **方案 A：根目录 Cargo Workspace（`crates/pdm-core` + `crates/pdm-app`）（已选定）**
   - `crates/pdm-core`：纯 Rust 核心库，零 GUI/图形库依赖，承载下载引擎、进度账本、SQLite、代理池、WebSocket 服务、配置、更新检查与日志。
   - `crates/pdm-app`：纯 Rust CPUI 桌面二进制，承载 3 个原生窗口、5 个弹窗、原生文件图标提取（`file_icon/`）、`cpui-desktop` 桌面集成、原生文件对话框/通知/打开文件适配。
   - **优点**：核心单测（`cargo test -p pdm-core`）无需链接 GUI 库且可在 headless 环境秒级运行；UI 迭代不触发核心重编；架构边界硬隔离。
   - **代价**：需要将原 `src-tauri/src` 拆为两个 crate，并给核心模块补齐 `pub` 导出。

2. **方案 B：根目录单 Crate 扁平结构（根 `Cargo.toml` + `src/ui/`）（未选）**
   - 把 `src-tauri/` 移到根目录作为单 crate，在 `src/ui/` 下编写 CPUI 代码。
   - **未选原因**：核心测试与 CPUI / `winit` / `softbuffer` / 桌面系统库强绑定，UI 高频迭代时增量编译慢，且未来容易再次发生业务与界面逻辑耦合。

### 连带边界决策（已确认）
- **`src-present/` 与 `.github/workflows/pages.yml`**：移除旧 React 演示站及 `package.json` / `pnpm-lock.yaml` / Vite 配置；若后续需要 GitHub Pages，可由纯静态 HTML/截图页面替代，不再为演示站保留前端工具链。
- **三端发布产物（`.github/workflows/build.yml`）**：彻底放弃各类安装包与 `cargo-packager`，改为直接 `cargo build --release` 产出原生可执行产物（Windows `.exe`、macOS `.app` 压缩包、Linux 可执行归档），同时继续附带 `proxydm-extension-*.zip`。

---

## 5. 架构设计

### 5.1 仓库目录布局

```text
ProxyDownloadManager/
├── Cargo.toml                     # Workspace root (shared version, release/dev profiles)
├── Cargo.lock
├── crates/
│   ├── pdm-core/                  # 无 GUI/图形库依赖的核心库
│   │   ├── Cargo.toml
│   │   └── src/
│   │       ├── lib.rs
│   │       ├── config.rs
│   │       ├── download_manager.rs
│   │       ├── download_manager/lifecycle_tests.rs
│   │       ├── engine/            # adaptive, chunk, concurrent, file_io, hls, part_progress, range_http, single, transfer
│   │       ├── event_bus.rs       # 强类型 CoreEvent 回调 sink，不再依赖 Tauri/events.json
│   │       ├── filename.rs
│   │       ├── headers.rs         # + parse_header_lines() (从前端迁入并配单测)
│   │       ├── logger.rs
│   │       ├── network/           # limiter, pool, protocol
│   │       ├── probe.rs
│   │       ├── retry.rs
│   │       ├── services/          # network_service, settings_service
│   │       ├── state/             # db, gob, ledger, runtime
│   │       ├── types/             # config, download, engine_config, error, event
│   │       ├── update.rs          # 纯异步检查更新逻辑，不依赖 tauri::State
│   │       ├── worker.rs
│   │       └── ws/                # WebSocket server (127.0.0.1:18999) + PendingRequestStore
│   └── pdm-app/                   # CPUI 原生桌面应用 ([[bin]] name = "proxydownloadmanager")
│       ├── Cargo.toml
│       ├── build.rs               # Windows 嵌入应用图标资源 (winresource)
│       ├── icons/                 # 迁自 src-tauri/icons (含 macOS tray-icon.rgba、icon.icns、icon.ico)
│       └── src/
│           ├── main.rs            # 入口：SingleInstance -> Tokio runtime -> cpui::run_in_background
│           ├── app.rs             # App + App::update + 多窗口调度 + 异步命令派发
│           ├── bridge.rs          # UiEvent / AsyncResult 通道 + cpui::Waker 唤醒封装
│           ├── desktop.rs         # cpui-desktop Tray / GlobalShortcuts / SingleInstance + autostart + extensions dir + open/reveal + notifications + rfd
│           ├── file_icon/         # 迁自 src-tauri/src/file_icon/ (仅 UI 使用，含平台图标提取与磁盘缓存)
│           ├── i18n/              # en.rs, zh.rs, mod.rs (完整迁移原 src/i18n/*)
│           ├── model/             # 纯逻辑视图模型（可单测）：filter, format, speed, progress, runtime_controls, selection, url
│           ├── icon_cache.rs      # FileIconService -> cpui::Bitmap 异步加载与内存缓存
│           └── ui/
│               ├── mod.rs
│               ├── theme.rs       # 对齐原 index.css 语义色与间距常量
│               ├── main_window.rs # 工具栏 + 筛选栏 + 下载表格 + 右键菜单
│               ├── new_download.rs# 独立新建下载窗 (640x560)
│               ├── details.rs     # 独立下载详情窗 (560x320 / 560x470)
│               ├── headers_editor.rs
│               └── dialogs/       # delete, settings, proxy_table, about, extension, log
├── tools/
│   └── pdm-coretest/              # 保留既有压测/基准测试套件，去除 #[path] 胶水，直接依赖 crates/pdm-core
├── browsers-extension/            # 保持不动 (chrome, edge, firefox, build.sh)
└── docs/
```

### 5.2 `pdm-core` 剥离 Tauri 变更点

原 `src-tauri/src` 中仅 7 个文件触及 Tauri，全部干净移除：
1. **`event_bus.rs`**：移除 `tauri::{AppHandle, Emitter}` 与 `build.rs` 的 `events.json` 代码生成。`EventBus` 改为派发强类型 `CoreEvent` 枚举（`BrowserDownloadUrl(PendingDownloadRequest)`、`DownloadCreated(DownloadItem)`、`DownloadStarted(u64)`、`DownloadProgress(ProgressUpdate)`、`DownloadCompleted { id, file_name }`、`DownloadError { id, message }`、`DownloadPaused(u64)`、`DownloadResumed(u64)`、`DownloadCancelled(u64)`），保留 `with_sink(...)` 以便核心单测继续直接录制事件。
2. **`update.rs`**：移除 `#[tauri::command]` 与 `tauri::State`，对外提供普通异步函数 `check_update(settings: &SettingsService, network: &NetworkService, proxy_name: &str, current_version: &str) -> Result<UpdateInfo, PdmError>`。
3. **`cmd.rs`、`lib.rs`、`tray.rs`、`platform.rs`**：移除 Tauri 命令宏与壳胶水；其中纯业务编排（如 `save_settings` 的配置保存 + 速率/并发更新 + TLS 池清理）下沉为 `pdm-core` 的服务方法，平台相关（`sync_autostart`、`sync_extension_dirs`、`resolve_extensions_dir`、macOS Dock 隐藏、托盘、快捷键）迁入 `pdm-app/src/desktop.rs`（去掉 `tauri::AppHandle` 参数，改为接收 `app_name` / `version` / 路径参数，保留既有单元测试）。
4. **`ws/server.rs`**：去除那 1 处 Tauri 引用，保持 `127.0.0.1:18999` 协议与单测完全不变。

### 5.3 并发、异步与 UI 唤醒模型

```text
  ┌──────────────────────────┐        mpsc::UnboundedSender<UiMsg>
  │  Tokio Multi-Thread RT   │ ──────────────────────────────────────┐
  │  - DownloadManager       │        + cpui::Waker::wake()          ▼
  │  - WorkerPool / Engines  │                              ┌─────────────────┐
  │  - ProgressLedger flush  │                              │   CPUI Main     │
  │  - WsServer (18999)      │ ◄─────────────────────────── │   Event Loop    │
  │  - Probe / TestProxy /   │   tokio::runtime::Handle     │  (App::update & │
  │    CheckUpdate / Icons   │      .spawn(...)             │   App::ui)      │
  └──────────────────────────┘                              └─────────────────┘
                                                                    ▲
  ┌──────────────────────────┐        mpsc::UnboundedSender<UiMsg>  │
  │  cpui-desktop callbacks  │ ─────────────────────────────────────┘
  │  - Tray / TrayMenu       │        + cpui::Waker::wake()
  │  - GlobalShortcuts       │
  │  - SingleInstance        │
  └──────────────────────────┘
```

- **后台常驻启动**：使用 `cpui::run_in_background` 启动事件循环，使得主窗口关闭时仅 `hide_window` 留在托盘，应用继续在后台运行下载与 WebSocket 监听；`--silent` 参数启动时不打开/显示主窗口。
- **零轮询高效重绘**：
  - 所有后台事件（下载进度、状态变化、浏览器扩展请求、探测完成、代理测速完成、更新检查完成、图标解码完成、托盘点击、全局快捷键、单实例激活）都通过统一的 `UiMsg` 通道入队并调用 `waker.wake()`。
  - 在 `App::update` 中一次性排空 `UiMsg` 队列并更新本地 UI 快照（`downloads: Vec<DownloadItem>`、速度采样、弹窗/子窗状态），然后处理窗口开关/聚焦请求（通过 `AppControl`）。
  - 仅在存在活跃下载任务（`is_active_status`）时，通过 `ui.request_repaint_after(Duration::from_secs(1))` 维持每秒一次的速度/ETA 衰减刷新；完全空闲时 CPU 占用接近 0。
- **本地状态真相源**：`ProgressLedger` / SQLite 仍是后端唯一真相源；`pdm-app` 内存持有 `downloads` 列表快照，启动时由 `ledger.list_items()` 初始化，并由 `CoreEvent` 增量同步（关键状态变更如创建/完成/失败/删除/恢复同时与账本对齐），彻底取代原 `@tanstack/react-query` 缓存层。

---

## 6. 界面布局与交互规格（忠实还原原设计）

### 6.1 视觉基调（对齐原 `src/index.css`）
- 浅色中性现代桌面风格（与 CPUI 默认 shadcn 风格高度一致）：白底主内容区、浅灰工具栏/表头、1px 细边框、13px 基础字号、数值列启用 `.tabular_nums(true)`。
- 正在活跃下载的行在左侧展示 3px 主色强调条（复刻原 `.row-live`）。
- 中英双语（`zh` / `en`）实时切换，完整保留原 `src/i18n/{en,zh}.ts` 的全部文案键（其中 `about.techStack` 更新为 `"Rust + CPUI"`）。

### 6.2 主窗口 (`Window::MAIN`, 默认 `1020×587`)
标题：`ProxyDownloadManager <version>`；点击关闭按钮时阻止退出并隐藏至托盘。

自上而下三段布局：
1. **顶部工具栏**（单行，浅灰底 + 底边框）：
   - 左侧主操作：`+ 新建`（主按钮）、`继续`（仅选中含已暂停项可用）、`暂停`（仅选中含活跃项可用）、`删除`（destructive，有选中项可用）
   - 全局限速：`Gauge` 图标 + 下拉选择（`不限速`、`256 KB/s`、`1 MB/s`、`5 MB/s`、`10 MB/s`），切换即刻持久化并生效
   - 弹性空白
   - 右侧工具按钮（ghost）：`日志`、`设置`、`浏览器扩展`、`关于`、`退出`
2. **筛选栏**（单行，底边框）：
   - 左侧 4 个状态切换按钮（带实时数量角标）：`全部 N`、`下载中 N`、`已完成 N`、`未完成 N`
   - 弹性空白
   - 右侧：搜索输入框（宽 180px，按文件名或 URL 过滤）+ 文件类型下拉菜单（`全部类型`、`压缩包`、`视频`、`音频`、`文档`、`其他`）
3. **下载表格**（占满剩余高度，垂直滚动）：
   - 7 列固定结构：`[全选复选框]`、`文件名`（18×18 原生文件图标 `cpui::Bitmap` + 省略截断名）、`大小`（普通文件显示 `已下 / 总计` 或完成总计；HLS 显示 `done / total 分片`）、`状态`（活跃下载时显示内联进度条 + 百分比；失败显示 `失败 · HTTP xxx` 与错误 tooltip）、`速度`（滑动窗口 EMA）、`剩余时间`（ETA）、`代理`。
   - **交互**：
     - 单击单选、`Shift+单击` 范围多选、`Ctrl/Cmd+单击` 切换多选、复选框独立切换；表头复选框支持全选/取消全选/半选态。
     - 双击：已完成项直接用系统默认程序打开文件；其余状态打开/聚焦 `download-details` 窗口。
     - 右键上下文菜单（CPUI `ContextMenu`）：`继续`（暂停态显示）、`暂停`（活跃态显示）、`打开`（完成态显示）、`打开所在文件夹`、`重新下载`、`复制链接`、`详情`、分隔线、`删除`（destructive）。
   - 空状态：`下载列表为空` 与 `无匹配结果` 两种提示居中展示。

### 6.3 独立新建下载窗 (`Window::named("new-download")`, `640×560`)
- 单实例子窗：已打开时直接聚焦并载入新请求；浏览器扩展通过 WebSocket 发来下载请求时自动弹出并置顶聚焦（不再需要 WebView 的 URL query + Claim-Check 竞态绕路，直接把 `PendingDownloadRequest` 传入新建窗状态；`PendingRequestStore` 在核心层仍可保留或精简）。
- 表单布局（自上而下，与原 `NewDownloadWindow.tsx` 一致）：
  1. `URL` 输入框（550ms 防抖自动探测；按 Enter 若已探测完成则直接提交，否则立即探测；支持签名 `final_url` 遇 401/403/410 自动回退一次原始 URL）
  2. `文件名` 输入框（未手动编辑前随 URL/探测结果自动填充）
  3. `保存到` 输入框 + `浏览` 按钮（调用 `rfd::AsyncFileDialog::pick_folder`）
  4. 两列网格：`连接数`（`自动` / `自动 (N)` + `1, 4, 8, 16, 32, 64`）与 `代理`（`直连` + 已配置代理列表）
  5. 条件显示：`清晰度`（当探测结果为多码率 HLS 时按带宽降序展示选项）
  6. 可折叠 `请求头` 区域（默认折叠，非空时提示将发送的请求头数量；展开后内嵌 `HeadersEditor`，支持增删行与粘贴 DevTools / `curl -H` 自动解析；修改请求头触发重新探测）
  7. 探测结果摘要卡片（等待链接 / 探测中 / 2×2 展示大小、类型、断点续传、最终 URL + HTML 陷阱红色警告 / 探测失败提示）
  8. 底部右对齐操作区：`稍后下载`（以暂停态入库）、`下载`（主按钮）。提交成功后自动打开/聚焦该任务的 `download-details` 窗口并关闭新建窗。

### 6.4 独立下载详情窗 (`Window::named("download-details")`, `560×320` / 高级页 `560×470`)
- 窗口标题随当前下载的 `file_name` 动态更新；重复打开其他任务时复用该窗口并切换 `id`。
- 布局（与原 `DownloadDetailsWindow.tsx` 一致）：
  1. 顶部：精简 URL（省略协议头，带完整 URL tooltip）+ `复制` 按钮（复制后短暂显示 `OK`）
  2. 标签切换：`概览` | `高级`（切到 `高级` 时窗口高度调整为 `470`，切回 `概览` 恢复 `320`）
  3. **`概览` 页**：
     - 3×3 元数据网格（状态、大小、剩余时间、已下载、速度、续传支持、代理、连接数、限速）+ 右侧 52×52 文件图标
     - 整体进度条 + 右侧百分比（tabular）
     - 分片进度条（`连接进度 · N`）：按 `connectionSegments` 逻辑绘制按各分片字节权重比例切分的水平分段条（每段带独立填充进度与 hover tooltip 显示 `#index`、字节区间与已下载/分片大小）
  4. **`高级` 页**：
     - `HeadersEditor`（按当前任务 `headers` 初始化一次，刷新不覆盖用户编辑）
     - `保存并重试` 按钮（调用 `dm.refresh_url` 重新探测校验后再 `resume_download`）+ 内联错误提示
  5. 底部控制栏（顶边框）：
     - 左侧（仅非完成且非失败时显示）：运行时代理切换、连接数切换、单任务限速切换（按 `runtime_control_capabilities` 精确控制禁用态与 tooltip，切换期间显示忙状态与错误提示）
     - 右侧动作按钮：已完成显示 `打开` + `打开所在文件夹`；已失败显示 `重试`（重新下载并切换详情窗到新 ID）+ `关闭`；进行中/暂停/排队显示 `暂停` / `继续` + `取消`（删除记录不删文件并关窗）。

### 6.5 主窗口内 5 个模态弹窗（CPUI `Dialog`）
1. **删除确认 (`DeleteDialog`)**：单选/多选文案，`取消` / `仅删除记录` / `同时删除文件`（destructive）；执行删除并从多选集中移除。
2. **设置 (`SettingsDialog` + `ProxyTable`)**：
   - 分 `下载`、`网络`、`应用` 三节可滚动表单，完整保留全部字段：下载目录 + 浏览、默认线程数、最大重试次数、同时下载上限、文件冲突策略；默认代理、代理列表表格（编辑 / 异步测速显示延迟或错误 / 删除 + 内联新增/编辑表单含协议 `SOCKS5/HTTP/HTTPS`、Host、Port、用户名、密码）、全局限速（bytes/s）、User-Agent、跳过 TLS 证书校验；主数据目录 + 浏览、开机自启、静默启动（仅勾选开机自启后可用）、语言（English / 中文）、全局快捷键。
   - 底部 `取消` / `保存`；保存后即时同步语言、限速、最大并发、TLS 连接池、自启与全局快捷键。
3. **关于 (`AboutDialog`)**：应用名、版本号、简介、`Rust + CPUI`、代理选择器 + `检查更新` 按钮；检查结果展示最新版本对比、当前平台推荐安装包下载按钮（点击拉起新建下载窗）、其他资产按钮、Release Notes 滚动区与 Release 页面链接（调用 `open::that`）。
4. **浏览器扩展 (`ExtensionDialog`)**：展示扩展说明、`打开扩展目录` 按钮、`复制路径` 按钮、Chrome/Edge 与 Firefox 安装步骤。
5. **日志 (`LogDialog`)**：展示条目数 + `刷新` 按钮 + 等宽滚动日志区（默认读取最近 50 行）。

---

## 7. 桌面壳与跨平台原生能力替代方案

| 原 Tauri 能力 | 纯 Rust + CPUI 替代方案 |
|---|---|
| 主窗 / 多窗口 / 后台保活 | `cpui` (`Window::MAIN`, `Window::named(...)`, `AppControl`, `cpui::run_in_background`) |
| 系统托盘与托盘菜单 | `cpui-desktop::Tray` + `TrayMenu` + `TrayEvent`（保留 macOS 36×36 模板图标与 Win/Linux 彩色图标逻辑） |
| 全局快捷键 | `cpui-desktop::GlobalShortcuts`（支持在设置中动态注销/重注册） |
| 单实例 | `cpui-desktop::SingleInstance`（二次启动不带 `--silent` 时转发激活主窗） |
| 剪贴板写入/读取 | `cpui` 原生剪贴板 API（必要时回退 `arboard`） |
| 系统目录选择框 | `rfd`（异步 `AsyncFileDialog::pick_folder`） |
| 桌面通知（开始/完成/失败） | `notify-rust`（Linux/macOS/Windows 跨平台，调用失败静默降级不阻断下载） |
| 打开文件 / 网页 / 在文件夹中显示 | `open` crate（打开文件与 URL）+ 跨平台 reveal（Windows `explorer /select,`, macOS `open -R`, Linux `dbus`/打开父目录） |
| 开机自启 | 既有 `auto-launch` crate（去掉 `tauri::AppHandle` 依赖，直接从 `std::env::var_os("APPIMAGE")` / `current_exe()` 获取路径） |
| macOS 隐藏 Dock / 激活前台 | 保留现有 `objc2` / `objc2-app-kit` 调用 |
| 扩展目录定位与 macOS 部署 | `pdm-app/src/desktop.rs` 解析可执行文件旁资源目录（macOS `.app/Contents/Resources/extensions`，Win/Linux 同级 `extensions/`，开发态回退工作区 `browsers-extension/`），保留 `sync_extension_dirs` 版本戳同步；便携单文件场景下若本地不存在 `extensions/`，扩展弹窗引导直接下载 Release 扩展 zip |
| 三端发布产物 | 纯 `cargo build --release`：Windows 便携 `.exe`（`build.rs` 嵌入图标）、macOS 轻量脚本组装 `.app` 并打包 `.zip`、Linux 打包二进制 + `extensions/` 为 `.tar.gz`，无需安装包与 `cargo-packager` |

---

## 8. CI 与工程清理

1. **删除旧前端与 Tauri 文件**：
   - 删除 `src/`、`src-tauri/`、`src-present/`、`index.html`、`package.json`、`pnpm-lock.yaml`、`pnpm-workspace.yaml`、`tsconfig.json`、`tsconfig.node.json`、`vite.config.ts`、`vitest.config.ts`、`write-hud.cjs`（若不再使用）。
   - 删除 `.github/workflows/pages.yml`（或改为后续独立静态页时再引入）。
2. **更新 `.github/workflows/check.yml`**：
   - 移除 Node/pnpm/tsc/vitest 与 `libwebkit2gtk` / `libgtk-3` 等 WebView 依赖。
   - 保留 Rust `cargo fmt --check`、`cargo check --workspace --locked`、`cargo test --workspace --locked`（Linux 下仅安装 CPUI/托盘所需的轻量系统库，核心测试 `cargo test -p pdm-core` 零 GUI 依赖）。
3. **更新 `.github/workflows/build.yml`**：
   - 保持现有增量上传 Release 与浏览器扩展 zip 打包逻辑；桌面产物改为直接 `cargo build --release`：
     - macOS (arm64 & x64)：组装 `ProxyDownloadManager.app`（含 `Info.plist`、`icon.icns`、`Contents/Resources/extensions/`）并打 `.zip` 上传。
     - Windows (x64)：直接上传带图标的 `proxydownloadmanager-<ver>-windows-x64.exe`。
     - Linux (x64)：打包 `proxydownloadmanager` + `extensions/` 为 `.tar.gz` 上传。
   - 同步更新 `pdm-core/src/update.rs` 的 `current_platform_suffix()` 匹配新的产物后缀。
4. **更新文档**：
   - 同步更新 `AGENTS.md`（验证命令、版本同步文件清单）、`README.md`、`CHANGELOG.md`（在 `[Unreleased]` 下记录本次全面迁移）。

---

## 9. 验证与测试策略

- **核心零回归**：原有 `src-tauri` 下全部 Rust 单元测试迁移到 `pdm-core`（以及 `file_icon` / `desktop` 迁移到 `pdm-app`）并全部通过（`cargo test -p pdm-core`、`cargo test --workspace`）；`tools/pdm-coretest/` 改为直接依赖 `pdm-core`（移除原有 `#[path = "../../../src-tauri/src/..."]` 胶水，不纳入默认 workspace 测试以免拖慢 CI，可独立运行）。
- **纯逻辑视图模型测试迁移**：原前端 `src/__tests__/*` 中所有不依赖 DOM 的核心测试（`format`、`url`、`headersEditor`、`progressMap`、`runtimeControls`、`speed`、`status`、`fileIcon`、`extensionProtocol`）在 `pdm-app/src/model/` 中用 Rust 单元测试等价重写，确保行为完全一致。
- **编译与手工烟测**：
  - `cargo fmt --all -- --check`
  - `cargo check --workspace --locked`
  - `cargo test --workspace --locked`
  - 启动 `pdm-app` 验证：主窗口渲染、新建下载与探测、暂停/恢复/限速/切代理、下载详情窗与分片进度条、右键菜单、5 个弹窗、中英切换、托盘隐藏与唤起、浏览器扩展 WebSocket 接管。

---

## 10. 留给实施阶段的工程细节（由实现者决策）

- `cpui 0.5.0` 具体 widget API 签名（如 `Table` 列宽配置、`Select`/`Dropdown` 绑定、`Dialog` 尺寸约束、自定义分片进度条用容器布局还是 `Canvas`/自定义绘制、`Bitmap` 构造细节）在实施前先读取已下载的 `cpui 0.5.0` crate 源码确认，以真实 API 为准。
- `cpui-icons 0.5.0` 中每个工具栏图标的精确变体名映射。
- Windows `.exe` 内嵌图标使用的轻量 build 依赖（如 `winresource`）与 macOS `.app` bundle `Info.plist` 模板细节。
- `pdm-app` 模块内部拆分子文件的粒度与辅助函数命名。
