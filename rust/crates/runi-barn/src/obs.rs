// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Observability for barn: structured
//! JSON-line events, a flight recorder, a Prometheus text registry. Hand
//! written (no `tracing`) and small: `obs::event!`, `obs::counter!`,
//! [`Histogram`].
//!
//! Events are one JSON object per line on stderr with fields in this order:
//! `ts`, `level`, `component`, `event`, `msg`, then the event's own fields.
//! The 10,000 newest events (every level, even those the filter drops from
//! stderr) are kept in a ring and can be read with [`flight_recorder`] or
//! dumped with [`dump_flight_recorder`]. Nothing here ever receives row keys,
//! payloads, keys or tokens: call sites pass identifiers, counts and codes.
//!
//! The level filter is `BARN_LOG`, for example `info,barn.group=debug`, and
//! can be changed at runtime with [`set_filter`].
//!
//! Limits, stated: stderr is written synchronously under a lock (there is no
//! bounded async queue yet), so `barn_log_dropped_total` is exported but stays
//! 0; the sink of a slow reader can therefore slow a commit.

#![allow(dead_code)] // private module: some helpers are used only by tests

use std::collections::{BTreeMap, VecDeque};
use std::fmt::Write as _;
use std::sync::{Mutex, OnceLock, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Event severity, ascending.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Protocol messages.
    Trace,
    /// Per-request decisions.
    Debug,
    /// State transitions and lifecycle.
    Info,
    /// Degraded but served.
    Warn,
    /// An operation failed; a person must look.
    Error,
}

impl Level {
    fn as_str(self) -> &'static str {
        match self {
            Level::Trace => "trace",
            Level::Debug => "debug",
            Level::Info => "info",
            Level::Warn => "warn",
            Level::Error => "error",
        }
    }

    fn parse(s: &str) -> Option<Level> {
        Some(match s.trim() {
            "trace" => Level::Trace,
            "debug" => Level::Debug,
            "info" => Level::Info,
            "warn" => Level::Warn,
            "error" => Level::Error,
            _ => return None,
        })
    }
}

/// One event field value.
#[derive(Debug, Clone)]
pub enum Field {
    /// A signed integer.
    I(i64),
    /// An unsigned integer.
    U(u64),
    /// A string (cut to 512 characters).
    S(String),
    /// A boolean.
    B(bool),
}

impl From<i64> for Field {
    fn from(v: i64) -> Self {
        Field::I(v)
    }
}
impl From<u64> for Field {
    fn from(v: u64) -> Self {
        Field::U(v)
    }
}
impl From<usize> for Field {
    fn from(v: usize) -> Self {
        Field::U(v as u64)
    }
}
impl From<u32> for Field {
    fn from(v: u32) -> Self {
        Field::U(u64::from(v))
    }
}
impl From<bool> for Field {
    fn from(v: bool) -> Self {
        Field::B(v)
    }
}
impl From<&str> for Field {
    fn from(v: &str) -> Self {
        Field::S(v.to_owned())
    }
}
impl From<String> for Field {
    fn from(v: String) -> Self {
        Field::S(v)
    }
}
impl From<&String> for Field {
    fn from(v: &String) -> Self {
        Field::S(v.clone())
    }
}

/// Emits one event. See the module docs.
macro_rules! event {
    ($lvl:expr, $comp:expr, $ev:expr, $msg:expr $(, $k:ident = $v:expr)* $(,)?) => {
        $crate::obs::emit(
            $lvl, $comp, $ev, $msg,
            &[$((stringify!($k), $crate::obs::Field::from($v))),*],
        )
    };
}
pub(crate) use event;

/// Adds to a counter: `counter!("barn_mt_tx_total", "outcome" => "committed")`.
macro_rules! counter {
    ($name:expr $(, $k:expr => $v:expr)* $(,)?) => {
        $crate::obs::count($name, &[$(($k, $v)),*], 1)
    };
}
pub(crate) use counter;

