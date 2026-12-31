// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports example_test.go: each Go Example becomes a test that builds the same
//! output and compares it with the Go `// Output:` block verbatim.

use std::fmt::Write;
use std::time::Duration;

use runi_sustain::{Band, Debounce, Delay, Direction, Edge, Hysteresis, NofM, Slew, Time};

const START: Time = Time::from_nanos(1_767_225_600_000_000_000);

/// Go's time.Duration String for whole and fractional seconds.
fn go_dur(d: Duration) -> String {
    let ns = d.as_nanos();
    if ns == 0 {
        return "0s".into();
    }
    let (s, frac) = (ns / 1_000_000_000, ns % 1_000_000_000);
    if frac == 0 {
        format!("{s}s")
    } else {
        format!("{s}.{}s", format!("{frac:09}").trim_end_matches('0'))
    }
}

/// at.Format("15:04:05") for a time on the day START begins.
fn clock(at: Time) -> String {
    let s = at.since(START) / 1_000_000_000;
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

// ports example_test.go: Example
#[test]
fn example() {
    let mut plain = false;
    let mut h = Hysteresis::new(Direction::High, 90.0, 85.0, Duration::ZERO).unwrap();
    let mut flips = 0;
    let temps = [
        86.0, 88.0, 89.5, 90.2, 89.8, 90.4, 89.6, 90.1, 89.7, 87.0, 84.5, 86.0,
    ];
    let mut out = String::new();
    for (i, x) in temps.into_iter().enumerate() {
        let at = START.add(Duration::from_secs(10 * i as u64));
        if (x >= 90.0) != plain {
            (plain, flips) = (!plain, flips + 1);
        }
        let was = h.active();
        let on = h.update(x, at);
        if on != was {
            writeln!(out, "{}  {x:.1}  hot={on}", clock(at)).unwrap();
        }
    }
    writeln!(
        out,
        "single threshold changed {flips} times; hysteresis {}",
        h.transitions()
    )
    .unwrap();
    assert_eq!(
        out,
        "00:00:30  90.2  hot=true\n00:01:40  84.5  hot=false\nsingle threshold changed 6 times; hysteresis 2\n"
    );
}

// ports example_test.go: ExampleHysteresis
#[test]
fn example_hysteresis() {
    let mut h = Hysteresis::new(Direction::Low, 10.0, 15.0, Duration::from_secs(30)).unwrap();
    let mut out = String::new();
    for (i, free) in [12.0, 8.0, 16.0, 14.0, 17.0].into_iter().enumerate() {
        let at = START.add(Duration::from_secs(10 * i as u64));
        writeln!(
            out,
            "t={:2}s free={free:2.0}%  low={}",
            i * 10,
            h.update(free, at)
        )
        .unwrap();
    }
    writeln!(out, "held {}", h.held()).unwrap();
    assert_eq!(
        out,
        "t= 0s free=12%  low=false
t=10s free= 8%  low=true
t=20s free=16%  low=true
t=30s free=14%  low=true
t=40s free=17%  low=false
held 1
"
    );
}

// ports example_test.go: ExampleDebounce
#[test]
fn example_debounce() {
    let mut d = Debounce::new(
        Delay {
            duration: Duration::from_secs(30),
            readings: 0,
        },
        Delay {
            duration: Duration::ZERO,
            readings: 3,
        },
    );
    let failing = [
        false, true, false, true, true, true, true, false, true, false, false, false,
    ];
    let mut out = String::new();
    for (i, f) in failing.into_iter().enumerate() {
        let at = START.add(Duration::from_secs(10 * i as u64));
        let was = d.active();
        let now = d.update(f, at);
        if now != was {
            writeln!(out, "t={:3}s unhealthy={now}", i * 10).unwrap();
        }
    }
    let end = START.add(Duration::from_secs(10 * (failing.len() as u64 - 1)));
    writeln!(out, "healthy for {}", go_dur(d.in_state(end))).unwrap();
    assert_eq!(
        out,
        "t= 60s unhealthy=true\nt=110s unhealthy=false\nhealthy for 0s\n"
    );
}

// ports example_test.go: ExampleNofM
#[test]
fn example_nofm() {
    let mut w = NofM::new(Direction::High, 250.0, 3, 5).unwrap();
    let mut out = String::new();
    writeln!(out, "escalate on {} of the last {}", w.need(), w.size()).unwrap();
    for (i, ms) in [
        120.0,
        260.0,
        140.0,
        300.0,
        f64::NAN,
        180.0,
        255.0,
        130.0,
        110.0,
        100.0,
    ]
    .into_iter()
    .enumerate()
    {
        let on = w.update(ms, START.add(Duration::from_secs(i as u64)));
        writeln!(out, "{ms:4.0}  {}/{}  escalated={on}", w.count(), w.len()).unwrap();
    }
    assert_eq!(
        out,
        "escalate on 3 of the last 5
 120  0/1  escalated=false
 260  1/2  escalated=false
 140  1/3  escalated=false
 300  2/4  escalated=false
 NaN  2/4  escalated=false
 180  2/5  escalated=false
 255  3/5  escalated=true
 130  2/5  escalated=false
 110  2/5  escalated=false
 100  1/5  escalated=false
"
    );
}

// ports example_test.go: ExampleSlew
#[test]
fn example_slew() {
    let mut s = Slew::new(2.0, 4.0).unwrap();
    let ms = Duration::from_millis;
    let mut out = String::new();
    for (after, target) in [
        (ms(0), 4.0),
        (ms(1000), 20.0),
        (ms(3000), 20.0),
        (ms(3500), 20.0),
        (ms(10000), 20.0),
        (ms(11000), 4.0),
        (ms(12000), 4.0),
        (ms(20000), 4.0),
    ] {
        let o = s.update(target, START.add(after));
        writeln!(
            out,
            "t={:<4} target {target:2.0}  output {o:4.1}  limited={}",
            go_dur(after),
            s.limited()
        )
        .unwrap();
    }
    assert_eq!(
        out,
        "t=0s   target  4  output  4.0  limited=false
t=1s   target 20  output  6.0  limited=true
t=3s   target 20  output 10.0  limited=true
t=3.5s target 20  output 11.0  limited=true
t=10s  target 20  output 20.0  limited=false
t=11s  target  4  output 16.0  limited=true
t=12s  target  4  output 12.0  limited=true
t=20s  target  4  output  4.0  limited=false
"
    );
}

// ports example_test.go: ExampleBand
#[test]
fn example_band() {
    let mut b = Band::new(
        Duration::ZERO,
        &[
            Edge {
                up: 70.0,
                down: 65.0,
            },
            Edge {
                up: 90.0,
                down: 85.0,
            },
        ],
    )
    .unwrap();
    let names = ["normal", "warning", "critical"];
    let mut out = String::new();
    for (i, cpu) in [60.0, 71.0, 68.0, 69.0, 92.0, 88.0, 89.0, 84.0, 66.0, 64.0]
        .into_iter()
        .enumerate()
    {
        let l = b.update(cpu, START.add(Duration::from_secs(60 * i as u64)));
        writeln!(out, "{cpu:3.0}%  {}", names[l]).unwrap();
    }
    assert_eq!(
        out,
        " 60%  normal
 71%  warning
 68%  warning
 69%  warning
 92%  critical
 88%  critical
 89%  critical
 84%  warning
 66%  warning
 64%  normal
"
    );
}
