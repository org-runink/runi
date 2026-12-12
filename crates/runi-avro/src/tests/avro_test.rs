// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The encoder against the Avro specification's golden bytes, not against the decoder.

use super::*;

#[test]
fn long_is_spec_zigzag_varint() {
    let cases: &[(i64, &str)] = &[
        (0, "00"),
        (-1, "01"),
        (1, "02"),
        (-2, "03"),
        (2, "04"),
        (-64, "7f"),
        (64, "8001"),
        (63, "7e"),
        (-65, "8101"),
        (8192, "808001"),
        (-8193, "818001"),
        (i64::MAX, "feffffffffffffffff01"),
        (i64::MIN, "ffffffffffffffffff01"),
    ];
    for &(v, want) in cases {
        let mut e = Encoder::new();
        e.long(v);
        assert_eq!(hex(e.bytes()), want, "Long({v})");
        let raw = unhex(want);
        let mut r: &[u8] = &raw;
        let got = Decoder::new(&mut r).long().expect("decode spec bytes");
        assert_eq!(got, v, "decoding spec bytes {want}");
    }
}

#[test]
fn string_and_bytes_are_length_prefixed() {
    let mut e = Encoder::new();
    e.string("foo");
    assert_eq!(hex(e.bytes()), "06666f6f");
    let mut e = Encoder::new();
    e.string("é");
    assert_eq!(hex(e.bytes()), "04c3a9", "byte length 2, not rune length 1");
    let mut e = Encoder::new();
    e.string("");
    assert_eq!(hex(e.bytes()), "00");
    let mut e = Encoder::new();
    e.blob(&[0x00, 0xff]);
    assert_eq!(hex(e.bytes()), "0400ff");
}

#[test]
fn bool_is_single_byte() {
    let mut e = Encoder::new();
    e.bool(true);
    e.bool(false);
    assert_eq!(hex(e.bytes()), "0100");
    for (b, want) in [(0x00u8, false), (0x01, true), (0x02, true), (0xff, true)] {
        assert_eq!(dec(&[b]).bool().unwrap(), want, "boolean byte {b:#x}");
    }
}

#[test]
fn float_and_double_are_little_endian_ieee754() {
    let mut e = Encoder::new();
    e.double(1.0);
    assert_eq!(hex(e.bytes()), "000000000000f03f");
    let mut e = Encoder::new();
    e.float(1.0);
    assert_eq!(hex(e.bytes()), "0000803f");
    let mut e = Encoder::new();
    e.double(-2.0);
    assert_eq!(hex(e.bytes()), "00000000000000c0");
}

#[test]
fn optional_string_is_a_union_branch_index() {
    let mut e = Encoder::new();
    e.optional_string(None);
    assert_eq!(hex(e.bytes()), "00");
    let mut e = Encoder::new();
    e.optional_string(Some("hi"));
    assert_eq!(hex(e.bytes()), "02046869");
    let mut e = Encoder::new();
    e.optional_string(Some(""));
    assert_eq!(hex(e.bytes()), "0200", "must differ from null (00)");
    assert_eq!(
        dec(&[0x02, 0x00]).optional_string().unwrap(),
        Some(String::new())
    );
    assert_eq!(dec(&[0x00]).optional_string().unwrap(), None);
}

#[test]
fn float64_array_uses_spec_block_framing() {
    let mut e = Encoder::new();
    e.float64_array(&[]);
    assert_eq!(hex(e.bytes()), "00");
    let mut e = Encoder::new();
    e.float64_array(&[1.0]);
    assert_eq!(hex(e.bytes()), "02000000000000f03f00");
    let mut e = Encoder::new();
    e.float64_matrix(&[vec![1.0], vec![]]);
    assert_eq!(hex(e.bytes()), "0402000000000000f03f000000");
}

#[test]
fn decoder_reads_spec_negative_block_counts() {
    let mut e = Encoder::new();
    e.long(-2);
    e.long(16);
    e.double(1.0);
    e.double(2.0);
    e.long(0);
    let mut r: &[u8] = e.bytes();
    assert_eq!(
        Decoder::new(&mut r).float64_array().unwrap(),
        vec![1.0, 2.0]
    );
}

#[test]
fn decoder_rejects_negative_lengths() {
    let err = dec(&[0x01]).blob().unwrap_err();
    assert!(err.to_string().contains("negative"), "{err}");
}

