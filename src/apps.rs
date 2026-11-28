//! Application metrics (phase 4): what the programs themselves say, read over local HTTP.
//!
//! | Key | Unit |
//! |---|---|
//! | `app.qbittorrent.dl`, `.ul` | bytes/s downloaded and uploaded by qBittorrent (its WebUI API) |
//! | `probe.<name>.up` | 1 when the URL answers 2xx, checked once a minute |
//! | `probe.<name>.ms` | its response time, in milliseconds |
//! | `file.<name>.age` | hours since the file was last modified (a backup's marker file) |
//! | `app.plex.streams`, `.transcodes` | Plex sessions playing now, and how many of them are transcoded |
//! | `app.plex.tx` | bytes/s Plex says it streams to its players |
//! | `app.<service>.<metric>` | a number a program writes to a file (`[[value]]`, e.g. the fan's decision) |
//!
//! Events: Plex sessions starting and ending (title, user, player, transcoded or not); VPN connections, restarts
//! and changes of public address, read from the VPN container's log. Text facts (the VPN's public address and
//! its location) go to `info`.

use serde::Deserialize;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant, SystemTime};

use crate::collector::{Event, Samples};
use crate::config::Config;
use crate::{docker, Result};

pub const ENV_PLEX_TOKEN: &str = "MONIPI_PLEX_TOKEN";

/// GET over plain HTTP/1.0: (status, body). Local services only, so no TLS and short timeouts.
pub fn http_get(hostport: &str, path: &str, timeout: Duration) -> Result<(u16, String)> {
    http_get_with(hostport, path, &[], timeout)
}

