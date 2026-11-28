# MoniPI

Lightweight monitor for a Raspberry Pi home server: system and per-service statistics (CPU, memory, disk and
network I/O, states), stored with a long history in SQLite, shown on a web page with live charts. Written in
Rust, it uses about 6 MB of RAM. On my Pi it watches Plex, qBittorrent behind a VPN, and two of my own
projects, [JukePI](https://github.com/abreheret/JukePI) and [PhotoPI](https://github.com/abreheret/PhotoPI) (see [Related projects](#related-projects)).

[Version française](README.fr.md)

**Status**: in daily use on my Pi: the collector, the web page, starting and stopping services from it, and
application metrics (Plex sessions, torrent speeds, the VPN tunnel, the age of the last backup).

## The web page

`http://<pi>:8090/`, open to the local network. Reading needs no login; starting or stopping a service does (see
below). It answers the questions in the order one asks them:

1. **Is everything fine?** A banner at the top: "Tout va bien", or each problem (a service down, a disk gone, a
   dead tunnel, heat, under-voltage, an old backup) with a link to the page that explains it.
2. **What happens now?** Plex sessions (what, who, on which player, transcoded or not), torrent speeds, the VPN's
   exit, the last backup, the fan.
3. **Who uses what?** CPU and memory split by service, as a bar and as figures.
4. **What happened?** Charts over any period, and the events.

![Overview: banner, tiles, what happens now, who uses what, services by group, disks, events](docs/screenshots/overview.png)

<table>
<tr>
<td><img src="docs/screenshots/system.png" alt="System page: CPU stacked per service, then the total, per core, load"></td>
<td><img src="docs/screenshots/service-qbittorrent.png" alt="One service: up or not, CPU, memory, disk, what the program says, with its events as markers"></td>
</tr>
<tr>
<td><img src="docs/screenshots/disks.png" alt="Disks page: reads and writes stacked per service, then each disk"></td>
<td><img src="docs/screenshots/services.png" alt="Services page: average CPU and memory per service, table grouped by theme"></td>
</tr>
<tr>
<td><img src="docs/screenshots/network.png" alt="Network page: throughput and volume of the network card, the torrents and the VPN tunnel"></td>
<td><img src="docs/screenshots/events.png" alt="Events page: grouped by day, with a search and a type filter"></td>
</tr>
<tr>
<td><img src="docs/screenshots/overview-light.png" alt="Overview in the light theme"></td>
<td align="center"><img src="docs/screenshots/mobile.png" width="260" alt="Overview on a phone"></td>
</tr>
</table>

*Screenshots taken after five hours of history, period "Tout" (all of it).*

How it reads:

- **One color per service, everywhere.** Blue is the Pi itself (its CPU, memory, temperature...). The first 7
  services of the configuration have a hue each, the same on the cards, in the charts and in the shares; the
  others, and what belongs to no service, are gray (the tooltip details them).
- **Charts that work together.** Hovering one chart draws the same instant on all the others of the page. Dragging
  across a chart zooms the whole page on that span (Escape or the ✕ goes back). Restarts, recreated containers,
  boots and actions show as thin vertical lines; their text appears under the pointer.
- **The period** (1 h to all the history) applies to every chart of the page; `?range=<seconds>` in the address
  sets it. Up to 6 hours, charts show the 10 s samples and follow each new one; longer periods read the
  one-minute, hourly or daily points.
- Every chart has a **"Tableau"** switch that shows its values as a table. Services are **grouped** by theme
  (`group` in the configuration). Events are grouped by day, with a search. The **theme** follows the system or
  is chosen in the header (auto, light, dark; `?theme=` in the address). It works on a phone.

Charts use [Apache ECharts](https://echarts.apache.org), bundled in the binary (`web/vendor`). The JSON API behind
the page: `/api/meta`, `/api/now`, `/api/series?keys=a,b&from=&to=&points=` (or `&step=`),
`/api/events?from=&to=&subjects=&limit=`, and `/api/live` (server-sent events, one per sample).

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
the `monipi` user start, stop and restart only the listed units (example to copy into `/etc/polkit-1/rules.d/`: [`deploy/50-monipi.rules`](deploy/50-monipi.rules)). Enabling or disabling a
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
requests on the socket. Its secrets (the password hash, and the Plex token when Plex sessions are read) come
from `/etc/monipi/secrets.env`, readable by root only and passed by systemd; this repository holds none.

## Related projects

Two of the services in the screenshots and in `config.example.toml` are my own projects, public too:

- [JukePI](https://github.com/abreheret/JukePI): self-hosted music server, with an Android remote that drives a Denon HEOS
  amplifier or plays offline on the phone. Watched here as `jukepi` (its unit and the response time of its API)
  and `import-albums` (its import of the albums downloaded by qBittorrent).
- [PhotoPI](https://github.com/abreheret/PhotoPI): photo and video backup server compatible with the Immich mobile app, with
  [its Android app](https://github.com/abreheret/immich) (a fork of Immich's). Watched here as `photopi` (its unit and the
  response time of its API).

## License

MIT
