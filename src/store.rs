//! SQLite storage: one-minute points (mean, low, high) kept `keep_minutes_days` days, hourly and daily points
//! forever, and events.
//!
//! Points are keyed by (ts, series): minutes are appended at the end of the table, so a write touches a few
//! pages, not one page per series. Complete minutes also wait in memory and are written `write_every`
//! at a time, in one transaction: a page is then written once full instead of being rewritten every minute.
//! Both spare the SD card. A clean stop writes everything; a crash loses at most those minutes.
//!
//! Daily points (UTC days) are keyed by (series, ts) instead: they are written once a day, and a chart of
//! one metric over years then reads only that metric's rows. Events are written at once (they are rare).

use rusqlite::{params, Connection, OpenFlags, OptionalExtension};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use crate::collector::Event;
use crate::Result;

const SCHEMA: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
CREATE TABLE IF NOT EXISTS series (id INTEGER PRIMARY KEY, key TEXT NOT NULL UNIQUE);
CREATE TABLE IF NOT EXISTS m1 (
    ts INTEGER NOT NULL, series INTEGER NOT NULL, mean REAL NOT NULL, lo REAL NOT NULL, hi REAL NOT NULL,
    PRIMARY KEY (ts, series)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS h1 (
    ts INTEGER NOT NULL, series INTEGER NOT NULL, mean REAL NOT NULL, lo REAL NOT NULL, hi REAL NOT NULL,
    PRIMARY KEY (ts, series)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS d1 (
    series INTEGER NOT NULL, ts INTEGER NOT NULL, mean REAL NOT NULL, lo REAL NOT NULL, hi REAL NOT NULL,
    PRIMARY KEY (series, ts)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY, ts INTEGER NOT NULL, kind TEXT NOT NULL, subject TEXT NOT NULL, detail TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS events_ts ON events (ts);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
";

#[derive(Clone, Copy, Debug)]
struct Acc {
    sum: f64,
    n: u32,
    lo: f64,
    hi: f64,
}

pub struct Store {
    conn: Connection,
    ids: HashMap<String, i64>,
    /// Minutes not written yet: minute -> series -> samples. The last one is the current minute.
    pending: BTreeMap<i64, HashMap<i64, Acc>>,
    events: Vec<Event>,
    /// Complete minutes kept in memory before they are written.
    write_every: usize,
}

impl Store {
    pub fn open(path: &Path, write_every_minutes: u32) -> Result<Store> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute_batch(SCHEMA)?;
        let mut ids = HashMap::new();
        {
            let mut st = conn.prepare("SELECT key, id FROM series")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
            for row in rows {
                let (k, id) = row?;
                ids.insert(k, id);
            }
        }
        Ok(Store {
            conn,
            ids,
            pending: BTreeMap::new(),
            events: Vec::new(),
            write_every: write_every_minutes.max(1) as usize,
        })
    }

    /// Read-only connection, for `monipi status` (and later the web pages).
    pub fn open_read_only(path: &Path) -> Result<Connection> {
        let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        Ok(conn)
    }

    fn series_id(&mut self, key: &str) -> Result<i64> {
        if let Some(&id) = self.ids.get(key) {
            return Ok(id);
        }
        self.conn.execute("INSERT OR IGNORE INTO series (key) VALUES (?1)", [key])?;
        let id: i64 = self.conn.query_row("SELECT id FROM series WHERE key = ?1", [key], |r| r.get(0))?;
        self.ids.insert(key.to_string(), id);
        Ok(id)
    }

    /// Adds the samples taken at `ts`. Once `write_every` complete minutes wait in memory, they are written.
    pub fn add(&mut self, ts: i64, samples: &[(String, f64)]) -> Result<()> {
        let minute = ts - ts.rem_euclid(60);
        let complete = self.pending.range(..minute).count();
        let result = if complete >= self.write_every { self.write(Some(minute)) } else { Ok(()) };
        for (key, v) in samples {
            if !v.is_finite() {
                continue;
            }
            let id = self.series_id(key)?;
            let a = self.pending.entry(minute).or_default().entry(id).or_insert(Acc { sum: 0.0, n: 0, lo: *v, hi: *v });
            a.sum += v;
            a.n += 1;
            a.lo = a.lo.min(*v);
            a.hi = a.hi.max(*v);
        }
        result
    }

    /// Writes events at once (on failure they wait for the next write).
    pub fn add_events(&mut self, events: Vec<Event>) -> Result<()> {
        if events.is_empty() && self.events.is_empty() {
            return Ok(());
        }
        self.events.extend(events);
        let events = std::mem::take(&mut self.events);
        let written = (|| -> Result<()> {
            let tx = self.conn.transaction()?;
            {
                let mut se = tx.prepare_cached("INSERT INTO events (ts, kind, subject, detail) VALUES (?1, ?2, ?3, ?4)")?;
                for e in &events {
                    se.execute(params![e.ts, e.kind, e.subject, e.detail])?;
                }
            }
            tx.commit()?;
            Ok(())
        })();
        if written.is_err() {
            self.events = events;
        }
        written
    }

    /// Writes one event with a connection of its own (from the web server, next to the collector's writes).
    pub fn append_event(path: &Path, e: &Event) -> Result<()> {
        let conn = Connection::open(path)?;
        conn.busy_timeout(std::time::Duration::from_secs(5))?;
        conn.execute(
            "INSERT INTO events (ts, kind, subject, detail) VALUES (?1, ?2, ?3, ?4)",
            params![e.ts, e.kind, e.subject, e.detail],
        )?;
        Ok(())
    }

    /// One-minute points before this time are in the database; `i64::MAX` when nothing waits.
    pub fn written_until(&self) -> i64 {
        self.pending.keys().next().copied().unwrap_or(i64::MAX)
    }

    /// Writes everything waiting, the current minute included (when stopping).
    pub fn flush(&mut self) -> Result<()> {
        self.write(None)
    }

    /// Writes the minutes before `before` (all of them if `None`) and the pending events. A minute written
    /// twice (MoniPI restarted within the same minute) is merged with the first write.
    fn write(&mut self, before: Option<i64>) -> Result<()> {
        let batch = match before {
            Some(m) => {
                let rest = self.pending.split_off(&m);
                std::mem::replace(&mut self.pending, rest)
            }
            None => std::mem::take(&mut self.pending),
        };
        let events = std::mem::take(&mut self.events);
        if batch.is_empty() && events.is_empty() {
            return Ok(());
        }
        let written = (|| -> Result<()> {
            let tx = self.conn.transaction()?;
            {
                let mut st = tx.prepare_cached(
                    "INSERT INTO m1 (ts, series, mean, lo, hi) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (ts, series) DO UPDATE SET
                       mean = (mean + excluded.mean) / 2, lo = min(lo, excluded.lo), hi = max(hi, excluded.hi)",
                )?;
                for (minute, accs) in &batch {
                    let mut sorted: Vec<_> = accs.iter().collect();
                    sorted.sort_by_key(|(id, _)| **id);
                    for (id, a) in sorted {
                        st.execute(params![minute, id, a.sum / a.n as f64, a.lo, a.hi])?;
                    }
                }
                let mut se = tx.prepare_cached("INSERT INTO events (ts, kind, subject, detail) VALUES (?1, ?2, ?3, ?4)")?;
                for e in &events {
                    se.execute(params![e.ts, e.kind, e.subject, e.detail])?;
                }
            }
            tx.commit()?;
            Ok(())
        })();
        if written.is_err() {
            // Those points are lost; events are kept for the next attempt.
            let mut kept = events;
            kept.append(&mut self.events);
            self.events = kept;
        }
        written
    }

    /// Computes the hourly points of every complete hour not done yet, then drops the one-minute points
    /// older than `keep_days`. Cheap when there is nothing to do: call it after every sample.
    pub fn rollup(&mut self, now: i64, keep_days: u32) -> Result<()> {
        // Only hours whose minutes are all written: none of them may still wait in memory.
        let written_until = self.pending.keys().next().map_or(now, |m| (*m).min(now));
        let hour = written_until - written_until.rem_euclid(3600);
        let from = match self.meta("h1_done")?.and_then(|v| v.parse::<i64>().ok()) {
            Some(v) => v,
            None => {
                let first: Option<i64> = self.conn.query_row("SELECT min(ts) FROM m1", [], |r| r.get(0))?;
                match first {
                    Some(t) => t - t.rem_euclid(3600),
                    None => hour,
                }
            }
        };
        if from >= hour {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO h1 (ts, series, mean, lo, hi)
             SELECT ts - ts % 3600 AS h, series, avg(mean), min(lo), max(hi) FROM m1
             WHERE ts >= ?1 AND ts < ?2 GROUP BY h, series
             ON CONFLICT (ts, series) DO UPDATE SET mean = excluded.mean, lo = excluded.lo, hi = excluded.hi",
            params![from, hour],
        )?;
        tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('h1_done', ?1)", [hour.to_string()])?;
        tx.execute("DELETE FROM m1 WHERE ts < ?1", [now - keep_days as i64 * 86_400])?;
        // Daily points, from the hourly ones, for every complete UTC day not done yet.
        let day = hour - hour.rem_euclid(86_400);
        let from_day = match tx
            .query_row("SELECT value FROM meta WHERE key = 'd1_done'", [], |r| r.get::<_, String>(0))
            .optional()?
            .and_then(|v| v.parse::<i64>().ok())
        {
            Some(v) => v,
            None => {
                let first: Option<i64> = tx.query_row("SELECT min(ts) FROM h1", [], |r| r.get(0))?;
                first.map_or(day, |t| t - t.rem_euclid(86_400))
            }
        };
        if from_day < day {
            tx.execute(
                "INSERT INTO d1 (series, ts, mean, lo, hi)
                 SELECT series, ts - ts % 86400 AS d, avg(mean), min(lo), max(hi) FROM h1
                 WHERE ts >= ?1 AND ts < ?2 GROUP BY series, d
                 ON CONFLICT (series, ts) DO UPDATE SET mean = excluded.mean, lo = excluded.lo, hi = excluded.hi",
                params![from_day, day],
            )?;
            tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('d1_done', ?1)", [day.to_string()])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self.conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0)).optional()?)
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(key: &str, v: f64) -> (String, f64) {
        (key.to_string(), v)
    }

    #[test]
    fn minutes_hours_and_retention() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub/monipi.db");
        let mut st = Store::open(&path, 1).unwrap();
        let t0 = 1_800_001_234 - 1_800_001_234 % 3600; // an hour start
        // Two minutes of samples, every 10 s.
        for i in 0..12 {
            st.add(t0 + i * 10, &[s("sys.cpu", i as f64), s("sys.temp", 50.0)]).unwrap();
        }
        st.add_events(vec![Event::new(t0, "monipi", "monipi", "started")]).unwrap();
        // The first sample of the next hour writes the last minute.
        st.add(t0 + 3600, &[s("sys.cpu", 100.0)]).unwrap();
        st.rollup(t0 + 3600, 90).unwrap();

        let conn = Store::open_read_only(&path).unwrap();
        let m1: Vec<(i64, f64, f64, f64)> = conn
            .prepare("SELECT ts, mean, lo, hi FROM m1 JOIN series ON id = series WHERE key = 'sys.cpu' ORDER BY ts")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert_eq!(m1, vec![(t0, 2.5, 0.0, 5.0), (t0 + 60, 8.5, 6.0, 11.0)]);
        let h1: (i64, f64, f64, f64) = conn
            .query_row("SELECT ts, mean, lo, hi FROM h1 JOIN series ON id = series WHERE key = 'sys.cpu'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(h1, (t0, 5.5, 0.0, 11.0));
        let events: i64 = conn.query_row("SELECT count(*) FROM events", [], |r| r.get(0)).unwrap();
        assert_eq!(events, 1);

        // Nothing more to roll up in the same hour.
        st.rollup(t0 + 3700, 90).unwrap();
        // Retention: one day later with keep_days = 1, the first hour's minutes go, its hourly point stays.
        st.flush().unwrap();
        st.rollup(t0 + 86_400 + 3600, 1).unwrap();
        let left: i64 = conn.query_row("SELECT count(*) FROM m1 WHERE ts < ?1", [t0 + 3600], |r| r.get(0)).unwrap();
        assert_eq!(left, 0);
        let hours: i64 = conn.query_row("SELECT count(*) FROM h1", [], |r| r.get(0)).unwrap();
        assert!(hours >= 2);
        // The first UTC day is complete: one daily point per series.
        let (days, mean): (i64, f64) = conn
            .query_row("SELECT count(*), max(mean) FROM d1 JOIN series ON id = series WHERE key = 'sys.cpu'", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        assert_eq!(days, 1);
        assert!(mean > 0.0);
    }

    #[test]
    fn minutes_wait_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("monipi.db");
        let mut st = Store::open(&path, 5).unwrap();
        let t0 = 1_800_001_234 - 1_800_001_234 % 3600;
        let count = |path: &Path| -> i64 {
            Store::open_read_only(path).unwrap().query_row("SELECT count(*) FROM m1", [], |r| r.get(0)).unwrap()
        };
        for m in 0..5 {
            st.add(t0 + m * 60, &[s("x", m as f64)]).unwrap();
        }
        assert_eq!(count(&path), 0);
        // The 6th minute starts: the 5 complete ones are written, the 6th waits.
        st.add(t0 + 300, &[s("x", 5.0)]).unwrap();
        assert_eq!(count(&path), 5);
        // An hour is rolled up only once all its minutes are written.
        st.add(t0 + 3600, &[s("x", 9.0)]).unwrap();
        st.rollup(t0 + 3600, 90).unwrap();
        let h1 = |path: &Path| -> i64 {
            Store::open_read_only(path).unwrap().query_row("SELECT count(*) FROM h1", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(h1(&path), 0);
        st.flush().unwrap();
        assert_eq!(count(&path), 7);
        st.rollup(t0 + 3601, 90).unwrap();
        assert_eq!(h1(&path), 1);
    }

    #[test]
    fn restart_in_the_same_minute_merges() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("monipi.db");
        let t = 1_800_001_234 - 1_800_001_234 % 60;
        {
            let mut st = Store::open(&path, 1).unwrap();
            st.add(t, &[s("x", 10.0)]).unwrap();
            st.flush().unwrap();
        }
        let mut st = Store::open(&path, 1).unwrap();
        st.add(t + 30, &[s("x", 20.0), s("y", f64::NAN)]).unwrap();
        st.flush().unwrap();
        st.set_meta("btime", "42").unwrap();
        assert_eq!(st.meta("btime").unwrap().as_deref(), Some("42"));
        let conn = Store::open_read_only(&path).unwrap();
        let (mean, lo, hi): (f64, f64, f64) =
            conn.query_row("SELECT mean, lo, hi FROM m1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!((mean, lo, hi), (15.0, 10.0, 20.0));
    }
}
