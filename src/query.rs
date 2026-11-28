//! Reads for the web page: a set of metrics over a time range, at a resolution that keeps charts light, merged
//! from the daily, hourly and one-minute tables and from the samples held in memory.

use rusqlite::{params_from_iter, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;

use crate::live::{tidy, Live};
use crate::Result;

/// Bucket widths offered to charts, in seconds.
const STEPS: [i64; 19] = [
    10, 20, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600, 43200, 86400, 172800, 604800, 1209600,
    2592000,
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Src {
    D1,
    H1,
    M1,
    Ring,
}

#[derive(Serialize, Debug)]
pub struct Line {
    pub key: String,
    pub mean: Vec<Option<f64>>,
    pub lo: Vec<Option<f64>>,
    pub hi: Vec<Option<f64>>,
}

#[derive(Serialize, Debug)]
pub struct SeriesOut {
    /// Bucket width, in seconds. `ts[i]` is the start of bucket i.
    pub step: i64,
    pub ts: Vec<i64>,
    pub series: Vec<Line>,
}

#[derive(Clone, Copy)]
struct Bucket {
    sum: f64,
    w: f64,
    lo: f64,
    hi: f64,
}

/// The smallest offered step at least `range / points` wide and not finer than the samples.
pub fn choose_step(range: i64, points: i64, interval: i64) -> i64 {
    let want = (range / points.max(1)).max(interval);
    STEPS.iter().copied().find(|s| *s >= want && (*s >= 60 || s % interval == 0)).unwrap_or(STEPS[STEPS.len() - 1])
}

fn meta_ts(conn: &Connection, key: &str) -> Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get::<_, String>(0))
        .optional()?
        .and_then(|v| v.parse().ok()))
}

/// Mean, low and high of each metric per bucket of `step` seconds, for from <= t < to. Each source covers the
/// part of the range it holds best: daily points, then hourly, then one-minute, then the samples in memory.
pub fn series(conn: &Connection, live: &Live, keys: &[String], from: i64, to: i64, step: i64, interval: i64) -> Result<SeriesOut> {
    let from = from - from.rem_euclid(step);
    let n = ((to - from + step - 1) / step).clamp(0, 20_000) as usize;
    let to = from + n as i64 * step;
    let mut acc: HashMap<&str, Vec<Option<Bucket>>> = keys.iter().map(|k| (k.as_str(), vec![None; n])).collect();
    let mut add = |key: &str, ts: i64, mean: f64, lo: f64, hi: f64, w: f64| {
        let Some(v) = acc.get_mut(key) else { return };
        let i = (ts - from) / step;
        if i < 0 || i as usize >= n {
            return;
        }
        let b = v[i as usize].get_or_insert(Bucket { sum: 0.0, w: 0.0, lo, hi });
        b.sum += mean * w;
        b.w += w;
        b.lo = b.lo.min(lo);
        b.hi = b.hi.max(hi);
    };

    let h1_done = meta_ts(conn, "h1_done")?.unwrap_or(i64::MIN);
    let d1_done = meta_ts(conn, "d1_done")?.unwrap_or(i64::MIN);
    let written = live.written_until();
    let plan: &[(Src, i64)] = if step < 60 {
        &[(Src::M1, live.ring_start()), (Src::Ring, i64::MAX)]
    } else if step < 3600 {
        &[(Src::M1, written), (Src::Ring, i64::MAX)]
    } else if step < 86400 {
        &[(Src::H1, h1_done), (Src::M1, written), (Src::Ring, i64::MAX)]
    } else {
        &[(Src::D1, d1_done), (Src::H1, h1_done), (Src::M1, written), (Src::Ring, i64::MAX)]
    };

    let ids = series_ids(conn, keys)?;
    let interval = interval.max(1) as f64;
    let mut cursor = from;
    for &(src, end) in plan {
        let end = end.min(to);
        if end <= cursor {
            continue;
        }
        match src {
            Src::Ring => live.rows(keys, cursor, end, |k, t, v| add(k, t, v, v, v, 1.0)),
            _ if ids.is_empty() => {}
            _ => {
                let (table, res) = match src {
                    Src::D1 => ("d1", 86400),
                    Src::H1 => ("h1", 3600),
                    _ => ("m1", 60),
                };
                let w = res as f64 / interval;
                let marks = vec!["?"; ids.len()].join(",");
                let sql = format!(
                    "SELECT t.ts, s.key, t.mean, t.lo, t.hi FROM {table} t JOIN series s ON s.id = t.series
                     WHERE t.series IN ({marks}) AND t.ts >= ? AND t.ts < ?"
                );
                let mut args: Vec<i64> = ids.values().copied().collect();
                args.push(cursor);
                args.push(end);
                let mut st = conn.prepare_cached(&sql)?;
                let mut rows = st.query(params_from_iter(args))?;
                while let Some(r) = rows.next()? {
                    let key: String = r.get(1)?;
                    let (ts, mean, lo, hi): (i64, f64, f64, f64) = (r.get(0)?, r.get(2)?, r.get(3)?, r.get(4)?);
                    // A point covers `res` seconds: when buckets are finer (the hour before a restart, read
                    // from one-minute points, in 30 s buckets), it fills each of them, so lines do not break.
                    let mut t = ts;
                    while t < ts + res && t < end {
                        add(&key, t, mean, lo, hi, w * step.min(res) as f64 / res as f64);
                        t += step.min(res);
                    }
                }
            }
        }
        cursor = end;
    }

    let series = keys
        .iter()
        .map(|k| {
            let b = &acc[k.as_str()];
            Line {
                key: k.clone(),
                mean: b.iter().map(|x| x.map(|b| tidy(b.sum / b.w))).collect(),
                lo: b.iter().map(|x| x.map(|b| tidy(b.lo))).collect(),
                hi: b.iter().map(|x| x.map(|b| tidy(b.hi))).collect(),
            }
        })
        .collect();
    Ok(SeriesOut { step, ts: (0..n as i64).map(|i| from + i * step).collect(), series })
}

