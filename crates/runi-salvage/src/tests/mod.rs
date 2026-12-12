// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! The Go package's tests, file by file, and the destination types they
//! share. Go's struct tags become `Object` field tables.

use crate::*;

mod coverage;
mod fast;
mod oracle;
mod property;
mod salvage;

/// splitmix64, the tests' random source.
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub(crate) fn int_n(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    /// A standard normal draw (Box–Muller).
    pub(crate) fn norm(&mut self) -> f64 {
        let u1 = ((self.next() >> 11) as f64 + 1.0) / (1u64 << 53) as f64;
        let u2 = (self.next() >> 11) as f64 / (1u64 << 53) as f64;
        (-2.0 * u1.ln()).sqrt() * (2.0 * std::f64::consts::PI * u2).cos()
    }
}

/// salvage_test.go's card.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Card {
    pub(crate) title: String,
    pub(crate) impact: f64,
}

impl Object for Card {
    const FIELDS: &'static [&'static str] = &["title", "impact"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::Str(&mut self.title),
            _ => Slot::F64(&mut self.impact),
        }
    }
}

/// fast_test.go's scalars. Go's `Skip string \`json:"-"\`` and the
/// unexported `tiny int` answer to no key, so they are not listed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Scalars {
    pub(crate) s: String,
    pub(crate) b: bool,
    pub(crate) i: i64,
    pub(crate) i8: i8,
    pub(crate) u: u64,
    pub(crate) u8: u8,
    pub(crate) f: f64,
    pub(crate) f32: f32,
    pub(crate) list: Vec<i64>, // known to the layout, never set by it
    pub(crate) any: Json,
    pub(crate) skip: String,
    pub(crate) opt: String,
    pub(crate) bare: String,
    pub(crate) tiny: i64,
}

impl Object for Scalars {
    const FIELDS: &'static [&'static str] = &[
        "s", "b", "i", "i8", "u", "u8", "f", "f32", "list", "any", "opt", "Bare",
    ];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::Str(&mut self.s),
            1 => Slot::Bool(&mut self.b),
            2 => Slot::I64(&mut self.i),
            3 => Slot::I8(&mut self.i8),
            4 => Slot::U64(&mut self.u),
            5 => Slot::U8(&mut self.u8),
            6 => Slot::F64(&mut self.f),
            7 => Slot::F32(&mut self.f32),
            8 => Slot::Other(&mut self.list),
            9 => Slot::Other(&mut self.any),
            10 => Slot::Str(&mut self.opt),
            _ => Slot::Str(&mut self.bare),
        }
    }
}

/// salvage_test.go / coverage_test.go's verdict: `Findings []string`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Verdict {
    pub(crate) findings: Vec<String>,
    pub(crate) note: String,
}

impl Object for Verdict {
    const FIELDS: &'static [&'static str] = &["findings", "note"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::Other(&mut self.findings),
            _ => Slot::Str(&mut self.note),
        }
    }
}

/// `{"name": ...}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Doc {
    pub(crate) name: String,
}

impl Object for Doc {
    const FIELDS: &'static [&'static str] = &["name"];
    fn field(&mut self, _: usize) -> Slot<'_> {
        Slot::Str(&mut self.name)
    }
}

/// Go's benchVerdict / TestOrdinaryReplyTakesTheFastPath's verdict.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BenchVerdict {
    pub(crate) id: i64,
    pub(crate) verdict: String,
    pub(crate) score: f64,
    pub(crate) notes: String,
}

impl Object for BenchVerdict {
    const FIELDS: &'static [&'static str] = &["id", "verdict", "score", "notes"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        match i {
            0 => Slot::I64(&mut self.id),
            1 => Slot::Str(&mut self.verdict),
            2 => Slot::F64(&mut self.score),
            _ => Slot::Str(&mut self.notes),
        }
    }
}

/// Decodes text into two fresh values of the same type, once with the fast
/// path and once without, and fails on any difference in the outcome or the
/// value (compared by Debug, so -0.0 and 0.0 differ). Returns the fast
/// path's result.
pub(crate) fn both_ways<T: Decode + Default + fmt::Debug>(text: &str) -> Result<(), Error> {
    let mut fast = T::default();
    let ef = decode_with(text, &mut fast, false, true);
    let mut slow = T::default();
    let es = decode_with(text, &mut slow, false, false);
    assert_eq!(
        ef.is_ok(),
        es.is_ok(),
        "fast {ef:?}, general {es:?}, for {text:?}"
    );
    assert_eq!(
        format!("{fast:?}"),
        format!("{slow:?}"),
        "fast and general decoded differently from {text:?}"
    );
    ef
}

use std::fmt;
