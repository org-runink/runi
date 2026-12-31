// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports mad_test.go

use crate::mad;

// ports mad_test.go: TestMAD
#[test]
fn mad_table() {
    for (name, input, want) in [
        ("odd", vec![1.0, 2.0, 3.0, 4.0, 5.0], 1.0),
        ("even", vec![1.0, 2.0, 3.0, 4.0], 1.0),
        ("no spread", vec![7.0, 7.0, 7.0], 0.0),
        ("outlier resistant", vec![1.0, 2.0, 3.0, 4.0, 1000.0], 1.0),
        ("single", vec![42.0], 0.0),
    ] {
        let got = mad(&input);
        assert_eq!(got, want, "{name}: MAD({input:?})");
    }
}

// ports mad_test.go: TestMADOfNothingIsNaN
#[test]
fn mad_of_nothing_is_nan() {
    assert!(mad(&[]).is_nan(), "MAD(empty) must be NaN");
    let empty: Vec<f64> = Vec::new();
    assert!(mad(&empty).is_nan(), "MAD(empty vec) must be NaN");
}

// ports mad_test.go: TestMADPropagatesNaN
#[test]
fn mad_propagates_nan() {
    assert!(
        mad(&[1.0, 2.0, 3.0, 4.0, 5.0, f64::NAN]).is_nan(),
        "MAD with a NaN must not silently drop the value"
    );
    assert!(mad(&[f64::NAN, f64::NAN]).is_nan(), "MAD(all NaN)");
}
