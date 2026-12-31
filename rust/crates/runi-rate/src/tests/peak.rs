// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ports peak_test.go

use std::time::Duration;

use super::{SEC, T0};
use crate::Peak;

// ports peak_test.go: TestPeak
#[test]
fn peak() {
    let mut p = Peak::default();
    assert!(p.max().is_nan() && p.at().is_zero() && p.n() == 0);
    // A first value below zero is still the peak: no implicit 0 to beat.
    p.add(-5.0, T0);
    assert!(p.max() == -5.0 && p.at() == T0);
    p.add(3.0, T0.add(SEC));
    p.add(1.0, T0.add(2 * SEC));
    p.add(3.0, T0.add(3 * SEC)); // a tie keeps the first
    p.add(f64::NAN, T0.add(4 * SEC));
    p.add(f64::INFINITY, T0.add(5 * SEC));
    assert!(
        p.max() == 3.0 && p.at() == T0.add(SEC) && p.n() == 4 && p.skipped() == 2,
        "{p:?}"
    );
    // Times need not increase: a larger value with an earlier time wins.
    let hour_ago = T0.sub(Duration::from_secs(3600));
    p.add(10.0, hour_ago);
    assert!(p.max() == 10.0 && p.at() == hour_ago);
    p.reset();
    assert!(p.max().is_nan() && p.at().is_zero() && p.n() == 0 && p.skipped() == 0);
    p.add(-1.0, T0);
    assert_eq!(p.max(), -1.0, "after reset the first value is the peak");
}