pub fn http_get_with(hostport: &str, path: &str, headers: &[(&str, &str)], timeout: Duration) -> Result<(u16, String)> {
    let addr = hostport.to_socket_addrs()?.next().ok_or("no address")?;
    let mut s = TcpStream::connect_timeout(&addr, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    let extra: String = headers.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {hostport}\r\nUser-Agent: monipi\r\n{extra}Connection: close\r\n\r\n").as_bytes())?;
    // Some servers (qBittorrent) keep the connection open anyway: stop at Content-Length.
    let mut buf = Vec::new();
    let mut chunk = [0u8; 16384];
    loop {
        let n = match s.read(&mut chunk) {
            Ok(n) => n,
            Err(_) if !buf.is_empty() => 0,
            Err(e) => return Err(e.into()),
        };
        if n == 0 || buf.len() > 4 << 20 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
            let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok());
            if len.is_some_and(|len| buf.len() >= end + 4 + len) {
                break;
            }
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status = head.split_ascii_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or("malformed HTTP answer")?;
    Ok((status, body.to_string()))
}

/// "127.0.0.1:8765/health" -> ("127.0.0.1:8765", "/health")
fn split_url(url: &str) -> (&str, String) {
    let u = url.trim_start_matches("http://");
    match u.find('/') {
        Some(i) => (&u[..i], u[i..].to_string()),
        None => (u, "/".to_string()),
    }
}

#[derive(Deserialize)]
struct TransferInfo {
    dl_info_speed: f64,
    up_info_speed: f64,
}

pub fn parse_transfer(body: &str) -> Option<(f64, f64)> {
    serde_json::from_str::<TransferInfo>(body).ok().map(|t| (t.dl_info_speed, t.up_info_speed))
}

// ---------------------------------------------------------------- Plex

#[derive(Deserialize, Default)]
struct PlexRoot {
    #[serde(rename = "MediaContainer", default)]
    container: PlexContainer,
}
#[derive(Deserialize, Default)]
struct PlexContainer {
    #[serde(rename = "Metadata", default)]
    items: Vec<PlexItem>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct PlexItem {
    #[serde(rename = "type")]
    kind: String,
    title: String,
    #[serde(rename = "grandparentTitle")]
    show: String,
    #[serde(rename = "parentIndex")]
    season: Option<u32>,
    index: Option<u32>,
    year: Option<u32>,
    #[serde(rename = "User")]
    user: Named,
    #[serde(rename = "Player")]
    player: Named,
    #[serde(rename = "Session")]
    session: PlexSession,
    #[serde(rename = "TranscodeSession")]
    transcode: Option<PlexTranscode>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    title: String,
    product: String,
}
#[derive(Deserialize, Default)]
#[serde(default)]
struct PlexSession {
    id: String,
    /// kbit/s
    bandwidth: f64,
}
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct PlexTranscode {
    video_decision: String,
    audio_decision: String,
}

/// One playing session, as MoniPI reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct PlexPlay {
    pub id: String,
    pub what: String,
    pub user: String,
    pub player: String,
    /// "transcode", "direct stream" (video copied, audio transcoded or container changed) or "direct play".
    pub decision: String,
    pub bytes_per_sec: f64,
}

pub fn parse_plex_sessions(body: &str) -> Option<Vec<PlexPlay>> {
    let root: PlexRoot = serde_json::from_str(body).ok()?;
    Some(
        root.container
            .items
            .into_iter()
            .map(|m| {
                let what = match (m.kind.as_str(), m.season, m.index) {
                    ("episode", Some(s), Some(e)) => format!("{} S{s:02}E{e:02} {}", m.show, m.title),
                    ("episode", _, _) => format!("{} {}", m.show, m.title),
                    _ => match m.year {
                        Some(y) => format!("{} ({y})", m.title),
                        None => m.title.clone(),
                    },
                };
                let decision = match &m.transcode {
                    Some(t) if t.video_decision == "transcode" => "transcode",
                    Some(t) if t.audio_decision == "transcode" || t.video_decision == "copy" => "direct stream",
                    Some(_) | None => "direct play",
                };
                let player = if m.player.title.is_empty() { m.player.product.clone() } else { m.player.title.clone() };
                PlexPlay {
                    id: m.session.id,
                    what,
                    user: m.user.title,
                    player,
                    decision: decision.to_string(),
                    bytes_per_sec: m.session.bandwidth * 125.0,
                }
            })
            .collect(),
    )
}

// ---------------------------------------------------------------- VPN log

/// What the VPN container (gluetun) says in its log.
#[derive(Debug, PartialEq)]
pub enum VpnLine {
    Connected,
    Restarting,
    PublicIp { ip: String, place: String },
}

/// gluetun lines: "... INFO [openvpn] Initialization Sequence Completed",
/// "... [healthcheck] program has been unhealthy for 21s: restarting VPN",
/// "... INFO [ip getter] Public IP address is 1.2.3.4 (Switzerland, Zurich, Zürich - source: ipinfo)".
pub fn parse_vpn_line(line: &str) -> Option<VpnLine> {
    if line.contains("Initialization Sequence Completed") || line.contains("[wireguard] Connecting to") {
        return Some(VpnLine::Connected);
    }
    if line.contains("restarting VPN") {
        return Some(VpnLine::Restarting);
    }
    let rest = line.split_once("Public IP address is ")?.1;
    let (ip, place) = match rest.split_once(" (") {
        Some((ip, p)) => (ip, p.trim_end_matches(')')),
        None => (rest, ""),
    };
    let place = place.split(" - source:").next().unwrap_or("").trim();
    Some(VpnLine::PublicIp { ip: ip.trim().to_string(), place: place.to_string() })
}

#[derive(Default)]
pub struct Apps {
    /// Last probe results, repeated at every sample between two checks.
    probes: Vec<(String, f64, Option<f64>)>,
    probed_at: Option<Instant>,
    plex_token: Option<String>,
    plex: Option<Vec<PlexPlay>>,
    plex_at: Option<Instant>,
    vpn_at: Option<Instant>,
    /// Unix time of the last log read: the next read starts there.
    vpn_since: Option<i64>,
    /// Lines already handled at `vpn_since` (Docker's `since` is inclusive).
    vpn_seen: Vec<String>,
    vpn_ip: Option<(String, String)>,
}

impl Apps {
    pub fn new() -> Apps {
        Apps { plex_token: std::env::var(ENV_PLEX_TOKEN).ok().filter(|t| !t.is_empty()), ..Apps::default() }
    }

    /// Text facts for the page: (key, value). `plex.playing`: one line per session, fields separated by tabs
    /// (what, user, player, decision).
    pub fn info(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some((ip, place)) = &self.vpn_ip {
            out.push(("vpn.ip".into(), ip.clone()));
            out.push(("vpn.place".into(), place.clone()));
        }
        if let Some(plays) = &self.plex {
            let lines: Vec<String> = plays.iter().map(|p| format!("{}\t{}\t{}\t{}", p.what, p.user, p.player, p.decision)).collect();
            out.push(("plex.playing".into(), lines.join("\n")));
        }
        out
    }

    pub fn sample(&mut self, cfg: &Config, ts: i64, out: &mut Samples, events: &mut Vec<Event>) {
        self.plex(cfg, ts, out, events);
        self.vpn(cfg, ts, events);
        let t = Duration::from_secs(2);
        if let Some(addr) = cfg.apps.qbittorrent.as_deref() {
            if let Some((dl, ul)) = http_get(addr, "/api/v2/transfer/info", t)
                .ok()
                .filter(|(s, _)| *s == 200)
                .and_then(|(_, b)| parse_transfer(&b))
            {
                out.push(("app.qbittorrent.dl".into(), dl));
                out.push(("app.qbittorrent.ul".into(), ul));
            }
        }
        if self.probed_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(60)) {
            self.probed_at = Some(Instant::now());
            self.probes = cfg
                .probes
                .iter()
                .map(|p| {
                    let (host, path) = split_url(&p.url);
                    let start = Instant::now();
                    match http_get(host, &path, Duration::from_secs(5)) {
                        Ok((s, _)) if (200..300).contains(&s) => (p.name.clone(), 1.0, Some(start.elapsed().as_secs_f64() * 1000.0)),
                        _ => (p.name.clone(), 0.0, None),
                    }
                })
                .collect();
        }
        for (name, up, ms) in &self.probes {
            out.push((format!("probe.{name}.up"), *up));
            if let Some(ms) = ms {
                out.push((format!("probe.{name}.ms"), *ms));
            }
        }
        for v in &cfg.values {
            if let Some(x) = std::fs::read_to_string(&v.path).ok().and_then(|t| t.trim().parse::<f64>().ok()) {
                out.push((format!("app.{}.{}", v.service, v.metric), x));
            }
        }
        for f in &cfg.files {
            let age = std::fs::metadata(&f.path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|m| SystemTime::now().duration_since(m).ok());
            if let Some(age) = age {
                out.push((format!("file.{}.age", f.name), age.as_secs_f64() / 3600.0));
            }
        }
    }

    /// Plex sessions, every 30 s (each request is a line in Plex's own log, on the SD card).
    fn plex(&mut self, cfg: &Config, ts: i64, out: &mut Samples, events: &mut Vec<Event>) {
        let (Some(addr), Some(token)) = (cfg.apps.plex.as_deref(), self.plex_token.as_deref()) else { return };
        if self.plex_at.is_none_or(|at| at.elapsed() >= Duration::from_secs(30)) {
            self.plex_at = Some(Instant::now());
            let now = http_get_with(addr, "/status/sessions", &[("X-Plex-Token", token), ("Accept", "application/json")], Duration::from_secs(3))
                .ok()
                .filter(|(s, _)| *s == 200)
                .and_then(|(_, b)| parse_plex_sessions(&b));
            if let (Some(before), Some(after)) = (&self.plex, &now) {
                for p in after.iter().filter(|p| !before.iter().any(|b| b.id == p.id)) {
                    events.push(Event::new(ts, "plex", "plex", format!("start · {} · {} · {} · {}", p.what, p.user, p.player, p.decision)));
                }
                for p in before.iter().filter(|b| !after.iter().any(|p| p.id == b.id)) {
                    events.push(Event::new(ts, "plex", "plex", format!("stop · {} · {} · {}", p.what, p.user, p.player)));
                }
            }
            // Plex unreachable: keep nothing, so that the charts show a gap rather than zero.
            self.plex = now;
        }
        if let Some(plays) = &self.plex {
            out.push(("app.plex.streams".into(), plays.len() as f64));
            out.push(("app.plex.transcodes".into(), plays.iter().filter(|p| p.decision == "transcode").count() as f64));
            // An empty f64 sum is -0.0: + 0.0 makes it a plain zero.
            out.push(("app.plex.tx".into(), plays.iter().map(|p| p.bytes_per_sec).sum::<f64>() + 0.0));
        }
    }

    /// The VPN container's log, once a minute: connections, restarts, public address.
    fn vpn(&mut self, cfg: &Config, ts: i64, events: &mut Vec<Event>) {
        let Some(container) = cfg.apps.vpn.as_deref() else { return };
        if self.vpn_at.is_some_and(|at| at.elapsed() < Duration::from_secs(60)) {
            return;
        }
        self.vpn_at = Some(Instant::now());
        // First read: the last lines, to learn the current public address (no events for the past).
        let first = self.vpn_since.is_none();
        let query = match self.vpn_since {
            Some(since) => format!("/containers/{container}/logs?stdout=1&stderr=1&since={since}"),
            None => format!("/containers/{container}/logs?stdout=1&stderr=1&tail=3000"),
        };
        let Ok(text) = docker::logs(&cfg.docker_socket, &query) else { return };
        let subject = cfg
            .services
            .iter()
            .find(|s| s.containers.iter().any(|c| c == container))
            .map_or(container.to_string(), |s| s.name.clone());
        let lines: Vec<&str> = text.lines().collect();
        let mut seen_now = Vec::new();
        for line in lines {
            if self.vpn_seen.iter().any(|l| l == line) {
                continue;
            }
            seen_now.push(line.to_string());
            match parse_vpn_line(line) {
                Some(VpnLine::Connected) if !first => events.push(Event::new(ts, "vpn", &subject, "connected")),
                Some(VpnLine::Restarting) if !first => events.push(Event::new(ts, "vpn", &subject, "restarting (unhealthy)")),
                Some(VpnLine::PublicIp { ip, place }) => {
                    let changed = self.vpn_ip.as_ref().is_some_and(|(old, _)| *old != ip);
                    if changed && !first {
                        events.push(Event::new(ts, "vpn", &subject, format!("public address {ip} ({place})")));
                    }
                    self.vpn_ip = Some((ip, place));
                }
                _ => {}
            }
        }
        self.vpn_since = Some(ts);
        self.vpn_seen = seen_now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(parse_transfer(r#"{"connection_status":"connected","dl_info_speed":1234,"up_info_speed":56,"dht_nodes":300}"#), Some((1234.0, 56.0)));
        assert_eq!(parse_transfer("Forbidden"), None);
        assert_eq!(split_url("127.0.0.1:8765/health"), ("127.0.0.1:8765", "/health".to_string()));
        assert_eq!(split_url("http://127.0.0.1:2283/api/server/ping"), ("127.0.0.1:2283", "/api/server/ping".to_string()));
        assert_eq!(split_url("localhost:80"), ("localhost:80", "/".to_string()));
    }

    #[test]
    fn plex_sessions() {
        let body = r#"{"MediaContainer":{"size":2,"Metadata":[
          {"type":"episode","title":"Pilot","grandparentTitle":"Breaking Bad","parentIndex":1,"index":1,
           "User":{"id":"1","title":"amaury"},"Player":{"title":"Salon","product":"Plex for Android (TV)","state":"playing"},
           "Session":{"id":"a1","bandwidth":12000,"location":"lan"},
           "TranscodeSession":{"videoDecision":"transcode","audioDecision":"copy","throttled":false}},
          {"type":"movie","title":"Heat","year":1995,"User":{"title":"invite"},"Player":{"product":"Plex Web"},
           "Session":{"id":"b2","bandwidth":8000}}]}}"#;
        let p = parse_plex_sessions(body).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], PlexPlay { id: "a1".into(), what: "Breaking Bad S01E01 Pilot".into(), user: "amaury".into(),
            player: "Salon".into(), decision: "transcode".into(), bytes_per_sec: 1_500_000.0 });
        assert_eq!(p[1].what, "Heat (1995)");
        assert_eq!(p[1].player, "Plex Web");
        assert_eq!(p[1].decision, "direct play");
        assert_eq!(parse_plex_sessions(r#"{"MediaContainer":{"size":0}}"#), Some(vec![]));
        assert_eq!(parse_plex_sessions("<html>"), None);
    }

    #[test]
    fn vpn_lines() {
        assert_eq!(parse_vpn_line("2026-11-28T17:36:22+01:00 INFO [openvpn] Initialization Sequence Completed"), Some(VpnLine::Connected));
        assert_eq!(parse_vpn_line("2026-11-28T18:00:00+01:00 INFO [healthcheck] program has been unhealthy for 21s: restarting VPN"), Some(VpnLine::Restarting));
        assert_eq!(
            parse_vpn_line("2026-11-28T17:36:23+01:00 INFO [ip getter] Public IP address is 147.90.236.111 (Switzerland, Zurich, Zürich - source: ipinfo+ifconfig.co)"),
            Some(VpnLine::PublicIp { ip: "147.90.236.111".into(), place: "Switzerland, Zurich, Zürich".into() })
        );
        assert_eq!(parse_vpn_line("├── Public IP settings:"), None);
        assert_eq!(parse_vpn_line("INFO [dns] ready"), None);
    }

    #[test]
    fn get_from_a_local_server() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = c.read(&mut b);
            c.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"status\":\"ok\"}").unwrap();
        });
        // A server that keeps the connection open after a response with Content-Length.
        let l2 = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr2 = l2.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut c, _) = l2.accept().unwrap();
            let mut b = [0u8; 512];
            let _ = c.read(&mut b);
            c.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok").unwrap();
            std::thread::sleep(Duration::from_secs(5));
        });
        let t = Instant::now();
        assert_eq!(http_get(&addr2, "/", Duration::from_secs(3)).unwrap(), (200, "ok".to_string()));
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(http_get(&addr, "/health", Duration::from_secs(2)).unwrap(), (200, "{\"status\":\"ok\"}".to_string()));
    }
}
