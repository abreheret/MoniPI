//! One sample of everything, every `interval_secs`.
//!
//! Metric keys and units (rates are per second, between two samples):
//!
//! | Key | Unit |
//! |---|---|
//! | `sys.cpu`, `sys.cpu0`.. | % busy, of all cores / of that core |
//! | `sys.iowait` | % of the CPU time spent waiting for disks |
//! | `sys.load1` | load average over 1 minute |
//! | `sys.mem`, `sys.cache`, `sys.swap` | bytes: used (total minus available), buff/cache, swap used |
//! | `sys.temp`, `sys.freq` | °C, MHz |
//! | `sys.undervolt` | 1 while the Pi reports under-voltage |
//! | `net.<iface>.rx`, `.tx` | bytes/s received, sent |
//! | `disk.<name>.mounted` | 1 or 0; nothing else is recorded while 0 |
//! | `disk.<name>.used`, `.free` | bytes, as `df` counts them |
//! | `disk.<name>.read`, `.write` | bytes/s |
//! | `disk.<name>.busy` | % of the time with I/O in flight |
//! | `svc.<name>.up` | 1 when the unit is active and all its containers run |
//! | `svc.<name>.cpu` | % of one core (100 = one core fully used) |
//! | `svc.<name>.mem` | bytes held: anonymous + kernel memory, without the file cache |
//! | `svc.<name>.read`, `.write` | bytes/s of block I/O done by the service itself |
//! | `svc.<name>.rx`, `.tx` | bytes/s, only for containers with their own network (VPN tunnel when there is one) |

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::{apps, cgroup, docker, sys, systemd};

pub type Samples = Vec<(String, f64)>;

#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub ts: i64,
    pub kind: String,
    pub subject: String,
    pub detail: String,
}

impl Event {
    pub fn new(ts: i64, kind: &str, subject: &str, detail: impl Into<String>) -> Event {
        Event { ts, kind: kind.into(), subject: subject.into(), detail: detail.into() }
    }
}

pub struct Collector<'a> {
    cfg: &'a Config,
    last: Option<Instant>,
    cpu: Option<sys::Stat>,
    net: HashMap<String, (u64, u64)>,
    disk_io: HashMap<(u32, u32), sys::DiskIo>,
    /// cgroup directory -> (cpu µs, bytes read, bytes written) at the previous sample.
    cg: HashMap<PathBuf, (u64, u64, u64)>,
    /// container id -> (rx, tx) at the previous sample.
    ctr_net: HashMap<String, (u64, u64)>,
    /// State of each unit at the previous sample, by service name (for events).
    units: HashMap<String, systemd::UnitState>,
    /// Last answer of systemd, in the order of the services, when it was asked, and the cgroup signature then.
    unit_states: Vec<systemd::UnitState>,
    unit_states_at: Option<Instant>,
    unit_sig: Vec<u8>,
    mounted: HashMap<String, Option<String>>,
    /// Running containers, as Docker last listed them; `None` when unknown (daemon unreachable).
    containers: Option<Vec<docker::Container>>,
    containers_at: Option<Instant>,
    undervolt: Option<PathBuf>,
    apps: apps::Apps,
    /// Services seen with a container of their own network: their tunnel is reported down when it vanishes.
    netns_services: HashSet<String>,
    docker_failing: bool,
    systemd_failing: bool,
}

/// Bytes per second between two cumulative counters; `None` when the counter went back (reset).
fn rate(prev: u64, cur: u64, dt: f64) -> Option<f64> {
    cur.checked_sub(prev).map(|d| d as f64 / dt)
}

fn flag(b: bool) -> f64 {
    if b {
        1.0
    } else {
        0.0
    }
}

