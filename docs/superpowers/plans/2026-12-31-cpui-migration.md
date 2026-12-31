# ProxyDownloadManager CPUI Migration Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking. Note: per `AGENTS.md` Rule #6, do **not** run `git commit` or `git push` without explicit user approval; treat commit checkboxes as ready-to-commit verification checkpoints until the user authorizes committing.

**Goal:** Completely replace Tauri 2 + React 19 + WebView with a pure Rust Cargo Workspace (`crates/pdm-core` + `crates/pdm-app`) using CPUI `0.5.0`, faithfully preserving the existing 3-window layout, 5 dialogs, desktop shell integrations, data compatibility, and portable native executable releases while auditing for bugs along the way.

**Architecture:** Extract all Tauri-free backend logic into a headless `crates/pdm-core` library (zero GUI/graphics deps) communicating via a strongly-typed `CoreEvent` sink. Build `crates/pdm-app` (`[[bin]] name = "proxydownloadmanager"`) on `cpui 0.5.0` + `cpui-desktop 0.5.0` + `cpui-icons 0.5.0`, driving a multi-threaded Tokio runtime bridged to CPUI's immediate-mode event loop through an `mpsc` queue + `cpui::Waker`. Remove all JS/TS/Tauri/installer files and update CI to build portable native executables (`.exe`, `.app.zip`, `.tar.gz`).

**Tech Stack:** Rust (≥ 1.89, local 1.97.1), `cpui 0.5.0`, `cpui-desktop 0.5.0`, `cpui-icons 0.5.0`, `tokio`, `reqwest`, `rusqlite`, `tungstenite`, `rfd`, `notify-rust`, `open`, `auto-launch`, `winresource` (Windows), `objc2`/`objc2-app-kit` (macOS), `resvg` (Linux).

**Spec:** [docs/superpowers/specs/2026-12-31-cpui-migration-design.md](../specs/2026-12-31-cpui-migration-design.md)

## Global Constraints

- Rust toolchain ≥ 1.89 (`mise exec rust@1.97.1 -- ...` locally where `rustc` shim is unset); CI uses `dtolnay/rust-toolchain@stable`.
- CPUI crates pinned to `cpui = "0.5.0"`, `cpui-desktop = "0.5.0"`, `cpui-icons = "0.5.0"`.
- Root `Cargo.toml` MUST include `[profile.dev.package."*"] opt-level = 2` for smooth CPU rendering in debug builds.
- `crates/pdm-core` MUST have zero GUI, windowing, AppKit, Win32-GDI/UI, or SVG-rasterizer dependencies; `cargo test -p pdm-core` MUST pass headless.
- OS identity preserved verbatim: binary name `proxydownloadmanager` (`[[bin]] name = "proxydownloadmanager"`), macOS Bundle ID `com.fb0sh.proxydownloadmanager`, macOS deployed extensions path `~/Library/Application Support/com.fb0sh.proxydownloadmanager/extensions`, WebSocket listener `127.0.0.1:18999`, existing SQLite/TOML/`.pdm` schemas untouched.
- Zero legacy Tauri/Node/React/installer files left after Task 8 (`src/`, `src-tauri/`, `src-present/`, `package.json`, `pnpm-lock.yaml`, `vite.config.ts`, `vitest.config.ts`, `tsconfig*.json`, `index.html`, `.github/workflows/pages.yml`).
- Bilingual UI (`zh` / `en`) preserved with all existing i18n keys (`about.techStack` updated to `"Rust + CPUI"`); set `FontSet::cjk_language` for Chinese.
- No blocking I/O or network calls on the CPUI main thread.
- User requested **"顺便查找bug"**: record every real bug found during migration/audit; fix bugs directly within migrated code with regression tests, and report all findings clearly in the final summary.

## Review Focus

1. **Stale async probe / 401-403-410 signed URL fallback race in New Download**: If the user edits the URL (or switches proxy/headers) while an older `probe_url` request is still in flight, the older response MUST be ignored (`seq != current_seq`), and an expired signed `final_url` returning 401/403/410 MUST fall back to the original URL at most once (pinned by unit tests in Task 6).
2. **Shift/Ctrl multi-select & selection cleanup after delete/filter**: Deleting selected downloads or filtering rows MUST NOT panic on out-of-bounds indices or stale anchor IDs, and selecting a range with Shift+Click across a filtered subset MUST only select visible filtered items (pinned by unit tests in Task 2).
3. **Ephemeral/degraded Progress Map & HLS segment display**: `overall_percent` MUST use floor-based math (never showing 100% prematurely, always 100% on `Completed`), `connection_segments` MUST handle empty parts, single-part degradation, and zero-length ranges without dividing by zero (pinned by unit tests in Task 2).
4. **Portable `.exe` / `.tar.gz` missing local `extensions/` directory**: When a Windows user downloads the standalone portable `.exe` without an adjacent `extensions/` folder, `resolve_extensions_dir` MUST return a clean `Err` (never panic), and `ExtensionDialog` MUST display the fallback guidance/release link cleanly (pinned by unit tests in Task 3).
5. **macOS / Windows / Linux `update.rs` asset matching under portable releases**: `current_platform_suffix()` MUST match the exact CI artifact names (`.exe` on Windows, arch-specific `macos-aarch64.app.zip` vs `macos-x86_64.app.zip` on macOS, `linux-x64.tar.gz` on Linux) so Apple Silicon users are never recommended an Intel build (pinned by unit tests in Task 1).

