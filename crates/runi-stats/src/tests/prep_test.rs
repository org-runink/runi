// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// ports prep_test.go
//
// Go's nil *Standardiser / *MinMaxScaler receivers have no Rust analogue (a
// reference cannot be null); those cases are ported as the Default value,
// which is the unfitted scaler. Go's encoding/json round trip is ported as
// copying the public fields into a Default value, which is exactly what
// json.Unmarshal does to the Go struct: the fields arrive, `fitted` does not.

use super::approx;
use crate::*;

/// What json.Marshal + json.Unmarshal does to a Go Standardiser: only the
/// exported fields survive.
fn decoded_standardiser(s: &Standardiser) -> Standardiser {
    Standardiser {
        mean: s.mean,
        std_dev: s.std_dev,
        ..Standardiser::default()
    }
}

fn decoded_min_max(s: &MinMaxScaler) -> MinMaxScaler {
    MinMaxScaler {
        min: s.min,
        max: s.max,
        ..MinMaxScaler::default()
    }
}

// ports prep_test.go: TestStandardiserRoundTrip
#[test]
fn standardiser_round_trip() {
    let train = [10.0, 12.0, 14.0, 16.0, 18.0];
    let sc = Standardiser::fit(&train);
    let z = sc.transform(&train).unwrap();
    approx(mean(&z), 0.0, 1e-12, "standardised mean");
    approx(std_dev(&z), 1.0, 1e-12, "standardised sd");
    let back = sc.inverse(&z).unwrap();
    for (b, t) in back.iter().zip(train) {
        approx(*b, t, 1e-9, "Inverse");
    }
}

// ports prep_test.go: TestStandardiserUsesTrainingParametersOnTestData
#[test]
fn standardiser_uses_training_parameters_on_test_data() {
    let train = [0.0, 1.0, 2.0, 3.0, 4.0];
    let test = [10.0, 11.0, 12.0];
    let sc = Standardiser::fit(&train);
    let z = sc.transform(&test).unwrap();
    assert!(
        mean(&z).abs() >= 1.0,
        "test data centred on itself (mean {}); the training mean must be used",
        mean(&z)
    );
    let want = (10.0 - sc.mean) / sc.std_dev;
    approx(
        z[0],
        want,
        1e-12,
        "test value scaled by training parameters",
    );
}

// ports prep_test.go: TestStandardiserOnAConstantColumn
#[test]
fn standardiser_on_a_constant_column() {
    let sc = Standardiser::fit(&[7.0, 7.0, 7.0, 7.0]);
    let z = sc.transform(&[7.0, 7.0]).unwrap();
    for (i, v) in z.iter().enumerate() {
        assert!(
            v.is_finite(),
            "z[{i}] = {v}; a constant column must not produce NaN/Inf"
        );
        assert_eq!(*v, 0.0, "z[{i}] want 0 for a constant column");
    }
    assert_eq!(
        sc.std_dev, 1.0,
        "StdDev; want the documented 1 for a constant column"
    );
}

// ports prep_test.go: TestStandardiserNotFitted
#[test]
fn standardiser_not_fitted() {
    let nil_sc = Standardiser::default(); // Go: var nilSc *Standardiser
    assert_eq!(nil_sc.transform(&[1.0]), Err(Error::NotFitted));
    assert_eq!(nil_sc.inverse(&[1.0]), Err(Error::NotFitted));
    let empty = Standardiser::fit(&[]);
    assert_eq!(empty.transform(&[1.0]), Err(Error::NotFitted));
    assert_eq!(empty.inverse(&[1.0]), Err(Error::NotFitted));
}

// ports prep_test.go: TestStandardiserSingleValue
#[test]
fn standardiser_single_value() {
    let sc = Standardiser::fit(&[5.0]);
    let z = sc.transform(&[5.0, 6.0]).unwrap();
    for (i, v) in z.iter().enumerate() {
        assert!(!v.is_nan(), "z[{i}] is NaN after fitting on a single value");
    }
}

// ports prep_test.go: TestMinMaxScaler
#[test]
fn min_max_scaler() {
    let train = [10.0, 20.0, 30.0, 40.0, 50.0];
    let sc = MinMaxScaler::fit(&train);
    let z = sc.transform(&train).unwrap();
    approx(z[0], 0.0, 1e-12, "min maps to 0");
    approx(z[z.len() - 1], 1.0, 1e-12, "max maps to 1");
    approx(z[2], 0.5, 1e-12, "midpoint");
    let back = sc.inverse(&z).unwrap();
    for (b, t) in back.iter().zip(train) {
        approx(*b, t, 1e-9, "MinMax Inverse");
    }
}

// ports prep_test.go: TestMinMaxDoesNotClipOutOfRangeValues
#[test]
fn min_max_does_not_clip_out_of_range_values() {
    let sc = MinMaxScaler::fit(&[0.0, 10.0]);
    let z = sc.transform(&[-5.0, 15.0]).unwrap();
    assert!(
        z[0] < 0.0,
        "below-range value mapped to {}; want < 0, not clipped",
        z[0]
    );
    assert!(
        z[1] > 1.0,
        "above-range value mapped to {}; want > 1, not clipped",
        z[1]
    );
}

