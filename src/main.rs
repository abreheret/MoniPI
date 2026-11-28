//! MoniPI: system and per-service statistics of a Raspberry Pi home server, with a long history.

mod apps;
mod auth;
mod cgroup;
mod collector;
mod config;
mod docker;
mod live;
mod query;
mod status;
mod store;
mod sys;
mod systemd;
mod web;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use collector::{Collector, Event};
use config::Config;
use live::Live;
use store::Store;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const DEFAULT_CONFIG: &str = "/etc/monipi/config.toml";

const USAGE: &str = "\
Usage: monipi [--config FILE] COMMAND

Commands:
  run      collect samples, store them and serve the web page (what the systemd service runs)
  status   show the database: sizes, last minute, last events
  check    check the configuration and print two samples taken one second apart (writes nothing)
  set-password  set the password of the web page's actions (as root; restarts MoniPI)
  version  print the version

The configuration is read from --config, else $MONIPI_CONFIG, else /etc/monipi/config.toml.";

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    STOP.store(true, Ordering::SeqCst);
}

fn main() {
    // Terminal commands end quietly when their output is cut (`monipi status | head`). `run` keeps Rust's
    // default (SIGPIPE ignored): a web client that goes away must not kill the server.
    if !std::env::args().any(|a| a == "run") {
        unsafe {
            libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        }
    }
    let mut args = std::env::args().skip(1);
    let mut config = std::env::var_os("MONIPI_CONFIG").map(PathBuf::from).unwrap_or_else(|| DEFAULT_CONFIG.into());
    let mut command = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--config" | "-c" => match args.next() {
                Some(p) => config = p.into(),
                None => fail("--config needs a file"),
            },
            "-h" | "--help" | "help" => {
                println!("{USAGE}");
                return;
            }
            _ if command.is_none() => command = Some(a),
            _ => fail(&format!("unexpected argument {a:?}\n\n{USAGE}")),
        }
    }
    let result = match command.as_deref() {
        Some("version") => {
            println!("monipi {VERSION}");
            Ok(())
        }
        Some("run") => Config::load(&config).and_then(run),
        Some("status") => Config::load(&config).and_then(|c| status::print_db(&c.db_path)),
        Some("check") => Config::load(&config).and_then(|c| check(&c)),
        Some("set-password") => auth::set_password(&config.with_file_name("secrets.env")),
        Some(other) => Err(format!("unknown command {other:?}\n\n{USAGE}").into()),
        None => Err(USAGE.into()),
    };
    if let Err(e) = result {
        fail(&e.to_string());
    }
}

fn fail(msg: &str) -> ! {
    eprintln!("monipi: {msg}");
    std::process::exit(1);
}

fn now() -> Duration {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()
}

/// Sleeps until the next multiple of `interval` seconds (so samples fall on whole minutes), waking up often
/// enough to see a stop signal. Returns that time, or `None` when asked to stop.
fn wait_next(interval: u64) -> Option<i64> {
    let mut target = (now().as_secs() / interval + 1) * interval;
    loop {
        if STOP.load(Ordering::SeqCst) {
            return None;
        }
        let n = now();
        let t = Duration::from_secs(target);
        if n >= t {
            return Some(target as i64);
        }
        let left = t - n;
        if left > Duration::from_secs(interval + 1) {
            // The clock went back (no RTC on a Pi: NTP sets it after boot): aim again.
            target = (n.as_secs() / interval + 1) * interval;
            continue;
        }
        std::thread::sleep(left.min(Duration::from_millis(250)));
    }
}

fn run(cfg: Config) -> Result<()> {
    unsafe {
        libc::signal(libc::SIGTERM, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
    let mut store = Store::open(&cfg.db_path, cfg.write_every_minutes)?;
    let start = now().as_secs() as i64;
    let mut events = vec![Event::new(start, "monipi", "monipi", format!("started (version {VERSION})"))];
    let btime = std::fs::read_to_string("/proc/stat").ok().and_then(|t| sys::parse_stat(&t).btime);
    if let Some(b) = btime {
        if store.meta("btime")?.as_deref() != Some(b.to_string().as_str()) {
            events.insert(0, Event::new(b, "boot", "pi", "system started"));
            store.set_meta("btime", &b.to_string())?;
        }
    }
    store.add_events(events)?;
    store.rollup(start, cfg.keep_minutes_days)?;
    eprintln!(
        "monipi {VERSION}: {} services, {} disks, a sample every {} s, database {}",
        cfg.services.len(),
        cfg.disks.len(),
        cfg.interval_secs,
        cfg.db_path.display()
    );

    let cfg = Arc::new(cfg);
    let live = Live::new(cfg.live_hours);
    let collector = {
        let (cfg, live) = (cfg.clone(), live.clone());
        std::thread::Builder::new().name("collector".into()).spawn(move || collect(&cfg, store, &live))?
    };
    if !cfg.listen.is_empty() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().max_blocking_threads(4).build()?;
        let stop = async {
            while !STOP.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        };
        // A web server that cannot start (port taken...) must not stop the measurements.
        if let Err(e) = rt.block_on(web::serve(cfg.clone(), live.clone(), start, stop)) {
            eprintln!("web server: {e}");
        }
    }
    collector.join().map_err(|_| "the collector thread panicked")??;
    eprintln!("monipi stopped");
    Ok(())
}

/// The measuring loop, in its own thread: sample, store, share with the web page.
fn collect(cfg: &Config, mut store: Store, live: &Live) -> Result<()> {
    let mut col = Collector::new(cfg);
    let mut failing = false;
    while let Some(ts) = wait_next(cfg.interval_secs) {
        let (samples, events) = col.tick(ts);
        let r = store
            .add_events(events.clone())
            .and(store.add(ts, &samples))
            .and_then(|_| store.rollup(ts, cfg.keep_minutes_days));
        live.push(ts, &samples, store.written_until(), &events, &col.info());
        match r {
            Ok(()) if failing => {
                eprintln!("database writable again");
                failing = false;
            }
            Ok(()) => {}
            // Keep sampling: a full or read-only card can come back.
            Err(e) if !failing => {
                eprintln!("cannot write the database: {e}");
                failing = true;
            }
            Err(_) => {}
        }
    }
    let stopped = store.add_events(vec![Event::new(now().as_secs() as i64, "monipi", "monipi", "stopped")]);
    let flushed = store.flush();
    live.bye();
    stopped.and(flushed)
}

fn check(cfg: &Config) -> Result<()> {
    println!("Configuration OK: a sample every {} s, database {}", cfg.interval_secs, cfg.db_path.display());
    println!("  interfaces: {}", cfg.interfaces.join(", "));
    for d in &cfg.disks {
        println!("  disk {:<10} {}", d.name, d.mount.display());
    }
    for s in &cfg.services {
        let ctr = if s.containers.is_empty() { String::new() } else { format!(" + containers {}", s.containers.join(", ")) };
        println!("  service {:<16} {}{ctr}", s.name, s.unit);
    }
    let mut col = Collector::new(cfg);
    let t = now().as_secs() as i64;
    col.tick(t);
    std::thread::sleep(Duration::from_secs(1));
    let (samples, events) = col.tick(t + 1);
    println!("\nSample ({} values):", samples.len());
    status::print_samples(&samples);
    if !events.is_empty() {
        println!("\nEvents:");
        status::print_events(&events);
    }
    Ok(())
}