---

## File Structure Map

- **Workspace root**: `Cargo.toml`, `Cargo.lock`
- **`crates/pdm-core/`**: `Cargo.toml`, `src/lib.rs`, `src/config.rs`, `src/download_manager.rs`, `src/download_manager/lifecycle_tests.rs`, `src/engine/*`, `src/event_bus.rs`, `src/filename.rs`, `src/headers.rs`, `src/logger.rs`, `src/network/*`, `src/probe.rs`, `src/retry.rs`, `src/services/*`, `src/state/*`, `src/types/*`, `src/update.rs`, `src/worker.rs`, `src/ws/*`
- **`crates/pdm-app/`**:
  - `Cargo.toml`, `build.rs`, `icons/*` (copied from `src-tauri/icons`)
  - `src/main.rs`, `src/app.rs`, `src/bridge.rs`, `src/desktop.rs`, `src/icon_cache.rs`
  - `src/file_icon/*` (moved from `src-tauri/src/file_icon/*`)
  - `src/i18n/{mod.rs, en.rs, zh.rs}`
  - `src/model/{mod.rs, format.rs, url.rs, filter.rs, progress.rs, runtime_controls.rs, speed.rs, selection.rs, headers.rs}`
  - `src/ui/{mod.rs, theme.rs, main_window.rs, new_download.rs, details.rs, headers_editor.rs}`
  - `src/ui/dialogs/{mod.rs, delete.rs, settings.rs, proxy_table.rs, about.rs, extension.rs, log.rs}`
- **`tools/pdm-coretest/`**: `Cargo.toml`, `src/lib.rs` (updated to depend on `pdm-core`)
- **CI & Docs**: `.github/workflows/check.yml`, `.github/workflows/build.yml`, `AGENTS.md`, `README.md`, `CHANGELOG.md`

---

### Task 1: Workspace Scaffold & `crates/pdm-core` Extraction

**Files:**
- Create: `Cargo.toml`
- Create: `crates/pdm-core/Cargo.toml`
- Create: `crates/pdm-core/src/lib.rs`
- Move/Copy & adapt from `src-tauri/src/`: `config.rs`, `download_manager.rs`, `download_manager/lifecycle_tests.rs`, `engine/*`, `event_bus.rs`, `filename.rs`, `headers.rs`, `logger.rs`, `network/*`, `probe.rs`, `retry.rs`, `services/*`, `state/*`, `types/*`, `update.rs`, `worker.rs`, `ws/*`
- Modify: `tools/pdm-coretest/Cargo.toml`, `tools/pdm-coretest/src/lib.rs`

**Interfaces:**
- Produces:
  - `pdm_core::event_bus::{CoreEvent, EventBus}` where `EventBus::with_sink(impl Fn(CoreEvent) + Send + Sync + 'static) -> Self` and `EventBus::emit(&self, event: CoreEvent)`
  - `pdm_core::headers::parse_header_lines(text: &str) -> HashMap<String, String>`
  - `pdm_core::update::{AssetInfo, UpdateInfo, check_update, compare_versions, current_platform_suffix}` where `pub async fn check_update(settings: &SettingsService, network: &NetworkService, proxy_name: &str, current_version: &str) -> PdmResult<UpdateInfo>`
  - `pdm_core::services::settings_service::SettingsService` and `pdm_core::download_manager::DownloadManager` with `pub async fn apply_settings(&self, settings_svc: &SettingsService, settings: &Settings) -> PdmResult<SettingsSaveResult>` (or called directly by `pdm-app`)
  - Public re-exports of `config`, `download_manager`, `engine`, `event_bus`, `filename`, `headers`, `logger`, `network`, `probe`, `retry`, `services`, `state`, `types`, `update`, `worker`, `ws`

- [ ] **Step 1: Create root workspace `Cargo.toml` and `crates/pdm-core/Cargo.toml`**

Root `Cargo.toml`:
- `[workspace]` with `resolver = "2"`, `members = ["crates/pdm-core"]` (add `"crates/pdm-app"` in Task 2), `exclude = ["tools/pdm-coretest"]`
- `[workspace.package]` with `version = "0.23.0"`, `edition = "2021"`, `authors = ["fb0sh"]`
- `[profile.dev.package."*"] opt-level = 2`
- `[profile.release]` preserving `opt-level = "z"`, `lto = true`, `codegen-units = 1`, `strip = true`, `panic = "abort"`