// ports prep_test.go: TestMinMaxConstantColumnAndNotFitted
#[test]
fn min_max_constant_column_and_not_fitted() {
    let sc = MinMaxScaler::fit(&[3.0, 3.0, 3.0]);
    let z = sc.transform(&[3.0, 3.0]).unwrap();
    assert!(
        z.iter().all(|&v| v == 0.0),
        "{z:?}; want 0 for a constant column"
    );
    let nil_sc = MinMaxScaler::default(); // Go: var nilSc *MinMaxScaler
    assert_eq!(nil_sc.transform(&[1.0]), Err(Error::NotFitted));
    assert_eq!(nil_sc.inverse(&[1.0]), Err(Error::NotFitted));
    let empty = MinMaxScaler::fit(&[]);
    assert_eq!(empty.transform(&[1.0]), Err(Error::NotFitted));
    assert_eq!(empty.inverse(&[1.0]), Err(Error::NotFitted));
    for v in sc.inverse(&[0.0, 1.0]).unwrap() {
        approx(v, 3.0, 1e-12, "constant Inverse");
    }
}

// ports prep_test.go: TestSplitIndexAndSplit
#[test]
fn split_index_and_split() {
    assert_eq!(split_index(10, 0.8), 8);
    assert_eq!(split_index(10, 0.001), 1);
    assert_eq!(split_index(10, 0.999), 9);
    for (n, frac) in [
        (1, 0.5),
        (0, 0.5),
        (10, 0.0),
        (10, 1.0),
        (10, -0.5),
        (10, f64::NAN),
    ] {
        assert_eq!(split_index(n, frac), 0, "SplitIndex({n},{frac})");
    }
    let x = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
    let (train, test) = split(&x, 0.7).expect("split");
    assert!(
        train.len() == 7 && test.len() == 3,
        "Split sizes = {}/{}; want 7/3",
        train.len(),
        test.len()
    );
    assert!(
        train[0] == 1.0 && train[6] == 7.0 && test[0] == 8.0,
        "Split did not preserve order: train={train:?} test={test:?}"
    );
    assert!(
        split(&x, 0.0).is_none(),
        "Split with an invalid fraction must be None"
    );
}

// ports prep_test.go: TestRollingFoldsOnlyTrainOnThePast
#[test]
fn rolling_folds_only_train_on_the_past() {
    let folds = rolling_folds(100, 4);
    assert_eq!(folds.len(), 4);
    for (i, f) in folds.iter().enumerate() {
        assert_eq!(f.train_start, 0, "fold {i}: expanding windows start at 0");
        assert!(
            f.test_start >= f.train_end,
            "fold {i} validates on data it trained on: {f:?}"
        );
        assert!(
            f.test_end > f.test_start && f.train_end > f.train_start,
            "fold {i} has an empty window: {f:?}"
        );
    }
    for i in 1..folds.len() {
        assert!(
            folds[i].train_end > folds[i - 1].train_end,
            "fold {i} did not expand the training window"
        );
    }
    assert_eq!(folds[folds.len() - 1].test_end, 100);
}

// ports prep_test.go: TestRollingFoldsGuards
// Go's {10, -1} case cannot be expressed: k is a usize.
#[test]
fn rolling_folds_guards() {
    for (n, k) in [(1, 1), (0, 1), (10, 0), (10, 10), (10, 20), (2, 5)] {
        assert!(
            rolling_folds(n, k).is_empty(),
            "RollingFolds({n},{k}) must be empty"
        );
    }
    assert_eq!(rolling_folds(4, 1).len(), 1, "RollingFolds(4,1)");
}

// ports prep_test.go: TestRollingFoldsInvariantHoldsForEveryValidInput
#[test]
fn rolling_folds_invariant_holds_for_every_valid_input() {
    for n in 2..=60 {
        for k in 1..n {
            let folds = rolling_folds(n, k);
            assert_eq!(folds.len(), k, "n={n} k={k}");
            for (i, f) in folds.iter().enumerate() {
                assert!(f.train_end > f.train_start, "n={n} k={k} fold {i}: {f:?}");
                assert!(f.test_end > f.test_start, "n={n} k={k} fold {i}: {f:?}");
                assert!(f.test_start >= f.train_end, "n={n} k={k} fold {i}: {f:?}");
                assert!(f.test_end <= n, "n={n} k={k} fold {i}: {f:?}");
            }
            assert_eq!(folds[folds.len() - 1].test_end, n, "n={n} k={k}");
        }
    }
}

