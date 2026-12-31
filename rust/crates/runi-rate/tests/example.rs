// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports example_test.go: each Go Example becomes a test that builds the same
//! output and compares it with the Go `// Output:` block verbatim.

use std::fmt::Write;
use std::time::Duration;

use runi_rate::{Counter, Time, Window};

/// Go's time.Duration String for the values the examples print.
fn go_dur(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns == 0 {
        return "0s".into();
    }
    let frac = |v: u128, digits: usize| -> String {
        if v == 0 {
            return String::new();
        }
        let s = format!(".{v:0digits$}");
        s.trim_end_matches('0').to_string()
    };
    if ns < 1_000 {
        return format!("{ns}ns");
    }
    if ns < 1_000_000 {
        return format!("{}{}µs", ns / 1_000, frac(ns % 1_000, 3));
    }
    if ns < 1_000_000_000 {
        return format!("{}{}ms", ns / 1_000_000, frac(ns % 1_000_000, 6));
    }
    let (h, rem) = (ns / 3_600_000_000_000, ns % 3_600_000_000_000);
    let (m, rem) = (rem / 60_000_000_000, rem % 60_000_000_000);
    let mut out = String::new();
    if h > 0 {
        write!(out, "{h}h").unwrap();
    }
    if h > 0 || m > 0 {
        write!(out, "{m}m").unwrap();
    }
    write!(
        out,
        "{}{}s",
        rem / 1_000_000_000,
        frac(rem % 1_000_000_000, 9)
    )
    .unwrap();
    out
}

// ports example_test.go: Example
#[test]
fn example() {
    let mut c = Counter::new(32).unwrap();
    let start = Time::from_nanos(1_767_225_600_000_000_000);
    let ms = Duration::from_millis;
    let readings = [
        (Duration::ZERO, 4_294_966_000u64),
        (ms(1000), 4_294_967_000), // +1000
        (ms(2000), 704),           // wrapped: 296 to the top, then 704
        (ms(2000), 900),           // same time: skipped
        (ms(3000), 600),           // fell by 104: a restart
        (ms(3500), 1_100),         // +500 over 0.5 s
        (ms(4500), 5_000_000_000), // above 2^32 − 1: not from this counter
    ];
    let mut out = String::new();
    for (after, total) in readings {
        match c.update(total, start.add(after)) {
            None => writeln!(out, "t={}: no rate", go_dur(after)).unwrap(),
            Some(r) => writeln!(
                out,
                "t={}: +{} over {} = {:.0} B/s",
                go_dur(after),
                r.delta,
                go_dur(r.interval),
                r.per_second
            )
            .unwrap(),
        }
    }
    writeln!(
        out,
        "wraps {} resets {} skipped {} invalid {}",
        c.wraps(),
        c.resets(),
        c.skipped(),
        c.invalid()
    )
    .unwrap();
    assert_eq!(
        out,
        "t=0s: no rate
t=1s: +1000 over 1s = 1000 B/s
t=2s: +1000 over 1s = 1000 B/s
t=2s: no rate
t=3s: no rate
t=3.5s: +500 over 500ms = 1000 B/s
t=4.5s: no rate
wraps 1 resets 1 skipped 1 invalid 1
"
    );
}

// ports example_test.go: ExampleWindow
#[test]
fn example_window() {
    let mut w = Window::new(3).unwrap();
    let mut out = String::new();
    for r in [120.0, 80.0, 95.0, 300.0, f64::NAN, 90.0, 110.0, 105.0] {
        w.add(r);
        writeln!(out, "{r:5.0}  min {:3.0}  max {:3.0}", w.min(), w.max()).unwrap();
    }
    writeln!(out, "skipped {}", w.skipped()).unwrap();
    assert_eq!(
        out,
        "  120  min 120  max 120
   80  min  80  max 120
   95  min  80  max 120
  300  min  80  max 300
  NaN  min  80  max 300
   90  min  90  max 300
  110  min  90  max 300
  105  min  90  max 110
skipped 1
"
    );
}