`crates/pdm-core/Cargo.toml`:
- Zero Tauri, zero GUI/graphics deps (`serde`, `serde_json`, `toml`, `dirs`, `rusqlite`, `reqwest`, `tokio`, `futures-util`, `url`, `log`, `tungstenite`, `fs2`, `async-trait`).

- [ ] **Step 2: Copy all Tauri-free modules into `crates/pdm-core/src/` and write `crates/pdm-core/src/lib.rs`**

Expose all modules as `pub mod ...` so `pdm-app` and `tools/pdm-coretest` can import them cleanly without `#[path]` shims. Remove any remaining Tauri comments/imports.

- [ ] **Step 3: Refactor `crates/pdm-core/src/event_bus.rs` to strongly-typed `CoreEvent`**

Replace `tauri::AppHandle` + `generated_events.rs` with:
```rust
#[derive(Debug, Clone)]
pub enum CoreEvent {
    BrowserDownloadUrl(PendingDownloadRequest),
    DownloadCreated(DownloadItem),
    DownloadStarted(u64),
    DownloadProgress(ProgressUpdate),
    DownloadCompleted { id: u64, file_name: String },
    DownloadError { id: u64, message: String },
    DownloadPaused(u64),
    DownloadResumed(u64),
    DownloadCancelled(u64),
}
```
Update all `bus.emit(...)` call sites in `download_manager.rs` (and `lifecycle_tests.rs`) to emit typed `CoreEvent` variants instead of `(FrontendEvent, json!({...}))`.

- [ ] **Step 4: Write failing unit tests for `update::current_platform_suffix` and `headers::parse_header_lines`**

In `crates/pdm-core/src/update.rs`:
- `test_platform_suffix_matches_portable_artifacts`: verify `current_platform_suffix()` returns `".exe"` on Windows, `"-macos-aarch64.app.zip"` on macOS aarch64, `"-macos-x86_64.app.zip"` on macOS x86_64, and `"-linux-x64.tar.gz"` on Linux; test `compare_versions` ordering.

In `crates/pdm-core/src/headers.rs`:
- `test_parse_header_lines_devtools_and_curl`: parse DevTools raw `Name: value` lines, `curl 'https://example.com' -H 'Referer: https://a.test/' -H "Cookie: sid=1" \`, comments `# ...`, trailing commas/backslashes, and verify `https:` URL lines are skipped because `https` isn't a valid header line after `curl` prefix.

- [ ] **Step 5: Implement `update.rs` (Tauri-free `check_update` + portable suffixes) and `headers::parse_header_lines`**

Run: `mise exec rust@1.97.1 -- cargo test -p pdm-core`
Expected: ALL existing core tests + new `update` and `headers` tests PASS with zero warnings.

- [ ] **Step 6: Migrate `tools/pdm-coretest` to depend on `pdm-core`**

Update `tools/pdm-coretest/Cargo.toml` to add `pdm-core = { path = "../../crates/pdm-core" }`, replace the `#[path = "../../../src-tauri/src/..."]` shims in `tools/pdm-coretest/src/lib.rs` with `pub use pdm_core::*;`.
Run: `mise exec rust@1.97.1 -- cargo check --manifest-path tools/pdm-coretest/Cargo.toml --tests`
Expected: Compiles cleanly without referencing `src-tauri/`.

- [ ] **Step 7: Audit `pdm-core` for bugs while reading/adapting modules**

Note any real bugs encountered in `download_manager.rs`, `state/ledger.rs`, `ws/server.rs`, `engine/*`, `update.rs`; fix clear regressions or document findings in the bug audit log.

---

### Task 2: `crates/pdm-app` Scaffold, `i18n`, Pure View-Model Layer (`model/*`) & `file_icon`

**Files:**
- Modify: `Cargo.toml` (add `"crates/pdm-app"` to workspace members)
- Create: `crates/pdm-app/Cargo.toml`, `crates/pdm-app/build.rs`
- Copy: `src-tauri/icons/*` → `crates/pdm-app/icons/*`
- Create: `crates/pdm-app/src/lib.rs` (exposes `i18n`, `model`, `file_icon` for clean unit testing)
- Create: `crates/pdm-app/src/i18n/{mod.rs, en.rs, zh.rs}`
- Create: `crates/pdm-app/src/model/{mod.rs, format.rs, url.rs, filter.rs, progress.rs, runtime_controls.rs, speed.rs, selection.rs, headers.rs}`
- Move/Copy: `src-tauri/src/file_icon/*` → `crates/pdm-app/src/file_icon/*`
- Create: `crates/pdm-app/src/icon_cache.rs`