// ports prep_test.go: TestStandardiserReloadsThroughJSON
#[test]
fn standardiser_reloads_through_stored_fields() {
    let fitted = Standardiser::fit(&[1.0, 3.0, 5.0, 7.0, 9.0]);
    let stored = decoded_standardiser(&fitted);
    assert_eq!(
        stored.transform(&[1.0]),
        Err(Error::NotFitted),
        "decoded-only Transform"
    );
    let sc = Standardiser::new(stored.mean, stored.std_dev).unwrap();
    let x = [-2.0, 0.0, 5.0, 12.0];
    let want = fitted.transform(&x).unwrap();
    let got = sc.transform(&x).unwrap();
    assert_eq!(got, want, "reloaded z");
    let back = sc.inverse(&got).unwrap();
    for (b, v) in back.iter().zip(x) {
        approx(*b, v, 1e-12, "reloaded Inverse");
    }
    // The literal from the issue: {"Mean":5,"StdDev":2}.
    let lit = Standardiser {
        mean: 5.0,
        std_dev: 2.0,
        ..Standardiser::default()
    };
    let sc = Standardiser::new(lit.mean, lit.std_dev).unwrap();
    assert_eq!(sc.transform(&[9.0]), Ok(vec![2.0]));
}

// ports prep_test.go: TestStandardiserLiteralAndZeroValue
#[test]
fn standardiser_literal_and_zero_value() {
    let zero = Standardiser::default();
    assert_eq!(zero.transform(&[1.0]), Err(Error::NotFitted));
    assert_eq!(zero.inverse(&[1.0]), Err(Error::NotFitted));
    let lit = Standardiser {
        mean: 5.0,
        std_dev: 2.0,
        ..Standardiser::default()
    };
    assert_eq!(lit.transform(&[1.0]), Err(Error::NotFitted));
    let sc = Standardiser::new(lit.mean, lit.std_dev).unwrap();
    assert_eq!(sc.transform(&[1.0]), Ok(vec![-2.0]));
    let c = Standardiser::fit(&[7.0, 7.0, 7.0]);
    assert!(
        Standardiser::new(c.mean, c.std_dev).is_ok(),
        "constant-column scaler did not reload"
    );
}

// ports prep_test.go: TestNewStandardiserRejects
#[test]
fn new_standardiser_rejects() {
    let (inf, nan) = (f64::INFINITY, f64::NAN);
    for (m, s) in [
        (nan, 1.0),
        (inf, 1.0),
        (-inf, 1.0),
        (0.0, 0.0),
        (0.0, -1.0),
        (0.0, nan),
        (0.0, inf),
    ] {
        assert!(
            matches!(Standardiser::new(m, s), Err(Error::Invalid(_))),
            "NewStandardiser({m}, {s}) want Invalid"
        );
    }
}

// ports prep_test.go: TestMinMaxScalerReloadsThroughJSON
#[test]
fn min_max_scaler_reloads_through_stored_fields() {
    for train in [
        vec![10.0, 20.0, 30.0, 40.0, 50.0],
        vec![3.0, 3.0, 3.0],
        vec![0.0, 0.0],
    ] {
        let fitted = MinMaxScaler::fit(&train);
        let stored = decoded_min_max(&fitted);
        assert_eq!(stored.transform(&[1.0]), Err(Error::NotFitted));
        let sc = MinMaxScaler::new(stored.min, stored.max).unwrap();
        let x = [-5.0, 0.0, 3.0, 25.0, 60.0];
        let want = fitted.transform(&x).unwrap();
        let got = sc.transform(&x).unwrap();
        assert_eq!(got, want, "{train:?}: reloaded z");
        let want_back = fitted.inverse(&want).unwrap();
        let got_back = sc.inverse(&got).unwrap();
        assert_eq!(got_back, want_back, "{train:?}: reloaded Inverse");
    }
}

// ports prep_test.go: TestMinMaxScalerLiteralAndZeroValue
#[test]
fn min_max_scaler_literal_and_zero_value() {
    let zero = MinMaxScaler::default();
    assert_eq!(zero.transform(&[1.0]), Err(Error::NotFitted));
    assert_eq!(zero.inverse(&[1.0]), Err(Error::NotFitted));
    let lit = MinMaxScaler {
        min: 0.0,
        max: 10.0,
        ..MinMaxScaler::default()
    };
    assert_eq!(lit.transform(&[5.0]), Err(Error::NotFitted));
    let sc = MinMaxScaler::new(lit.min, lit.max).unwrap();
    assert_eq!(sc.transform(&[5.0]), Ok(vec![0.5]));
}

// ports prep_test.go: TestNewMinMaxScalerRejects
#[test]
fn new_min_max_scaler_rejects() {
    let (inf, nan) = (f64::INFINITY, f64::NAN);
    for (lo, hi) in [(nan, 1.0), (0.0, nan), (-inf, 1.0), (0.0, inf), (2.0, 1.0)] {
        assert!(
            matches!(MinMaxScaler::new(lo, hi), Err(Error::Invalid(_))),
            "NewMinMaxScaler({lo}, {hi}) want Invalid"
        );
    }
}