fn series_ids(conn: &Connection, keys: &[String]) -> Result<HashMap<String, i64>> {
    if keys.is_empty() {
        return Ok(HashMap::new());
    }
    let marks = vec!["?"; keys.len()].join(",");
    let mut st = conn.prepare(&format!("SELECT key, id FROM series WHERE key IN ({marks})"))?;
    let rows = st.query_map(params_from_iter(keys.iter()), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

#[derive(Serialize, Debug)]
pub struct EventOut {
    pub ts: i64,
    pub kind: String,
    pub subject: String,
    pub detail: String,
}

/// Events with from <= ts < to, newest first; only those about `subjects` when given.
pub fn events(conn: &Connection, from: i64, to: i64, subjects: &[String], limit: i64) -> Result<Vec<EventOut>> {
    let mut sql = String::from("SELECT ts, kind, subject, detail FROM events WHERE ts >= ? AND ts < ?");
    let mut args: Vec<rusqlite::types::Value> = vec![from.into(), to.into()];
    if !subjects.is_empty() {
        sql.push_str(&format!(" AND subject IN ({})", vec!["?"; subjects.len()].join(",")));
        args.extend(subjects.iter().map(|s| s.clone().into()));
    }
    sql.push_str(" ORDER BY ts DESC, id DESC LIMIT ?");
    args.push(limit.into());
    let mut st = conn.prepare(&sql)?;
    let rows = st.query_map(params_from_iter(args), |r| {
        Ok(EventOut { ts: r.get(0)?, kind: r.get(1)?, subject: r.get(2)?, detail: r.get(3)? })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

/// Oldest time with data in the database. Hourly and daily points start at the top of their hour or day:
/// the finer table is preferred when it covers the same period.
pub fn first_ts(conn: &Connection) -> Result<Option<i64>> {
    let min = |table: &str| -> Result<Option<i64>> {
        Ok(conn.query_row(&format!("SELECT min(ts) FROM {table}"), [], |r| r.get(0))?)
    };
    let (d, h, m) = (min("d1")?, min("h1")?, min("m1")?);
    let first = match (d, h, m) {
        (d, h, Some(m)) if h.is_none_or(|h| m < h + 3600) && d.is_none_or(|d| m < d + 86400) => Some(m),
        (d, Some(h), _) if d.is_none_or(|d| h < d + 86400) => Some(h),
        (d, h, m) => d.or(h).or(m),
    };
    Ok(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;

    #[test]
    fn steps() {
        assert_eq!(choose_step(3600, 800, 10), 10);
        assert_eq!(choose_step(6 * 3600, 800, 10), 30);
        assert_eq!(choose_step(86400, 800, 10), 120);
        assert_eq!(choose_step(7 * 86400, 800, 10), 900);
        assert_eq!(choose_step(365 * 86400, 800, 10), 43200);
        assert_eq!(choose_step(3600, 800, 15), 30); // 10 and 20 are not multiples of 15
    }

    #[test]
    fn merges_database_and_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("monipi.db");
        let t0 = 1_800_001_234 - 1_800_001_234 % 3600;
        let mut st = Store::open(&path, 1).unwrap();
        let live = Live::new(6);
        // Two hours of samples every 10 s: cpu = minute number.
        for i in 0..720 {
            let ts = t0 + i * 10;
            let s = vec![("sys.cpu".to_string(), (i / 6) as f64)];
            st.add(ts, &s).unwrap();
            live.push(ts, &s, st.written_until(), &[], &[]);
        }
        st.rollup(t0 + 7200, 90).unwrap();
        let conn = Store::open_read_only(&path).unwrap();
        let keys = vec!["sys.cpu".to_string(), "nothing".to_string()];

        // One-minute buckets: from the database, except the last minute (still in memory).
        let out = series(&conn, &live, &keys, t0, t0 + 7200, 60, 10).unwrap();
        assert_eq!(out.ts.len(), 120);
        assert_eq!(out.series[0].mean[0], Some(0.0));
        assert_eq!(out.series[0].mean[119], Some(119.0));
        assert!(out.series[1].mean.iter().all(|v| v.is_none()));

        // Hourly buckets: the first hour from h1, the second from m1 and memory.
        let out = series(&conn, &live, &keys, t0, t0 + 7200, 3600, 10).unwrap();
        assert_eq!(out.series[0].mean, vec![Some(29.5), Some(89.5)]);
        assert_eq!(out.series[0].lo, vec![Some(0.0), Some(60.0)]);
        assert_eq!(out.series[0].hi, vec![Some(59.0), Some(119.0)]);

        // 30 s buckets but nothing in memory (MoniPI just restarted): one-minute points fill both halves.
        let empty = Live::new(6);
        let out = series(&conn, &empty, &keys, t0, t0 + 300, 30, 10).unwrap();
        assert_eq!(out.series[0].mean, vec![Some(0.0), Some(0.0), Some(1.0), Some(1.0), Some(2.0), Some(2.0), Some(3.0), Some(3.0), Some(4.0), Some(4.0)]);

        // Raw 10 s buckets from memory.
        let out = series(&conn, &live, &keys, t0 + 7140, t0 + 7200, 10, 10).unwrap();
        assert_eq!(out.series[0].mean, vec![Some(119.0); 6]);

        st.add_events(vec![crate::collector::Event::new(t0 + 5, "service", "plex", "x")]).unwrap();
        assert_eq!(events(&conn, t0, t0 + 10, &[], 10).unwrap().len(), 1);
        assert_eq!(events(&conn, t0, t0 + 10, &["jukepi".to_string()], 10).unwrap().len(), 0);
        assert_eq!(first_ts(&conn).unwrap(), Some(t0));
    }
}
