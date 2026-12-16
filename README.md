# CasaRust OS

A lightweight, secure reimplementation of [CasaOS](https://github.com/IceWhaleTech/CasaOS)
in Rust — one static binary, no runtime dependencies, built for old Linux hardware.

## Features

- **Dashboard** — CPU / memory / disk / network / temperature, hardware info
- **App Store** — CasaOS-compatible catalog (local seed + remote sync), one-click install
- **App management** — install/start/stop/logs/uninstall via the Docker Engine API
- **Docker management** — containers, images, logs, lifecycle actions
- **File manager** — browse/upload/download/copy/move/search with path-traversal and
  symlink-escape protection
- **Users & auth** — Argon2id, sessions, CSRF protection, rate limiting, RBAC, audit log
- **Terminal** — allowlisted commands only (no unrestricted shell)
- **Notifications** — REST + SSE event stream
- **Backup & restore** — tar.gz of database, settings and app definitions
- **Frontend** — embedded vanilla HTML/CSS/JS, no build step

## Quick start

```bash
cargo build --release
./target/release/casarust --port 8089
# open http://localhost:8089 and create the first admin account
```

Docker management activates automatically when `/var/run/docker.sock` exists.

## Configuration

`/etc/casarust/casarust.conf` (TOML) — see `crates/casarust/config/casarust.conf.sample`.
Paths fall back to `./casarust-*` when the system directories are not writable.

## Layout

- `crates/casarust/src/` — server modules (see docs/ARCHITECTURE.md)
- `frontend/` — embedded SPA
- `docs/` — research, architecture, security, benchmarks, feature parity, status
- `scripts/install.sh`, `packaging/` — systemd unit + Debian packaging

## Verification

```bash
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
cargo build --release
```

Measured performance and honest limitations: `docs/BENCHMARKS.md`,
`docs/FEATURE_PARITY.md`, `docs/SECURITY.md`.

## License

Apache-2.0. CasaRust is an independent reimplementation; it is not affiliated with
IceWhale Tech.
