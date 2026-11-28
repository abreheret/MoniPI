//! Application metrics (phase 4): what the programs themselves say, read over local HTTP.
//!
//! | Key | Unit |
//! |---|---|
//! | `app.qbittorrent.dl`, `.ul` | bytes/s downloaded and uploaded by qBittorrent (its WebUI API) |
//! | `probe.<name>.up` | 1 when the URL answers 2xx, checked once a minute |
//! | `probe.<name>.ms` | its response time, in milliseconds |
//! | `file.<name>.age` | hours since the file was last modified (a backup's marker file) |

use serde::Deserialize;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant, SystemTime};

use crate::collector::Samples;
use crate::config::Config;
use crate::Result;

/// GET over plain HTTP/1.0: (status, body). Local services only, so no TLS and short timeouts.
pub fn http_get(hostport: &str, path: &str, timeout: Duration) -> Result<(u16, String)> {
    let addr = hostport.to_socket_addrs()?.next().ok_or("no address")?;
    let mut s = TcpStream::connect_timeout(&addr, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {hostport}\r\nUser-Agent: monipi\r\nConnection: close\r\n\r\n").as_bytes())?;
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

#[derive(Default)]
pub struct Apps {
    /// Last probe results, repeated at every sample between two checks.
    probes: Vec<(String, f64, Option<f64>)>,
    probed_at: Option<Instant>,
}

impl Apps {
    pub fn sample(&mut self, cfg: &Config, out: &mut Samples) {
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
