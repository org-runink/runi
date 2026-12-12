// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::super::{classical, decompose};
use super::opts;

/// dailyOrders from example_test.go.
fn daily_orders() -> Vec<f64> {
    let weekly = [-8.0, -2.0, 3.0, 5.0, 6.0, 4.0, -8.0];
    let mut seed = 7u64;
    (0..56)
        .map(|i| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            let noise = (seed >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0;
            100.0 + 0.5 * i as f64 + weekly[i % 7] + noise
        })
        .collect()
}

fn fmt1(v: &[f64]) -> String {
    let parts: Vec<String> = v.iter().map(|x| format!("{x:.1}")).collect();
    format!("[{}]", parts.join(" "))
}

// ports example_test.go: Example (its Output: lines, asserted)
#[test]
fn example() {
    let d = decompose(&daily_orders(), opts(0, 0, -1)).expect("decompose");
    assert_eq!(format!("period: {}", d.period), "period: 7");
    assert_eq!(
        fmt1(&d.forecast(7)),
        "[119.6 126.6 131.9 134.2 135.7 134.3 123.0]"
    );
}

// ports example_test.go: ExampleClassical
#[test]
fn example_classical() {
    let d = classical(&daily_orders(), 7).expect("classical");
    assert_eq!(fmt1(&d.seasonal[..7]), "[-8.2 -1.8 3.0 4.9 5.9 4.0 -7.6]");
}