const RING_CAP: usize = 10_000;
const FIELD_MAX: usize = 512;

struct Filter {
    default: Level,
    overrides: Vec<(String, Level)>,
}

fn filter() -> &'static RwLock<Filter> {
    static F: OnceLock<RwLock<Filter>> = OnceLock::new();
    F.get_or_init(|| RwLock::new(parse_filter(&std::env::var("BARN_LOG").unwrap_or_default())))
}

fn parse_filter(spec: &str) -> Filter {
    let mut f = Filter {
        default: Level::Info,
        overrides: Vec::new(),
    };
    for part in spec.split(',').filter(|p| !p.trim().is_empty()) {
        match part.split_once('=') {
            Some((c, l)) => {
                if let Some(l) = Level::parse(l) {
                    f.overrides.push((c.trim().to_owned(), l));
                }
            }
            None => {
                if let Some(l) = Level::parse(part) {
                    f.default = l;
                }
            }
        }
    }
    f
}

/// Replaces the stderr level filter (`BARN_LOG` syntax) at runtime.
pub fn set_filter(spec: &str) {
    *filter().write().unwrap_or_else(PoisonError::into_inner) = parse_filter(spec);
}

fn enabled(level: Level, component: &str) -> bool {
    let f = filter().read().unwrap_or_else(PoisonError::into_inner);
    let mut min = f.default;
    let mut best = 0usize;
    for (c, l) in &f.overrides {
        if component.starts_with(c.as_str()) && c.len() >= best {
            best = c.len();
            min = *l;
        }
    }
    level >= min
}

fn ring() -> &'static Mutex<VecDeque<String>> {
    static R: OnceLock<Mutex<VecDeque<String>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(VecDeque::with_capacity(RING_CAP)))
}

/// RFC 3339 UTC with microseconds.
fn rfc3339(t: SystemTime) -> String {
    let d = t.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = d.as_secs();
    let (days, rem) = ((secs / 86_400) as i64, secs % 86_400);
    // Howard Hinnant's civil-from-days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:06}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60,
        d.subsec_micros()
    )
}

fn json_str(out: &mut String, s: &str) {
    out.push('"');
    for (n, c) in s.chars().enumerate() {
        if n >= FIELD_MAX {
            out.push_str("...");
            break;
        }
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Emits an event: always into the flight recorder, to stderr when the filter
/// allows it. Prefer the `event!` macro.
pub fn emit(level: Level, component: &str, event: &str, msg: &str, fields: &[(&str, Field)]) {
    let mut line = String::with_capacity(192);
    let _ = write!(
        line,
        "{{\"ts\":\"{}\",\"level\":\"",
        rfc3339(SystemTime::now())
    );
    line.push_str(level.as_str());
    line.push_str("\",\"component\":");
    json_str(&mut line, component);
    line.push_str(",\"event\":");
    json_str(&mut line, event);
    line.push_str(",\"msg\":");
    json_str(&mut line, msg);
    for (k, v) in fields {
        line.push(',');
        json_str(&mut line, k);
        line.push(':');
        match v {
            Field::I(n) => {
                let _ = write!(line, "{n}");
            }
            Field::U(n) => {
                let _ = write!(line, "{n}");
            }
            Field::B(b) => line.push_str(if *b { "true" } else { "false" }),
            Field::S(s) => json_str(&mut line, s),
        }
    }
    line.push('}');
    if enabled(level, component) {
        write_stderr(&line);
    }
    let mut r = ring().lock().unwrap_or_else(PoisonError::into_inner);
    if r.len() == RING_CAP {
        r.pop_front();
    }
    r.push_back(line);
}

#[cfg(not(test))]
fn write_stderr(line: &str) {
    use std::io::Write;
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(line.as_bytes());
    let _ = e.write_all(b"\n");
}

#[cfg(test)]
fn write_stderr(_line: &str) {}

/// The flight recorder, oldest first.
pub fn flight_recorder() -> Vec<String> {
    ring()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .cloned()
        .collect()
}

/// Writes the flight recorder to stderr as one `flight_recorder_dump` block
/// (call it on a fatal error, or from a SIGUSR1 handler).
pub fn dump_flight_recorder() {
    let events = flight_recorder();
    let mut block = String::from("{\"event\":\"flight_recorder_dump\",\"events\":[");
    block.push_str(&events.join(","));
    block.push_str("]}");
    write_stderr(&block);
}

// ── metrics ─────────────────────────────────────────────────────────────────

/// Fixed histogram buckets, seconds.
pub const BUCKETS: [f64; 10] = [0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 5.0];

/// A histogram with fixed buckets.
#[derive(Debug, Clone, Default)]
pub struct Histogram {
    counts: [u64; 10],
    count: u64,
    sum: f64,
}

impl Histogram {
    /// Records one observation in seconds.
    pub fn observe(&mut self, secs: f64) {
        for (i, b) in BUCKETS.iter().enumerate() {
            if secs <= *b {
                self.counts[i] += 1;
            }
        }
        self.count += 1;
        self.sum += secs;
    }
}

#[derive(Default)]
struct Registry {
    counters: BTreeMap<String, u64>,
    gauges: BTreeMap<String, i64>,
    hist: BTreeMap<String, Histogram>,
}

fn registry() -> &'static Mutex<Registry> {
    static R: OnceLock<Mutex<Registry>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Registry::default()))
}

