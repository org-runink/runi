// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's numbers, pinned: what strconv.ParseFloat(s, 64) accepts and returns,
//! and what encoding/json writes for a float64 and a float32. Goldens from Go
//! 1.27.4. Whether a cell is quoted, and whether it reads back as a number,
//! turns on exactly these edges.

use crate::num::{parse_float, push_json_float};

#[test]
fn parse_float_matches_go() {
    // (input, Go's err == nil, math.Float64bits of the result)
    let golden: &[(&str, bool, u64)] = &[
        ("0", true, 0x0),
        ("-0", true, 0x8000000000000000),
        ("+1", true, 0x3ff0000000000000),
        (".5", true, 0x3fe0000000000000),
        ("-.5", true, 0xbfe0000000000000),
        ("+.5", true, 0x3fe0000000000000),
        ("1e10", true, 0x4202a05f20000000),
        ("1E-10", true, 0x3ddb7cdfd9d7bdbb),
        ("-1e+10", true, 0xc202a05f20000000),
        ("0x1p-2", true, 0x3fd0000000000000),
        ("Inf", true, 0x7ff0000000000000),
        ("+Inf", true, 0x7ff0000000000000),
        ("-Inf", true, 0xfff0000000000000),
        ("inf", true, 0x7ff0000000000000),
        ("infinity", true, 0x7ff0000000000000),
        ("NaN", true, 0x7ff8000000000001),
        ("nan", true, 0x7ff8000000000001),
        ("+nan", false, 0x0),
        ("-NaN", false, 0x0),
        ("infin", false, 0x0),
        ("INFINITY", true, 0x7ff0000000000000),
        ("+infinity", true, 0x7ff0000000000000),
        ("1_000", true, 0x408f400000000000),
        ("0x_1p0", true, 0x3ff0000000000000),
        ("0x1_0p0", true, 0x4030000000000000),
        ("0x1__0p0", false, 0x0),
        ("1__0", false, 0x0),
        ("_1", false, 0x0),
        ("1_", false, 0x0),
        ("1_.5", false, 0x0),
        ("01", true, 0x3ff0000000000000),
        ("1.", true, 0x3ff0000000000000),
        ("..", false, 0x0),
        ("", false, 0x0),
        (" 1", false, 0x0),
        ("1 ", false, 0x0),
        ("abc", false, 0x0),
        ("e5", false, 0x0),
        ("-", false, 0x0),
        ("+", false, 0x0),
        ("1e", false, 0x0),
        ("1e+", false, 0x0),
        ("0x1", false, 0x0),
        ("0x", false, 0x0),
        ("0x1.8p1", true, 0x4008000000000000),
        ("0X1P3", true, 0x4020000000000000),
        ("0x1p1024", false, 0x7ff0000000000000),
        ("0x1p1023", true, 0x7fe0000000000000),
        ("0x1.fffffffffffffp1023", true, 0x7fefffffffffffff),
        ("0x1.fffffffffffff8p1023", false, 0x7ff0000000000000),
        ("0x1p-1074", true, 0x1),
        ("0x1p-1075", true, 0x0),
        ("0x1.8p-1075", true, 0x1),
        ("0x1p-1076", true, 0x0),
        ("0x.8p1", true, 0x3ff0000000000000),
        ("0x1.p0", true, 0x3ff0000000000000),
        ("0xp1", false, 0x0),
        ("0x1p+_1", false, 0x0),
        ("0x1p1_0", true, 0x4090000000000000),
        ("1e400", false, 0x7ff0000000000000),
        ("-1e400", false, 0xfff0000000000000),
        ("1e-400", true, 0x0),
        ("1e308", true, 0x7fe1ccf385ebc8a0),
        ("1.7976931348623157e308", true, 0x7fefffffffffffff),
        ("1.7976931348623158e308", true, 0x7fefffffffffffff),
        ("1.7976931348623159e308", false, 0x7ff0000000000000),
        ("4.9e-324", true, 0x1),
        ("2.4e-324", true, 0x0),
        ("2.5e-324", true, 0x1),
        ("123456789012345678901234567890", true, 0x45f8ee90ff6c373e),
        ("0.1", true, 0x3fb999999999999a),
        ("1e-5", true, 0x3ee4f8b588e368f1),
        ("9007199254740993", true, 0x4340000000000000),
        ("1.5e", false, 0x0),
        ("1.5e5x", false, 0x0),
        ("1..5", false, 0x0),
        ("+-1", false, 0x0),
        ("0x1.0000000000000801p0", true, 0x3ff0000000000001),
        ("0x10000000000000001p0", true, 0x43f0000000000000),
        ("0x1fffffffffffff8p0", true, 0x4380000000000000),
    ];
    for &(s, ok, bits) in golden {
        let got = parse_float(s);
        assert_eq!(got.is_some(), ok, "ParseFloat({s:?}) ok");
        if let Some(f) = got {
            if f.is_nan() {
                assert!(f64::from_bits(bits).is_nan(), "{s:?}");
            } else {
                assert_eq!(f.to_bits(), bits, "ParseFloat({s:?}) = {f}");
            }
        }
    }
}

#[test]
fn json_float_text_matches_go() {
    let f64s: &[(u64, &str)] = &[
        (0x3ff0000000000000, "1"),
        (0xbff0000000000000, "-1"),
        (0x3fb999999999999a, "0.1"),
        (0x3ff8000000000000, "1.5"),
        (0xc002000000000000, "-2.25"),
        (0x444b1ae4d6e2ef50, "1e+21"),
        (0x3e7ad7f29abcaf48, "1e-7"),
        (0x444b1ae4d6e2ef4f, "999999999999999900000"),
        (0x4415af1d78b58c40, "100000000000000000000"),
        (0x3eb0c6f7a0b5ed8d, "0.000001"),
        (0x3eb0c2ac1dbbe3d8, "9.99e-7"),
        (0x419d6f3454800000, "123456789.125"),
        (0x1, "5e-324"),
        (0x7fefffffffffffff, "1.7976931348623157e+308"),
        (0x3df12e0be826d695, "2.5e-10"),
        (0x54cb6e83b85f253b, "3e+100"),
        (0x3eb4b3fd5942cd96, "0.000001234"),
        (0x7e37e43c8800759c, "1e+300"),
        (0x4085da6666666666, "699.3"),
        (0x3fd5555555555555, "0.3333333333333333"),
        (0x4340000000000000, "9007199254740992"),
        (0x3ee9e409302678ba, "0.000012345678901234568"),
        (0x3e9d313e3b79fe9f, "4.35e-7"),
    ];
    for &(bits, want) in f64s {
        let mut s = String::new();
        push_json_float(&mut s, f64::from_bits(bits), false);
        assert_eq!(s, want, "{}", f64::from_bits(bits));
    }
    let f32s: &[(u32, &str)] = &[
        (0x3fc00000, "1.5"),
        (0x3dcccccd, "0.1"),
        (0x7f7fffff, "3.4028235e+38"),
        (0x6258d727, "1e+21"),
        (0x33d6bf95, "1e-7"),
        (0x3eaaaaab, "0.33333334"),
        (0x4b800000, "16777216"),
        (0x1, "1e-45"),
        (0x3627c5ac, "0.0000025"),
        (0x6256ac0a, "990000000000000000000"),
    ];
    for &(bits, want) in f32s {
        let mut s = String::new();
        push_json_float(&mut s, f64::from(f32::from_bits(bits)), true);
        assert_eq!(s, want, "{}", f32::from_bits(bits));
    }
}
