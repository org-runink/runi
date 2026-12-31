// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Every test here is a can-fail control: each one would pass against a
//! "sealer" that passed bytes through, or ignored part of the header, only if
//! the assertion were wrong.

use runi_seal::{Error, Kek, KeyRing, MAGIC, Sealer, VERSION, sealed_key_id};

const MARKER: &[u8] = b"PLAINTEXT-MARKER-7f3a9c";

fn kek(b: u8, id: &str) -> Kek {
    Kek::from_bytes([b; 32], id).expect("valid kek")
}

fn payload() -> Vec<u8> {
    let mut p = b"row: ".to_vec();
    p.extend_from_slice(MARKER);
    p.extend_from_slice(b" end");
    p
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// Offsets into a blob sealed by a KEK whose id has `kid_len` bytes.
struct Layout {
    kid: usize,
    wrap_nonce: usize,
    wrapped: usize,
    wrap_tag: usize,
    nonce: usize,
    body: usize,
}

fn layout(kid_len: usize) -> Layout {
    let kid = MAGIC.len() + 2;
    let wrap_nonce = kid + kid_len;
    let wrapped = wrap_nonce + 12;
    let wrap_tag = wrapped + 32;
    let nonce = wrap_tag + 16;
    let body = nonce + 12;
    Layout {
        kid,
        wrap_nonce,
        wrapped,
        wrap_tag,
        nonce,
        body,
    }
}

#[test]
fn round_trip() {
    let k = kek(1, "k1");
    for len in [0usize, 1, 15, 16, 17, 1024, 65536] {
        let p: Vec<u8> = (0..len).map(|i| (i * 31 % 251) as u8).collect();
        let s = k.seal(b"ctx", &p).unwrap();
        assert_eq!(s.len(), layout(2).body + len + 16);
        assert_eq!(k.open(b"ctx", &s).unwrap(), p, "len {len}");
    }
}

#[test]
fn header_starts_with_magic_and_version() {
    let s = kek(1, "k1").seal(b"", b"x").unwrap();
    assert_eq!(&s[..MAGIC.len()], &MAGIC);
    assert_eq!(s[MAGIC.len()], VERSION);
    assert_eq!(sealed_key_id(&s).unwrap(), "k1");
}

#[test]
fn known_plaintext_marker_is_absent_from_sealed_bytes() {
    let p = payload();
    // Control: the marker really is in the plaintext, so the search works.
    assert!(contains(&p, MARKER));
    let s = kek(1, "k1").seal(b"t/k", &p).unwrap();
    assert!(
        !contains(&s, MARKER),
        "sealed bytes contain the plaintext marker"
    );
}

#[test]
fn two_seals_of_the_same_plaintext_differ() {
    let k = kek(1, "k1");
    let a = k.seal(b"ctx", &payload()).unwrap();
    let b = k.seal(b"ctx", &payload()).unwrap();
    assert_ne!(a, b);
    let l = layout(2);
    assert_ne!(
        a[l.wrapped..l.wrap_tag],
        b[l.wrapped..l.wrap_tag],
        "DEK reused"
    );
    assert_ne!(a[l.nonce..l.body], b[l.nonce..l.body], "nonce reused");
    assert_ne!(a[l.body..], b[l.body..]);
}

#[test]
fn every_flipped_byte_fails_to_open() {
    // Header, wrapped DEK, nonces, ciphertext and tag: no byte is unprotected.
    let k = kek(1, "k1");
    let s = k.seal(b"ctx", b"hello world").unwrap();
    for i in 0..s.len() {
        let mut t = s.clone();
        t[i] ^= 0x01;
        assert!(
            k.open(b"ctx", &t).is_err(),
            "flipping byte {i} still opened"
        );
    }
}

#[test]
fn tampered_regions_fail_with_the_expected_error() {
    let k = kek(1, "k1");
    let s = k.seal(b"ctx", &payload()).unwrap();
    let l = layout(2);
    let flip = |at: usize| {
        let mut t = s.clone();
        t[at] ^= 0x80;
        k.open(b"ctx", &t)
    };
    assert_eq!(flip(0), Err(Error::NotSealed), "magic");
    assert_eq!(
        flip(MAGIC.len()),
        Err(Error::UnsupportedVersion(VERSION ^ 0x80))
    );
    assert!(matches!(
        flip(l.kid),
        Err(Error::UnknownKey(_)) | Err(Error::Malformed)
    ));
    assert_eq!(flip(l.wrap_nonce), Err(Error::Authentication), "wrap nonce");
    assert_eq!(
        flip(l.wrapped + 5),
        Err(Error::Authentication),
        "wrapped DEK"
    );
    assert_eq!(flip(l.wrap_tag), Err(Error::Authentication), "wrap tag");
    assert_eq!(flip(l.nonce), Err(Error::Authentication), "nonce");
    assert_eq!(flip(l.body + 3), Err(Error::Authentication), "ciphertext");
    assert_eq!(flip(s.len() - 1), Err(Error::Authentication), "tag");
}

#[test]
fn wrong_aad_fails() {
    let k = kek(1, "k1");
    let s = k.seal(b"orders/42", b"v").unwrap();
    assert!(k.open(b"orders/42", &s).is_ok());
    assert_eq!(k.open(b"orders/43", &s), Err(Error::Authentication));
    assert_eq!(k.open(b"", &s), Err(Error::Authentication));
    assert_eq!(k.open(b"orders/42\0", &s), Err(Error::Authentication));
}

#[test]
fn wrong_kek_fails() {
    let s = kek(1, "k1").seal(b"ctx", b"v").unwrap();
    // Same id, different material: the DEK unwrap fails.
    assert_eq!(kek(2, "k1").open(b"ctx", &s), Err(Error::Authentication));
    // Different id: refused before any crypto.
    assert_eq!(
        kek(1, "k2").open(b"ctx", &s),
        Err(Error::UnknownKey("k1".into()))
    );
    let ring = KeyRing::new(kek(2, "k1"));
    assert_eq!(ring.open(b"ctx", &s), Err(Error::Authentication));
}

#[test]
fn plaintext_and_garbage_are_refused() {
    let k = kek(1, "k1");
    assert_eq!(k.open(b"ctx", &payload()), Err(Error::NotSealed));
    assert_eq!(k.open(b"ctx", b""), Err(Error::NotSealed));
    assert_eq!(k.open(b"ctx", b"RNSEA"), Err(Error::NotSealed));
    assert_eq!(k.open(b"ctx", b"RNSEAL"), Err(Error::Malformed));
    assert_eq!(k.open(b"ctx", b"RNSEAL\x01"), Err(Error::Malformed));
    assert_eq!(
        k.open(b"ctx", b"RNSEAL\x02\x02k1"),
        Err(Error::UnsupportedVersion(2))
    );
    assert_eq!(k.open(b"ctx", b"RNSEAL\x01\x00"), Err(Error::Malformed));
    // A well-formed magic followed by the plaintext is still refused.
    let mut fake = b"RNSEAL\x01\x02k1".to_vec();
    fake.extend_from_slice(&[0u8; 72]);
    fake.extend_from_slice(&payload());
    assert_eq!(k.open(b"ctx", &fake), Err(Error::Authentication));
}

#[test]
fn truncation_is_refused() {
    let k = kek(1, "k1");
    let s = k.seal(b"ctx", b"hello").unwrap();
    for n in 0..s.len() {
        assert!(k.open(b"ctx", &s[..n]).is_err(), "truncated to {n} opened");
    }
    let mut longer = s.clone();
    longer.push(0);
    assert!(k.open(b"ctx", &longer).is_err());
}

#[test]
fn swapping_the_wrapped_dek_between_objects_fails() {
    let k = kek(1, "k1");
    let a = k.seal(b"ctx", b"aaaa").unwrap();
    let b = k.seal(b"ctx", b"bbbb").unwrap();
    let l = layout(2);
    let mut t = a.clone();
    t[l.wrap_nonce..l.nonce].copy_from_slice(&b[l.wrap_nonce..l.nonce]);
    assert_eq!(k.open(b"ctx", &t), Err(Error::Authentication));
}

#[test]
fn rotation_keeps_old_objects_open() {
    let ring = KeyRing::new(kek(1, "2026-10"));
    let old = ring.seal(b"ctx", b"old").unwrap();
    ring.rotate(kek(2, "2026-11")).unwrap();
    assert_eq!(ring.active_id(), "2026-11");
    let new = ring.seal(b"ctx", b"new").unwrap();
    assert_eq!(sealed_key_id(&old).unwrap(), "2026-10");
    assert_eq!(sealed_key_id(&new).unwrap(), "2026-11");
    assert_eq!(ring.open(b"ctx", &old).unwrap(), b"old");
    assert_eq!(ring.open(b"ctx", &new).unwrap(), b"new");

    // Re-seal onto the active key, then retire the old one.
    let moved = ring.reseal(b"ctx", &old).unwrap();
    assert_eq!(sealed_key_id(&moved).unwrap(), "2026-11");
    assert!(ring.retire("2026-10"));
    assert_eq!(
        ring.open(b"ctx", &old),
        Err(Error::UnknownKey("2026-10".into()))
    );
    assert_eq!(ring.open(b"ctx", &moved).unwrap(), b"old");
    // The active key cannot be retired.
    assert!(!ring.retire("2026-11"));
}

#[test]
fn ring_rejects_duplicate_ids() {
    let ring = KeyRing::new(kek(1, "a"));
    assert_eq!(
        ring.insert(kek(2, "a")),
        Err(Error::DuplicateKeyId("a".into()))
    );
    assert_eq!(
        ring.rotate(kek(2, "a")),
        Err(Error::DuplicateKeyId("a".into()))
    );
    ring.insert(kek(2, "b")).unwrap();
    let s = kek(2, "b").seal(b"", b"x").unwrap();
    assert_eq!(ring.open(b"", &s).unwrap(), b"x");
}

#[test]
fn key_ids_are_bounded() {
    assert_eq!(
        Kek::from_bytes([0; 32], "").err(),
        Some(Error::InvalidKeyId)
    );
    assert_eq!(
        Kek::from_bytes([0; 32], "x".repeat(256)).err(),
        Some(Error::InvalidKeyId)
    );
    let long = Kek::from_bytes([0; 32], "x".repeat(255)).unwrap();
    let s = long.seal(b"", b"v").unwrap();
    assert_eq!(long.open(b"", &s).unwrap(), b"v");
}

#[test]
fn generated_keks_differ() {
    let a = Kek::generate("g").unwrap();
    let b = Kek::generate("g").unwrap();
    let s = a.seal(b"", b"v").unwrap();
    assert_eq!(a.open(b"", &s).unwrap(), b"v");
    assert_eq!(b.open(b"", &s), Err(Error::Authentication));
}

#[test]
fn debug_never_prints_key_material() {
    let k = Kek::from_bytes([0xAB; 32], "visible-id").unwrap();
    let d = format!("{k:?}");
    assert!(d.contains("visible-id"));
    assert!(!d.to_lowercase().contains("ab, ab") && !d.contains("171"));
}

#[test]
fn sealer_is_object_safe_and_shareable() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Kek>();
    assert_send_sync::<KeyRing>();
    let s: std::sync::Arc<dyn Sealer> = std::sync::Arc::new(kek(1, "k1"));
    let b = s.seal(b"", b"v").unwrap();
    assert_eq!(s.open(b"", &b).unwrap(), b"v");
}
