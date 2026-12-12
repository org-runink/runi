// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Unit tests, one module per area. They live in the crate because several reach
//! internals (the window, the pools, the random source).

use std::io::{self, Read, Write};

use crate::{Decoder, Encoder, Error};

mod avro_test;
mod coverage_test;
mod deflate_test;
mod errorpaths_test;
mod ocf_test;
mod pool_test;
mod property_test;
mod roundtrip_test;

// -- the record used throughout --

pub(crate) const TEST_SCHEMA: &str = concat!(
    r#"{"type":"record","name":"Ev","fields":["#,
    r#"{"name":"id","type":"long"},"#,
    r#"{"name":"name","type":"string"},"#,
    r#"{"name":"score","type":"double"},"#,
    r#"{"name":"note","type":["null","string"]},"#,
    r#"{"name":"vec","type":{"type":"array","items":"double"}}]}"#
);

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Ev {
    pub id: i64,
    pub name: String,
    pub score: f64,
    pub note: Option<String>,
    pub vec: Vec<f64>,
}

pub(crate) fn marshal_ev(e: &mut Encoder, v: &Ev) {
    e.long(v.id);
    e.string(&v.name);
    e.double(v.score);
    e.optional_string(v.note.as_deref());
    e.float64_array(&v.vec);
}

pub(crate) fn unmarshal_ev(d: &mut Decoder<'_>) -> Result<Ev, Error> {
    Ok(Ev {
        id: d.long()?,
        name: d.string()?,
        score: d.double()?,
        note: d.optional_string()?,
        vec: d.float64_array()?,
    })
}

pub(crate) fn sample_events() -> Vec<Ev> {
    vec![
        Ev {
            id: 1,
            name: "alpha".into(),
            score: 0.5,
            note: Some("n1".into()),
            vec: vec![1.0, 2.0, 3.0],
        },
        Ev {
            id: i64::MIN,
            name: String::new(),
            score: -0.0,
            note: None,
            vec: vec![],
        },
        Ev {
            id: 42,
            name: "héllo \u{1F600}".into(),
            score: 1e308,
            note: Some(String::new()),
            vec: vec![0.0],
        },
    ]
}

/// Equality is ==, so -0.0 equals 0.0: PartialEq on f64 does
/// the same.
pub(crate) fn equal_ev(a: &Ev, b: &Ev) -> bool {
    a == b
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub(crate) fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("test vector is hex"))
        .collect()
}

pub(crate) fn dec(b: &[u8]) -> Decoder<'_> {
    Decoder::from_slice(b)
}

/// The first data block's (compressed) payload, parsed structurally so the
/// tests do not depend on read_ocf. blockPayload.
pub(crate) fn block_payload(ocf: &[u8]) -> Vec<u8> {
    assert_eq!(
        &ocf[..4],
        &[b'O', b'b', b'j', 1],
        "the OCF magic is 'Obj' followed by version byte 1"
    );
    let mut r: &[u8] = &ocf[4..];
    let mut d = Decoder::new(&mut r);
    let n = d.long().expect("meta count");
    for _ in 0..n {
        d.string().expect("meta key");
        d.blob().expect("meta value");
    }
    assert_eq!(d.long().expect("meta terminator"), 0);
    d.raw(16).expect("sync marker");
    d.long().expect("block count");
    let size = d.long().expect("block size");
    d.raw(size as u64).expect("block payload").to_vec()
}

/// headerSync.
pub(crate) fn header_sync(ocf: &[u8]) -> Vec<u8> {
    let mut r: &[u8] = &ocf[4..];
    let mut d = Decoder::new(&mut r);
    let n = d.long().unwrap();
    for _ in 0..n {
        d.string().unwrap();
        d.blob().unwrap();
    }
    d.long().unwrap();
    d.raw(16).unwrap().to_vec()
}

/// Yields one byte per read: every multi-byte value straddles a refill.
/// oneByteReader.
pub(crate) struct OneByteReader(pub Vec<u8>, pub usize);

impl Read for OneByteReader {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        if self.1 == self.0.len() || p.is_empty() {
            return Ok(0);
        }
        p[0] = self.0[self.1];
        self.1 += 1;
        Ok(1)
    }
}

pub(crate) fn disk_full() -> io::Error {
    io::Error::other("disk full")
}

/// Accepts `left` bytes and then fails. A Rust Write returns a short count
/// or the error, never both, so
/// the short count comes first and the error on the next call, which is what
/// write_all sees either way.
pub(crate) struct FailWriter {
    pub left: usize,
}

impl Write for FailWriter {
    fn write(&mut self, p: &[u8]) -> io::Result<usize> {
        if p.len() <= self.left {
            self.left -= p.len();
            return Ok(p.len());
        }
        if self.left > 0 {
            let n = self.left;
            self.left = 0;
            return Ok(n);
        }
        Err(disk_full())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Returns `n` good bytes and then a real error.
pub(crate) struct ErrReader {
    pub data: Vec<u8>,
    pub pos: usize,
    pub n: usize,
}

impl Read for ErrReader {
    fn read(&mut self, p: &mut [u8]) -> io::Result<usize> {
        if self.n == 0 {
            return Err(disk_full());
        }
        let k = p.len().min(self.n).min(self.data.len() - self.pos);
        p[..k].copy_from_slice(&self.data[self.pos..self.pos + k]);
        self.pos += k;
        self.n -= k;
        Ok(k)
    }
}

/// splitmix64, the local PRNG for the property tests.
pub(crate) struct Rng(pub u64);

impl Rng {
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next_u64() % n as u64) as usize
    }
    pub fn f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// A roughly normal value (sum of uniforms), enough to spread exponents.
    pub fn norm(&mut self) -> f64 {
        (0..4).map(|_| self.f64()).sum::<f64>() - 2.0
    }
    pub fn string(&mut self, max: usize) -> String {
        let n = self.below(max + 1);
        (0..n)
            .map(|_| match self.below(4) {
                0 => char::from(self.below(128) as u8),
                1 => char::from_u32(0x80 + self.below(0x700) as u32).unwrap_or('x'),
                2 => char::from_u32(0x1F600 + self.below(64) as u32).unwrap_or('y'),
                _ => char::from(b'a' + self.below(26) as u8),
            })
            .collect()
    }
    pub fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max + 1);
        (0..n).map(|_| self.next_u64() as u8).collect()
    }
}
