// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports example_test.go: each Go Example becomes a test that builds the same
//! output and compares it with the Go `// Output:` block verbatim.

use std::fmt::Write;
use std::time::Duration;

use runi_drift::{Cusum, Decayed, Signal, Time};

// ports example_test.go: Example
#[test]
fn example() {
    let latency = [
        21.0, 19.0, 22.0, 18.0, 20.0, 21.0, 17.0, 20.0, 23.0, 19.0, 20.0, 18.0, // in control
        24.0, 22.0, 23.0, 25.0, 21.0, 24.0, 23.0, 22.0, 24.0, 25.0, // +3 ms from sample 13
    ];
    let mut c = Cusum::with_defaults(20.0, 2.0).unwrap(); // k = 1, h = 10
    let mut out = String::new();
    for (i, x) in latency.into_iter().enumerate() {
        let s = c.add(x);
        if s != Signal::None {
            writeln!(
                out,
                "sample {}: shift {s}, began at sample {}",
                i + 1,
                c.n() - c.since() + 1
            )
            .unwrap();
            writeln!(out, "upper sum {:.0} over h = 10", c.upper()).unwrap();
            break;
        }
    }
    assert_eq!(
        out,
        "sample 18: shift up, began at sample 13\nupper sum 13 over h = 10\n"
    );
}

// ports example_test.go: ExampleDecayed
#[test]
fn example_decayed() {
    let mut d = Decayed::new(Duration::from_secs(10)).unwrap();
    let start = Time::from_nanos(1_767_225_600_000_000_000);
    let readings = [
        (0u64, "0s", 5_000_000u64),
        (1000, "1s", 5_100_000),
        (3000, "3s", 5_300_000),
        (3000, "3s", 5_300_000), // a duplicate: skipped
        (3500, "3.5s", 5_550_000),
        (7000, "7s", 7_300_000),
        (8000, "8s", 40), // the counter restarted
        (10000, "10s", 1_000_040),
    ];
    let mut out = String::new();
    for (ms, label, total) in readings {
        match d.update(total, start.add(Duration::from_millis(ms))) {
            None => writeln!(out, "t={label}: no rate").unwrap(),
            Some(rate) => writeln!(out, "t={label}: {:.1}% stalled", rate / 1e6 * 100.0).unwrap(),
        }
    }
    writeln!(out, "skipped {} resets {}", d.skipped(), d.resets()).unwrap();
    assert_eq!(
        out,
        "t=0s: no rate
t=1s: 10.0% stalled
t=3s: 10.0% stalled
t=3s: no rate
t=3.5s: 12.0% stalled
t=7s: 23.2% stalled
t=8s: no rate
t=10s: 28.0% stalled
skipped 1 resets 1
"
    );
}
