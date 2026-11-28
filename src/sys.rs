//! Readers for `/proc` and `/sys`. The parsers take the file text, so they are tested anywhere.

use std::collections::HashMap;
use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// Cumulative CPU time of one line of `/proc/stat`, in clock ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CpuTimes {
    pub busy: u64,
    pub iowait: u64,
    pub total: u64,
}

#[derive(Debug, Default)]
pub struct Stat {
    pub all: CpuTimes,
    pub cores: Vec<CpuTimes>,
    /// Boot time, in seconds since the epoch.
    pub btime: Option<i64>,
}

pub fn parse_stat(text: &str) -> Stat {
    let mut stat = Stat::default();
    for line in text.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(name) = fields.next() else { continue };
        if name == "btime" {
            stat.btime = fields.next().and_then(|v| v.parse().ok());
            continue;
        }
        if !name.starts_with("cpu") {
            continue;
        }
        // user nice system idle iowait irq softirq steal (guest times are already counted in user).
        let v: Vec<u64> = fields.take(8).filter_map(|x| x.parse().ok()).collect();
        if v.len() < 5 {
            continue;
        }
        let total: u64 = v.iter().sum();
        let times = CpuTimes { busy: total - v[3] - v[4], iowait: v[4], total };
        if name == "cpu" {
            stat.all = times;
        } else {
            stat.cores.push(times);
        }
    }
    stat
}

/// Busy and I/O-wait percentages between two readings. The kernel's iowait counter can step back,
/// hence the saturating subtractions and the clamp.
pub fn cpu_pct(prev: CpuTimes, cur: CpuTimes) -> Option<(f64, f64)> {
    let dt = cur.total.checked_sub(prev.total).filter(|d| *d > 0)? as f64;
    let busy = cur.busy.saturating_sub(prev.busy) as f64 * 100.0 / dt;
    let iowait = cur.iowait.saturating_sub(prev.iowait) as f64 * 100.0 / dt;
    Some((busy.clamp(0.0, 100.0), iowait.clamp(0.0, 100.0)))
}

/// Memory figures, in bytes.
#[derive(Debug, Default, PartialEq)]
pub struct Mem {
    pub total: u64,
    pub available: u64,
    /// Page cache, buffers and reclaimable kernel memory (the "buff/cache" column of `free`).
    pub cache: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

pub fn parse_meminfo(text: &str) -> Mem {
    let mut kb: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        if let Some((key, rest)) = line.split_once(':') {
            if let Some(v) = rest.split_ascii_whitespace().next().and_then(|v| v.parse().ok()) {
                kb.insert(key, v);
            }
        }
    }
    let get = |k: &str| kb.get(k).copied().unwrap_or(0) * 1024;
    Mem {
        total: get("MemTotal"),
        available: get("MemAvailable"),
        cache: get("Cached") + get("Buffers") + get("SReclaimable"),
        swap_total: get("SwapTotal"),
        swap_free: get("SwapFree"),
    }
}

pub fn parse_loadavg(text: &str) -> Option<f64> {
    text.split_ascii_whitespace().next()?.parse().ok()
}

/// `/proc/net/dev`: interface -> (received bytes, sent bytes).
pub fn parse_net_dev(text: &str) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else { continue };
        let v: Vec<u64> = rest.split_ascii_whitespace().filter_map(|x| x.parse().ok()).collect();
        if v.len() >= 9 {
            out.insert(name.trim().to_string(), (v[0], v[8]));
        }
    }
    out
}

/// Traffic of one network namespace: the VPN tunnel (`tun*`) when there is one, else every interface but
/// the loopback.
pub fn netns_traffic(dev: &HashMap<String, (u64, u64)>) -> (u64, u64) {
    let tun = dev.keys().any(|k| k.starts_with("tun"));
    dev.iter()
        .filter(|(k, _)| k.as_str() != "lo" && (!tun || k.starts_with("tun")))
        .fold((0, 0), |(r, t), (_, (rx, tx))| (r + rx, t + tx))
}

/// Cumulative I/O of a block device, from `/proc/diskstats`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskIo {
    pub read: u64,
    pub written: u64,
    /// Milliseconds during which the device had I/O in flight.
    pub busy_ms: u64,
}

/// `/proc/diskstats`, keyed by (major, minor): the device name can change when a USB disk comes back.
pub fn parse_diskstats(text: &str) -> HashMap<(u32, u32), DiskIo> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_ascii_whitespace().collect();
        if f.len() < 13 {
            continue;
        }
        let num = |i: usize| f[i].parse::<u64>().unwrap_or(0);
        if let (Ok(major), Ok(minor)) = (f[0].parse(), f[1].parse()) {
            // Sectors are always 512 bytes in this file.
            out.insert((major, minor), DiskIo { read: num(5) * 512, written: num(9) * 512, busy_ms: num(12) });
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mount {
    pub dev: (u32, u32),
    pub source: String,
}

/// `/proc/self/mountinfo`: mount point -> device. A later line (a mount on top) wins.
pub fn parse_mountinfo(text: &str) -> HashMap<PathBuf, Mount> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split(' ').collect();
        let Some(sep) = f.iter().position(|x| *x == "-") else { continue };
        if f.len() < 5 || f.len() < sep + 3 {
            continue;
        }
        let Some((major, minor)) = f[2].split_once(':') else { continue };
        let (Ok(major), Ok(minor)) = (major.parse(), minor.parse()) else { continue };
        out.insert(PathBuf::from(unescape(f[4])), Mount { dev: (major, minor), source: unescape(f[sep + 2]) });
    }
    out
}

