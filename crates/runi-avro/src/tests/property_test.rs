// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Property tests over a seeded splitmix64 stream (5000 cases for the quick checks).

use super::*;

const QUICK: usize = 5000;

#[test]
fn property_long_round_trips() {
    let mut r = Rng(1);
    for _ in 0..QUICK {
        let v = r.next_u64() as i64 >> r.below(64);
        let mut e = Encoder::new();
        e.long(v);
        assert_eq!(dec(e.bytes()).long().unwrap(), v);
    }
}

#[test]
fn property_long_round_trips_at_every_varint_boundary() {
    let mut vals = Vec::new();
    for shift in 0..64 {
        let b = 1i64.wrapping_shl(shift);
        vals.extend([
            b.wrapping_sub(1),
            b,
            b.wrapping_add(1),
            b.wrapping_neg().wrapping_sub(1),
            b.wrapping_neg(),
            b.wrapping_neg().wrapping_add(1),
        ]);
    }
    vals.extend([0, 1, -1, i64::MAX, i64::MIN, i64::MAX - 1, i64::MIN + 1]);
    for v in vals {
        let mut e = Encoder::new();
        e.long(v);
        let mut src = e.bytes();
        assert_eq!(Decoder::new(&mut src).long().unwrap(), v);
    }
}

#[test]
fn property_int_round_trips() {
    let mut r = Rng(2);
    for _ in 0..QUICK {
        let v = r.next_u64() as i32;
        let mut e = Encoder::new();
        e.int(v);
        assert_eq!(dec(e.bytes()).int().unwrap(), v);
    }
}

#[test]
fn property_string_and_blob_round_trip() {
    let mut r = Rng(3);
    for _ in 0..QUICK {
        let s = r.string(40);
        let b = r.bytes(40);
        let mut e = Encoder::new();
        e.string(&s);
        e.blob(&b);
        let mut src = e.bytes();
        let mut d = Decoder::new(&mut src);
        assert_eq!(d.string().unwrap(), s);
        assert_eq!(d.blob().unwrap(), b);
    }
}

#[test]
fn property_double_round_trips_bit_for_bit() {
    let mut r = Rng(4);
    for _ in 0..QUICK {
        let bits = r.next_u64();
        let mut e = Encoder::new();
        e.double(f64::from_bits(bits));
        assert_eq!(dec(e.bytes()).double().unwrap().to_bits(), bits);
    }
    for v in [
        0.0,
        -0.0,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NAN,
        f64::from_bits(1),
        f64::MAX,
    ] {
        let mut e = Encoder::new();
        e.double(v);
        assert_eq!(dec(e.bytes()).double().unwrap().to_bits(), v.to_bits());
    }
}

#[test]
fn property_float_round_trips_bit_for_bit() {
    let mut r = Rng(5);
    for _ in 0..QUICK {
        let bits = r.next_u64() as u32;
        let mut e = Encoder::new();
        e.float(f32::from_bits(bits));
        assert_eq!(dec(e.bytes()).float().unwrap().to_bits(), bits);
    }
}

#[test]
fn property_optional_string_keeps_presence() {
    let mut r = Rng(6);
    for _ in 0..QUICK {
        let s = r.string(20);
        let v = (r.below(2) == 0).then_some(s.as_str());
        let mut e = Encoder::new();
        e.optional_string(v);
        assert_eq!(dec(e.bytes()).optional_string().unwrap().as_deref(), v);
    }
    let mut e = Encoder::new();
    e.optional_string(Some(""));
    assert_eq!(
        dec(e.bytes()).optional_string().unwrap(),
        Some(String::new())
    );
}

#[test]
fn property_float64_array_and_matrix_round_trip() {
    let mut r = Rng(161);
    for _ in 0..3000 {
        let xs: Vec<f64> = (0..r.below(40))
            .map(|_| r.norm() * 10f64.powi(r.below(40) as i32 - 20))
            .collect();
        let m: Vec<Vec<f64>> = (0..r.below(8))
            .map(|_| (0..r.below(8)).map(|_| r.norm()).collect())
            .collect();
        let mut e = Encoder::new();
        e.float64_array(&xs);
        e.float64_matrix(&m);
        let mut src = e.bytes();
        let mut d = Decoder::new(&mut src);
        let got = d.float64_array().unwrap();
        assert_eq!(got.len(), xs.len());
        for (g, w) in got.iter().zip(&xs) {
            assert_eq!(g.to_bits(), w.to_bits());
        }
        assert_eq!(d.float64_matrix().unwrap(), m);
    }
}

//
// Rust strings are
// UTF-8, so the string field draws arbitrary chars (multi-byte included).
#[test]
fn property_mixed_streams_round_trip_in_order() {
    enum F {
        L(i64),
        S(String),
        B(bool),
        D(f64),
    }
    let mut r = Rng(163);
    for _ in 0..2000 {
        let n = 1 + r.below(30);
        let fields: Vec<F> = (0..n)
            .map(|_| match r.below(4) {
                0 => F::L(r.next_u64() as i64),
                1 => F::S(r.string(20)),
                2 => F::B(r.below(2) == 0),
                _ => F::D(r.norm()),
            })
            .collect();
        let mut e = Encoder::new();
        for f in &fields {
            match f {
                F::L(v) => e.long(*v),
                F::S(v) => e.string(v),
                F::B(v) => e.bool(*v),
                F::D(v) => e.double(*v),
            }
        }
        let mut src = e.bytes();
        let mut d = Decoder::new(&mut src);
        for (j, f) in fields.iter().enumerate() {
            match f {
                F::L(v) => assert_eq!(d.long().unwrap(), *v, "field {j}"),
                F::S(v) => assert_eq!(&d.string().unwrap(), v, "field {j}"),
                F::B(v) => assert_eq!(d.bool().unwrap(), *v, "field {j}"),
                F::D(v) => assert_eq!(d.double().unwrap(), *v, "field {j}"),
            }
        }
    }
}

#[test]
fn property_truncated_input_always_errors() {
    let mut r = Rng(165);
    for _ in 0..3000 {
        let mut e = Encoder::new();
        let s: String = (0..1 + r.below(30))
            .map(|_| char::from(b'a' + r.below(26) as u8))
            .collect();
        e.string(&s);
        e.long(r.next_u64() as i64);
        let full = e.bytes();
        let cut = r.below(full.len());
        let mut src = &full[..cut];
        let mut d = Decoder::new(&mut src);
        let e1 = d.string();
        let e2 = d.long();
        assert!(
            e1.is_err() || e2.is_err(),
            "a {cut}-byte prefix of {} decoded cleanly",
            full.len()
        );
    }
}
