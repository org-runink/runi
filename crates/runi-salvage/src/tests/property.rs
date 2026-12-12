// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use std::collections::BTreeMap;

use super::*;

/// randJSON: nested objects, arrays, strings with quotes and backslashes in
/// them, numbers, booleans and nulls.
pub(crate) fn rand_json(r: &mut Rng, depth: usize) -> Json {
    if depth == 0 {
        return match r.int_n(4) {
            0 => Json::String(rand_string(r)),
            1 => Json::Number(r.norm() * 100.0),
            2 => Json::Bool(r.int_n(2) == 0),
            _ => Json::Null,
        };
    }
    match r.int_n(6) {
        0 | 1 => {
            let mut m = BTreeMap::new();
            for _ in 0..r.int_n(4) {
                let k = rand_string(r);
                m.insert(k, rand_json(r, depth - 1));
            }
            Json::Object(m)
        }
        2 | 3 => Json::Array((0..r.int_n(4)).map(|_| rand_json(r, depth - 1)).collect()),
        _ => rand_json(r, 0),
    }
}

/// randString: the characters that break a naive scanner.
pub(crate) fn rand_string(r: &mut Rng) -> String {
    const ALPHABET: &[char] = &[
        'a', 'b', 'c', ' ', '{', '}', '[', ']', '"', '\\', '\n', '\t', ',', ':',
    ];
    (0..r.int_n(8))
        .map(|_| ALPHABET[r.int_n(ALPHABET.len())])
        .collect()
}

// ports property_test.go: TestPropertyScanOffsetsAlwaysMatchTheText
#[test]
fn property_scan_offsets_always_match_the_text() {
    let mut r = Rng(41);
    for _ in 0..3000 {
        let text = rand_string(&mut r) + &rand_json(&mut r, 3).to_json() + &rand_string(&mut r);
        for got in scan(&text).0 {
            assert!(
                got.start < got.end && got.end <= text.len(),
                "{got:?} in {text:?}"
            );
            assert_eq!(&text[got.start..got.end], got.json);
        }
    }
}

// ports property_test.go: TestPropertyScanValuesAreDisjointAndOrdered
#[test]
fn property_scan_values_are_disjoint_and_ordered() {
    let mut r = Rng(43);
    for _ in 0..3000 {
        let mut parts = Vec::new();
        for _ in 0..1 + r.int_n(4) {
            parts.push(rand_string(&mut r));
            parts.push(rand_json(&mut r, 2).to_json());
        }
        let text = parts.join(" ");
        let vals = scan(&text).0;
        for w in vals.windows(2) {
            assert!(w[1].start >= w[0].end, "overlap in {text:?}");
        }
    }
}

// ports property_test.go: TestPropertyAnyWrappedValueRoundTrips
#[test]
fn property_any_wrapped_value_round_trips() {
    let mut r = Rng(45);
    for _ in 0..3000 {
        let v = rand_json(&mut r, 3);
        if !matches!(v, Json::Object(_) | Json::Array(_)) {
            continue; // scan looks for bracketed values, by design
        }
        let raw = v.to_json();
        let text = format!("Sure, here you go:\n```json\n{raw}\n```\nHope that helps.");
        let mut got = Json::Null;
        decode(&text, &mut got).unwrap_or_else(|e| panic!("decode failed on {raw:?}: {e}"));
        let mut want = Json::Null;
        decode(&raw, &mut want).expect("raw decodes");
        assert_eq!(
            got.to_json(),
            want.to_json(),
            "round trip changed the value"
        );
        assert_eq!(got, v, "the value is not the one marshalled");
    }
}

// ports property_test.go: TestPropertyEveryTruncationFailsClosed
#[test]
fn property_every_truncation_fails_closed() {
    let mut r = Rng(47);
    let mut checked = 0;
    let mut i = 0;
    while i < 4000 && checked < 2000 {
        i += 1;
        let inner: Vec<Json> = (0..1 + r.int_n(4))
            .map(|j| {
                let mut m = BTreeMap::new();
                m.insert("id".to_owned(), Json::Number(j as f64));
                m.insert("note".to_owned(), Json::String(rand_string(&mut r)));
                Json::Object(m)
            })
            .collect();
        let mut top = BTreeMap::new();
        top.insert("findings".to_owned(), Json::Array(inner));
        let full = Json::Object(top).to_json();
        let mut cut = 1 + r.int_n(full.len() - 1); // strictly inside
        while !full.is_char_boundary(cut) {
            cut -= 1;
        }
        let text = &full[..cut];
        checked += 1;
        let (vals, truncated) = scan(text);
        if truncated {
            continue;
        }
        for got in vals {
            assert!(
                !(got.start == 0 && got.end == text.len()),
                "a {cut}-byte cut was returned whole and NOT flagged: {:?}",
                got.json
            );
        }
    }
}

/// strayProse: filler that cannot merge two values into one.
fn stray_prose(r: &mut Rng) -> String {
    const ALPHABET: &[char] = &['a', 'b', 'c', ' ', ':', ',', '}', ']', '\n', '\t'];
    (0..r.int_n(8))
        .map(|_| ALPHABET[r.int_n(ALPHABET.len())])
        .collect()
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Dest {
    a: i64,
    b: String,
}

impl Object for Dest {
    const FIELDS: &'static [&'static str] = &["a", "b"];
    fn field(&mut self, i: usize) -> Slot<'_> {
        if i == 0 {
            Slot::I64(&mut self.a)
        } else {
            Slot::Str(&mut self.b)
        }
    }
}