**Interfaces:**
- Consumes: `pdm_core::types::{DownloadItem, DownloadPart, DownloadStatus, ProbeInfo, Settings}`, `pdm_core::headers::parse_header_lines`
- Produces:
  - `pdm_app::i18n::{Lang, Strings, strings(Lang) -> &'static Strings}`
  - `pdm_app::model::format::{format_bytes, format_rate_limit, format_timestamp, format_eta, is_active_status, is_failed, is_segment_item, status_label, failure_text, error_detail}`
  - `pdm_app::model::url::{extract_filename, looks_like_download_url, is_html_trap, compact_url, file_type_of, StatusFilter, TypeFilter}`
  - `pdm_app::model::filter::{apply_filter, filter_counts, FilterCounts}`
  - `pdm_app::model::progress::{overall_percent, part_percent, connection_segments, auto_connection_count, live_connection_count, ConnectionSegment}`
  - `pdm_app::model::runtime_controls::{runtime_control_capabilities, RuntimeControlCapabilities}`
  - `pdm_app::model::speed::{SpeedTracker, SpeedInfo, compute_eta}`
  - `pdm_app::model::selection::SelectionState` (`click`, `shift_click`, `toggle`, `select_all`, `clear`, `remove_ids`, `retain_visible`)
  - `pdm_app::model::headers::{HeaderRow, headers_to_rows, rows_to_headers, import_pasted_headers}`
  - `pdm_app::file_icon::{FileIconService, IconRequest}` with `get_png(&self, req: &IconRequest) -> (String, Arc<[u8]>)`
  - `pdm_app::icon_cache::IconBitmapCache` (in-memory `HashMap<String, cpui::Bitmap>` + pending set + decode helper)

- [ ] **Step 1: Add `crates/pdm-app` to workspace and configure `crates/pdm-app/Cargo.toml` + `build.rs`**

Configure `[[bin]] name = "proxydownloadmanager"`, `path = "src/main.rs"`, `[lib] name = "pdm_app"`, `path = "src/lib.rs"`.
Add `cpui = "0.5.0"`, `cpui-desktop = "0.5.0"`, `cpui-icons = "0.5.0"`, `pdm-core = { path = "../pdm-core" }`, `tokio`, `rfd`, `notify-rust`, `open`, `auto-launch`, `png`, `sha2`, `log`, `dirs`, `url`, `serde`, `serde_json`, plus platform deps (`windows` for Windows icons/shell, `objc2`/`objc2-foundation`/`objc2-app-kit` for macOS, `resvg` for Linux; `[target.'cfg(windows)'.build-dependencies] winresource = "0.1"`).
Run: `mise exec rust@1.97.1 -- cargo fetch` so `cpui 0.5.0` / `cpui-desktop 0.5.0` / `cpui-icons 0.5.0` crate sources are cached locally for exact API inspection in Task 3.

