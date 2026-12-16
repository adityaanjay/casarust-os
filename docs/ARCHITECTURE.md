# CasaRust OS — Architecture

## Goals

Single Rust binary ("modular monolith") replacing the CasaOS microservice cluster,
optimized for old Linux hardware (1 GB RAM target, single/dual-core CPU).

## Layout

```
crates/casarust/            single binary crate, feature modules
  src/main.rs               startup, config, db, router, graceful shutdown
  src/config.rs             TOML configuration
  src/db.rs                 SQLite (sqlx), embedded migrations
  src/error.rs              unified API error type
  src/auth.rs               Argon2id, sessions, CSRF, rate limiting, RBAC, audit log
  src/users.rs              user management + per-user settings
  src/sysmon.rs             hardware info, utilization, version, ports, networks
  src/files.rs              file manager (list/mkdir/rename/delete/read/write/upload/
                            download/copy/move), path containment, symlink checks
  src/docker/               minimal Docker Engine API client over unix socket
  src/apps.rs               app store + compose-based app lifecycle
  src/notify.rs             notifications + internal event bus
  src/backup.rs             backup/restore (tar.gz of DB + config + user data index)
  src/terminal.rs           allowlisted command execution (no unrestricted shell)
  src/settings.rs           system settings KV
  src/api.rs                route assembly, static UI serving
frontend/                   vanilla HTML/CSS/JS SPA (embedded into binary)
docs/                       research, architecture, status, parity, benchmarks
```

## Key decisions

- **Axum + Tokio**: async, small, widely audited. No tower extras beyond what is needed.
- **SQLite via sqlx** (runtime queries, no macro codegen): same storage choice as CasaOS,
  single-file, zero-ops. Embedded ordered migrations.
- **Auth**: Argon2id password hashing; opaque random 256-bit session tokens stored only
  as SHA-256 hashes in `sessions`; delivered via HttpOnly SameSite=Strict cookie plus
  `Authorization: Bearer` for API clients; CSRF double-submit-style token per session
  required on unsafe methods when cookie auth is used; per-IP rate limiting on auth
  endpoints; role-based authorization (admin/user) via extractor; audit log table.
- **Docker**: hand-rolled minimal HTTP/1.1 client over the Docker unix socket (no bollard
  dependency; keeps binary small). Supports the subset CasaOS uses: version, info,
  containers list/create/start/stop/restart/remove/logs, images list/pull/remove.
  Falls back to clear "docker unavailable" errors when the socket is absent.
- **Event bus**: tokio broadcast channel replaces CasaOS MessageBus (single process).
- **Terminal**: no unrestricted shell. Only commands whose basename is in the configured
  allowlist run, via `shlex`-parsed argv, no shell interpreter, output captured.
- **Frontend**: static files embedded with `include_dir`, no build step.
- **Config**: TOML (`/etc/casarust/casarust.conf` by default, `--config` flag).

## Performance engineering

- Release profile: `opt-level=2` for deps, `lto = "thin"`, `codegen-units = 1`,
  `strip = true`.
- sysinfo refreshed on demand with bounded refresh scopes (no busy polling); the
  dashboard snapshot endpoint computes one refresh per call.
- Session cache: DB hits only on token lookup; rate limiter is in-memory bounded map.
- SQLite: WAL mode, single writer via pool limit.
- Measured results recorded in `docs/BENCHMARKS.md` — no unverified claims.

## Security posture

See `docs/SECURITY.md`. Highlights: Argon2id, hashed session tokens, CSRF on cookie
auth, rate-limited auth, path traversal + symlink escape protection in the file manager,
allowlisted terminal, audit logging, no destructive disk ops (storage endpoints are
read-only detect + mount status), Docker API never runs privileged containers.
