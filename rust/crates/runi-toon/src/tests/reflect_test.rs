// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports reflect_test.go. Go holds its reflection walk to encoding/json's
//! results over random struct TYPES; Rust has no run-time types, so the same
//! rules are held over random VALUES of struct types that carry every tag
//! shape the Go generator draws from, against an expectation built from
//! encoding/json's rules written out by hand. The hand-written-input table is
//! pinned to Go's own output, field for field.

use std::collections::BTreeMap;

use crate::tests::util::{Rng, json};
use crate::typed::valid_tag;
use crate::{
    Bytes, Cx, Error, FromToon, Map, Number, Options, ToToon, Value, decode, decode_into, encode,
    encode_with, object, toon_struct,
};

/// A type with its own text form, as time.Time is in Go: an RFC 3339 UTC
/// instant, held as Unix seconds. Its default is Go's zero time.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stamp(i64);

impl Default for Stamp {
    fn default() -> Self {
        Stamp(-62_135_596_800)
    }
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

impl ToToon for Stamp {
    fn to_toon(&self) -> Result<Value, Error> {
        let days = self.0.div_euclid(86_400);
        let secs = self.0.rem_euclid(86_400);
        // civil_from_days
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + i64::from(m <= 2);
        Ok(Value::String(format!(
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
            secs / 3600,
            secs / 60 % 60,
            secs % 60
        )))
    }
}

impl FromToon for Stamp {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        match v {
            Value::String(s) => {
                let b = s.as_bytes();
                let num = |r: std::ops::Range<usize>| s.get(r).and_then(|t| t.parse::<i64>().ok());
                let ok =
                    b.len() == 20 && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[19] == b'Z';
                match (
                    ok,
                    num(0..4),
                    num(5..7),
                    num(8..10),
                    num(11..13),
                    num(14..16),
                    num(17..19),
                ) {
                    (true, Some(y), Some(mo), Some(d), Some(h), Some(mi), Some(se)) => {
                        self.0 = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se;
                    }
                    _ => cx.fail(Error::Encode(format!("parsing time {s:?}"))),
                }
            }
            Value::Null => {}
            other => cx.mismatch(&other, "Time"),
        }
    }
}

/// Go's `fmt.Stringer` field: an interface with methods, which encoding/json
/// can set to nil and can fill with nothing else.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Stringer;

impl ToToon for Stringer {
    fn to_toon(&self) -> Result<Value, Error> {
        Ok(Value::Null)
    }
}