// ports property_test.go: TestPropertyDecodeOneNeverPartiallyFills
#[test]
fn property_decode_one_never_partially_fills() {
    let mut r = Rng(49);
    let obj = |r: &mut Rng| {
        let mut m = BTreeMap::new();
        m.insert("a".to_owned(), Json::Number((1 + r.int_n(100)) as f64));
        m.insert("b".to_owned(), Json::String(rand_string(r)));
        Json::Object(m).to_json()
    };
    for _ in 0..2000 {
        let text = stray_prose(&mut r) + &obj(&mut r) + &stray_prose(&mut r) + &obj(&mut r);
        let sentinel = Dest {
            a: -7,
            b: "untouched".into(),
        };
        let mut got = sentinel.clone();
        assert!(
            decode_one(&text, &mut got).is_err(),
            "decode_one accepted two candidates: {text:?}"
        );
        assert_eq!(
            got, sentinel,
            "decode_one wrote to the destination before failing"
        );
    }
}

// ports property_test.go: TestPropertyFirstIsTheFirstValidScanValue
#[test]
fn property_first_is_the_first_valid_scan_value() {
    let mut r = Rng(51);
    for _ in 0..3000 {
        let text = rand_string(&mut r) + &rand_json(&mut r, 3).to_json() + &rand_string(&mut r);
        let want = scan(&text).0.into_iter().map(|v| v.json).find(|j| valid(j));
        assert_eq!(first(&text), want, "text {text:?}");
    }
}

/// scanReference: the loop as it was, a byte at a time.
fn scan_reference(text: &str) -> (Vec<Value<'_>>, bool) {
    let s = text.as_bytes();
    let mut vals = Vec::new();
    let mut stack: Vec<u8> = Vec::new();
    let mut start: Option<usize> = None;
    let (mut in_string, mut escaped, mut truncated) = (false, false, false);
    let mut loose_quotes = 0;
    for (i, &c) in s.iter().enumerate() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == b'\\' {
                escaped = true;
            } else if c == b'"' {
                in_string = false;
            }
            continue;
        }
        match c {
            b'"' => {
                if stack.is_empty() {
                    loose_quotes += 1;
                    continue;
                }
                in_string = true;
            }
            b'{' | b'[' => {
                if stack.is_empty() {
                    start = Some(i);
                }
                stack.push(c);
            }
            b'}' | b']' => {
                let Some(&top) = stack.last() else { continue };
                let want = if top == b'[' { b']' } else { b'}' };
                if c != want {
                    stack.clear();
                    start = None;
                    truncated = true;
                    continue;
                }
                stack.pop();
                if let (true, Some(st)) = (stack.is_empty(), start) {
                    vals.push(Value {
                        json: &text[st..i + 1],
                        start: st,
                        end: i + 1,
                    });
                    start = None;
                }
            }
            _ => {}
        }
    }
    if !stack.is_empty() || loose_quotes % 2 == 1 {
        truncated = true;
    }
    (vals, truncated)
}

fn same_scan(text: &str) {
    assert_eq!(scan(text), scan_reference(text), "for {text:?}");
}

// ports property_test.go: TestPropertyScanMatchesAByteAtATime
#[test]
fn property_scan_matches_a_byte_at_a_time() {
    let mut r = Rng(57);
    let pieces = [
        "\"",
        "\\\"",
        "\"\\\\\"",
        "{",
        "}",
        "[",
        "]",
        r#"{"a":"}""#,
        " ",
        "\n",
        "abc",
        ":",
        ",",
        r#"{"a":1}"#,
        "[1,2]",
        r#"{"a":[1,{"b":"]"}]}"#,
        "\"unclosed",
        r#"{"a": [}]}"#,
        "\\",
        "\"\"",
    ];
    for _ in 0..6000 {
        let mut text = String::new();
        for _ in 0..r.int_n(10) {
            if r.int_n(5) == 0 {
                text += &rand_string(&mut r);
            } else {
                text += pieces[r.int_n(pieces.len())];
            }
        }
        same_scan(&text);
        let cut = r.int_n(text.len() + 1);
        if cut < text.len() && text.is_char_boundary(cut) {
            same_scan(&text[..cut]);
        }
    }
}

// ports property_test.go: FuzzScan (seed corpus + generated inputs)
#[test]
fn fuzz_scan() {
    for s in [
        "",
        "\"",
        r#"{"a":"}"}"#,
        r#"{"a": [}]}"#,
        r#"x "y {"z":1}"#,
        r#"{"a":"\\"}"#,
        "[[{}]]",
        "{\"a\":\"\\\"",
        "}{",
        r#""a" "b" {"c":1}"#,
    ] {
        same_scan(s);
    }
    // A stack deeper than the scanner's inline array, closed and unclosed.
    same_scan(&("[".repeat(40) + &"]".repeat(40)));
    same_scan(&("x [".to_owned() + &"{\"a\":[".repeat(20) + "1" + &"]}".repeat(19)));
    let alphabet = ['{', '}', '[', ']', '"', '\\', 'a', ' ', ':'];
    let mut r = Rng(0x5ca7);
    for _ in 0..4000 {
        let s: String = (0..r.int_n(48))
            .map(|_| alphabet[r.int_n(alphabet.len())])
            .collect();
        same_scan(&s);
    }
}
