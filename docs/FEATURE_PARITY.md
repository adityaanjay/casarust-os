# CasaRust OS — Feature Parity Tracker

Legend: ✅ implemented + tested · 🟡 partial (documented gap) · ❌ not implemented
"Source" cites the reference CasaOS code that defines the behavior.

## 1. Dashboard
| Feature | Status | Source | Notes |
|---|---|---|---|
| Hardware info | ✅ | `CasaOS/route/v1.go` sys/hardware | sysinfo-backed |
| Utilization (CPU/mem/disk/net/temp/uptime) | ✅ | sys/utilization | one-shot refresh, no polling daemon |
| Listening ports + port check | ✅ | v1/port | `/proc/net/tcp*` + fd scan |
| Periodic websocket hardware push (5 s) | 🟡 | `main.go:99-104` | replaced by on-demand polling + SSE events; no websocket push |

## 2. Application Store
| Feature | Status | Notes |
|---|---|---|
| Catalog list/search/category/pagination | ✅ | CasaOS-compatible JSON schema (`model/app.go` ServerAppList) |
| Catalog sync | ✅ | remote URL (curl fetch) or bundled seed catalog |
| App detail | ✅ | |
| Categories | ✅ | |

## 3. Application Management
| Feature | Status | Notes |
|---|---|---|
| Install from store / custom image | ✅ | pulls image, creates container, writes `docker-compose.yml` |
| App lifecycle start/stop/restart/uninstall | ✅ | |
| App logs | ✅ | multiplexed stream decoder |
| Compose project files | ✅ | generated on install; backed up |
| Container status in app detail | ✅ | live from Docker API |
| Upgradable-app detection (digest compare) | ❌ | digest comparison not implemented |
| Health checks / healthcheck endpoints | ❌ | |
| CasaOS `convert` (legacy app → compose) | ❌ | legacy format only |

## 4. Docker Management
| Feature | Status | Notes |
|---|---|---|
| Version / system info | ✅ | hand-rolled Engine API client over unix socket |
| Container list | ✅ | |
| Start/stop/restart/remove | ✅ | admin-only, audit-logged |
| Container logs | ✅ | |
| Image list / pull | ✅ | |
| Image remove | ✅ (untested against live daemon) | no Docker daemon in build sandbox |
| Network/volume management | ❌ | |
| Stats streaming | ❌ | |

## 5. File Manager
| Feature | Status | Notes |
|---|---|---|
| List (hidden toggle), mkdir, rename, delete | ✅ | |
| Read/write/create, download, upload | ✅ | streaming download; dir → tar.gz |
| Copy/move tasks with progress | ✅ | bounded task map, status endpoint |
| Size/count scan, filename search | ✅ | bounded traversal |
| Shares registry | ✅ | DB-backed records only; **no Samba daemon integration** |
| Symlink escape + traversal protection | ✅ | tested |
| Websocket file browser (v1/file/ws) | 🟡 | replaced by REST + polling |

## 6. Storage Manager
| Feature | Status | Notes |
|---|---|---|
| Disk detection (mount, fs, size, removable) | ✅ | sysinfo Disks |
| Network interfaces | ✅ | getifaddrs + /proc |
| Mount/format/merge (LocalStorage parity) | ❌ | destructive disk ops intentionally out of scope |

## 7. Users & Authentication
| Feature | Status | Notes |
|---|---|---|
| First-run registration → admin | ✅ | |
| Login/logout/refresh-style sessions | ✅ | opaque tokens instead of RSA JWT |
| Profile update, password change | ✅ | |
| Per-user custom settings (key/value) | ✅ | |
| User CRUD (admin), RBAC | ✅ | |
| Avatar upload | ❌ | |

## 8. Notifications
| Feature | Status | Notes |
|---|---|---|
| Create/list/read/delete | ✅ | |
| Event stream | ✅ | SSE over in-process bus (replaces MessageBus) |

## 9. Backup & Restore
| Feature | Status | Notes |
|---|---|---|
| Create/list/download/delete backup | ✅ | tar.gz: DB + catalog + compose files |
| Restore | ✅ | file restore into db/data dirs |
| Scheduled backups | ❌ | |
| Cloud/recover storage (Zerotier/cloud drives) | ❌ | external-service proxies, out of scope |

## 10. Remote Access Integrations
| Feature | Status | Notes |
|---|---|---|
| Zerotier proxy, Samba mgmt, DDNS, cloud drivers | ❌ | require external daemons; tracked as future work |

## 11. System Settings / Updates / Gateway
| Feature | Status | Notes |
|---|---|---|
| Settings KV API | ✅ | |
| Version endpoint | ✅ | no update download (update_api unused) |
| Self-update | ❌ | package-manager-based update recommended |
| Gateway route registry / reverse proxy | ❌ (by design) | single process serves everything; no gateway needed |
| Web SSH terminal | 🟡 | allowlisted terminal instead, see SECURITY.md |

## 12. Frontend
| Feature | Status | Notes |
|---|---|---|
| Login/first-run | ✅ | |
| Dashboard, apps, store, files, docker, terminal, settings | ✅ | vanilla JS SPA, embedded |
| Upload UI, drag-drop | ❌ | API exists; UI button pending |
| Dark mode / i18n | ❌ | |
