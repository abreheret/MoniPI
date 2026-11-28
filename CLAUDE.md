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

After a change of `deploy/monipi.service` or the Pi's `config.toml`, copy them into PiConfig too
(`pi/etc/systemd/system/monipi.service`, `pi/etc/monipi/config.toml`).

## Roadmap

1. Collector + SQLite + systemd unit (done).
2. Web page, read only, open on the LAN, port 8090: axum on one thread, ECharts bundled in the binary, the last
   6 h of 10 s samples kept in memory for live charts.
3. Start/stop/restart from the page, behind a login; the polkit rule (PiConfig) allows only a fixed list of units.
4. Application metrics: Plex sessions (https://192.168.1.49:32400, no token needed on the LAN), qBittorrent API
   (no login from the Pi), VPN state, JukePI/PhotoPI health, backups, fan, USB disconnects.
5. PiConfig integration: backup of the database and the binary, installer, docs.
