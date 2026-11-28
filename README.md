# MoniPI

Lightweight monitor for a Raspberry Pi home server: system and per-service statistics (CPU, memory, disk and
network I/O, states), stored with a long history in SQLite. Written in Rust, it uses about 4 MB of RAM.

[Version française](README.fr.md)

**Status**: the collector works (phase 1). The web page with charts (phase 2), starting and stopping services
from that page (phase 3) and application metrics such as Plex sessions or torrent speeds (phase 4) come next.

## What it measures

Every 10 seconds:

| Group | Values |
|---|---|
| System | CPU (total and per core), I/O wait, load, memory, cache, swap, temperature, CPU frequency, under-voltage |
| Network | bytes/s received and sent, per interface |
| Disks | mounted or not, used and free space, read and write bytes/s, busy time |
| Services | up or not, CPU (% of one core), memory (working set), block I/O, and network traffic for containers with their own network (a VPN container: the tunnel's traffic) |
| Events | boots, services starting, stopping or restarted by systemd, containers started or stopped, disks mounted or gone |

A service is a systemd unit plus, optionally, the Docker containers it starts: a `docker compose` unit is only a
launcher, its programs live in the containers' cgroups. The exact metric keys and units are listed at the top of
[`src/collector.rs`](src/collector.rs).

## How it stores data

- Samples are summed up per minute in memory: one point per metric and minute (mean, low, high). Complete
  minutes are written 5 at a time (`write_every_minutes`), in one transaction. A clean stop writes everything; a
  crash loses at most those minutes.
- One-minute points are kept 90 days (`keep_minutes_days`), hourly points forever.
- Points are keyed by (time, metric), so minutes are appended at the end of the table. With the batching, a
  database page is written once full instead of being rewritten every minute: this spares an SD card.
- The database lives on the SD card (`/var/lib/monipi`), on purpose: the monitor must keep working when a USB
  disk drops, to show it.

## What it costs

MoniPI reads `/proc`, `/sys` and the cgroup files, which is cheap. Two sources are not, on a Raspberry Pi 4:

- listing Docker containers costs the daemon about 90 ms of CPU: MoniPI asks only when a container's cgroup
  appears or disappears;
- `systemctl show` costs about 95 ms (38 ms of them in systemd): MoniPI asks once a minute, or at once when a
  unit's cgroup changes.

## Install

On your computer (needs `zig`, `cargo-zigbuild` and the `aarch64-unknown-linux-gnu` target):

```bash
PI=pi@raspberrypi.local ./deploy/deploy.sh
```

This builds the binary, installs `/usr/local/bin/monipi` and the systemd unit, creates the system user `monipi`
(groups `adm` for the journal and `docker` for the container list), and installs `/etc/monipi/config.toml` from
[`config.example.toml`](config.example.toml) if the Pi has none yet. Then edit that file: disks, network
interfaces, services.

Per-service memory needs the kernel's memory cgroup, which Raspberry Pi OS turns off: add
`cgroup_memory=1 cgroup_enable=memory` at the end of the line in `/boot/firmware/cmdline.txt` and reboot.
Without it, MoniPI records everything except the services' memory.

## Commands

```bash
monipi check     # checks the configuration and prints one sample, writes nothing
monipi status    # database size, the last minute of every metric, the last events
monipi run       # what the service runs
```

`--config FILE` (or `MONIPI_CONFIG`) chooses another configuration file.

## Security

MoniPI runs as its own system user, without root, in a systemd sandbox (read-only system, no access to
`/home`). The group `docker` is powerful (it can start containers as root); MoniPI only sends fixed `GET`
requests on the socket. It holds no secret.

## License

MIT
