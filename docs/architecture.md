# Architecture

Current layout of ProxyDownloadManager (Pure Rust Cargo Workspace). Historical design notes live in `docs/archive/legacy-design.md` and `docs/superpowers/` and are not implementation references.

## Workspace & Process

One native Rust desktop binary built from two workspace crates (plus a standalone stress-test crate):

- **`crates/pdm-core`** — Headless download engine with zero GUI dependencies. Owns HTTP probing, proxy routing (`NetworkPool`), download engines (`ConcurrentDownloader`, `SingleDownloader`, `HlsDownloader`), `WorkerPool`, `ProgressLedger`, SQLite persistence, TOML config, local WebSocket server (`ws://127.0.0.1:18999`), and GitHub Releases update checks.
- **`crates/pdm-app`** — Native CPU-rendered desktop UI built on [CPUI 0.5](https://cpui.io/) (`cpui`, `cpui-desktop`, `cpui-icons`) in the Winc Day light aesthetic. Talks to `pdm-core` asynchronously through `AppBridge` (`src/bridge.rs`) and receives strongly typed `CoreEvent` updates via `EventBus` (`event_bus.rs`). Also owns OS desktop integration (`desktop.rs`), native file icons (`file_icon/`), compile-time embedded browser extension extraction (`build.rs` + `desktop.rs`), and in-place atomic self-update (`self_update.rs`).
- **`tools/pdm-coretest`** — Independent benchmark and integration stress-test suite against `pdm-core`.

`EventBus` hands every `CoreEvent` to a pluggable sink: the `AppBridge` channel in the desktop app, or a test recorder in `download_manager/lifecycle_tests.rs`. Those lifecycle tests drive start, pause, resume, queueing, failure, and delete through `DownloadManager` against a local origin and assert on ledger rows and emitted events.

## Download path

1. `DownloadManager::execute_download` probes the URL (reusing a recent probe from the New Download window when fresh, and falling back to `default_proxy` if a direct probe stalls for 3s), applies the filename conflict policy, and inserts a row in SQLite.
2. `WorkerPool` admits the task or queues it (FIFO when `max_concurrent_downloads` is reached). Pause removes that worker's cancel token before the ledger is marked paused, so a late error from the old worker is dropped.
3. `run_download` picks an engine from `EngineConfig`:
   - `is_hls` → `HlsDownloader` (master/media playlist resolution, `#EXT-X-MAP` fMP4 init support, 8-way sliding-window segment downloads to disk, sequential merge, then finalize into `.mp4` / `.ts`)
   - `supports_range` → `ConcurrentDownloader` (dynamic chunk workers with `SpanLease` in-flight tail stealing at 1 MiB minimum split granularity; initial workers and mid-flight added workers share the same loop)
   - otherwise → `SingleDownloader`
4. A ranged transfer that loses `Range` (`RangeLost` or `Incomplete`) invalidates ledger progress first, truncates the `.pdm` temp file, and retries once with `SingleDownloader`. Retry exhaustion does **not** degrade—progress is preserved and the task is marked `Failed` so the user can resume later.
5. A task is `Completed` only after the temp file is flushed, synced, and `finalize_file` renames it (with safe copy-and-rename fallback across filesystems on `EXDEV`). The engine emits `DownloadCompleted` only after that rename succeeds.

Every engine reads response bodies through `engine/transfer.rs`. One `attempt` is one HTTP request: status rules, `Content-Range` verification, shared `MultiLimiter` rate limiting, 30s no-data stall detection, 512 KiB buffered writes, and returning any remaining range on early stop. `fetch` wraps `attempt` with retry budget and backoff. A stop (pause, delete, abort) is observed promptly even while the origin is silent.

## Network & Proxy Isolation

`NetworkPool` caches shared `reqwest::Client` instances per proxy configuration with `TCP_NODELAY` and HTTP/2 adaptive flow control. Direct mode (`proxy_name = ""`) explicitly configures `.no_proxy()` so inherited `HTTP_PROXY` / `ALL_PROXY` environment variables never leak into direct tasks. Browser-captured headers are replayed via a hop-by-hop blocklist while stripping `Authorization` and `Cookie` across cross-origin redirects; sensitive header values are redacted in logs.

## Files & Persistence

- Partial downloads live at `{home}/temp/{id}.pdm`. HLS segments live at `{home}/temp/hls-{id}/`. Two tasks with the same filename never share a temp file. `home` defaults to `~/.ProxyDM` and can be changed in Settings.
- SQLite metadata, `.gob` resume snapshots, and TOML config live under `{home}` (`~/.ProxyDM`).
- Embedded Chrome, Edge, and Firefox extensions are compiled into `pdm-app` via `build.rs` and extracted into the platform app-data directory (`com.fb0sh.proxydownloadmanager/extensions/`) stamped by app version (or loaded from a sibling `extensions/` directory in portable Linux archives).

## Progress

Engines report through a typed channel (`types/event.rs`): started, byte progress with per-part bytes, segment progress, phase changes (`downloading` / `retrying` / `merging`), completion, or typed `PdmError` failure. `ProgressLedger::apply` is the sole mutator of progress state; `DownloadManager::handle_event` updates the ledger before forwarding `CoreEvent` to the UI.

Engines throttle progress events (~500ms / 256 KiB) and skip unchanged snapshots. A phase-only event does not zero downloaded bytes. HLS tasks with unknown total byte size report segment counts in `downloaded` / `total_size`.

## Connections

`connections = 0` is Auto. The ledger stores `0`. Live workers start conservatively and adapt based on measured throughput (capped by the configured maximum, or 64 when uncapped). Explicit manual connection counts are honored verbatim.

## Self-Update

`crates/pdm-core/src/update.rs` queries GitHub Releases metadata; `crates/pdm-app/src/self_update.rs` handles silent background checks (5s after launch and every 24h), status-bar update pill state transitions (direct download or user-selected proxy), binary magic validation, and atomic `.old` backup swap + relaunch across Windows `.exe`, macOS `.app.zip`, and Linux `.tar.gz`.