impl<'a> Collector<'a> {
    pub fn new(cfg: &'a Config) -> Collector<'a> {
        Collector {
            cfg,
            last: None,
            cpu: None,
            net: HashMap::new(),
            disk_io: HashMap::new(),
            cg: HashMap::new(),
            ctr_net: HashMap::new(),
            units: HashMap::new(),
            unit_states: Vec::new(),
            unit_states_at: None,
            unit_sig: Vec::new(),
            mounted: HashMap::new(),
            containers: None,
            containers_at: None,
            undervolt: sys::find_hwmon("rpi_volt").map(|p| p.join("in0_lcrit_alarm")),
            apps: apps::Apps::new(),
            netns_services: HashSet::new(),
            docker_failing: false,
            systemd_failing: false,
        }
    }

    /// Takes one sample. The first call only sets the baselines of the rates; events compare with the
    /// previous call, so the first call never reports one.
    pub fn tick(&mut self, ts: i64) -> (Samples, Vec<Event>) {
        let now = Instant::now();
        let dt = self.last.map(|l| now.duration_since(l).as_secs_f64()).filter(|d| *d > 0.0);
        self.last = Some(now);
        let mut out = Samples::with_capacity(128);
        let mut events = Vec::new();
        self.system(&mut out);
        self.network(&mut out, dt);
        self.disks(ts, &mut out, &mut events, dt);
        self.services(ts, &mut out, &mut events, dt);
        self.apps.sample(self.cfg, ts, &mut out, &mut events);
        (out, events)
    }

    fn system(&mut self, out: &mut Samples) {
        if let Ok(text) = std::fs::read_to_string("/proc/stat") {
            let st = sys::parse_stat(&text);
            if let Some(prev) = &self.cpu {
                if let Some((busy, iowait)) = sys::cpu_pct(prev.all, st.all) {
                    out.push(("sys.cpu".into(), busy));
                    out.push(("sys.iowait".into(), iowait));
                }
                for (i, (p, c)) in prev.cores.iter().zip(&st.cores).enumerate() {
                    if let Some((busy, _)) = sys::cpu_pct(*p, *c) {
                        out.push((format!("sys.cpu{i}"), busy));
                    }
                }
            }
            self.cpu = Some(st);
        }
        if let Some(load) = std::fs::read_to_string("/proc/loadavg").ok().and_then(|t| sys::parse_loadavg(&t)) {
            out.push(("sys.load1".into(), load));
        }
        if let Ok(text) = std::fs::read_to_string("/proc/meminfo") {
            let m = sys::parse_meminfo(&text);
            out.push(("sys.mem".into(), m.total.saturating_sub(m.available) as f64));
            out.push(("sys.cache".into(), m.cache as f64));
            out.push(("sys.swap".into(), m.swap_total.saturating_sub(m.swap_free) as f64));
        }
        if let Some(t) = sys::read_u64(Path::new("/sys/class/thermal/thermal_zone0/temp")) {
            out.push(("sys.temp".into(), t as f64 / 1000.0));
        }
        if let Some(f) = sys::read_u64(Path::new("/sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq")) {
            out.push(("sys.freq".into(), f as f64 / 1000.0));
        }
        if let Some(v) = self.undervolt.as_deref().and_then(sys::read_u64) {
            out.push(("sys.undervolt".into(), flag(v != 0)));
        }
    }

    fn network(&mut self, out: &mut Samples, dt: Option<f64>) {
        let Ok(text) = std::fs::read_to_string("/proc/net/dev") else { return };
        let dev = sys::parse_net_dev(&text);
        for iface in &self.cfg.interfaces {
            let Some(&(rx, tx)) = dev.get(iface) else { continue };
            if let (Some(&(prx, ptx)), Some(dt)) = (self.net.get(iface), dt) {
                if let Some(r) = rate(prx, rx, dt) {
                    out.push((format!("net.{iface}.rx"), r));
                }
                if let Some(t) = rate(ptx, tx, dt) {
                    out.push((format!("net.{iface}.tx"), t));
                }
            }
            self.net.insert(iface.clone(), (rx, tx));
        }
    }

    fn disks(&mut self, ts: i64, out: &mut Samples, events: &mut Vec<Event>, dt: Option<f64>) {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo").map(|t| sys::parse_mountinfo(&t)).unwrap_or_default();
        let io = std::fs::read_to_string("/proc/diskstats").map(|t| sys::parse_diskstats(&t)).unwrap_or_default();
        for d in &self.cfg.disks {
            let mount = mounts.get(&d.mount);
            let source = mount.map(|m| m.source.clone());
            if let Some(prev) = self.mounted.get(&d.name) {
                if *prev != source {
                    let detail = match &source {
                        Some(s) => format!("mounted ({s})"),
                        None => "not mounted".to_string(),
                    };
                    events.push(Event::new(ts, "disk", &d.name, detail));
                }
            }
            self.mounted.insert(d.name.clone(), source);
            let key = |m: &str| format!("disk.{}.{m}", d.name);
            out.push((key("mounted"), flag(mount.is_some())));
            // Not mounted: the mount point is an empty folder of the SD card, its figures would be wrong.
            let Some(mount) = mount else { continue };
            if let Some((used, free)) = sys::disk_space(&d.mount) {
                out.push((key("used"), used as f64));
                out.push((key("free"), free as f64));
            }
            if let (Some(cur), Some(prev), Some(dt)) = (io.get(&mount.dev), self.disk_io.get(&mount.dev), dt) {
                if let Some(r) = rate(prev.read, cur.read, dt) {
                    out.push((key("read"), r));
                }
                if let Some(w) = rate(prev.written, cur.written, dt) {
                    out.push((key("write"), w));
                }
                if let Some(b) = rate(prev.busy_ms, cur.busy_ms, dt) {
                    out.push((key("busy"), (b / 10.0).min(100.0))); // ms per s -> %
                }
            }
        }
        self.disk_io = io;
    }

    fn services(&mut self, ts: i64, out: &mut Samples, events: &mut Vec<Event>, dt: Option<f64>) {
        let states = self.refresh_units();

        let containers = if self.cfg.services.iter().any(|s| !s.containers.is_empty()) {
            self.refresh_containers(ts, events);
            self.containers.clone()
        } else {
            Some(Vec::new())
        };
        let by_name: HashMap<&str, &docker::Container> =
            containers.iter().flatten().map(|c| (c.name.as_str(), c)).collect();

        let mut cg_now = HashMap::new();
        let mut net_now = HashMap::new();
        for (i, svc) in self.cfg.services.iter().enumerate() {
            let state = states.get(i);
            if let (Some(st), Some(prev)) = (state, self.units.get(&svc.name)) {
                if st.active != prev.active {
                    events.push(Event::new(ts, "service", &svc.name, format!("{} -> {} ({})", prev.active, st.active, st.sub)));
                }
                if st.restarts > prev.restarts {
                    events.push(Event::new(ts, "restart", &svc.name, format!("restarted by systemd ({} in all)", st.restarts)));
                }
            }

            let mut dirs = Vec::new();
            if let Some(st) = state.filter(|s| !s.cgroup.is_empty()) {
                dirs.push(cgroup::dir(&st.cgroup));
            }
            let mut all_running = true;
            let mut own_net = Vec::new();
            for name in &svc.containers {
                match by_name.get(name.as_str()) {
                    Some(c) => {
                        dirs.push(cgroup::docker_scope(&c.id));
                        if c.own_netns {
                            own_net.push(*c);
                        }
                    }
                    None => all_running = false,
                }
            }

            let (mut cpu, mut mem, mut read, mut write) = (0.0, 0.0, 0.0, 0.0);
            let mut mem_known = dirs.is_empty();
            for d in dirs {
                let Some(s) = cgroup::read(&d) else { continue };
                if let Some(m) = s.mem {
                    mem += m as f64;
                    mem_known = true;
                }
                if let (Some(&(pc, pr, pw)), Some(dt)) = (self.cg.get(&d), dt) {
                    cpu += rate(pc, s.cpu_usec, dt).unwrap_or(0.0) / 10_000.0; // µs per s -> % of one core
                    read += rate(pr, s.read, dt).unwrap_or(0.0);
                    write += rate(pw, s.written, dt).unwrap_or(0.0);
                }
                cg_now.insert(d, (s.cpu_usec, s.read, s.written));
            }

            let key = |m: &str| format!("svc.{}.{m}", svc.name);
            if let Some(st) = state {
                // Containers count only when docker answered: an unreachable daemon says nothing about them.
                let up = st.active == "active" && (containers.is_none() || all_running);
                out.push((key("up"), flag(up)));
            }
            if mem_known {
                out.push((key("mem"), mem));
            }
            if dt.is_some() {
                out.push((key("cpu"), cpu));
                out.push((key("read"), read));
                out.push((key("write"), write));
            }

            if !own_net.is_empty() || self.netns_services.contains(&svc.name) {
                self.netns_services.insert(svc.name.clone());
                let (mut rx, mut tx) = (0.0, 0.0);
                let mut tunnel = false;
                for c in own_net {
                    let dev = cgroup::first_pid(&cgroup::docker_scope(&c.id))
                        .and_then(|pid| std::fs::read_to_string(format!("/proc/{pid}/net/dev")).ok())
                        .map(|t| sys::parse_net_dev(&t));
                    let Some(dev) = dev else { continue };
                    tunnel |= dev.keys().any(|k| k.starts_with("tun") || k.starts_with("wg"));
                    let (r, t) = sys::netns_traffic(&dev);
                    if let (Some(&(pr, pt)), Some(dt)) = (self.ctr_net.get(&c.id), dt) {
                        rx += rate(pr, r, dt).unwrap_or(0.0);
                        tx += rate(pt, t, dt).unwrap_or(0.0);
                    }
                    net_now.insert(c.id.clone(), (r, t));
                }
                if dt.is_some() {
                    out.push((key("rx"), rx));
                    out.push((key("tx"), tx));
                }
                // The VPN service ([apps] vpn): is its tunnel interface (tun*, wg*) there? 0 when it vanished.
                if self.cfg.apps.vpn.as_ref().is_some_and(|v| svc.containers.contains(v)) {
                    out.push((key("tunnel"), flag(tunnel)));
                }
            }

            if let Some(st) = state {
                self.units.insert(svc.name.clone(), st.clone());
            }
        }
        self.cg = cg_now;
        self.ctr_net = net_now;
    }

    /// Text facts for the page (the VPN's public address and location).
    pub fn info(&self) -> Vec<(String, String)> {
        self.apps.info()
    }

    /// Unit states, asked to systemd once a minute, or at once when a unit's processes appear or disappear.
    /// One `systemctl show` costs about 95 ms on a Pi 4 (38 ms of them in systemd itself): too much for
    /// every sample. A unit that starts or stops changes its `cgroup.events`, which costs nothing to read.
    fn refresh_units(&mut self) -> Vec<systemd::UnitState> {
        let sig: Vec<u8> = self.cfg.services.iter().map(|s| populated(&s.unit)).collect();
        let fresh = !self.systemd_failing
            && self.unit_states.len() == self.cfg.services.len()
            && sig == self.unit_sig
            && self.unit_states_at.is_some_and(|t| t.elapsed() < Duration::from_secs(60));
        self.unit_sig = sig;
        if fresh {
            return self.unit_states.clone();
        }
        let units: Vec<&str> = self.cfg.services.iter().map(|s| s.unit.as_str()).collect();
        match systemd::show(&units) {
            Ok(s) => {
                if self.systemd_failing {
                    eprintln!("unit states available again");
                }
                self.systemd_failing = false;
                self.unit_states = s;
                self.unit_states_at = Some(Instant::now());
            }
            Err(e) => {
                if !self.systemd_failing {
                    eprintln!("unit states unavailable: {e}");
                }
                self.systemd_failing = true;
                self.unit_states = Vec::new();
            }
        }
        self.unit_states.clone()
    }

    /// Asks Docker for its containers only when they changed. One request costs the daemon about 90 ms of
    /// CPU on a Pi 4, so asking every 10 s would cost more than MoniPI itself. Each running container has a
    /// `docker-<id>.scope` cgroup: when that set differs from the known list, something started or stopped.
    fn refresh_containers(&mut self, ts: i64, events: &mut Vec<Event>) {
        let scopes = docker_scopes();
        let fresh = match (&self.containers, self.containers_at) {
            (Some(list), Some(at)) => {
                at.elapsed() < Duration::from_secs(3600)
                    && list.iter().map(|c| c.id.as_str()).collect::<HashSet<_>>()
                        == scopes.iter().map(String::as_str).collect::<HashSet<_>>()
            }
            _ => false,
        };
        if fresh {
            return;
        }
        match docker::list(&self.cfg.docker_socket) {
            Ok(list) => {
                if self.docker_failing {
                    eprintln!("docker answers again");
                }
                self.docker_failing = false;
                if let Some(prev) = &self.containers {
                    for e in container_events(prev, &list) {
                        events.push(Event::new(ts, "container", &e.0, e.1));
                    }
                }
                self.containers = Some(list);
                self.containers_at = Some(Instant::now());
            }
            Err(e) => {
                if !self.docker_failing {
                    eprintln!("containers unavailable: {e}");
                }
                self.docker_failing = true;
                // Unknown: the services' "up" then ignores their containers. Retried at the next sample.
                self.containers = None;
            }
        }
    }
}

/// Containers that started, stopped, or were recreated (same name, new id: an update, a `compose up`) between
/// two lists. A recreation faster than one sample shows no stop and no start, only the new id.
fn container_events(before: &[docker::Container], after: &[docker::Container]) -> Vec<(String, &'static str)> {
    let old: HashMap<&str, &str> = before.iter().map(|c| (c.name.as_str(), c.id.as_str())).collect();
    let new: HashMap<&str, &str> = after.iter().map(|c| (c.name.as_str(), c.id.as_str())).collect();
    let mut out = Vec::new();
    for (name, id) in &new {
        match old.get(name) {
            None => out.push((name.to_string(), "started")),
            Some(o) if o != id => out.push((name.to_string(), "recreated")),
            Some(_) => {}
        }
    }
    for name in old.keys().filter(|n| !new.contains_key(*n)) {
        out.push((name.to_string(), "stopped"));
    }
    out.sort();
    out
}

/// 0: the unit has no cgroup, 1: it has one without processes, 2: it has processes.
fn populated(unit: &str) -> u8 {
    let events = Path::new(cgroup::ROOT).join("system.slice").join(unit).join("cgroup.events");
    match std::fs::read_to_string(events) {
        Ok(t) if t.lines().any(|l| l == "populated 1") => 2,
        Ok(_) => 1,
        Err(_) => 0,
    }
}

/// Ids of the running Docker containers, from their cgroup directories (no request to the daemon).
fn docker_scopes() -> HashSet<String> {
    std::fs::read_dir(Path::new(cgroup::ROOT).join("system.slice"))
        .map(|dir| {
            dir.flatten()
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    Some(name.strip_prefix("docker-")?.strip_suffix(".scope")?.to_string())
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers_started_stopped_recreated() {
        let c = |name: &str, id: &str| docker::Container { id: id.into(), name: name.into(), own_netns: false };
        let before = vec![c("plex", "a"), c("gluetun", "b"), c("qbittorrent", "c")];
        let after = vec![c("plex", "a2"), c("gluetun", "b"), c("new", "d")];
        assert_eq!(
            container_events(&before, &after),
            vec![("new".to_string(), "started"), ("plex".to_string(), "recreated"), ("qbittorrent".to_string(), "stopped")]
        );
    }

    #[test]
    fn rates() {
        assert_eq!(rate(100, 300, 2.0), Some(100.0));
        assert_eq!(rate(300, 100, 2.0), None);
        assert_eq!(flag(true), 1.0);
    }
}
