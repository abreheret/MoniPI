# MoniPI

Lightweight monitor for a Raspberry Pi home server: system and per-service statistics (CPU, memory, disk and
network I/O, states), stored with a long history in SQLite, shown on a web page with live charts. Written in
Rust, it uses about 6 MB of RAM.

[Version française](README.fr.md)

**Status**: the collector (phase 1), the web page (phase 2) and starting or stopping services from it (phase 3)
work. Application metrics such as Plex sessions or torrent speeds (phase 4) come next.

## The web page

![Overview: tiles, alerts, disks, services, events](docs/screenshots/overview.png)

<table>
<tr>
<td><img src="docs/screenshots/system.png" alt="System page: CPU stacked per service, CPU with its min-max band, per core, load, I/O wait"></td>
<td><img src="docs/screenshots/services.png" alt="Services page: average CPU and memory per service, table with time up and a CPU sparkline"></td>
</tr>
<tr>
<td><img src="docs/screenshots/service-qbittorrent.png" alt="One service: up or not, CPU, memory, disk I/O, events"></td>
<td><img src="docs/screenshots/disks.png" alt="Disks page: reads and writes stacked per service, then each disk"></td>
</tr>
<tr>
<td><img src="docs/screenshots/network.png" alt="Network page: throughput and volume per interface and for the VPN tunnel"></td>
<td><img src="docs/screenshots/overview-light.png" alt="Overview in the light theme"></td>
</tr>
</table>

*Screenshots taken after four hours of history, period "Tout" (all of it). The System page opens with the CPU
stacked per service, the Disks page with the reads and writes per service. The light theme follows the system,
or `?theme=light` in the address.*


`http://<pi>:8090/`, open to the local network, read only, no login. Pages:

- **Overview**: CPU, memory, temperature, network and uptime tiles, alerts (a service down, a disk gone,
  under-voltage, heat, a nearly full disk), disks, one card per service, last events. Updated live.
- **System**: CPU (total with its min-max band, per core), load, I/O wait, memory, swap, temperature,
  frequency, under-voltage, and a year of daily CPU and temperature as calendars.
- **Disks**: space (with a projection of when the disk is full), reads and writes, busy time, mounted or not.
- **Network**: throughput per interface and per container network (the VPN tunnel), volume per hour, day or
  week.
- **Services**: average and peak CPU and memory per service on the period, time up, a page per service.
- **Events**: every event of the period, filtered by type.

The period (1 h to all the history) applies to every chart; `?range=<seconds>` in the address sets it. Up to 6 hours, charts show the 10 s samples and
follow each new one; longer periods read the one-minute, hourly or daily points. Every chart has a table of
its values. Light and dark themes follow the system. Charts use [Apache ECharts](https://echarts.apache.org),
bundled in the binary (`web/vendor`).

The JSON API behind it: `/api/meta`, `/api/now`, `/api/series?keys=a,b&from=&to=&points=` (or `&step=`),
`/api/events?from=&to=&subjects=&limit=`, and `/api/live` (server-sent events, one per sample).

## What it measures

Every 10 seconds:

| Group | Values |
|---|---|
| System | CPU (total and per core), I/O wait, load, memory, cache, swap, temperature, CPU frequency, under-voltage |
| Network | bytes/s received and sent, per interface |
| Disks | mounted or not, used and free space, read and write bytes/s, busy time |
| Services | up or not, CPU (% of one core), memory (held: anonymous + kernel, without the file cache), block I/O, and network traffic for containers with their own network (a VPN container: the tunnel's traffic) |
| Applications | Plex sessions and transcodes, and what each one plays (its API); qBittorrent download and upload speeds; the VPN tunnel, its public address and location, its reconnections (the VPN container's log); HTTP checks once a minute (answers or not, response time); age of a file (a backup's marker) |
| Events | boots, services starting, stopping or restarted by systemd, containers started or stopped, disks mounted or gone |

A service is a systemd unit plus, optionally, the Docker containers it starts: a `docker compose` unit is only a
launcher, its programs live in the containers' cgroups. The exact metric keys and units are listed at the top of
[`src/collector.rs`](src/collector.rs).

## Starting and stopping services

Reading the page needs no login. Starting, stopping and restarting a service does, and only for services marked
`control = true` in the configuration. Set the password on the Pi (asked twice, hidden; at least 6 characters):

```bash
sudo monipi --config /etc/monipi/config.toml set-password
```

It writes its argon2 hash to `/etc/monipi/secrets.env` (root only, passed by systemd) and restarts MoniPI.
Without it the page stays read only. Then "Se connecter" appears in the header, and each service page gets its
buttons; stopping and restarting ask for a confirmation, every action is recorded in the events.

Three locks: the session cookie (HttpOnly, SameSite=Strict, 30 days, sessions forgotten at restart; 5 wrong
passwords lock the login for a minute), the `control` list of the configuration, and a polkit rule that lets
the `monipi` user start, stop and restart only the listed units (example in PiConfig). Enabling or disabling a
unit at boot is not possible from the page. The page is plain HTTP: on the local network the password travels
unencrypted, as with most home appliances.

## How it stores data

- The last 6 hours of 10 s samples stay in memory (`live_hours`), for live charts.
- Samples are summed up per minute in memory: one point per metric and minute (mean, low, high). Complete
  minutes are written 5 at a time (`write_every_minutes`), in one transaction. A clean stop writes everything; a
  crash loses at most those minutes.
- One-minute points are kept 90 days (`keep_minutes_days`), hourly and daily points forever.
- Points are keyed by (time, metric), so minutes are appended at the end of the table. With the batching, a
  database page is written once full instead of being rewritten every minute: this spares an SD card.
- The database lives on the SD card (`/var/lib/monipi`), on purpose: the monitor must keep working when a USB
  disk drops, to show it.

## What it costs

Measured on a Raspberry Pi 4 with 12 services: 0.12 % of one core, about 6 MB of RAM, about 20 MB a day
written to the SD card (the Pi writes about 700 MB a day there anyway).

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
monipi run       # what the service runs: measures and serves the web page
```

`--config FILE` (or `MONIPI_CONFIG`) chooses another configuration file.

## Security

MoniPI runs as its own system user, without root, in a systemd sandbox (read-only system, no access to
`/home`). The group `docker` is powerful (it can start containers as root); MoniPI only sends fixed `GET`
requests on the socket. It holds no secret.

## License

MIT
