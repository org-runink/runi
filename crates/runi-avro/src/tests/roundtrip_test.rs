// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use super::*;
use crate::{CODEC_DEFLATE, CODEC_NULL, read_ocf, write_ocf};

fn reader(b: &[u8]) -> &[u8] {
    b
}

#[test]
fn blob_round_trip() {
    for input in [vec![], vec![], b"x".to_vec(), b"ab".repeat(5000)] {
        let mut e = Encoder::new();
        e.blob(&input);
        let mut r = reader(e.bytes());
        assert_eq!(Decoder::new(&mut r).blob().unwrap(), input);
    }
}

#[test]
fn blob_rejects_negative_length() {
    let mut e = Encoder::new();
    e.long(-5);
    let mut r = reader(e.bytes());
    let err = Decoder::new(&mut r).blob().unwrap_err();
    assert!(err.to_string().contains("negative length"), "{err}");
}

#[test]
fn blob_truncated_input() {
    let mut e = Encoder::new();
    e.long(1 << 20);
    let mut r = reader(e.bytes());
    assert!(Decoder::new(&mut r).blob().is_err());
    let mut r = reader(&[]);
    assert!(Decoder::new(&mut r).blob().is_err());
}

#[test]
fn optional_string() {
    let mut e = Encoder::new();
    e.optional_string(Some("hello"));
    let mut r = reader(e.bytes());
    assert_eq!(
        Decoder::new(&mut r).optional_string().unwrap(),
        Some("hello".into())
    );
    e.reset();
    e.optional_string(None);
    let mut r = reader(e.bytes());
    assert_eq!(Decoder::new(&mut r).optional_string().unwrap(), None);
    let mut r = reader(&[]);
    assert!(Decoder::new(&mut r).optional_string().is_err());
}

#[test]
fn float64_array_round_trip() {
    for input in [
        vec![],
        vec![1.5],
        vec![0.0, -0.0, 1e308, -1e308, f64::from_bits(1)],
        vec![0.0; 1000],
    ] {
        let mut e = Encoder::new();
        e.float64_array(&input);
        let mut r = reader(e.bytes());
        assert_eq!(Decoder::new(&mut r).float64_array().unwrap(), input);
    }
}

#[test]
fn float64_array_block_with_size_form() {
    let mut e = Encoder::new();
    e.long(-2);
    e.long(16);
    e.double(1.0);
    e.double(2.0);
    e.long(0);
    let mut r = reader(e.bytes());
    assert_eq!(
        Decoder::new(&mut r).float64_array().unwrap(),
        vec![1.0, 2.0]
    );
}

#[test]
fn float64_array_truncated() {
    let mut e = Encoder::new();
    e.long(3);
    e.double(1.0);
    let mut r = reader(e.bytes());
    assert!(Decoder::new(&mut r).float64_array().is_err());
    let mut r = reader(&[]);
    assert!(Decoder::new(&mut r).float64_array().is_err());
}

#[test]
fn float64_matrix_round_trip() {
    let cases: Vec<Vec<Vec<f64>>> = vec![
        vec![],
        vec![vec![1.0, 2.0, 3.0]],
        vec![vec![1.0], vec![2.0, 3.0], vec![]],
        vec![vec![1.5, -2.5], vec![0.0, 1e-300]],
    ];
    for input in cases {
        let mut e = Encoder::new();
        e.float64_matrix(&input);
        let mut r = reader(e.bytes());
        assert_eq!(Decoder::new(&mut r).float64_matrix().unwrap(), input);
    }
}

#[test]
fn float64_matrix_block_with_size_form() {
    let mut e = Encoder::new();
    e.long(-1);
    e.long(8);
    e.float64_array(&[7.0, 8.0]);
    e.long(0);
    let mut r = reader(e.bytes());
    assert_eq!(
        Decoder::new(&mut r).float64_matrix().unwrap(),
        vec![vec![7.0, 8.0]]
    );
}

#[test]
fn float64_matrix_truncated() {
    let mut e = Encoder::new();
    e.long(2);
    e.float64_array(&[1.0]);
    let mut r = reader(e.bytes());
    assert!(Decoder::new(&mut r).float64_matrix().is_err());
    let mut r = reader(&[]);
    assert!(Decoder::new(&mut r).float64_matrix().is_err());
}

#[test]
fn write_ocf_rejects_an_unknown_codec() {
    let mut buf = Vec::new();
    let err = write_ocf(
        &mut buf,
        r#"{"type":"record","name":"R","fields":[]}"#,
        "snappy",
        &[1i64],
        |e, v| e.long(*v),
    )
    .unwrap_err();
    assert!(err.is_invalid());
    assert!(buf.is_empty(), "wrote {} bytes before refusing", buf.len());
}

#[test]
fn read_ocf_rejects_non_ocf_input() {
    for input in [
        &b""[..],
        b"not an avro file",
        b"Obj",
        &[b'O', b'b', b'j', 0x09],
    ] {
        assert!(
            read_ocf(input, |d| d.long()).is_err(),
            "accepted {input:?} as a container"
        );
    }
}

#[test]
fn write_read_ocf_both_codecs() {
    let schema = r#"{"type":"record","name":"N","fields":[{"name":"v","type":"long"}]}"#;
    let input = [1i64, 2, 3, 4, 5];
    for codec in [CODEC_NULL, CODEC_DEFLATE] {
        let mut buf = Vec::new();
        write_ocf(&mut buf, schema, codec, &input, |e, v| e.long(*v)).unwrap();
        let (hdr, got) = read_ocf(&buf[..], |d| d.long()).unwrap();
        assert_eq!(hdr.codec, codec);
        assert_eq!(got, input);
    }
}

//
// In Rust a returned String/Vec cannot alias the window (the borrow checker
// forbids it); the test still runs both readers to pin the refill path.
#[test]
fn decoded_strings_do_not_alias_the_window() {
    let mut e = Encoder::new();
    e.string("first-record-name");
    e.blob(b"first-record-blob");
    e.string("SECOND-RECORD-NAME");
    e.blob(b"SECOND-RECORD-BLOB");
    let whole: Box<dyn Read> = Box::new(io::Cursor::new(e.bytes().to_vec()));
    let one: Box<dyn Read> = Box::new(OneByteReader(e.bytes().to_vec(), 0));
    for (name, mut r) in [("whole", whole), ("one byte", one)] {
        let mut d = Decoder::new(&mut r);
        let s1 = d.string().unwrap();
        let mut b1 = d.blob().unwrap();
        let s2 = d.string().unwrap();
        let b2 = d.blob().unwrap();
        assert_eq!(s1, "first-record-name", "{name}");
        assert_eq!(b1, b"first-record-blob", "{name}");
        assert_eq!(s2, "SECOND-RECORD-NAME", "{name}");
        assert_eq!(b2, b"SECOND-RECORD-BLOB", "{name}");
        b1[0] = b'X';
        assert_eq!(s2, "SECOND-RECORD-NAME", "{name}");
    }
}
