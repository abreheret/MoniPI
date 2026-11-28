//! Configuration file (TOML), by default `/etc/monipi/config.toml`.

use serde::Deserialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::Result;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Seconds between two samples. Must divide 60, so that samples fall on whole minutes.
    #[serde(default = "default_interval")]
    pub interval_secs: u64,
    /// SQLite database.
    #[serde(default = "default_db_path")]
    pub db_path: PathBuf,
    /// How long one-minute points are kept, in days. Hourly points are kept forever.
    #[serde(default = "default_keep_minutes_days")]
    pub keep_minutes_days: u32,
    /// Complete minutes kept in memory before they are written together (fewer writes on the SD card).
    /// A crash loses at most that many minutes; a clean stop loses nothing.
    #[serde(default = "default_write_every_minutes")]
    pub write_every_minutes: u32,
    /// Address of the web page (read only, no login). Empty: no web server.
    #[serde(default = "default_listen")]
    pub listen: String,
    /// Hours of 10 s samples kept in memory, for live charts.
    #[serde(default = "default_live_hours")]
    pub live_hours: u32,
    /// Docker Engine API socket, used to find the containers of a service.
    #[serde(default = "default_docker_socket")]
    pub docker_socket: PathBuf,
    /// Network interfaces of the host to measure (e.g. `eth0`).
    #[serde(default)]
    pub interfaces: Vec<String>,
    #[serde(default, rename = "disk")]
    pub disks: Vec<Disk>,
    #[serde(default, rename = "service")]
    pub services: Vec<Service>,
    #[serde(default)]
    pub apps: Apps,
    /// HTTP checks, once a minute: `probe.<name>.up` and `.ms`.
    #[serde(default, rename = "probe")]
    pub probes: Vec<Probe>,
    /// Files whose age matters (a backup's marker): `file.<name>.age`, in hours.
    #[serde(default, rename = "file")]
    pub files: Vec<WatchedFile>,
    /// Numbers that a program writes to a file (the fan's decision): `app.<service>.<metric>`.
    #[serde(default, rename = "value")]
    pub values: Vec<ValueFile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueFile {
    /// Usually a service name: the value shows on its page.
    pub service: String,
    pub metric: String,
    pub path: PathBuf,
}