- [ ] **Step 2: Write unit tests for `model/*` (porting all pure logic tests from `src/__tests__/*` + Review Focus #2 & #3)**

Include tests for:
- `format.rs`: `format_bytes`, `format_rate_limit`, `failure_text` (extracting HTTP status code), `error_detail` (not repeating `HTTP 403`), `is_active_status`, `is_segment_item`.
- `url.rs`: `extract_filename` (path, query `filename=`, regex fallback), `is_html_trap`, `file_type_of`, `compact_url`.
- `filter.rs`: status filters (`All`/`Downloading`/`Completed`/`Incomplete`), type filters, case-insensitive query matching name or URL, `filter_counts`.
- `progress.rs`: `overall_percent` (floor-based, 99% at 99.9%, 100% when `Completed`, 0 when `total_size == 0`), `connection_segments` (real parts, equal fallback slices, 0-length part guard, single-part degrade, completed forces 100%).
- `runtime_controls.rs`: paused/queued/downloading/HLS/non-resumable/completed/failed capability matrix.
- `speed.rs`: 12-sample rolling window EMA, decay on stall, `format_eta`, `compute_eta`.
- `selection.rs`: single click, Ctrl toggle, Shift range across filtered subset (not selecting hidden rows), `remove_ids` clearing stale anchor without panic, `select_all` / indeterminate state.
- `headers.rs`: `headers_to_rows`, `rows_to_headers` skipping blank rows, `import_pasted_headers` replacing case-insensitively.

- [ ] **Step 3: Implement `i18n/*`, `model/*`, `file_icon/*`, and `icon_cache.rs`**

Port every string from `src/i18n/en.ts` and `src/i18n/zh.ts` into strongly-typed `Strings` structs (`tech_stack = "Rust + CPUI"`).
Move `file_icon/` from `src-tauri/src/file_icon/` and add `get_png(&self, req: &IconRequest) -> (String, Arc<[u8]>)` (avoiding base64 round-trip) while keeping existing `file_icon` unit tests intact.

- [ ] **Step 4: Run `pdm-app` library tests**

Run: `mise exec rust@1.97.1 -- cargo test -p pdm-app --lib`
Expected: ALL `model/*` and `file_icon/*` unit tests PASS.

---

### Task 3: Desktop Shell, Async Bridge & Multi-Window App Skeleton

**Files:**
- Create: `crates/pdm-app/src/desktop.rs`
- Create: `crates/pdm-app/src/bridge.rs`
- Create: `crates/pdm-app/src/app.rs`
- Create: `crates/pdm-app/src/main.rs`

**Interfaces:**
- Consumes: `pdm_core::*`, `pdm_app::i18n::*`, `pdm_app::model::*`, `pdm_app::icon_cache::*`, `cpui 0.5.0`, `cpui_desktop 0.5.0`
- Produces:
  - `desktop::{DesktopServices, sync_autostart, resolve_extensions_dir, sync_extension_dirs, open_file, reveal_in_folder, open_url, send_notification, pick_folder_async, hide_from_dock, activate_app}`
  - `bridge::{UiMsg, UiSender}` where `UiSender::send(&self, msg: UiMsg)` enqueues and calls `cpui::Waker::wake()`
  - `app::{PdmApp, ActiveDialog, NewDownloadState, DetailsWindowState}` implementing `cpui::App` (`update` + `ui` dispatching `Window::MAIN`, `Window::named("new-download")`, `Window::named("download-details")`)

- [ ] **Step 1: Inspect cached `cpui 0.5.0`, `cpui-desktop 0.5.0`, and `cpui-icons 0.5.0` public APIs**

Read `lib.rs` / key module files in `~/.cargo/registry/src/.../{cpui,cpui-desktop,cpui-icons}-0.5.0/src/` so all method names (`App::update`, `AppControl`, `Window::named`, `Tray`, `GlobalShortcuts`, `SingleInstance`, `Bitmap`, `Table`, `Dialog`, `ContextMenu`, `Select`, `Tabs`, `FontSet::cjk_language`) match the real crate verbatim.

- [ ] **Step 2: Write unit tests for `desktop.rs` (including Review Focus #4 + macOS tray icon + extension sync)**

- `sync_copies_on_first_run_and_skips_same_version` (ported from `platform.rs`)
- `macos_tray_icon_rgba_matches_dimensions_and_has_opaque_strokes` (ported from `tray.rs`)
- `resolve_extensions_dir_returns_err_when_missing_in_portable_dir` (temp dir with no `extensions/` returns `Err`, never panics)

- [ ] **Step 3: Implement `desktop.rs`, `bridge.rs`, `app.rs`, and `main.rs`**

Key behaviors:
- `main.rs`: parse `--silent`, acquire `cpui_desktop::SingleInstance` (forwarding args if already running and exiting 0), initialize logger + settings + `gob::init_home_dir` + SQLite `Db` + `ProgressLedger` + `WorkerPool` + `NetworkService` + `DownloadManager` + `FileIconService`, spawn multi-threaded Tokio runtime, start `WsServer` on `127.0.0.1:18999`, spawn event handler + 3s ledger flush loop + crash recovery, hide from Dock on macOS, deploy macOS bundled extensions to `~/Library/Application Support/com.fb0sh.proxydownloadmanager/extensions`, register `Tray` + `GlobalShortcuts`, and start `cpui::run_in_background`.
- `app.rs`: `App::update` drains `UiMsg` (core download events, browser extension WS download requests, probe/proxy-test/update-check/logs/folder-picker/icon-decode results, tray clicks, global shortcut presses, single-instance activations), updates in-memory `downloads` snapshot + `SpeedTracker`, triggers desktop notifications (`notify-rust`) on started/completed/error, and manages window open/focus/hide/resize via `AppControl`.
- Closing `Window::MAIN` hides to tray (`hide_window`) instead of quitting; `Quit` (toolbar or tray menu) flushes ledger + logs and exits cleanly.

- [ ] **Step 4: Verify compilation and tests**

Run: `mise exec rust@1.97.1 -- cargo check --workspace && mise exec rust@1.97.1 -- cargo test -p pdm-app`
Expected: Compiles and all unit tests pass.

---

### Task 4: Theme & Main Window UI (`theme.rs`, `ui/main_window.rs`)

**Files:**
- Create: `crates/pdm-app/src/ui/mod.rs`
- Create: `crates/pdm-app/src/ui/theme.rs`
- Create: `crates/pdm-app/src/ui/main_window.rs`
- Modify: `crates/pdm-app/src/app.rs` (wire `main_window::render`)

**Interfaces:**
- Consumes: `PdmApp`, `Strings`, `model::{filter, format, progress, selection, speed}`, `IconBitmapCache`, `cpui_icons`
- Produces:
  - `ui::theme::*` (palette & spacing matching `src/index.css`: light neutral background/muted/border/destructive/success/warning, 3px live-row accent, 13px base font, tabular numbers)
  - `ui::main_window::render(app: &mut PdmApp, ui: &mut cpui::Ui<'_>)`

- [ ] **Step 1: Implement `ui/theme.rs`**

Configure CPUI theme colors, CJK font language (`zh` vs `en`), and layout constants matching `src/index.css`.

- [ ] **Step 2: Implement `ui/main_window.rs`**

Reproduce exact 3-part layout (`1020×587` default):
1. **Toolbar**: `+ New` (primary), `Resume` (enabled iff any selected is `Paused`), `Pause` (enabled iff any selected is active), `Delete` (destructive, enabled iff selection non-empty), global rate limit (`Gauge` icon + dropdown: `Unlimited`, `256 KB/s`, `1 MB/s`, `5 MB/s`, `10 MB/s` — persists and calls `dm.set_global_rate_limit`), spacer, ghost buttons `Log`, `Settings`, `Browsers`, `About`, `Quit`.
2. **Filter bar**: 4 status buttons (`All N`, `Downloading N`, `Completed N`, `Incomplete N`), spacer, 180px Search input, Type filter dropdown (`All types`, `Archives`, `Video`, `Audio`, `Documents`, `Other`).
3. **Download table**: 7 columns (`[Checkbox]`, `FileName` with 18×18 `cpui::Bitmap` file icon, `Size` / HLS segments, `Status` with inline progress bar + `%` or HTTP error + tooltip, `Speed`, `Remain`, `Proxy`), live-row 3px left bar, header select-all/indeterminate checkbox, click / Shift+click / Ctrl+click multi-select, double-click (open file if completed, else open details window), right-click `ContextMenu` (`Resume`, `Pause`, `Open`, `Open in Folder`, `Redownload`, `Copy URL`, `Details`, separator, `Delete`), empty & no-match centered placeholders.
4. Schedule 1-second repaint (`ui.request_repaint_after(Duration::from_secs(1))`) only while at least one download is active.

- [ ] **Step 3: Verify build and tests**

Run: `mise exec rust@1.97.1 -- cargo check --workspace && mise exec rust@1.97.1 -- cargo test --workspace`
Expected: PASS.

---

### Task 5: All 5 Main-Window Modal Dialogs (`ui/dialogs/*`)

**Files:**
- Create: `crates/pdm-app/src/ui/dialogs/mod.rs`
- Create: `crates/pdm-app/src/ui/dialogs/delete.rs`
- Create: `crates/pdm-app/src/ui/dialogs/settings.rs`
- Create: `crates/pdm-app/src/ui/dialogs/proxy_table.rs`
- Create: `crates/pdm-app/src/ui/dialogs/about.rs`
- Create: `crates/pdm-app/src/ui/dialogs/extension.rs`
- Create: `crates/pdm-app/src/ui/dialogs/log.rs`
- Modify: `crates/pdm-app/src/ui/main_window.rs` (render active dialog)

**Interfaces:**
- Consumes: `PdmApp`, `ActiveDialog`, `UiSender`, `pdm_core::{update, logger, services}`, `desktop::*`
- Produces: `ui::dialogs::render(app: &mut PdmApp, ui: &mut cpui::Ui<'_>)` handling all 5 `ActiveDialog` variants (`Delete`, `Settings`, `About`, `Extension`, `Log`)

- [ ] **Step 1: Implement `delete.rs`, `log.rs`, `extension.rs`, and `about.rs`**

- `delete.rs`: single/multi confirmation copy, `Cancel` / `Delete` (record only) / `Also delete downloaded file` (destructive), clears deleted IDs from selection.
- `log.rs`: loads last 50 lines asynchronously via `pdm_core::logger::read_logs(50)`, shows count + `Refresh` button + scrollable monospace output.
- `extension.rs`: shows intro, `Open Extensions Folder` & `Copy` (with `Copied!` feedback), Chrome/Edge/Firefox steps; when `resolve_extensions_dir` returns `Err` (standalone portable `.exe`), disables open/copy gracefully and shows release download hint + clickable button to open the GitHub Releases page.
- `about.rs`: app title, version, description, `"Rust + CPUI"`, proxy selector + `Check for Updates` button calling `pdm_core::update::check_update` async; displays up-to-date banner, or version diff + recommended asset button (opens `new-download` with asset URL) + other asset buttons + release notes + release page link (`desktop::open_url`).

- [ ] **Step 2: Implement `settings.rs` and `proxy_table.rs`**

- Exact 3 sections (`Download`, `Network`, `App`) inside scrollable modal dialog:
  - Download: download dir + `rfd` Browse, default threads (`Auto`, `4`, `8`, `16`, `32`, `64`) + hint, max retries (`3`, `5`, `10`, `20`, `50`), simultaneous downloads (`Unlimited`, `1`, `2`, `4`, `8`, `16`, `32`) + hint, file conflict policy (`Rename`, `Overwrite`, `Ask`, `Skip`).
  - Network: default proxy dropdown, `ProxyTable` (list with Edit / async Test showing latency ms or error / Remove + collapsible Add/Edit inline form with Name, Protocol `SOCKS5`/`HTTP`/`HTTPS`, Host, Port, Username, Password), global speed limit numeric input (bytes/s), User-Agent input, Skip TLS verification checkbox.
  - App: home dir + `rfd` Browse, Launch at startup checkbox, Silent startup checkbox (disabled unless launch at startup checked), Language select (`English`/`中文`), Global shortcut input + caption.
- `Save` persists via `SettingsService::save`, updates `DownloadManager` (global rate limit, max active downloads, TLS client pool clear if changed), syncs `auto-launch`, updates `GlobalShortcuts`, and updates UI language immediately.

- [ ] **Step 3: Verify build and tests**

Run: `mise exec rust@1.97.1 -- cargo check --workspace && mise exec rust@1.97.1 -- cargo test --workspace`
Expected: PASS.

---

### Task 6: Headers Editor & Independent New Download Window (`ui/headers_editor.rs`, `ui/new_download.rs`)

**Files:**
- Create: `crates/pdm-app/src/ui/headers_editor.rs`
- Create: `crates/pdm-app/src/ui/new_download.rs`
- Modify: `crates/pdm-app/src/app.rs` (wire `Window::named("new-download")` + debounced probe timer + WS incoming request activation)

**Interfaces:**
- Consumes: `pdm_core::headers::parse_header_lines`, `pdm_core::DownloadManager::{probe_url, start_download}`, `model::{headers, url, format}`, `desktop::pick_folder_async`
- Produces:
  - `ui::headers_editor::render(rows: &mut Vec<HeaderRow>, paste_open: &mut bool, paste_buf: &mut String, disabled: bool, s: &Strings, ui: &mut cpui::Ui<'_>) -> bool` (returns `true` if rows changed)
  - `ui::new_download::render(app: &mut PdmApp, ui: &mut cpui::Ui<'_>)`
  - Unit-testable `NewDownloadState::on_probe_result(seq, result)` handling stale-seq drop and one-shot 401/403/410 fallback to `fallback_origin_url`

- [ ] **Step 1: Write unit tests for `NewDownloadState` probe sequencing & signed-URL fallback (Review Focus #1)**

Test:
- `stale_probe_response_is_ignored`: probing seq 1 then seq 2, delivering seq 1 result does not overwrite state.
- `expired_signed_final_url_falls_back_once_on_403`: applying a `PendingDownloadRequest` with distinct `url` and `final_url`, receiving `Err("HTTP 403")` switches URL back to `url` and clears `fallback_origin_url`; a second `HTTP 403` sets `probe_error` instead of looping.
- `manual_filename_edit_is_not_overwritten_by_probe`: editing filename clears `auto_filled`, subsequent probe keeps user's filename.

- [ ] **Step 2: Implement `ui/headers_editor.rs` and `ui/new_download.rs`**

Match `src/NewDownloadWindow.tsx` (`640×560`):
- URL input (550ms debounce via `Instant` + `request_repaint_after`, Enter key probes or submits if already probed for current key)
- Filename input (auto-filled until edited)
- Save path input + `Browse` (`rfd`)
- 2-column grid: Connections (`Auto` / `Auto (N)` + `1, 4, 8, 16, 32, 64`) and Proxy (`Direct` + configured proxies)
- Conditional HLS Stream quality dropdown (variants sorted by descending bandwidth)
- Collapsible `Request headers` section embedding `headers_editor::render` + non-empty header count summary when collapsed
- Probe status card (idle / probing / 2×2 size, content-type, range support, final URL + red `htmlTrapWarning` / probe error + hint)
- Bottom buttons: `Download later` (`start_paused = true`) and `Download` (`start_paused = false`); on success open/focus `download-details` for the returned ID and close `new-download`; on error show inline error message.

- [ ] **Step 3: Verify build and tests**

Run: `mise exec rust@1.97.1 -- cargo check --workspace && mise exec rust@1.97.1 -- cargo test --workspace`
Expected: ALL tests including Review Focus #1 tests PASS.

---

### Task 7: Independent Download Details Window (`ui/details.rs`)

**Files:**
- Create: `crates/pdm-app/src/ui/details.rs`
- Modify: `crates/pdm-app/src/app.rs` (wire `Window::named("download-details")`, dynamic title + height resize `320` ↔ `470`)

**Interfaces:**
- Consumes: `PdmApp`, `DetailsWindowState`, `ui::headers_editor::render`, `model::{format, progress, runtime_controls, speed, url}`, `IconBitmapCache`, `pdm_core::DownloadManager::{set_runtime_connections, switch_download_proxy, set_runtime_rate_limit, refresh_url, pause_download, resume_download, redownload_download, delete_download}`
- Produces: `ui::details::render(app: &mut PdmApp, ui: &mut cpui::Ui<'_>)`

- [ ] **Step 1: Implement `ui/details.rs` matching `src/DownloadDetailsWindow.tsx`**

- Dynamic window title = `item.file_name` (via `AppControl` / `Ui` window title API).
- Top bar: compact URL (protocol stripped, full URL tooltip) + `Copy` button (shows `OK` briefly).
- Tab buttons: `Overview` | `Advanced`; switching tabs resizes window height between `320` and `470` (`width = 560`).
- `Overview` tab:
  - 3×3 metadata grid (`Status`, `Size`, `Left`, `Downloaded`, `Speed`, `Resume`, `Proxy`, `Conn.`, `Speed limit`) + right-side 52×52 file icon (`cpui::Bitmap`)
  - Overall progress bar + right-aligned tabular `%`
  - Segmented connection bar (`Connections · N`): proportional width slices from `model::progress::connection_segments`, each showing inner fill `%` and hover tooltip (`#index`, byte range, `downloaded / slice_size`)
- `Advanced` tab:
  - `HeadersEditor` seeded once per `item.id` so live progress updates never overwrite edits
  - `Save and retry` button (`refresh_url` → `resume_download`) + inline error text
- Bottom bar:
  - When adjustable (not `Completed` and not `Failed`): Proxy select, Connections select (with `Auto (N)` + `1, 4, 8, 16, 32, 64` + current), Speed limit select (`Unlimited`, `256 KB/s`, `1 MB/s`, `5 MB/s`, `10 MB/s` + current) — each enabled/disabled per `runtime_control_capabilities` with busy guard and error feedback
  - Right actions: Completed → `Open` + `Open in Folder`; Failed → `Retry` (redownload and switch window to new ID) + `Close`; Adjustable → `Pause` / `Resume` + `Cancel` (delete record without deleting file, then close window).

- [ ] **Step 2: Verify build and tests**

Run: `mise exec rust@1.97.1 -- cargo check --workspace && mise exec rust@1.97.1 -- cargo test --workspace`
Expected: PASS.

---

### Task 8: Legacy Cleanup, CI/Release Workflows, Documentation, Bug Audit & Final Verification

**Files:**
- Delete: `src/`, `src-tauri/`, `src-present/`, `index.html`, `package.json`, `pnpm-lock.yaml`, `pnpm-workspace.yaml`, `tsconfig.json`, `tsconfig.node.json`, `vite.config.ts`, `vitest.config.ts`, `write-hud.cjs`, `.github/workflows/pages.yml`
- Modify: `.github/workflows/check.yml`
- Modify: `.github/workflows/build.yml`
- Modify: `AGENTS.md`, `README.md`, `CHANGELOG.md`

**Interfaces:**
- Consumes: completed `crates/pdm-core`, `crates/pdm-app`, `tools/pdm-coretest`
- Produces: clean pure-Rust repository with passing CI workflows, updated docs/changelog, and full verification + bug audit summary

- [ ] **Step 1: Remove all legacy Tauri, React, Vite, Node, and `src-present/` files**

Ensure `browsers-extension/` and `tools/pdm-coretest/` remain intact.

- [ ] **Step 2: Update `.github/workflows/check.yml` and `.github/workflows/build.yml`**

- `check.yml`: pure Rust (`dtolnay/rust-toolchain@stable` with `rustfmt`, lightweight Linux desktop deps for CPUI/tray/rfd without WebKitGTK/GTK3/Node), runs `cargo fmt --all -- --check`, `cargo check --workspace --locked`, `cargo test --workspace --locked`, and `cargo check --manifest-path tools/pdm-coretest/Cargo.toml --tests`.
- `build.yml`: keeps `create-release` (changelog extraction + `proxydm-extension-{chrome,edge,firefox}-{ver}.zip`) and incremental platform uploads, replacing `pnpm tauri build` with `cargo build --release -p pdm-app`:
  - `macos` (aarch64) & `macos-x64`: assemble `ProxyDownloadManager.app` (`Info.plist` with `CFBundleIdentifier = com.fb0sh.proxydownloadmanager`, `icon.icns`, `Contents/MacOS/proxydownloadmanager`, `Contents/Resources/extensions/`) and zip as `proxydownloadmanager-<ver>-macos-<arch>.app.zip`.
  - `windows`: upload `proxydownloadmanager-<ver>-windows-x64.exe`.
  - `linux`: archive `proxydownloadmanager` + `extensions/` as `proxydownloadmanager-<ver>-linux-x64.tar.gz`.

- [ ] **Step 3: Update `AGENTS.md`, `README.md`, and `CHANGELOG.md`**

- `AGENTS.md`: update Section 3 verification commands (pure Cargo) and Section 7 version sync table (`Cargo.toml`, `Cargo.lock`, `browsers-extension/{chrome,edge,firefox}/manifest.json`).
- `CHANGELOG.md`: add entry under `## [Unreleased]` describing the full migration from Tauri + React to pure Rust + CPUI (`0.5.0`) and portable executable releases, plus any bugs fixed along the way.
- `README.md`: update architecture/build instructions from Tauri/pnpm to Cargo/CPUI.

- [ ] **Step 4: Run full verification suite & live launch smoke test**

```bash
mise exec rust@1.97.1 -- cargo fmt --all -- --check
mise exec rust@1.97.1 -- cargo check --workspace --locked
mise exec rust@1.97.1 -- cargo test --workspace --locked
mise exec rust@1.97.1 -- cargo check --manifest-path tools/pdm-coretest/Cargo.toml --tests
```
Expected: All commands exit 0 with zero errors. Report complete verification output, bug audit findings, and ask user for commit confirmation per `AGENTS.md` Rule #6.
