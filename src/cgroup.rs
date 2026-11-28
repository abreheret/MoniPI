//! Per-unit statistics from the cgroup v2 files under `/sys/fs/cgroup`.

use std::path::{Path, PathBuf};

pub const ROOT: &str = "/sys/fs/cgroup";

/// Cumulative counters of one cgroup, plus its memory right now.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CgStats {
    pub cpu_usec: u64,
    /// Memory the service holds and cannot give back: anonymous memory plus kernel memory charged to it
    /// (`memory.stat` anon + kernel). The file cache is left out, as the system's "used" figure leaves it out:
    /// the services then add up to less than the Pi's used memory. `None` when the kernel does not account
    /// memory (Raspberry Pi OS without `cgroup_enable=memory`).
    pub mem: Option<u64>,
    /// Bytes read from and written to block devices.
    pub read: u64,
    pub written: u64,
}

/// Directory of a cgroup given as systemd prints it (`/system.slice/plex.service`).
pub fn dir(cgroup: &str) -> PathBuf {
    Path::new(ROOT).join(cgroup.trim_start_matches('/'))
}

/// Directory of a Docker container (systemd cgroup driver).
pub fn docker_scope(id: &str) -> PathBuf {
    Path::new(ROOT).join("system.slice").join(format!("docker-{id}.scope"))
}

/// `None` when the cgroup does not exist (unit stopped, container gone).
pub fn read(dir: &Path) -> Option<CgStats> {
    let cpu = std::fs::read_to_string(dir.join("cpu.stat")).ok()?;
    let cpu_usec = parse_kv(&cpu, "usage_usec")?;
    let mem = std::fs::read_to_string(dir.join("memory.stat")).ok().and_then(|t| held_memory(&t));
    let (read, written) = std::fs::read_to_string(dir.join("io.stat")).map(|t| parse_io_stat(&t)).unwrap_or((0, 0));
    Some(CgStats { cpu_usec, mem, read, written })
}

/// anon + kernel from `memory.stat`; older kernels without the `kernel` line: its main parts.
pub fn held_memory(stat: &str) -> Option<u64> {
    let anon = parse_kv(stat, "anon")?;
    let kernel = parse_kv(stat, "kernel").unwrap_or_else(|| {
        ["slab_unreclaimable", "kernel_stack", "pagetables", "percpu"].iter().filter_map(|k| parse_kv(stat, k)).sum()
    });
    Some(anon + kernel)
}

/// First process of a cgroup (to reach its network namespace through `/proc/<pid>/net/dev`).
pub fn first_pid(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(dir.join("cgroup.procs")).ok()?.lines().next()?.trim().parse().ok()
}

/// Value of `key` in a "key value" file such as `cpu.stat` or `memory.stat`.
pub fn parse_kv(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        if k == key {
            v.trim().parse().ok()
        } else {
            None
        }
    })
}

/// `io.stat`: (bytes read, bytes written), summed over every device.
pub fn parse_io_stat(text: &str) -> (u64, u64) {
    let mut r = 0;
    let mut w = 0;
    for token in text.split_ascii_whitespace() {
        if let Some(v) = token.strip_prefix("rbytes=") {
            r += v.parse::<u64>().unwrap_or(0);
        } else if let Some(v) = token.strip_prefix("wbytes=") {
            w += v.parse::<u64>().unwrap_or(0);
        }
    }
    (r, w)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        assert_eq!(parse_kv("usage_usec 28678592\nuser_usec 1\n", "usage_usec"), Some(28678592));
        assert_eq!(parse_kv("anon 1\ninactive_file 11182080\n", "inactive_file"), Some(11182080));
        assert_eq!(parse_kv("anon 1\n", "inactive_file"), None);
        assert_eq!(
            parse_io_stat("8:0 rbytes=306266112 wbytes=32768 rios=4604 wios=8 dbytes=0 dios=0\n179:0 rbytes=598016 wbytes=0 rios=8 wios=0 dbytes=0 dios=0\n"),
            (306266112 + 598016, 32768)
        );
        assert_eq!(dir("/system.slice/plex.service"), Path::new("/sys/fs/cgroup/system.slice/plex.service"));
    }

    #[test]
    fn read_a_fake_cgroup() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path()), None);
        std::fs::write(d.path().join("cpu.stat"), "usage_usec 500\n").unwrap();
        assert_eq!(read(d.path()), Some(CgStats { cpu_usec: 500, mem: None, read: 0, written: 0 }));
        std::fs::write(d.path().join("memory.current"), "1000\n").unwrap();
        std::fs::write(d.path().join("memory.stat"), "anon 600\nfile 300\nkernel 100\ninactive_file 300\n").unwrap();
        std::fs::write(d.path().join("io.stat"), "8:0 rbytes=10 wbytes=20\n").unwrap();
        std::fs::write(d.path().join("cgroup.procs"), "1488\n1500\n").unwrap();
        assert_eq!(read(d.path()), Some(CgStats { cpu_usec: 500, mem: Some(700), read: 10, written: 20 }));
        assert_eq!(held_memory("anon 600\nslab_unreclaimable 50\nkernel_stack 20\npagetables 10\n"), Some(680));
        assert_eq!(held_memory("file 5\n"), None);
        assert_eq!(first_pid(d.path()), Some(1488));
    }
}
