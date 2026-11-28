# MoniPI

Rust monitor for the Raspberry Pi "piamo" (192.168.1.49, `ssh pi`). Its system configuration (units, polkit
rule, MoniPI's config file) is versioned in the private repo `../PiConfig`; this repo holds only code and must
never hold a secret, since it may become public.

## Layout

- `src/collector.rs`: one sample of everything; the metric keys and units table is at the top.
- `src/sys.rs`, `src/cgroup.rs`: parsers of `/proc`, `/sys` and cgroup v2 files (pure functions, tested on macOS).
- `src/docker.rs`: GET-only Docker client over the Unix socket. `src/systemd.rs`: `systemctl show` parser.
- `src/store.rs`: SQLite. Tables `m1` (one-minute mean/lo/hi, kept `keep_minutes_days`) and `h1` (hourly, kept
  forever), keyed by `(ts, series)` so that minutes append, and written `write_every_minutes` (5) at a time: do
  not change the key order or write every minute (measured: 32 KiB/min of SD writes when writing each minute).
- `src/status.rs`: terminal output of `status` and `check`.
- `src/live.rs`: shared with the web server: last `live_hours` of samples in memory, latest sample, broadcast
  of each sample (server-sent events). `written_until` tells which minutes are only in memory.
- `src/query.rs`: `/api/series` reads: picks the bucket step, then merges d1 -> h1 -> m1 -> memory, each for
  the part of the range it covers, weighted by how many samples a point stands for.
- `src/web.rs`: axum on a single-thread tokio runtime (main thread); the collector runs in its own thread.
- `web/`: the page (plain HTML/CSS/JS, no build step), embedded with `include_str!`; ECharts gzipped in
  `web/vendor`. Colors are the validated palette of the data-viz method (light and dark both chosen); slot 1
  (blue) is the Pi itself, slots 2-8 the first 7 services of the config (same hue everywhere), gray the rest;
  text never takes a series color; status = icon + label. Time charts share a crosshair and zoom by dragging
  (`linkTime`); events are markers (`markLine`). Check `node --check web/app.js` after edits, and look at the
  pages (headless Chrome via the DevTools protocol: Chrome's own --screenshot captures too early).

## Rules

- Keep the collector cheap. Measured on the Pi 4: one Docker container list = ~90 ms of dockerd CPU, one
  `systemctl show` = ~95 ms. Both are cached (see `refresh_containers` and `refresh_units`); do not call them
  every sample.
- The database stays on the SD card and the unit has no `RequiresMountsFor`: the monitor must run without the
  USB disks.
- A disk that is not mounted records only `mounted = 0` (its mount point is an empty folder of the SD card).
- Secrets (web password hash, session key: phase 3) go in `/etc/monipi/secrets.env`, tracked in PiConfig.

## Commits

The owner asked for it: in this repo, every commit Claude makes ends with the trailer
`Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>` (author stays the owner). This overrides the global
"never sign commits" rule, for MoniPI only.

## Build, test, deploy

```bash
cargo test && cargo clippy --all-targets
PI=pi ./deploy/deploy.sh            # interactive sudo on the Pi
ssh pi /usr/local/bin/monipi --config /etc/monipi/config.toml check
ssh pi /usr/local/bin/monipi --config /etc/monipi/config.toml status
```

After a change of `deploy/monipi.service`, `deploy/50-monipi.rules` (public example of the Pi's polkit rule) or
the Pi's `config.toml`, copy them into PiConfig too
(`pi/etc/systemd/system/monipi.service`, `pi/etc/polkit-1/rules.d/50-monipi.rules`,
`pi/etc/monipi/config.toml`).

## Roadmap

1. Collector + SQLite + systemd unit (done). Measured: 0.12 % of one core, ~6 MB RSS, ~20 MB/day of SD writes.
2. Web page, read only, open on the LAN, port 8090 (done).
3. Start/stop/restart from the page, behind a login (done): `src/auth.rs` (argon2 hash from MONIPI_PASSWORD_HASH,
   sessions in memory), `POST /api/action` (X-MoniPI header + cookie + `control = true` + polkit rule).
4. Application metrics (done: `src/apps.rs`: qBittorrent speeds, probes, file age, Plex sessions with MONIPI_PLEX_TOKEN, VPN log via the Docker API every minute; `svc.<vpn>.tunnel` from the container's netns; text facts in `info`): Plex sessions (https://192.168.1.49:32400, no token needed on the LAN), qBittorrent API
   (no login from the Pi), VPN state, JukePI/PhotoPI health, backups, fan, USB disconnects.
5. PiConfig integration: backup of the database and the binary, installer, docs.