impl FromToon for Stringer {
    fn merge_toon(&mut self, v: Value, cx: &mut Cx) {
        if v != Value::Null {
            cx.mismatch(&v, "fmt.Stringer");
        }
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Dst {
        i: i64 => json "i",
        i8: i8 => json "i8",
        u: u64 => json "u",
        u8: u8 => json "u8",
        f32: f32 => json "f32",
        f64: f64 => json "f64",
        s: String => json "s",
        b: bool => json "b",
        a: Value => json "a",
        p: Option<i64> => json "p",
        m: Option<BTreeMap<String, i64>> => json "m",
        l: Option<Vec<i64>> => json "l",
        ar: [i64; 2] => json "ar",
        n: Number => json "n",
        t: Stamp => json "t",
        im: BTreeMap<i64, String> => json "im",
        q: Stringer => json "q",
        by: Option<Bytes> => json "by",
    }
}

fn go_list(v: &[impl std::fmt::Display]) -> String {
    format!(
        "[{}]",
        v.iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(" ")
    )
}

/// The same line the Go generator printed for its dst after Decode.
fn describe(d: &Dst) -> String {
    let p = d.p.map_or("nil".to_string(), |p| p.to_string());
    let m = d.m.as_ref().map_or("nil".to_string(), |m| {
        let kv: Vec<String> = m.iter().map(|(k, v)| format!("{k}:{v}")).collect();
        format!("{{{}}}", kv.join(","))
    });
    let l = d.l.as_ref().map_or("nil".to_string(), |l| go_list(l));
    let im: Vec<String> = d.im.iter().map(|(k, v)| format!("{k}:{v}")).collect();
    let by = d.by.as_ref().map_or("nil".to_string(), |b| go_list(&b.0));
    format!(
        "i={} i8={} u={} u8={} f32={:#x} f64={:#x} s={:?} b={} a={} p={p} m={m} l={l} ar={} n={:?} t={} im={{{}}} q=true by={by}",
        d.i,
        d.i8,
        d.u,
        d.u8,
        d.f32.to_bits(),
        d.f64.to_bits(),
        d.s,
        d.b,
        json(&d.a),
        go_list(&d.ar),
        d.n.0,
        d.t.0,
        im.join(","),
    )
}

// ports reflect_test.go: TestReflectDecodeMatchesJSONOnHandWrittenInput. The
// Go test holds its walk to encoding/json; this holds the port to what that
// pair produced (Go 1.27.4): whether each input is refused, and every field of
// the destination afterwards, starting from the same non-zero p, m and l.
#[test]
fn decode_matches_go_on_hand_written_input() {
    let golden: &[(&str, bool, &str)] = &[
        (
            "i: 3.0",
            false,
            "i=3 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "i: 2.5",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 2.5 into Go struct field dst.i of type int
        (
            "i: 1e3",
            false,
            "i=1000 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "i: 99999999999999999999",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 100000000000000000000 into Go struct field dst.i of type int
        (
            "i8: 300",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 300 into Go struct field dst.i8 of type int8
        (
            "i8: -129",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number -129 into Go struct field dst.i8 of type int8
        (
            "u: -1",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number -1 into Go struct field dst.u of type uint
        (
            "u: 4.0",
            false,
            "i=0 i8=0 u=4 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "u: 1.5",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 1.5 into Go struct field dst.u of type uint
        (
            "u: 18446744073709551615",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 18446744073709552000 into Go struct field dst.u of type uint
        (
            "u: 18446744073709551616",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 18446744073709552000 into Go struct field dst.u of type uint
        (
            "u8: 256",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 256 into Go struct field dst.u8 of type uint8
        (
            "u8: 255",
            false,
            "i=0 i8=0 u=0 u8=255 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f32: 1e39",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 1e+39 into Go struct field dst.f32 of type float32
        (
            "f32: 16777217",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x4b800000 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f32: 0.1",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x3dcccccd f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f32: 3",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x40400000 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f32: 9007199254740993",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x5a000000 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f64: NaN",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // toon: json: unsupported value: NaN
        (
            "f64: 1e400",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into Go struct field dst.f64 of type float64
        (
            "f64: 9007199254740993",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x4340000000000000 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f64: -0",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f64: 2",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x4000000000000000 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "f32: 99999999999999999999999999999999999999999",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number 1e+41 into Go struct field dst.f32 of type float32
        (
            "i: true",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal bool into Go struct field dst.i of type int
        (
            "i: x",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into Go struct field dst.i of type int
        (
            "u: x",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into Go struct field dst.u of type uint
        (
            "f64: x",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into Go struct field dst.f64 of type float64
        (
            "f64: true",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal bool into Go struct field dst.f64 of type float64
        (
            "s: 1",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number into Go struct field dst.s of type string
        (
            "b: 1",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number into Go struct field dst.b of type bool
        (
            "b: true",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=true a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "a: NaN",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // toon: json: unsupported value: NaN
        (
            "a:\n  x: NaN",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // toon: json: unsupported value: NaN
        (
            "a[2]: 1,NaN",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // toon: json: unsupported value: NaN
        (
            "a[2]: 1,2",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=[1,2] p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "a:\n  x: 9007199254740993",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a={\"x\":9007199254740992} p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "p: 4",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=4 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "p: null",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=nil m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "m:\n  x: 1\n  y: z",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1,x:1,y:0} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into Go struct field dst.m.y of type int
        (
            "m: null",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m=nil l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "m: 3",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number into Go struct field dst.m of type map[string]int
        (
            "l[2]: 1,x",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[1 0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into dst.l.1 of type int
        (
            "l: null",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=nil ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "l: 3",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal number into Go struct field dst.l of type []int
        (
            "l[0]:",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "ar[2]: 1,2",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[1 2] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "n: 5",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"5\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "t: \"2024-01-02T03:04:05Z\"",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=1704164645 im={} q=true by=nil",
        ),
        (
            "im:\n  1: a",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={1:a} q=true by=nil",
        ),
        (
            "q: x",
            true,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        // json: cannot unmarshal string into Go struct field dst.q of type fmt.Stringer
        (
            "q: null",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "by: \"AQI=\"",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=[1 2]",
        ),
        (
            "by[2]: 1,2",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=[1 2]",
        ),
        (
            "I: 5",
            false,
            "i=5 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "i: 1\nI: 2",
            false,
            "i=1 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "unknown: 1\ni: 7",
            false,
            "i=7 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "s: null",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
        (
            "i: null",
            false,
            "i=0 i8=0 u=0 u8=0 f32=0x0 f64=0x0 s=\"\" b=false a=null p=0 m={keep:1} l=[0] ar=[0 0] n=\"\" t=-62135596800 im={} q=true by=nil",
        ),
    ];
    for &(text, want_err, want) in golden {
        let mut d = Dst {
            p: Some(0),
            m: Some([("keep".to_string(), 1)].into()),
            l: Some(vec![0]),
            ..Dst::default()
        };
        let res = decode_into(text, &mut d);
        assert_eq!(res.is_err(), want_err, "{text:?}: {res:?}");
        assert_eq!(describe(&d), want, "{text:?}");
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct GenInner {
        x: i64 => json "a",
        y: Option<String> => json "b,omitempty",
    }
}

// Every tag shape genStruct draws from, on fields of the kinds genType draws
// from. The comment on each says what encoding/json names it.
toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Gen {
        f0: bool,                                       // no tag: "f0"
        f1: i8 => json "a",                             // "a"
        f2: u16 => json "b,omitempty",                  // "b", left out when 0
        f3: f32 => json ",omitempty",                   // "f3", left out when 0
        f4: String => json "-",                         // skipped
        f5: f64 => json "-,",                           // "-"
        f6: Vec<String> => json "A",                    // "A"
        f7: BTreeMap<String, i64> => json "bad\\name",  // invalid name: "f7"
        f8: Option<i32> => json "c",                    // "c" twice, both tagged:
        f9: Value => json "Id",                         // "Id"
        f10: Bytes => json "c",                         // ... both dropped
        f11: [u8; 2] => json "d,omitempty",             // an array is never empty
        f12: Option<GenInner> => json "e",              // "e", null when None
        f13: Vec<GenInner> => json "rows",              // "rows"
        f14: BTreeMap<i64, f64>,                        // int keys as text
        f15: Number => json "n,omitempty",              // "n", left out when ""
        f16: u64,                                       // "f16"
        f17: i64 => toon "t17",                         // no json tag: "t17"
    }
}

const STRINGS: [&str; 19] = [
    "",
    "plain",
    "a,b",
    "a|b",
    "a\tb",
    "x: y",
    "q\"uote",
    "true",
    "12",
    "1.5",
    "- dash",
    " pad ",
    "new\nline",
    "naïve",
    "\u{fffd}\u{fffd}",
    "Kelvin \u{212a}",
    "{x}",
    "[y]",
    "back\\slash",
];
const SAFE_KEYS: [&str; 5] = ["k1", "k2", "Kelvin \u{212a}", "naïve", "plain"];

fn gen_string(r: &mut Rng) -> String {
    STRINGS[r.n(STRINGS.len())].to_string()
}

/// genFloat: negative zero, the exponent boundaries, eighths, values past
/// 2^53, and ordinary ones.
fn gen_float(r: &mut Rng) -> f64 {
    match r.n(8) {
        0 => -0.0,
        1 => 1e-7 * (1 + r.n(9)) as f64,
        2 => 1e21 * (1 + r.n(9)) as f64,
        3 => r.n(1 << 20) as f64 / 8.0,
        4 => (r.u64() >> 2) as f64 - (1u64 << 61) as f64,
        _ => (r.f64() - 0.5) * 1e6,
    }
}

/// genAny: generic shapes for a Value field.
fn gen_any(r: &mut Rng, depth: usize) -> Value {
    if depth > 3 {
        return Value::String(gen_string(r));
    }
    match r.n(8) {
        0 => Value::Float(gen_float(r)),
        1 => Value::Int(r.i(1 << 20)),
        2 => Value::String(gen_string(r)),
        3 => Value::Bool(r.n(2) == 0),
        4 => object([("x", gen_any(r, depth + 1)), ("y", gen_any(r, depth + 1))]),
        5 => Value::Array(vec![gen_any(r, depth + 1), gen_any(r, depth + 1)]),
        6 => Value::Array(vec![Value::String(gen_string(r))]),
        _ => Value::Null,
    }
}

fn gen_inner(r: &mut Rng) -> GenInner {
    GenInner {
        x: r.i(2000) - 1000,
        y: (r.n(2) == 0).then(|| gen_string(r)),
    }
}

/// genValue; zero about a sixth of the time per field, as Go's is.
fn gen_value(r: &mut Rng, safe_keys: bool) -> Gen {
    let z = |r: &mut Rng| r.n(6) != 0;
    let mut g = Gen::default();
    if z(r) {
        g.f0 = r.n(2) == 0;
    }
    if z(r) {
        g.f1 = (r.u64() >> 56) as i8;
    }
    if z(r) {
        g.f2 = (r.u64() >> 48) as u16;
    }
    if z(r) {
        g.f3 = gen_float(r) as f32;
    }
    if z(r) {
        g.f4 = gen_string(r);
    }
    if z(r) {
        g.f5 = gen_float(r);
    }
    if z(r) {
        g.f6 = (0..r.n(4)).map(|_| gen_string(r)).collect();
    }
    if z(r) {
        for _ in 0..r.n(4) {
            let k = if safe_keys {
                SAFE_KEYS[r.n(SAFE_KEYS.len())].to_string()
            } else {
                gen_string(r)
            };
            g.f7.insert(k, r.i(200) - 100);
        }
    }
    if z(r) {
        g.f8 = Some((r.u64() >> 32) as i32);
    }
    if z(r) {
        g.f9 = gen_any(r, 0);
    }
    if z(r) {
        g.f10 = Bytes((0..r.n(5)).map(|_| r.n(256) as u8).collect());
    }
    if z(r) {
        g.f11 = [r.n(256) as u8, r.n(256) as u8];
    }
    if z(r) {
        g.f12 = Some(gen_inner(r));
    }
    if z(r) {
        g.f13 = (0..r.n(4)).map(|_| gen_inner(r)).collect();
    }
    if z(r) {
        for _ in 0..r.n(4) {
            g.f14.insert(r.i(200) - 100, gen_float(r));
        }
    }
    if z(r) {
        g.f15 = Number((r.i(1000) - 500).to_string());
    }
    if z(r) {
        // Past i64::MAX a uint64 reads back as a float64 that no uint64
        // holds, in Go as here; the hand-written table pins that refusal.
        g.f16 = if safe_keys { r.u64() >> 1 } else { r.u64() };
    }
    if z(r) {
        g.f17 = r.u64() as i64;
    }
    g
}

fn inner_value(i: &GenInner) -> Value {
    let mut m = Map::new();
    m.insert("a".into(), Value::Int(i.x));
    if let Some(y) = &i.y {
        m.insert("b".into(), Value::String(y.clone()));
    }
    Value::Object(m)
}

/// What encoding/json makes of a Gen: the field names and omissions above,
/// written out rather than derived.
fn json_rules(g: &Gen) -> Value {
    let mut m = Map::new();
    let mut put = |k: &str, v: Value| {
        m.insert(k.into(), v);
    };
    put("f0", Value::Bool(g.f0));
    put("a", Value::Int(i64::from(g.f1)));
    if g.f2 != 0 {
        put("b", Value::Uint(u64::from(g.f2)));
    }
    if g.f3 != 0.0 {
        put("f3", Value::Float32(g.f3));
    }
    put("-", Value::Float(g.f5));
    put(
        "A",
        Value::Array(g.f6.iter().map(|s| Value::String(s.clone())).collect()),
    );
    put(
        "f7",
        Value::Object(
            g.f7.iter()
                .map(|(k, v)| (k.as_str().into(), Value::Int(*v)))
                .collect(),
        ),
    );
    put("Id", g.f9.clone());
    put(
        "d",
        Value::Array(g.f11.iter().map(|b| Value::Uint(u64::from(*b))).collect()),
    );
    put("e", g.f12.as_ref().map_or(Value::Null, inner_value));
    put(
        "rows",
        Value::Array(g.f13.iter().map(inner_value).collect()),
    );
    put(
        "f14",
        Value::Object(
            g.f14
                .iter()
                .map(|(k, v)| (k.to_string().into(), Value::Float(*v)))
                .collect(),
        ),
    );
    if !g.f15.0.is_empty() {
        put("n", Value::Number(g.f15.0.clone()));
    }
    put("f16", Value::Uint(g.f16));
    put("t17", Value::Int(g.f17));
    Value::Object(m)
}

// ports reflect_test.go: TestPropertyReflectEncodeMatchesJSONRoute
#[test]
fn property_typed_encode_matches_json_rules() {
    let mut r = Rng::new(901, 902);
    for _ in 0..6000 {
        let g = gen_value(&mut r, false);
        let delim = [',', '\t', '|'][r.n(3)];
        let o = Options { delimiter: delim };
        let typed = encode_with(&g, o);
        let rules = encode_with(&json_rules(&g), o);
        assert_eq!(typed, rules, "{g:?}");
    }
}

fn merge_inner(seed: Option<&GenInner>, g: &GenInner) -> GenInner {
    GenInner {
        x: g.x,
        // omitempty: a None is not written, so the seed's survives.
        y: g.y.clone().or_else(|| seed.and_then(|s| s.y.clone())),
    }
}

fn merge_map<K: Ord + Clone, V: Clone>(
    seed: &BTreeMap<K, V>,
    g: &BTreeMap<K, V>,
) -> BTreeMap<K, V> {
    // An empty map is written as a bare key, which reads as null, which json
    // stores as a nil map. Otherwise json adds to the map already there.
    if g.is_empty() {
        return BTreeMap::new();
    }
    let mut out = seed.clone();
    out.extend(g.iter().map(|(k, v)| (k.clone(), v.clone())));
    out
}

/// What json.Unmarshal leaves in seed after decoding the text of g.
fn json_merge(seed: &Gen, g: &Gen) -> Gen {
    let mut f9 = g.f9.clone();
    f9.make_json_generic();
    Gen {
        f0: g.f0,
        f1: g.f1,
        f2: if g.f2 != 0 { g.f2 } else { seed.f2 },
        f3: if g.f3 != 0.0 { g.f3 } else { seed.f3 },
        f4: seed.f4.clone(),
        f5: g.f5,
        f6: g.f6.clone(),
        f7: merge_map(&seed.f7, &g.f7),
        f8: seed.f8,
        f9,
        f10: seed.f10.clone(),
        f11: g.f11,
        f12: g.f12.as_ref().map(|gi| merge_inner(seed.f12.as_ref(), gi)),
        f13: g
            .f13
            .iter()
            .enumerate()
            .map(|(i, gi)| merge_inner(seed.f13.get(i), gi))
            .collect(),
        f14: merge_map(&seed.f14, &g.f14),
        f15: if g.f15.0.is_empty() {
            seed.f15.clone()
        } else {
            g.f15.clone()
        },
        f16: g.f16,
        f17: g.f17,
    }
}

// ports reflect_test.go: TestPropertyReflectDecodeMatchesJSONRoute. Both
// destinations in Go start from the same non-zero value, because
// json.Unmarshal merges into what is there; so does this, against the merge
// written out by hand.
#[test]
fn property_typed_decode_matches_json_rules() {
    let mut r = Rng::new(903, 904);
    let mut decoded = 0;
    for _ in 0..6000 {
        let g = gen_value(&mut r, true);
        let text = encode(&g).unwrap_or_else(|e| panic!("{e}: {g:?}"));
        let mut d = gen_value(&mut r, true);
        let want = json_merge(&d, &g);
        decode_into(&text, &mut d).unwrap_or_else(|e| panic!("{e}\n{text}"));
        assert_eq!(d, want, "\n--- text ---\n{text}");
        decoded += 1;
    }
    assert_eq!(decoded, 6000);
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Row {
        id: i64 => json "id",
        label: String => json "label,omitempty",
        score: f32 => json "score",
        tags: Vec<String> => json "tags",
        meta: BTreeMap<String, Value> => json "meta",
        next: Option<Box<Row>> => json "next",
        blob: Bytes => json "blob",
        seen: BTreeMap<u16, String> => json "seen",
        grid: [i64; 2] => json "grid",
        skip: String => json "-",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct BackNext {
        id: i64 => json "id",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Back {
        id: i64 => json "id",
        score: f32 => json "score",
        tags: Vec<String> => json "tags",
        meta: BTreeMap<String, Value> => json "meta",
        next: Option<BackNext> => json "next",
    }
}

// ports reflect_test.go: TestOrdinaryValuesDoNotNeedJSON. There is no JSON
// route to avoid here; what remains is that the shapes an inference payload is
// made of encode and decode back.
#[test]
fn ordinary_values_round_trip() {
    let v = Row {
        id: 1,
        tags: vec!["a".into()],
        meta: [("k".to_string(), Value::Float(1.5))].into(),
        next: Some(Box::new(Row {
            id: 2,
            ..Row::default()
        })),
        blob: Bytes(vec![1]),
        seen: [(7u16, "x".to_string())].into(),
        skip: "quiet".into(),
        ..Row::default()
    };
    let text = encode(&v).expect("encode");
    assert!(!text.contains("quiet"));
    let back: Back = decode(&text).expect("decode");
    assert_eq!(back.id, 1);
    assert_eq!(back.next.map(|n| n.id), Some(2));
    assert_eq!(back.meta["k"], Value::Float(1.5));
    assert_eq!(back.tags[0], "a");
    let again: Row = decode(&text).expect("decode into the same type");
    assert_eq!(
        again,
        Row {
            skip: String::new(),
            ..v
        }
    );
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Dup {
        a: i64 => json "same",
        b: i64 => json "same",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct OmitZero {
        a: i64 => json "a,omitzero",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct OneF64 {
        f: f64 => json "F",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct OneF32 {
        f: f32 => json "F",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct OneNumber {
        n: Number => json "N",
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Deep {
        d: Value => json "D",
    }
}

// ports reflect_test.go: TestShapesLeftToJSONAreDeclined. Go hands each of
// these to encoding/json; here each gets encoding/json's answer directly. Go's
// embedded structs, chans, complex numbers, func and TextMarshaler map keys and
// invalid UTF-8 keys have no Rust counterpart.
#[test]
fn shapes_json_decides() {
    // Two fields one name, both tagged: json drops both, silently.
    assert_eq!(encode(&Dup { a: 1, b: 2 }).unwrap(), "");
    // ",omitzero" and ",string" are refused, not half-implemented.
    assert!(matches!(
        encode(&OmitZero::default()),
        Err(Error::Unsupported(_))
    ));
    // json refuses NaN and infinity in a typed float.
    assert!(matches!(
        encode(&OneF64 { f: f64::NAN }),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        encode(&OneF32 { f: f32::INFINITY }),
        Err(Error::Unsupported(_))
    ));
    // A json.Number is written as its digits.
    assert_eq!(
        encode(&OneNumber {
            n: Number("1".into())
        })
        .unwrap(),
        "N: 1\n"
    );
    // Deeper than Go's walk goes: json takes it, and so does this.
    let mut deep = Value::Null;
    for _ in 0..1002 {
        deep = Value::Array(vec![deep]);
    }
    let text = encode(&Deep { d: deep.clone() }).expect("a deep value encodes");
    let back: Deep = decode(&text).expect("and decodes");
    assert_eq!(back.d, deep);
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Declined {
        when: Stamp => json "when",
        keys: BTreeMap<i64, String> => json "keys",
        pair: [String; 2] => json "pair",
        raw: Bytes => json "raw",
    }
}

// ports reflect_test.go: TestDeclinedDestinationsStillDecode
#[test]
fn declined_destinations_still_decode() {
    let text = "when: \"2024-05-06T07:08:09Z\"\nkeys:\n  3: three\npair[2]: a,b\nraw: \"AQID\"\n";
    let got: Declined = decode(text).expect("decode");
    assert_eq!(got.when.0, 1_714_979_289);
    assert_eq!(got.keys[&3], "three");
    assert_eq!(got.pair[1], "b");
    assert_eq!(got.raw.0.len(), 3);
    // and back
    assert_eq!(decode::<Declined>(&encode(&got).unwrap()).unwrap(), got);
}

// ports reflect_test.go: TestValidTag
#[test]
fn valid_tag_table() {
    for (tag, want) in [
        ("", false),
        ("name", true),
        ("with space", true),
        ("a-b.c", true),
        ("ünï", true),
        ("back\\slash", false),
        ("quote\"", false),
        ("comma,", false),
    ] {
        assert_eq!(valid_tag(tag), want, "valid_tag({tag:?})");
    }
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Empty {}
}

toon_struct! {
    #[derive(Debug, Default, Clone, PartialEq)]
    struct AllOmit {
        a: [i64; 0] => json "a,omitempty",
        b: bool => json "b,omitempty",
        i: i64 => json "i,omitempty",
        u: u64 => json "u,omitempty",
        f: f64 => json "f,omitempty",
        n: f64 => json "n,omitempty",
        p: Option<i64> => json "p,omitempty",
        x: Value => json "x,omitempty",
        m: BTreeMap<String, i64> => json "m,omitempty",
        s: String => json "s,omitempty",
        t: Empty => json "t,omitempty",
    }
}

// ports reflect_test.go: TestEmptyValueMatchesOmitempty
#[test]
fn empty_value_matches_omitempty() {
    let v = AllOmit {
        n: -0.0, // -0 is empty: it equals 0
        ..AllOmit::default()
    };
    let got = encode(&v).unwrap();
    assert_eq!(
        got.trim(),
        "t:",
        "a struct is never empty; everything else here is"
    );
}

// A Cx records the first error only, and says where it happened.
#[test]
fn the_first_error_wins_and_says_where() {
    let err = decode::<Dst>("i8: 300\nm:\n  y: z\n").unwrap_err();
    // Keys are visited in order: i8 before m.
    assert_eq!(
        err.to_string(),
        "toon: cannot unmarshal number 300 into field i8 of type i8"
    );
    let err = decode::<Dst>("l[2]: 1,x\n").unwrap_err();
    assert_eq!(
        err.to_string(),
        "toon: cannot unmarshal string into field l.1 of type i64"
    );
}