fn series(name: &str, labels: &[(&str, &str)]) -> String {
    if labels.is_empty() {
        return name.to_owned();
    }
    let mut s = String::from(name);
    s.push('{');
    for (i, (k, v)) in labels.iter().enumerate() {
        if i > 0 {
            s.push(',');
        }
        let _ = write!(
            s,
            "{k}=\"{}\"",
            v.replace('\\', "\\\\").replace('"', "\\\"")
        );
    }
    s.push('}');
    s
}

/// Adds `n` to a counter series. Prefer the `counter!` macro.
pub fn count(name: &str, labels: &[(&str, &str)], n: u64) {
    let mut r = registry().lock().unwrap_or_else(PoisonError::into_inner);
    *r.counters.entry(series(name, labels)).or_insert(0) += n;
}

/// Sets a gauge.
pub fn gauge(name: &str, v: i64) {
    registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .gauges
        .insert(name.to_owned(), v);
}

/// Records a duration into the named histogram.
pub fn observe(name: &str, d: Duration) {
    registry()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .hist
        .entry(name.to_owned())
        .or_default()
        .observe(d.as_secs_f64());
}

/// The registry in Prometheus text exposition format.
pub fn metrics_text() -> String {
    let r = registry().lock().unwrap_or_else(PoisonError::into_inner);
    let mut out = String::new();
    let mut last = "";
    for (k, v) in &r.counters {
        let base = k.split('{').next().unwrap_or(k);
        if base != last {
            let _ = writeln!(out, "# TYPE {base} counter");
        }
        last = base;
        let _ = writeln!(out, "{k} {v}");
    }
    let _ = writeln!(
        out,
        "# TYPE barn_log_dropped_total counter\nbarn_log_dropped_total 0"
    );
    for (k, v) in &r.gauges {
        let _ = writeln!(out, "# TYPE {k} gauge\n{k} {v}");
    }
    for (k, h) in &r.hist {
        let _ = writeln!(out, "# TYPE {k} histogram");
        for (i, b) in BUCKETS.iter().enumerate() {
            let _ = writeln!(out, "{k}_bucket{{le=\"{b}\"}} {}", h.counts[i]);
        }
        let _ = writeln!(out, "{k}_bucket{{le=\"+Inf\"}} {}", h.count);
        let _ = writeln!(out, "{k}_sum {}\n{k}_count {}", h.sum, h.count);
    }
    out
}
