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
    let mut s = UnixStream::connect(socket).map_err(|e| format!("{}: {e}", socket.display()))?;
    s.set_read_timeout(Some(Duration::from_secs(5)))?;
    s.set_write_timeout(Some(Duration::from_secs(5)))?;
    // HTTP/1.0: the daemon answers without chunked encoding and closes the connection.
    s.write_all(format!("GET {path} HTTP/1.0\r\nHost: docker\r\n\r\n").as_bytes())?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf)?;
    let text = String::from_utf8(buf)?;
    let (head, body) = text.split_once("\r\n\r\n").ok_or("docker: malformed HTTP answer")?;
    let status = head.split_ascii_whitespace().nth(1).unwrap_or("");
    if status != "200" {
        return Err(format!("docker: HTTP {status} for {path}").into());
    }
    Ok(body.to_string())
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
}
