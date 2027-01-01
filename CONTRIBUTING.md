# Contributing to ProxyDownloadManager

Thanks for your interest! ProxyDownloadManager is a lean pure-Rust desktop project, so every focused contribution counts.

## Table of Contents

- [Code of Conduct](#code-of-conduct)
- [Getting Started](#getting-started)
- [Development Workflow](#development-workflow)
- [Project Architecture](#project-architecture)
- [Coding Guidelines](#coding-guidelines)
- [Pull Request Process](#pull-request-process)
- [Browser Extension](#browser-extension)

## Code of Conduct

Be respectful, constructive, and assume good faith.

## Getting Started

1. Fork the repository and clone your fork:
   ```bash
   git clone https://github.com/<your-username>/ProxyDownloadManager.git
   cd ProxyDownloadManager
   ```
2. Install prerequisites:
   - [Rust](https://www.rust-lang.org/tools/install) (1.89+ stable)
   - On Linux, desktop development libraries:
     ```bash
     sudo apt-get install -y pkg-config libdbus-1-dev libfontconfig1-dev \
       libxkbcommon-dev libwayland-dev libx11-dev libxcursor-dev libxi-dev libxrandr-dev
     ```
3. Run the app:
   ```bash
   cargo run -p pdm-app
   ```

## Development Workflow

```bash
# Run the desktop application in debug mode
cargo run -p pdm-app

# Format check
cargo fmt --all -- --check

# Type-check & test the entire workspace
cargo check --workspace --locked
cargo test --workspace --locked

# Verify the standalone engine stress-test crate
cargo check --manifest-path tools/pdm-coretest/Cargo.toml --tests

# Build a release portable executable
cargo build --release -p pdm-app
```

### Debugging

- Persistent logs are written to `~/.ProxyDM/logs/proxydm.log` via the `log` crate and can also be viewed inside the app via the **Log** toolbar button.
- The local WebSocket server listens on `ws://127.0.0.1:18999` for browser extension communication.

## Project Architecture

See [`docs/architecture.md`](./docs/architecture.md) and [`CONTEXT.md`](./CONTEXT.md) for the full architecture and domain vocabulary.

### Data Flow

```
Browser Extension                  Desktop App (pdm-app + pdm-core)
┌──────────────────────┐          ┌──────────────────────────────────┐
│ Intercept download / │ WS 18999 │ ws/server.rs → EventBus          │
│ media sniffer click  │ ───────► │ → AppBridge → NewDownload window │
└──────────────────────┘          └──────────────────────────────────┘
                                                  │
                                                  ▼
                                  ┌──────────────────────────────────┐
                                  │ DownloadManager::execute_download│
                                  │ → probe URL → ProgressLedger     │
                                  └──────────────────────────────────┘
                                                  │
                                                  ▼
                                  ┌──────────────────────────────────┐
                                  │ WorkerPool (worker.rs)           │
                                  │ ├─ engine/concurrent.rs          │
                                  │ ├─ engine/single.rs              │
                                  │ └─ engine/hls.rs                 │
                                  └──────────────────────────────────┘
```

### Workspace Layout

| Path | Responsibility |
|------|----------------|
| `crates/pdm-core/` | Zero-GUI core engine: `engine/`, `worker.rs`, `network/`, `state/` (`ledger.rs`, `db.rs`, `gob.rs`), `probe.rs`, `ws/`, `update.rs`, `download_manager.rs` |
| `crates/pdm-app/` | Native CPUI 0.5 desktop UI (`ui/`, `model/`, `i18n/`, `file_icon/`, `bridge.rs`, `desktop.rs`, `self_update.rs`) |
| `tools/pdm-coretest/` | Core engine stress tests and benchmarks |
| `browsers-extension/` | Browser extension sources (`shared/`, `chrome/`, `edge/`, `firefox/`) |
| `docs/site/` | Zero-build static HTML/CSS/JS GitHub Pages showcase site |

## Coding Guidelines

### General

- **Simple over clever** — prefer straightforward code and surgical changes.
- **Respect crate boundaries** — `crates/pdm-core` must stay 100% GUI-free so it compiles and tests headlessly.
- **Match domain terminology** — follow [`CONTEXT.md`](./CONTEXT.md) (e.g., `ProgressLedger`, `Part`, `Transfer`).

### Rust

- Keep business logic pure and unit-testable (`crates/pdm-core` and `crates/pdm-app/src/model/`).
- Return typed `PdmError` across core boundaries.
- Use `log::info!` / `log::warn!` / `log::error!` for runtime diagnostics; never log unredacted `Cookie` or `Authorization` headers.
- Run `cargo fmt --all -- --check` before opening a PR.

### Commit Messages

Use [Conventional Commits](https://www.conventionalcommits.org/):

```
feat: add download rate limiter
fix: handle connection timeout on slow proxies
docs: update browser extension installation guide
refactor: extract chunk computation into engine/chunk.rs
i18n: add Japanese translation
```

## Pull Request Process

1. **Open an issue first** for features or significant changes to discuss the design.
2. Create a focused branch from `main` (e.g., `feat/rate-limiter`, `fix/proxy-timeout`, `docs/pages-site`).
3. Verify all checks pass locally:
   ```bash
   cargo fmt --all -- --check
   cargo check --workspace --locked
   cargo test --workspace --locked
   cargo check --manifest-path tools/pdm-coretest/Cargo.toml --tests
   ```
4. Update `README.md` and `CHANGELOG.md` (under `## [Unreleased]`) for user-facing changes.
5. Open a PR with a Conventional Commits title, clear summary, and screenshots for UI changes.

## Browser Extension

The companion extensions live in `browsers-extension/`:

```
browsers-extension/
├── shared/          # Shared source modules + build.sh
├── chrome/          # Manifest V3
├── edge/            # Manifest V3 (Edge store)
├── firefox/         # Manifest V2
└── store/           # Store listing copy & submission checklist
```

### How it works

1. The extension connects to ProxyDownloadManager over `ws://127.0.0.1:18999`.
2. When a download is intercepted or a sniffed media item is clicked, the extension sends a structured `DownloadRequest` (URL, filename, and captured request headers) and waits for an ACK before canceling the browser's own download.
3. `crates/pdm-app/build.rs` embeds `chrome/`, `edge/`, and `firefox/` into the desktop binary at compile time so single-file portable builds always deploy matching extensions automatically.
