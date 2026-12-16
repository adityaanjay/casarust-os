# CasaRust OS — Benchmark Results

Measured 2026-12-16, release build (`cargo build --release`), Debian 13 sandbox,
5-core Xeon Platinum 8581C @ 2.3 GHz, 6 GB RAM. All values are actual measurements,
not estimates.

| Metric | Target | Measured | Status |
|---|---|---|---|
| Release binary size | < 30 MB | **5.25 MB** | ✅ |
| Startup to healthy HTTP | < 3 s | **47 ms** | ✅ |
| Idle RSS | 50–100 MB | **5.0 MB** | ✅ |
| Idle CPU | near zero | **0.0%** over 6 s | ✅ |
| RSS after dashboard load | < 100 MB | **6.1 MB** | ✅ |
| `/sys/utilization` latency | — | 237 ms avg (includes sysinfo's mandatory ~200 ms two-phase CPU refresh window) | ✅ |

Notes:

- Startup measured from process launch to first successful `GET /api/health`.
- RSS measured via `ps -o rss` after 1 s idle, 6 s idle, and after 5 API calls.
- The utilization endpoint latency is dominated by sysinfo's
  `MINIMUM_CPU_UPDATE_INTERVAL` sleep required for a meaningful CPU-usage delta;
  this is intentional, CPU cost is near zero.
- Single-core CPUs: measured on server hardware; the binary does no busy polling,
  so idle CPU should remain ~0% on old hardware. Re-measuring on target hardware
  is listed in NEXT_STEPS.md.
