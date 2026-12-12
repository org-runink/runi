// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The IDF's logarithm must be Go's to the bit, or a score here and a score
//! from the Go package could differ in the last place. Golden values are
//! math.Float64bits(math.Log(x)) from Go 1.27.4 on amd64.

use crate::go_log;

#[test]
fn go_log_matches_go_bit_for_bit() {
    // No subnormal input: Go's amd64 assembly and its pure-Go fallback disagree
    // there (the assembly does not normalise), and an IDF argument is always
    // at least 1.
    let golden: [(u64, u64); 14] = [
        (0x3ff0000000000000, 0x0),
        (0x3ff8000000000000, 0x3fd9f323ecbf984c),
        (0x4000000000000000, 0x3fe62e42fefa39ef),
        (0x4005bf0a8b145769, 0x3ff0000000000000),
        (0x400a000000000000, 0x3ff2dbc55768deb3),
        (0x4024000000000000, 0x40026bb1bbb55516),
        (0x3fe8000000000000, 0xbfd269621134db92),
        (0x01a56e1fc2f8f359, 0xc085963447f87fb5),
        (0x7e37e43c8800759c, 0x4085963447f87fb5),
        (0x3ff000000006df38, 0x3ddb7cdffffa18d8),
        (0x40bf430000000000, 0x4021f9a301248f54),
        (0x401d555555555555, 0x3fffe0fe73ce8884),
        (0x40c3880000000000, 0x40226bb1bbb55516),
        (0x40fe240c9fbe76c9, 0x40277281cad8a844),
    ];
    for (x, want) in golden {
        let got = go_log(f64::from_bits(x)).to_bits();
        assert_eq!(
            got,
            want,
            "log({}) = {got:#x}, Go {want:#x}",
            f64::from_bits(x)
        );
    }
    assert!(go_log(f64::NAN).is_nan());
    assert!(go_log(-1.0).is_nan());
    assert_eq!(go_log(0.0), f64::NEG_INFINITY);
    assert_eq!(go_log(f64::INFINITY), f64::INFINITY);
}