#[derive(Debug, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Apps {
    /// qBittorrent WebUI ("127.0.0.1:8080"), reachable without login from the Pi.
    pub qbittorrent: Option<String>,
    /// Plex ("127.0.0.1:32400"): sessions and transcodes. Needs MONIPI_PLEX_TOKEN in the environment.
    pub plex: Option<String>,
    /// Name of the VPN container (gluetun): connections, restarts and public address, from its log.
    pub vpn: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Probe {
    pub name: String,
    /// "host:port/path", plain HTTP.
    pub url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchedFile {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Disk {
    /// Short name, used in metric keys (`disk.<name>.used`).
    pub name: String,
    /// Mount point. Nothing but `mounted = 0` is recorded while it is not mounted.
    pub mount: PathBuf,
    /// Name shown on the web page (default: `name`).
    #[serde(default)]
    pub label: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// Short name, used in metric keys (`svc.<name>.cpu`).
    pub name: String,
    /// Name shown on the web page (default: `name`).
    #[serde(default)]
    pub label: Option<String>,
    /// Heading the page groups it under ("Vidéo", "Système"...).
    #[serde(default)]
    pub group: Option<String>,
    /// systemd unit: its state, and the processes of its cgroup.
    pub unit: String,
    /// Docker containers whose processes belong to this service. A `docker compose` unit is only a
    /// launcher: the programs it starts live in the containers' own cgroups.
    #[serde(default)]
    pub containers: Vec<String>,
    /// Started on demand (by a timer, a path unit...): not running is normal, not an alert.
    #[serde(default)]
    pub on_demand: bool,
    /// Can be started, stopped and restarted from the web page (after login). The polkit rule must allow
    /// the unit too.
    #[serde(default)]
    pub control: bool,
}

fn default_interval() -> u64 {
    10
}
fn default_db_path() -> PathBuf {
    PathBuf::from("/var/lib/monipi/monipi.db")
}
fn default_keep_minutes_days() -> u32 {
    90
}
fn default_listen() -> String {
    "0.0.0.0:8090".into()
}
fn default_live_hours() -> u32 {
    6
}
fn default_write_every_minutes() -> u32 {
    5
}
fn default_docker_socket() -> PathBuf {
    PathBuf::from("/run/docker.sock")
}

impl Config {
    pub fn load(path: &Path) -> Result<Config> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()).into())
    }

    pub fn parse(text: &str) -> Result<Config> {
        let cfg: Config = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<()> {
        if self.interval_secs == 0 || 60 % self.interval_secs != 0 {
            return Err(format!(
                "interval_secs = {}: it must divide 60 (1, 2, 3, 4, 5, 6, 10, 12, 15, 20, 30 or 60)",
                self.interval_secs
            )
            .into());
        }
        if self.keep_minutes_days == 0 {
            return Err("keep_minutes_days must be at least 1".into());
        }
        if !(1..=24).contains(&self.live_hours) {
            return Err("live_hours must be between 1 and 24".into());
        }
        if !self.listen.is_empty() && self.listen.parse::<std::net::SocketAddr>().is_err() {
            return Err(format!("listen = {:?}: expected an address such as \"0.0.0.0:8090\"", self.listen).into());
        }
        if !(1..=60).contains(&self.write_every_minutes) {
            return Err("write_every_minutes must be between 1 and 60".into());
        }
        check_names("disk", self.disks.iter().map(|d| d.name.as_str()))?;
        check_names("service", self.services.iter().map(|s| s.name.as_str()))?;
        check_names("probe", self.probes.iter().map(|p| p.name.as_str()))?;
        check_names("file", self.files.iter().map(|f| f.name.as_str()))?;
        for v in &self.values {
            check_names("value service", std::iter::once(v.service.as_str()))?;
            check_names("value metric", std::iter::once(v.metric.as_str()))?;
        }
        Ok(())
    }
}

/// Names end up in metric keys: lowercase letters, digits, `-` and `_`, each used once.
fn check_names<'a>(kind: &str, names: impl Iterator<Item = &'a str>) -> Result<()> {
    let mut seen = HashSet::new();
    for name in names {
        let ok = !name.is_empty()
            && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
        if !ok {
            return Err(format!("{kind} name {name:?}: use only a-z, 0-9, - and _").into());
        }
        if !seen.insert(name) {
            return Err(format!("{kind} name {name:?} is used twice").into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_config_is_valid() {
        let cfg = Config::parse(include_str!("../config.example.toml")).unwrap();
        assert_eq!(cfg.interval_secs, 10);
        assert!(cfg.services.iter().any(|s| s.name == "plex" && s.containers == ["plex"]));
        assert!(cfg.disks.iter().any(|d| d.mount == Path::new("/mnt/usb")));
    }

    #[test]
    fn defaults_and_errors() {
        let cfg = Config::parse("").unwrap();
        assert_eq!(cfg.interval_secs, 10);
        assert_eq!(cfg.keep_minutes_days, 90);
        assert!(Config::parse("interval_secs = 7").is_err());
        assert!(Config::parse("[[disk]]\nname = \"Big Disk\"\nmount = \"/\"").is_err());
        assert!(Config::parse("[[service]]\nname = \"a\"\nunit = \"a.service\"\n[[service]]\nname = \"a\"\nunit = \"b.service\"").is_err());
        assert!(Config::parse("colour = \"blue\"").is_err());
        assert!(Config::parse("listen = \"8090\"").is_err());
        assert_eq!(Config::parse("").unwrap().listen, "0.0.0.0:8090");
    }
}
