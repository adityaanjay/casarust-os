# Next Steps

1. **Live Docker verification** — run on any host with a Docker daemon:
   ```
   casarust --port 8089
   # then: sync appstore, install an app from the store, check logs
   ```
2. **Scheduled backups** — add a tokio interval task + `backup.schedule` setting.
3. **Upgradable apps** — compare `RepoDigests` from Docker API with stored catalog
   digests (CasaOS: `service/appstore_management.go:559`).
4. **Frontend upload UI** — POST `/api/v1/file/upload` already implemented.
5. **Target-hardware benchmarks** — repeat docs/BENCHMARKS.md on a 1 GB RAM board.
6. **Optional integrations** — Zerotier/Samba/DDNS proxies (need external daemons).
