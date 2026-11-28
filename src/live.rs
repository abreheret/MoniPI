//! What the collector shares with the web server: the last hours of samples in memory (for live charts and
//! for the minutes not written to the database yet), the latest sample, and a channel for live updates.

use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use crate::collector::Event;

/// Sent to live subscribers when MoniPI stops, so that their streams end.
pub const BYE: &str = "bye";

pub struct Live {
    inner: Mutex<Inner>,
    /// Live updates, as JSON (one message per sample).
    pub tx: broadcast::Sender<Arc<str>>,
    keep_secs: i64,
}

#[derive(Default)]
struct Inner {
    /// key -> (ts, value), oldest first, `keep_secs` long.
    ring: HashMap<String, VecDeque<(u32, f32)>>,
    latest_ts: i64,
    latest: Vec<(String, f64)>,
    /// Text facts (the VPN's public address...), latest values.
    info: Vec<(String, String)>,
    /// One-minute points before this time are in the database; later samples exist only here.
    written_until: i64,
    first_ts: Option<i64>,
}

pub fn tidy(v: f64) -> f64 {
    if v.abs() >= 1000.0 {
        v.round()
    } else {
        (v * 1000.0).round() / 1000.0
    }
}

impl Live {
    pub fn new(keep_hours: u32) -> Arc<Live> {
        let (tx, _) = broadcast::channel(16);
        Arc::new(Live { inner: Mutex::new(Inner::default()), tx, keep_secs: keep_hours as i64 * 3600 })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Called by the collector after each sample.
    pub fn push(&self, ts: i64, samples: &[(String, f64)], written_until: i64, events: &[Event], info: &[(String, String)]) {
        {
            let mut g = self.lock();
            let cutoff = (ts - self.keep_secs).max(0) as u32;
            for (k, v) in samples {
                if !v.is_finite() {
                    continue;
                }
                let q = g.ring.entry(k.clone()).or_default();
                q.push_back((ts as u32, *v as f32));
                while q.front().is_some_and(|(t, _)| *t < cutoff) {
                    q.pop_front();
                }
            }
            g.ring.retain(|_, q| !q.is_empty());
            g.latest_ts = ts;
            g.latest = samples.to_vec();
            g.info = info.to_vec();
            g.written_until = written_until;
            g.first_ts.get_or_insert(ts);
        }
        let msg = json!({ "ts": ts, "values": values_json(samples), "events": events_json(events), "info": info_json(info) });
        let _ = self.tx.send(Arc::from(msg.to_string()));
    }

    pub fn bye(&self) {
        let _ = self.tx.send(Arc::from(BYE));
    }

    pub fn latest_json(&self) -> Value {
        let g = self.lock();
        json!({ "ts": g.latest_ts, "values": values_json(&g.latest), "info": info_json(&g.info) })
    }

    pub fn written_until(&self) -> i64 {
        self.lock().written_until
    }

    /// First time held in memory (samples before it are only in the database).
    pub fn ring_start(&self) -> i64 {
        let g = self.lock();
        g.ring.values().filter_map(|q| q.front().map(|(t, _)| *t as i64)).min().or(g.first_ts).unwrap_or(i64::MAX)
    }

    /// Samples of `keys` with from <= ts < to.
    pub fn rows(&self, keys: &[String], from: i64, to: i64, mut f: impl FnMut(&str, i64, f64)) {
        let g = self.lock();
        for k in keys {
            if let Some(q) = g.ring.get(k) {
                for &(t, v) in q {
                    let t = t as i64;
                    if t >= from && t < to {
                        f(k, t, v as f64);
                    }
                }
            }
        }
    }
}

fn values_json(samples: &[(String, f64)]) -> Value {
    let mut m = Map::new();
    for (k, v) in samples {
        if v.is_finite() {
            m.insert(k.clone(), json!(tidy(*v)));
        }
    }
    Value::Object(m)
}

fn info_json(info: &[(String, String)]) -> Value {
    Value::Object(info.iter().map(|(k, v)| (k.clone(), Value::String(v.clone()))).collect())
}

pub fn events_json(events: &[Event]) -> Value {
    Value::Array(
        events
            .iter()
            .map(|e| json!({ "ts": e.ts, "kind": e.kind, "subject": e.subject, "detail": e.detail }))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_keeps_hours_and_publishes() {
        let live = Live::new(1);
        for i in 0..400 {
            live.push(1_800_000_000 + i * 10, &[("sys.cpu".into(), i as f64)], 1_800_000_000, &[], &[]);
        }
        let mut rx = live.tx.subscribe();
        live.push(1_800_004_000, &[("sys.cpu".into(), 400.0)], 1_800_000_000, &[], &[]);
        let mut n = 0;
        live.rows(&["sys.cpu".into()], 0, i64::MAX, |_, _, _| n += 1);
        assert_eq!(n, 361); // one hour of 10 s samples, both ends included
        assert_eq!(live.ring_start(), 1_800_000_400);
        assert_eq!(live.latest_json()["values"]["sys.cpu"], json!(400.0));
        assert!(rx.try_recv().unwrap().contains("\"sys.cpu\""));
        assert_eq!(tidy(1.23456), 1.235);
        assert_eq!(tidy(123456.7), 123457.0);
    }
}
