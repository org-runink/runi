// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::deflate::Compressor;
use crate::inflate::Inflater;

/// The test corpus: 4000 random bytes (splitmix64 seed 42,
/// low byte), 3000 text rows, 5000 'a's -- 71,680 bytes, past the 32 KiB
/// window and the 64 KiB stored-block limit.
fn corpus() -> Vec<u8> {
    let mut r = Rng(42);
    let mut b: Vec<u8> = (0..4000).map(|_| r.next_u64() as u8).collect();
    for i in 0..3000 {
        let v = r.next_u64() % 1000;
        b.extend_from_slice(format!("row-{i:06},value={v};").as_bytes());
    }
    b.extend(std::iter::repeat_n(b'a', 5000));
    b
}

fn small() -> &'static [u8] {
    b"hello hello hello hello, avro deflate interop"
}

fn inflate(src: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    Inflater::new().inflate(src, &mut out).map(|()| out)
}

fn deflate(src: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    Compressor::new().compress(src, &mut out);
    out
}

#[test]
fn round_trips_and_compresses() {
    let data = corpus();
    let mut r = Rng(7);
    let random: Vec<u8> = (0..100_000).map(|_| r.next_u64() as u8).collect();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![]),
        ("one byte", vec![7]),
        ("small", small().to_vec()),
        ("corpus", data.clone()),
        ("random (stored)", random),
        ("run", vec![0u8; 300_000]),
        ("two corpora", [data.clone(), data.clone()].concat()),
    ];
    for (name, input) in cases {
        let z = deflate(&input);
        assert_eq!(inflate(&z).unwrap(), input, "{name}");
    }
    // The text-heavy corpus compresses within the fast-level ballpark
    // (about 20.8 KB); the bound is loose on purpose.
    assert!(deflate(&data).len() < 26_000, "{}", deflate(&data).len());
    // Incompressible data costs at most the stored-block framing (5 bytes per
    // flushed block) over its own length.
    let mut r = Rng(9);
    let random: Vec<u8> = (0..70_000).map(|_| r.next_u64() as u8).collect();
    let z = deflate(&random).len();
    assert!(z <= random.len() + random.len() / 1000 + 16, "{z}");
}

#[test]
fn reused_compressor_matches_a_fresh_one() {
    // The pooled state carries a match table across calls; stale entries must
    // never be followed into the previous input.
    let mut c = Compressor::new();
    let data = corpus();
    for chunk in [&data[..], &data[100..5000], &data[..], small()] {
        let mut out = Vec::new();
        c.compress(chunk, &mut out);
        assert_eq!(inflate(&out).unwrap(), chunk);
    }
}

#[test]
fn inflater_reads_a_hand_built_stored_block() {
    // BFINAL=1 BTYPE=00, LEN=5, NLEN=!5, "hello".
    let s = [0x01, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o'];
    assert_eq!(inflate(&s).unwrap(), b"hello");
    // NLEN that is not the complement is corrupt.
    let mut bad = s;
    bad[3] = 0;
    assert!(inflate(&bad).is_err());
    // Truncated body.
    assert!(inflate(&s[..8]).is_err());
}

#[test]
fn inflater_rejects_corrupt_streams_without_panicking() {
    assert!(inflate(&[]).is_err(), "empty input is not a stream");
    assert!(inflate(&[0x07]).is_err(), "reserved block type 3");
    let good = deflate(&corpus());
    let mut r = Rng(11);
    let mut errors = 0;
    for _ in 0..300 {
        let mut c = good.clone();
        let i = r.below(c.len());
        c[i] ^= 1 << r.below(8);
        let cut = if r.below(4) == 0 {
            r.below(c.len())
        } else {
            c.len()
        };
        if inflate(&c[..cut]).is_err() {
            errors += 1;
        }
    }
    assert!(errors > 0);
    for n in 0..good.len().min(2000) {
        assert!(inflate(&good[..n]).is_err(), "prefix {n} inflated cleanly");
    }
}
