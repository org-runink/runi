// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

mod common;

use std::time::Duration;

use common::*;
use runi_budget::*;

/// Go's Duration.String for the spans the example prints.
fn go(d: Duration) -> String {
    let secs = d.as_secs();
    match (secs / 60, secs % 60) {
        (0, s) => format!("{s}s"),
        (m, s) => format!("{m}m{s}s"),
    }
}

// ports example_test.go: Example
#[test]
fn example() {
    let plan = Plan {
        total: s(180),
        margin: s(5),
        min_slice: s(3),
        phases: vec![
            Phase::new("search", 0, s(90), s(0)),
            Phase::new("answer", 1, s(60), s(40)),
        ],
    };
    let c = FakeClock::new();
    let b = must_new(plan, &c);
    let mut out = format!("search may take {}\n", go(b.allowance("search")));
    let (ctx, _) = b.begin(&bg(), "search");
    c.advance(s(150)); // the search is slow and never returns
    out += &format!("answer still gets {}\n", go(b.allowance("answer")));
    for r in b.finalize() {
        out += &format!("{}: {} after {}\n", r.phase.name, r.status, go(r.elapsed));
    }
    ctx.cancel();
    assert_eq!(
        out,
        "search may take 1m30s\nanswer still gets 25s\nsearch: overrun after 2m30s\n"
    );
}
