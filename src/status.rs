//! `monipi status` and `monipi check`: human-readable output for the terminal.

use std::path::Path;

use crate::collector::{Event, Samples};
use crate::store::Store;
use crate::Result;

/// Local time, `YYYY-MM-DD HH:MM:SS`.
pub fn fmt_ts(ts: i64) -> String {
    let t = ts as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return ts.to_string();
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

fn bytes(v: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = v;
    let mut i = 0;
    while v.abs() >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{v:.0} {}", UNITS[0])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// A value with the unit its key implies (see the table in collector.rs).
pub fn fmt_value(key: &str, v: f64) -> String {
    let last = key.rsplit('.').next().unwrap_or(key);
    match last {
        "mem" | "cache" | "swap" | "used" | "free" => bytes(v),
        "rx" | "tx" | "read" | "write" | "dl" | "ul" => format!("{}/s", bytes(v)),
        "ms" => format!("{v:.0} ms"),
        "age" => format!("{v:.1} h"),
        "temp" => format!("{v:.1} °C"),
        "freq" => format!("{v:.0} MHz"),
        "up" | "mounted" | "undervolt" | "tunnel" | "on" => (if v >= 0.5 { "yes" } else { "no" }).to_string(),
        "load1" => format!("{v:.2}"),
        _ if last.starts_with("cpu") || last == "iowait" || last == "busy" => format!("{v:.1} %"),
        _ => format!("{v}"),
    }
}

pub fn print_samples(samples: &Samples) {
    for (k, v) in samples {
        println!("  {k:<28} {}", fmt_value(k, *v));
    }
}

pub fn print_events(events: &[Event]) {
    for e in events {
        println!("  {}  {:<9} {:<16} {}", fmt_ts(e.ts), e.kind, e.subject, e.detail);
    }
}

pub fn print_db(path: &Path) -> Result<()> {
    let conn = Store::open_read_only(path)?;
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
        + std::fs::metadata(path.with_extension("db-wal")).map(|m| m.len()).unwrap_or(0);
    println!("Database: {} ({})", path.display(), bytes(size as f64));
    for (table, label) in [("m1", "one-minute points"), ("h1", "hourly points")] {
        let (n, first, last): (i64, Option<i64>, Option<i64>) =
            conn.query_row(&format!("SELECT count(*), min(ts), max(ts) FROM {table}"), [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
        match (first, last) {
            (Some(a), Some(b)) => println!("  {label}: {n}, from {} to {}", fmt_ts(a), fmt_ts(b)),
            _ => println!("  {label}: none yet"),
        }
    }

    let last: Option<i64> = conn.query_row("SELECT max(ts) FROM m1", [], |r| r.get(0))?;
    if let Some(ts) = last {
        println!("\nMinute of {} (mean, low - high):", fmt_ts(ts));
        let mut st = conn.prepare(
            "SELECT key, mean, lo, hi FROM m1 JOIN series ON id = series WHERE ts = ?1 ORDER BY key",
        )?;
        let rows = st.query_map([ts], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?, r.get::<_, f64>(2)?, r.get::<_, f64>(3)?)))?;
        for row in rows {
            let (k, mean, lo, hi) = row?;
            let range = if lo == hi { String::new() } else { format!("  ({} - {})", fmt_value(&k, lo), fmt_value(&k, hi)) };
            println!("  {k:<28} {}{range}", fmt_value(&k, mean));
        }
    }

    let mut st = conn.prepare("SELECT ts, kind, subject, detail FROM events ORDER BY ts DESC, id DESC LIMIT 15")?;
    let mut events: Vec<Event> = st
        .query_map([], |r| Ok(Event { ts: r.get(0)?, kind: r.get(1)?, subject: r.get(2)?, detail: r.get(3)? }))?
        .collect::<std::result::Result<_, _>>()?;
    events.reverse();
    if !events.is_empty() {
        println!("\nLast events:");
        print_events(&events);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        assert_eq!(fmt_value("svc.plex.mem", 179.0 * 1024.0 * 1024.0), "179.0 MiB");
        assert_eq!(fmt_value("net.eth0.rx", 512.0), "512 B/s");
        assert_eq!(fmt_value("sys.cpu2", 3.04), "3.0 %");
        assert_eq!(fmt_value("svc.plex.cpu", 0.56), "0.6 %");
        assert_eq!(fmt_value("disk.wd.mounted", 1.0), "yes");
        assert_eq!(fmt_value("sys.temp", 56.94), "56.9 °C");
    }
}
