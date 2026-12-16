# CasaRust OS — Security Model

## Authentication
- Passwords hashed with **Argon2id** (argon2 crate defaults: m=19456 KiB, t=2, p=1).
- Login compares against a dummy hash for unknown users to reduce username
  enumeration timing signals.
- Sessions: 256-bit random tokens, delivered as `Authorization: Bearer` or an
  HttpOnly, SameSite=Strict cookie. Only SHA-256 hashes of tokens are stored in
  SQLite. 24 h expiry (configurable); expired sessions are purged on login.
- Password change invalidates all sessions of that user.

## Authorization
- Roles: `admin`, `user`. First registered account becomes admin.
- Admin-only: user management, terminal, docker container actions, backup
  create/restore, appstore sync, `sys/stop`.
- Enforced via handler-level extractors (`require_user` / `require_admin`).

## CSRF
- Cookie-authenticated unsafe methods (POST/PUT/DELETE/PATCH) require a matching
  `X-CSRF-Token` header (per-session token); requests fail with 403 otherwise.
- Bearer-token requests are exempt (no ambient credentials).

## Rate limiting
- Login/register/status endpoints are rate limited per client IP
  (default 30/min, configurable) via an in-memory sliding window.

## File manager
- All paths are canonicalized (including existing ancestors); canonical results
  must stay inside configured `file_roots` — blocks `..` traversal and symlink
  escapes.
- Symlinked targets are re-verified after create/move/copy (`verify_within`).
- Write-protected prefixes (default `/etc`, `/boot`, `/usr`, `/bin`, `/sbin`,
  `/lib*`, `/proc`, `/sys`, `/dev`) reject all write operations.
- Null bytes, embedded `/` in upload filenames rejected; uploads land only in the
  resolved target directory.

## Terminal
- No unrestricted shell and no PTY. Only commands whose basename is in
  `security.allowed_commands` run, argv-parsed with `shlex` (no shell
  interpreter), environment scrubbed, cwd pinned to the data directory, stdin
  closed. Admin-only. Every invocation is audit-logged.
- This deliberately replaces CasaOS's full web-SSH terminal.

## Docker
- Talks to the Docker Engine API over the local unix socket only.
- Containers created with `Privileged: false`; no `--privileged` escape hatch.
- Container lifecycle actions are admin-only and audit-logged.

## Audit logging
- `audit_log` table records login failures, logins, terminal commands, docker
  actions, app install/uninstall, backup create/restore with user and IP.

## Known limitations (honest)
- The file manager can **read** any path under the configured roots (default
  `/`) when running as root, mirroring CasaOS behavior. Restrict `file_roots`
  in the config for tighter setups.
- No HTTPS/TLS termination built in; deploy behind a reverse proxy.
- No session-bound account lockout (rate limiting only).
- Backup archives are not encrypted.
