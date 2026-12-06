//! `ZGX_WAKE_STATS=1`: what wakes the app, counted by source and logged to
//! stderr every ten seconds as rates (`zgx wake-stats: ...`). For finding
//! what keeps an idle app from sleeping; off, each count is one load.
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

const EVERY: Duration = Duration::from_secs(10);

struct Counts {
    since: Instant,
    counts: HashMap<String, u64>,
}

/// Whether wakes are being counted (`ZGX_WAKE_STATS`, read once).
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ZGX_WAKE_STATS").is_some_and(|v| v != "0"))
}

fn counts() -> &'static Mutex<Counts> {
    static COUNTS: OnceLock<Mutex<Counts>> = OnceLock::new();
    COUNTS.get_or_init(|| {
        Mutex::new(Counts {
            since: Instant::now(),
            counts: HashMap::new(),
        })
    })
}

/// Count one wake by `source` (made only while counting).
pub fn count(source: impl FnOnce() -> String) {
    if !enabled() {
        return;
    }
    *counts().lock().unwrap().counts.entry(source()).or_default() += 1;
}

/// Log the rates since the last report, once ten seconds have passed.
pub fn report() {
    if !enabled() {
        return;
    }
    let mut c = counts().lock().unwrap();
    let elapsed = c.since.elapsed();
    if elapsed < EVERY {
        return;
    }
    let mut rows: Vec<_> = c.counts.drain().collect();
    c.since = Instant::now();
    drop(c);
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let seconds = elapsed.as_secs_f64();
    let line: Vec<String> = rows
        .iter()
        .map(|(source, n)| format!("{source}={:.2}/s", *n as f64 / seconds))
        .collect();
    eprintln!("zgx wake-stats: {}", line.join(" "));
}
