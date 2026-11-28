//! Minimal, read-only client for the Docker Engine API over its Unix socket: it only lists containers.

use serde::Deserialize;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use crate::Result;

#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub id: String,
    pub name: String,
    /// The container has its own network namespace (not `host`, not shared with another container).
    pub own_netns: bool,
}

/// Running containers.
pub fn list(socket: &Path) -> Result<Vec<Container>> {
    parse_list(&get(socket, "/containers/json")?)
}

fn get(socket: &Path, path: &str) -> Result<String> {
    Ok(String::from_utf8(get_bytes(socket, path)?)?)
}

fn get_bytes(socket: &Path, path: &str) -> Result<Vec<u8>> {
    let mut s = UnixStream::connect(socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    // HTTP/1.0: the daemon answers without chunked encoding and closes the connection.
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: docker\r\n\r\n").as_bytes())?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf)?;
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n").ok_or("docker: malformed HTTP answer")?;
    let head = String::from_utf8_lossy(&buf[..end]);
    let status = head.split_ascii_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("docker: HTTP {status} for {path}").into());
    }
    Ok(buf.split_off(end + 4))
}

/// A container's log (`/containers/<name>/logs?...`), as text.
pub fn logs(socket: &Path, path: &str) -> Result<String> {
    Ok(demux(&get_bytes(socket, path)?))
}

/// Without a TTY, Docker frames each chunk of log with 8 bytes: stream (1 or 2), three zeros, length (big
/// endian). A TTY container sends plain text.
pub fn demux(b: &[u8]) -> String {
    if b.len() >= 8 && b[0] <= 2 && b[1..4] == [0, 0, 0] {
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i + 8 <= b.len() {
            let n = u32::from_be_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
            let end = (i + 8 + n).min(b.len());
            out.extend_from_slice(&b[i + 8..end]);
            i = end;
        }
        String::from_utf8_lossy(&out).into_owned()
    } else {
        String::from_utf8_lossy(b).into_owned()
    }
}

pub fn parse_list(body: &str) -> Result<Vec<Container>> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "Id")]
        id: String,
        #[serde(rename = "Names", default)]
        names: Vec<String>,
        #[serde(rename = "HostConfig", default)]
        host_config: HostConfig,
    }
    #[derive(Deserialize, Default)]
    struct HostConfig {
        #[serde(rename = "NetworkMode", default)]
        network_mode: String,
    }
    let raw: Vec<Raw> = serde_json::from_str(body)?;
    Ok(raw
        .into_iter()
        .map(|r| {
            let mode = r.host_config.network_mode;
            Container {
                name: r.names.first().map(|n| n.trim_start_matches('/').to_string()).unwrap_or_default(),
                id: r.id,
                own_netns: !(mode == "host" || mode == "none" || mode.starts_with("container:")),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_from_json() {
        let body = r#"[
          {"Id":"433717a0","Names":["/qbittorrent"],"State":"running","HostConfig":{"NetworkMode":"container:25d0dba9"}},
          {"Id":"25d0dba9","Names":["/gluetun"],"HostConfig":{"NetworkMode":"qbittorrent_default"}},
          {"Id":"6fd934f9","Names":["/plex"],"HostConfig":{"NetworkMode":"host"}}
        ]"#;
        let c = parse_list(body).unwrap();
        assert_eq!(c.len(), 3);
        assert_eq!(c[0], Container { id: "433717a0".into(), name: "qbittorrent".into(), own_netns: false });
        assert!(c[1].own_netns);
        assert!(!c[2].own_netns);
        assert!(parse_list("not json").is_err());
    }

    #[test]
    fn log_frames() {
        let mut b = vec![1u8, 0, 0, 0, 0, 0, 0, 6];
        b.extend_from_slice(b"hello\n");
        b.extend_from_slice(&[2, 0, 0, 0, 0, 0, 0, 3]);
        b.extend_from_slice(b"\xc3\xa9\n");
        assert_eq!(demux(&b), "hello\né\n");
        assert_eq!(demux(b"plain text\n"), "plain text\n");
    }
}