#[test]
fn decoder_rejects_varint_overflow() {
    let junk = [0xffu8; 32];
    let mut r: &[u8] = &junk;
    let err = Decoder::new(&mut r).long().unwrap_err();
    assert!(err.to_string().contains("overflow"), "{err}");
}

#[test]
fn decoder_reports_truncation_rather_than_returning_zero() {
    let mut r: &[u8] = &[1, 2, 3];
    assert!(Decoder::new(&mut r).double().is_err());
    let mut r: &[u8] = &[1];
    assert!(Decoder::new(&mut r).float().is_err());
    let mut r: &[u8] = &[0x14, b'a', b'b', b'c'];
    assert!(Decoder::new(&mut r).string().is_err());
    let mut r: &[u8] = &[];
    assert!(Decoder::new(&mut r).bool().is_err());
}

//
// A Rust String is UTF-8. The
// non-UTF-8 case ("\xff\xfe not utf8") is carried as a blob, and string() on
// those bytes must refuse rather than mangle them.
#[test]
fn round_trip_preserves_adversarial_values() {
    struct Rec {
        l: i64,
        i: i32,
        f: f32,
        d: f64,
        s: &'static str,
        blob: &'static [u8],
        b: bool,
    }
    let recs = [
        Rec {
            l: i64::MIN,
            i: i32::MIN,
            f: f32::NEG_INFINITY,
            d: f64::INFINITY,
            s: "",
            blob: &[],
            b: false,
        },
        Rec {
            l: i64::MAX,
            i: i32::MAX,
            f: 3.402_823_5e38,
            d: 5e-324,
            s: "a\0b",
            blob: &[0, 0, 0],
            b: true,
        },
        Rec {
            l: -1,
            i: -1,
            f: -0.0,
            d: -0.0,
            s: "héllo \u{1F600}",
            blob: &[0xff, 0xfe],
            b: true,
        },
        Rec {
            l: 0,
            i: 0,
            f: 1.0 / 3.0,
            d: 1.0 / 3.0,
            s: "plain",
            blob: b"\xff\xfe not utf8",
            b: false,
        },
    ];
    let mut e = Encoder::new();
    for r in &recs {
        e.long(r.l);
        e.int(r.i);
        e.float(r.f);
        e.double(r.d);
        e.string(r.s);
        e.blob(r.blob);
        e.bool(r.b);
    }
    let mut src: &[u8] = e.bytes();
    let mut d = Decoder::new(&mut src);
    for (k, w) in recs.iter().enumerate() {
        assert_eq!(d.long().unwrap(), w.l, "rec {k}");
        assert_eq!(d.int().unwrap(), w.i, "rec {k}");
        assert_eq!(
            d.float().unwrap().to_bits(),
            w.f.to_bits(),
            "rec {k} float32"
        );
        assert_eq!(
            d.double().unwrap().to_bits(),
            w.d.to_bits(),
            "rec {k} float64"
        );
        assert_eq!(d.string().unwrap(), w.s, "rec {k}");
        assert_eq!(d.blob().unwrap(), w.blob, "rec {k}");
        assert_eq!(d.bool().unwrap(), w.b, "rec {k}");
    }
    let mut e = Encoder::new();
    e.blob(b"\xff\xfe not utf8");
    assert!(
        dec(e.bytes()).string().is_err(),
        "non-UTF-8 must not read as a String"
    );
}

#[test]
fn float32_is_not_widened_through_float64() {
    let mut e = Encoder::new();
    e.float(1.5);
    e.string("sentinel");
    let mut d = dec(e.bytes());
    d.float().unwrap();
    assert_eq!(d.string().unwrap(), "sentinel");
}

#[test]
fn encoder_reset_clears_previous_record() {
    let mut e = Encoder::new();
    e.string("first");
    e.reset();
    e.string("second");
    assert_eq!(dec(e.bytes()).string().unwrap(), "second");
    assert_eq!(e.len(), 7);
}

#[test]
fn zero_encoder_is_usable() {
    let mut zero = Encoder::default();
    let mut fresh = Encoder::new();
    for e in [&mut zero, &mut fresh] {
        assert!(e.is_empty());
        e.long(-300);
        e.bool(true);
        e.blob(&[1, 2]);
        e.string("x");
        e.double(1.5);
        e.float(2.5);
    }
    assert_eq!(zero.bytes(), fresh.bytes());
    zero.reset();
    assert!(zero.is_empty(), "Reset left bytes behind");
}
