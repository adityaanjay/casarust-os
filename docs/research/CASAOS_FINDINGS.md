# CasaOS Reverse-Engineering Findings

Sources: cloned IceWhaleTech repositories (CasaOS, CasaOS-Gateway, CasaOS-AppManagement,
CasaOS-UserService, CasaOS-MessageBus, CasaOS-LocalStorage, CasaOS-UI, CasaOS-CLI), analyzed
2026-12. All findings below are verified against actual source files; assumptions and unknowns
are explicitly marked.

## 1. Overall architecture (verified)

CasaOS is a set of Go microservices behind a gateway:

| Service | Role |
|---|---|
| CasaOS | Main service: system, files, samba, zerotier, notify, recover, cloud |
| CasaOS-Gateway | Reverse proxy, route registry (`/port`, `/sys/...`), listens on `0.0.0.0:80` |
| CasaOS-UserService | Users, auth (JWT with RSA keypair), user custom config, events |
| CasaOS-AppManagement | App store, docker compose app lifecycle, container/image mgmt |
| CasaOS-MessageBus | Internal event bus (websocket-based) |
| CasaOS-LocalStorage | Disk/storage management (mount, merge/btrfs) |
| CasaOS-UI | Vue-based frontend served via gateway |

- Main service binds to `127.0.0.1:<random>` and registers its route prefixes
  (`/v1/sys`, `/v1/file`, `/v1/folder`, `/v1/batch`, ... ) with the gateway via the
  route registry API (`CasaOS/main.go:120-160`).
- Configuration: INI-style file (`CasaOS/conf/conf.conf.sample`): `[app]` (paths, DBPath
  `/var/lib/casaos`, ShellPath, UserDataPath), `[server]` (RunMode, ServerApi, Token,
  USBAutoMount), `[common]` (RuntimePath `/var/run/casaos`).
- Database: SQLite via gorm, at `<DBPath>/db`. No SQL migration files found; gorm
  auto-migrates Go structs.

## 2. Authentication (verified)

- `CasaOS-UserService`: `POST /v1/users/register` (creates first admin; later gated),
  `POST /v1/users/login`, `POST /v1/users/refresh`, user CRUD under `/v1/users/current`...
- JWT: RSA keypair generated per install (`service/user.go:117` `jwt.GenerateKeyPair()`),
  `Authorization` header (swagger: `@securityDefinitions.apikey ApiKeyAuth in header name
  Authorization`).
- User model `o_users`: id, username, password, role, email, nickname, avatar,
  description, created_at, updated_at (`CasaOS-UserService/service/model/o_user.go`).
- Original password storage: NOT Argon2id (legacy scheme). CasaRust uses Argon2id per
  the engineering directive (deliberate security improvement, not parity).

## 3. API surface (verified)

### CasaOS v1 (Echo framework, `CasaOS/route/v1.go`)
- `/v1/sys/*`: version/check, version/current, update, hardware, utilization, wsssh,
  ssh-login, logs, stop, proxy, state/:state, entry, config-debug, server-info
- `/v1/port`, `/v1/port/state/:port`
- `/v1/file` GET/POST/PUT (download, create, content), `/file/name`, `/file/upload`,
  `/file/ws`, `/file/peers`
- `/v1/folder` GET (list), POST (mkdir), `/name`, `/size`, `/count`
- `/v1/batch` GET/POST/DELETE (download, copy/move task, delete), `/batch/:id/task`
- `/v1/image` (file image), `/v1/samba/connections|shares`, `/v1/cloud`,
  `/v1/driver`, `/v1/notify/:path`, `/v1/other/search`, `/v1/zt/*` (zerotier proxy),
  `/v1/recover/:type`, `/v1/sys/wsssh` (websocket terminal)
- Periodic task: hardware status pushed over websocket every 5 s (`main.go:99-104`)

### CasaOS-UserService v1 (verified, `route/v1.go`)
- users register/login/refresh/name/image/status
- users/current (GET/PUT), current/password, current/custom/:key, current/image,
  avatar, `DELETE /:id`, `GET /:username`

### CasaOS-AppManagement v2 OpenAPI (verified, `api/app_management/openapi.yaml`)
- `/info`, `/convert`, `/global(/:key)`, `/appstore(/:id)`, `/categories`, `/apps`,
  `/apps/upgradable`, `/apps/:id`, `/apps/:id/stable(/:serviceName)`,
  `/apps/:id/compose`, `/compose(/:id)`, `/compose/:id/status|containers|logs|
  healthcheck`, `/container/:id`, `/image`, `/web/appgrid`, `/web/sync/appstore`

### Gateway v2 (verified): `/port` route registry
### LocalStorage v2 (verified): `/merge`, `/merge/init`, `/mount`

## 4. App store model (verified, `CasaOS-AppManagement/model/app.go`)

- Catalog entries (`ServerAppList`): id, title, description, tagline, tags, icon,
  screenshot_link, category(_id/_font), port_map, image_version, tip, envs, ports,
  volumes, devices, network_model, image, index, min_memory, min_disk, privileged,
  cap_add, cmd, architectures, latest_digests, developer, origin, state.
- Installed app (`MyAppList`): id, name, icon, state, custom_id, index, port, slogan,
  type, image, volumes, latest, host, protocol, created, app_store_id.
- Docker access via official Go docker client (`service/appstore_management.go:559`),
  images matched by digest for upgrade checks. Compose projects stored as YAML on disk.

## 5. Storage (verified)

- LocalStorage manages mounting, format, merge (btrfs). Samba share management in
  main service (`o_shares`, `o_connections` models).

## 6. Frontend (verified)

- CasaOS-UI: Vue 2/3 SPA. CasaRust replaces it with a vanilla JS SPA (per directive).

## 7. Assumptions (not fully verified)

- MessageBus protocol details (websocket envelope format) — not needed for a monolith;
  CasaRust uses an in-process event channel (tokio broadcast) instead. Documented as a
  deliberate architectural divergence.
- Zerotier / cloud-drive / ddns integrations are external-service proxies; CasaRust
  records them as out-of-scope v1 gaps (see FEATURE_PARITY.md).

## 8. Unknowns

- Exact gorm auto-created index definitions (irrelevant to reimplementation).
- Server-side appstore index URL behavior (`api.casaos.io`); CasaRust reads a local
  catalog file and can sync from a configurable URL.
