// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports property_test.go: what comes back out is what went in, for every
//! shape the encoder is willing to produce.

use std::collections::BTreeMap;

use crate::num::{could_be_number, parse_float};
use crate::tests::util::{Rng, canonical, rand_top_level};
use crate::{Error, ToToon, Value, decode, encode, parse};

// ports property_test.go: TestPropertyEncodeDecodeRoundTrips
#[test]
fn property_encode_decode_round_trips() {
    let mut r = Rng::new(301, 302);
    for _ in 0..4000 {
        let doc = rand_top_level(&mut r);
        let Ok(text) = encode(&doc) else { continue };
        let got: Value = decode(&text)
            .unwrap_or_else(|e| panic!("Decode rejected what Encode produced: {e}\n{text}"));
        assert_eq!(
            canonical(&doc),
            canonical(&got),
            "round trip changed the document\n{text}"
        );
    }
}

// ports property_test.go: TestPropertyEncodingIsDeterministic
#[test]
fn property_encoding_is_deterministic() {
    let mut r = Rng::new(303, 304);
    for _ in 0..2000 {
        let doc = rand_top_level(&mut r);
        let Ok(first) = encode(&doc) else { continue };
        for _ in 0..5 {
            assert_eq!(encode(&doc).expect("Encode succeeded then failed"), first);
        }
    }
}

// ports property_test.go: TestPropertyReEncodingIsStable
#[test]
fn property_re_encoding_is_stable() {
    let mut r = Rng::new(305, 306);
    for _ in 0..3000 {
        let doc = rand_top_level(&mut r);
        let Ok(first) = encode(&doc) else { continue };
        let mid: Value = decode(&first).unwrap_or_else(|e| panic!("{e}\n{first}"));
        let second = encode(&mid).unwrap_or_else(|e| panic!("re-Encode failed: {e}\n{first}"));
        let mid2: Value = decode(&second).unwrap_or_else(|e| panic!("{e}\n{second}"));
        let third = encode(&mid2).unwrap_or_else(|e| panic!("third Encode failed: {e}\n{second}"));
        assert_eq!(third, second, "the format never settles");
    }
}

// ports property_test.go: TestPropertyParseAgreesWithDecode
#[test]
fn property_parse_agrees_with_decode() {
    let mut r = Rng::new(307, 308);
    for _ in 0..3000 {
        let doc = rand_top_level(&mut r);
        let Ok(text) = encode(&doc) else { continue };
        let parsed = parse(&text);
        let decoded = decode::<Value>(&text);
        assert_eq!(
            parsed.is_ok(),
            decoded.is_ok(),
            "Parse and Decode disagree on validity\n{text}"
        );
        if let (Ok(p), Ok(d)) = (parsed, decoded) {
            assert_eq!(canonical(&p), canonical(&d));
        }
    }
}

// ports property_test.go: TestPropertyGarbageIsRefusedNeverPanics
#[test]
fn property_garbage_is_refused_never_panics() {
    let mut r = Rng::new(309, 310);
    let alphabet: Vec<char> = "ab: ,-\"\\\n\t[]{}#1|".chars().collect();
    for _ in 0..20000 {
        let n = r.n(60);
        let text: String = (0..n).map(|_| alphabet[r.n(alphabet.len())]).collect();
        match decode::<Value>(&text) {
            Ok(_) | Err(Error::Type(_)) => {}
            Err(Error::Syntax(se)) => {
                assert!(se.line >= 1 || text.trim().is_empty(), "{se} for {text:?}")
            }
            Err(e) => panic!("unexpected refusal {e} for {text:?}"),
        }
    }
}

// ports property_test.go: TestPropertyTruncationNeverInventsData (the cut is
// moved down to a character boundary: a Rust string cannot end inside one)
#[test]
fn property_truncation_never_invents_data() {
    let mut r = Rng::new(311, 312);
    for _ in 0..3000 {
        let doc = rand_top_level(&mut r);
        let Ok(text) = encode(&doc) else { continue };
        if text.is_empty() {
            continue;
        }
        let mut cut = r.n(text.len());
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        let Ok(got) = decode::<Value>(&text[..cut]) else {
            continue; // refusing a truncated document is the preferred outcome
        };
        if let Err(e) = encode(&got) {
            assert!(
                got.as_object().is_none(),
                "a truncated document parsed into something unencodable: {e}\n{:?}",
                &text[..cut]
            );
        }
    }
}

/// A value reached the long way: through ToToon's copy rather than encode's
/// borrow of a Value it already has.
struct ViaCopy<'a>(&'a Value);

impl ToToon for ViaCopy<'_> {
    fn to_toon(&self) -> Result<Value, Error> {
        self.0.to_toon()
    }
}

// ports property_test.go: TestPropertyFastPathMatchesTheRoundTrip. Go's fast
// path skips json.Marshal for a tree that is already generic; here the fast
// path is encode borrowing a Value instead of converting it, and it must be
// just as invisible.
#[test]
fn property_fast_path_matches_the_long_way() {
    let mut r = Rng::new(601, 602);
    for _ in 0..4000 {
        let doc = rand_top_level(&mut r);
        let fast = encode(&doc);
        let slow = encode(&ViaCopy(&doc));
        assert_eq!(fast.is_ok(), slow.is_ok());
        if let (Ok(f), Ok(s)) = (fast, slow) {
            assert_eq!(f, s);
        }
    }
}

// ports property_test.go: TestPropertyDecodeFastPathMatchesTheRoundTrip: a
// generic destination is filled from a float-number parse, and must equal the
// exact parse converted afterwards, which is what the JSON round trip did.
#[test]
fn property_decode_fast_path_matches_the_round_trip() {
    let mut r = Rng::new(701, 702);
    for _ in 0..3000 {
        let doc = rand_top_level(&mut r);
        let Ok(text) = encode(&doc) else { continue };
        let fast = decode::<BTreeMap<String, Value>>(&text);
        let Ok(mut slow) = parse(&text) else { continue };
        slow.make_json_generic();
        let fast = fast.unwrap_or_else(|e| panic!("{e}\n{text}"));
        let fast = Value::Object(fast.into_iter().map(|(k, v)| (k.into(), v)).collect());
        assert_eq!(fast, slow, "decode paths differ\n{text}");
    }
}

// ports property_test.go: TestPropertyCouldBeNumberNeverMissesOne
#[test]
fn property_could_be_number_never_misses_one() {
    let check = |s: &str| {
        if parse_float(s).is_some() {
            assert!(
                could_be_number(s),
                "could_be_number({s:?}) said no but ParseFloat accepts it"
            );
        }
    };
    for s in [
        "0", "-0", "+1", ".5", "-.5", "+.5", "1e10", "1E-10", "-1e+10", "0x1p-2", "Inf", "+Inf",
        "-Inf", "inf", "infinity", "NaN", "nan", "1_000", "01", "1.", "..", "", " 1", "1 ", "abc",
        "e5", "-", "+",
    ] {
        check(s);
    }
    let mut r = Rng::new(801, 802);
    let alphabet: Vec<char> = "0123456789+-.eExXpPinfaINFA_ ".chars().collect();
    for _ in 0..20000 {
        let n = r.n(8);
        let s: String = (0..n).map(|_| alphabet[r.n(alphabet.len())]).collect();
        check(&s);
    }
}