/// mountinfo writes space, tab, newline and backslash as octal escapes (`\040`...).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' && i + 3 < b.len() && b[i + 1..i + 4].iter().all(|c| (b'0'..=b'7').contains(c)) {
            out.push((b[i + 1] - b'0') * 64 + (b[i + 2] - b'0') * 8 + (b[i + 3] - b'0'));
            i += 4;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// (used, available) bytes of the file system holding `path`, as `df` counts them.
pub fn disk_space(path: &Path) -> Option<(u64, u64)> {
    let c = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    let used = (st.f_blocks as u64).saturating_sub(st.f_bfree as u64) * frsize;
    Some((used, st.f_bavail as u64 * frsize))
}

pub fn read_u64(path: &Path) -> Option<u64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// The `/sys/class/hwmon/hwmonN` directory whose `name` is `name` (e.g. `rpi_volt`).
pub fn find_hwmon(name: &str) -> Option<PathBuf> {
    std::fs::read_dir("/sys/class/hwmon").ok()?.flatten().map(|e| e.path()).find(|p| {
        std::fs::read_to_string(p.join("name")).map(|n| n.trim() == name).unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stat() {
        let s = parse_stat(
            "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 25 0 10 200 15 0 0 0 0 0\ncpu1 75 0 40 600 35 0 0 0 0 0\nintr 1 2\nbtime 1783600000\n",
        );
        assert_eq!(s.all, CpuTimes { busy: 150, iowait: 50, total: 1000 });
        assert_eq!(s.cores.len(), 2);
        assert_eq!(s.btime, Some(1783600000));
        let later = CpuTimes { busy: 250, iowait: 40, total: 2000 };
        let (busy, iowait) = cpu_pct(s.all, later).unwrap();
        assert!((busy - 10.0).abs() < 1e-9);
        assert_eq!(iowait, 0.0); // the counter stepped back
        assert_eq!(cpu_pct(later, later), None);
    }

    #[test]
    fn meminfo() {
        let m = parse_meminfo(
            "MemTotal:        3887436 kB\nMemFree:          363000 kB\nMemAvailable:    3288000 kB\nBuffers:          847148 kB\nCached:          2000000 kB\nSReclaimable:      92000 kB\nSwapTotal:       2097148 kB\nSwapFree:        2010000 kB\n",
        );
        assert_eq!(m.total, 3887436 * 1024);
        assert_eq!(m.cache, (847148 + 2000000 + 92000) * 1024);
        assert_eq!(m.swap_total - m.swap_free, 87148 * 1024);
        assert_eq!(parse_loadavg("0.04 0.07 0.07 1/400 12345\n"), Some(0.04));
    }

    #[test]
    fn net_dev() {
        let text = "Inter-|   Receive                                                |  Transmit\n face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    lo:   67463     100    0    0    0     0          0         0    67463     100    0    0    0     0       0          0\n  eth0: 7259461   5000    0    0    0     0          0         0 168716098   9000    0    0    0     0       0          0\n  tun0: 4844127   4000    0    0    0     0          0         0 158290308   8000    0    0    0     0       0          0\n";
        let dev = parse_net_dev(text);
        assert_eq!(dev["eth0"], (7259461, 168716098));
        assert_eq!(netns_traffic(&dev), (4844127, 158290308));
        let mut no_tun = dev.clone();
        no_tun.remove("tun0");
        assert_eq!(netns_traffic(&no_tun), (7259461, 168716098));
    }

    #[test]
    fn diskstats() {
        let d = parse_diskstats(
            " 179       2 mmcblk0p2 1000 0 73733592 0 2000 0 191576763 0 0 14068780 0 0 0 0 0\n   8       1 sda1 10 0 64 0 0 0 0 0 0 30 0\n   8 0 sda short\n",
        );
        assert_eq!(d[&(179, 2)], DiskIo { read: 73733592 * 512, written: 191576763 * 512, busy_ms: 14068780 });
        assert_eq!(d[&(8, 1)].busy_ms, 30);
        assert!(!d.contains_key(&(8, 0)));
    }

    #[test]
    fn mountinfo() {
        let m = parse_mountinfo(
            "25 1 179:2 / / rw,noatime shared:1 - ext4 /dev/mmcblk0p2 rw\n\
             61 25 8:17 / /mnt/usb rw,relatime shared:30 - ext4 /dev/sdb1 rw\n\
             62 25 8:1 / /mnt/music rw,relatime shared:31 master:2 - fuseblk /dev/sda1 rw,user_id=0\n\
             63 25 0:50 / /mnt/my\\040disk rw - vfat /dev/sdc1 rw\n",
        );
        assert_eq!(m[Path::new("/")], Mount { dev: (179, 2), source: "/dev/mmcblk0p2".into() });
        assert_eq!(m[Path::new("/mnt/music")].dev, (8, 1));
        assert_eq!(m[Path::new("/mnt/music")].source, "/dev/sda1");
        assert!(m.contains_key(Path::new("/mnt/my disk")));
    }

    #[test]
    fn space_of_root() {
        let (used, avail) = disk_space(Path::new("/")).unwrap();
        assert!(used > 0 && avail > 0);
        assert_eq!(disk_space(Path::new("/no/such/dir")), None);
    }
}
