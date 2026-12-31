// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Envelope encryption for data at rest, with AES-256-GCM at both layers.
//!
//! Every sealed object gets its own random 256-bit data key (DEK). The DEK
//! encrypts the payload under a random 96-bit nonce, and is itself encrypted
//! ("wrapped") by a key-encryption key (KEK) that is named by a key id. The
//! sealed bytes carry that id, so a [`KeyRing`] can rotate: it seals with the
//! active KEK and opens with whichever KEK the object names.
//!
//! The format is runi-seal's own (`RNSEAL` v1) and is not interchangeable with
//! any other envelope format.
//!
//! ```
//! use runi_seal::{Kek, KeyRing, Sealer};
//!
//! let ring = KeyRing::new(Kek::from_bytes([7; 32], "kek-2026-11")?);
//! let blob = ring.seal(b"orders/42", b"secret row")?;
//! assert_eq!(ring.open(b"orders/42", &blob)?, b"secret row");
//! // The context is bound: the same blob does not open under another name.
//! assert!(ring.open(b"orders/43", &blob).is_err());
//! # Ok::<(), runi_seal::Error>(())
//! ```
//!
//! # There is no plaintext mode
//!
//! [`Sealer::open`] accepts only bytes that [`Sealer::seal`] produced: anything
//! without the magic header, of an unknown version, truncated, sealed under a
//! KEK the opener does not hold, or whose authentication tag does not verify
//! is an error. Nothing is ever passed through unopened, so a store that reads
//! through a sealer cannot be fed a planted plaintext file.
//!
//! # Format (version 1)
//!
//! ```text
//! magic "RNSEAL" | version 0x01 | kid_len u8 | kid (1..=255 bytes, UTF-8)
//! | wrap_nonce [12] | wrapped_dek [32] | wrap_tag [16] | nonce [12]
//! | ciphertext [..] | tag [16]
//! ```
//!
//! The DEK wrap authenticates `"runi-seal/dek/v1"` followed by the header up to
//! and including the key id. The payload authenticates the WHOLE header
//! (magic through nonce) followed by the caller's context, length-prefixed, so
//! changing any header byte, the wrapped key, the nonce, or the context makes
//! the open fail.
//!
//! # Key hygiene
//!
//! DEKs live in [`zeroize::Zeroizing`] buffers and are wiped as soon as the
//! payload cipher is built. A [`Kek`] keeps only the expanded AES key schedule,
//! which the `aes` crate's `zeroize` feature wipes on drop; the raw bytes passed
//! to [`Kek::from_bytes`] are wiped once the schedule is built. Upstream
//! limitation: the GHASH subkey held by `aes-gcm` 0.10's CLMUL backend is not
//! zeroized on drop.
#![deny(unsafe_code)]

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use aes_gcm::aead::{AeadInPlace, KeyInit};
use aes_gcm::{Aes256Gcm, Key, Nonce, Tag};
use zeroize::{Zeroize, Zeroizing};

/// The first bytes of every sealed object.
pub const MAGIC: [u8; 6] = *b"RNSEAL";
/// The format version this crate writes and reads.
pub const VERSION: u8 = 1;

const NONCE_LEN: usize = 12;
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
const WRAP_DOMAIN: &[u8] = b"runi-seal/dek/v1";
/// magic, version, kid_len.
const PREFIX_LEN: usize = MAGIC.len() + 2;
/// wrap_nonce, wrapped_dek, wrap_tag, nonce: the header after the key id.
const FIXED_TAIL: usize = NONCE_LEN + KEY_LEN + TAG_LEN + NONCE_LEN;

/// Why sealing or opening failed. Deliberately coarse on the authentication
/// side: a wrong key, a flipped bit and a swapped context all read as
/// [`Error::Authentication`], so a caller cannot be used as an oracle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The input does not start with the magic header: it was never sealed.
    NotSealed,
    /// A sealed object of a format version this build does not read.
    UnsupportedVersion(u8),
    /// The header is truncated or inconsistent.
    Malformed,
    /// The object names a KEK the opener does not hold.
    UnknownKey(String),
    /// A tag did not verify: tampered bytes, wrong KEK material, or wrong context.
    Authentication,
    /// A key id that is empty or longer than 255 bytes.
    InvalidKeyId,
    /// The operating system's random source failed.
    Random,
    /// A key ring was given a second KEK under an id it already holds.
    DuplicateKeyId(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotSealed => f.write_str("runi-seal: input is not a sealed object"),
            Error::UnsupportedVersion(v) => write!(f, "runi-seal: unsupported format version {v}"),
            Error::Malformed => f.write_str("runi-seal: malformed sealed object"),
            Error::UnknownKey(id) => write!(f, "runi-seal: no key-encryption key {id:?}"),
            Error::Authentication => f.write_str("runi-seal: authentication failed"),
            Error::InvalidKeyId => f.write_str("runi-seal: key id must be 1..=255 bytes"),
            Error::Random => f.write_str("runi-seal: random source failed"),
            Error::DuplicateKeyId(id) => write!(f, "runi-seal: key id {id:?} already present"),
        }
    }
}

impl std::error::Error for Error {}

/// Seals and opens objects. Implementations are safe to share between threads.
///
/// `aad` is the caller's context, such as a table and key name. It is not
/// stored in the sealed bytes; it must be supplied again to open them, and a
/// different context fails the open.
pub trait Sealer: Send + Sync {
    /// Encrypts `plaintext` under a fresh DEK and nonce.
    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error>;
    /// Authenticates and decrypts what [`Sealer::seal`] produced. Never returns
    /// bytes that were not sealed.
    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error>;
}

impl<S: Sealer + ?Sized> Sealer for Arc<S> {
    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        (**self).seal(aad, plaintext)
    }
    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
        (**self).open(aad, sealed)
    }
}

impl<S: Sealer + ?Sized> Sealer for &S {
    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        (**self).seal(aad, plaintext)
    }
    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
        (**self).open(aad, sealed)
    }
}

/// A key-encryption key and its id. Its material is never printed, cloned or
/// exposed, and is wiped on drop.
pub struct Kek {
    id: String,
    cipher: Aes256Gcm,
}

impl Kek {
    /// Builds a KEK from 32 bytes of key material. The id is stored in every
    /// object this KEK seals and must be 1..=255 bytes.
    ///
    /// The bytes are taken by value and wiped here once the key schedule is
    /// built; wiping any copy the caller kept is the caller's job.
    pub fn from_bytes(mut bytes: [u8; KEY_LEN], id: impl Into<String>) -> Result<Self, Error> {
        let id = id.into();
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&bytes));
        bytes.zeroize();
        if id.is_empty() || id.len() > usize::from(u8::MAX) {
            return Err(Error::InvalidKeyId);
        }
        Ok(Kek { id, cipher })
    }

    /// Builds a KEK from fresh OS randomness.
    pub fn generate(id: impl Into<String>) -> Result<Self, Error> {
        let mut bytes = Zeroizing::new([0u8; KEY_LEN]);
        random(&mut bytes[..])?;
        Kek::from_bytes(*bytes, id)
    }

    /// The key id written into sealed objects.
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl fmt::Debug for Kek {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Kek")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Sealer for Kek {
    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        seal_with(self, aad, plaintext)
    }
    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
        let h = parse(sealed)?;
        if h.kid != self.id {
            return Err(Error::UnknownKey(h.kid.to_owned()));
        }
        open_with(self, &h, aad, sealed)
    }
}

/// A set of KEKs: one active for sealing, all of them for opening.
///
/// Rotation is [`KeyRing::rotate`]: the new KEK seals from then on, and the
/// old ones stay to open what they sealed. [`KeyRing::reseal`] moves one object
/// onto the active KEK, after which an old KEK can be [`KeyRing::retire`]d.
pub struct KeyRing {
    inner: RwLock<Ring>,
}

struct Ring {
    active: Arc<Kek>,
    keys: HashMap<String, Arc<Kek>>,
}

impl KeyRing {
    /// A ring holding one KEK, which is active.
    pub fn new(active: Kek) -> Self {
        let active = Arc::new(active);
        let mut keys = HashMap::new();
        keys.insert(active.id.clone(), Arc::clone(&active));
        KeyRing {
            inner: RwLock::new(Ring { active, keys }),
        }
    }

    /// Adds a KEK for opening only.
    pub fn insert(&self, kek: Kek) -> Result<(), Error> {
        let mut r = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if r.keys.contains_key(&kek.id) {
            return Err(Error::DuplicateKeyId(kek.id.clone()));
        }
        r.keys.insert(kek.id.clone(), Arc::new(kek));
        Ok(())
    }

    /// Makes `kek` the sealing key. The previous one is kept for opening.
    pub fn rotate(&self, kek: Kek) -> Result<(), Error> {
        let mut r = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if r.keys.contains_key(&kek.id) {
            return Err(Error::DuplicateKeyId(kek.id.clone()));
        }
        let kek = Arc::new(kek);
        r.keys.insert(kek.id.clone(), Arc::clone(&kek));
        r.active = kek;
        Ok(())
    }

    /// Removes a KEK that is not active. Objects it sealed no longer open.
    /// Reports whether it was present.
    pub fn retire(&self, id: &str) -> bool {
        let mut r = self.inner.write().unwrap_or_else(PoisonError::into_inner);
        if r.active.id == id {
            return false;
        }
        r.keys.remove(id).is_some()
    }

    /// The id of the active KEK.
    pub fn active_id(&self) -> String {
        let r = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        r.active.id.clone()
    }

    /// Opens `sealed` and seals it again under the active KEK with a fresh DEK.
    pub fn reseal(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
        let plain = Zeroizing::new(self.open(aad, sealed)?);
        self.seal(aad, &plain[..])
    }

    fn lookup(&self, id: &str) -> Option<Arc<Kek>> {
        let r = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        r.keys.get(id).cloned()
    }
}

impl fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let r = self.inner.read().unwrap_or_else(PoisonError::into_inner);
        let mut ids: Vec<&str> = r.keys.keys().map(String::as_str).collect();
        ids.sort_unstable();
        f.debug_struct("KeyRing")
            .field("active", &r.active.id)
            .field("keys", &ids)
            .finish()
    }
}

impl Sealer for KeyRing {
    fn seal(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
        let active = {
            let r = self.inner.read().unwrap_or_else(PoisonError::into_inner);
            Arc::clone(&r.active)
        };
        seal_with(&active, aad, plaintext)
    }
    fn open(&self, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
        let h = parse(sealed)?;
        let kek = self
            .lookup(h.kid)
            .ok_or_else(|| Error::UnknownKey(h.kid.to_owned()))?;
        open_with(&kek, &h, aad, sealed)
    }
}

/// The key id a sealed object names, without opening it. Errors as
/// [`Sealer::open`] does for input that is not a well-formed sealed object.
pub fn sealed_key_id(sealed: &[u8]) -> Result<&str, Error> {
    parse(sealed).map(|h| h.kid)
}

/// Fills `buf` from the kernel's random source (getrandom(2), blocking until the pool is
/// initialised). Linux only; this avoids a getrandom-crate dependency and its
/// platform dependencies.
#[allow(unsafe_code)]
pub fn random(buf: &mut [u8]) -> Result<(), Error> {
    let mut done = 0;
    while done < buf.len() {
        let tail = &mut buf[done..];
        // SAFETY: the pointer and length name `tail`, valid writable memory of exactly that
        // many bytes; getrandom(2) writes at most that many and returns how many it wrote.
        let n = unsafe { libc::getrandom(tail.as_mut_ptr().cast(), tail.len(), 0) };
        if n > 0 {
            done += n as usize;
        } else if std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            return Err(Error::Random);
        }
    }
    Ok(())
}

struct Header<'a> {
    kid: &'a str,
    /// Length of the header up to and including the key id.
    kid_end: usize,
    /// Length of the whole header; the ciphertext starts here.
    len: usize,
}

fn parse(sealed: &[u8]) -> Result<Header<'_>, Error> {
    if sealed.len() < MAGIC.len() || sealed[..MAGIC.len()] != MAGIC {
        return Err(Error::NotSealed);
    }
    let version = *sealed.get(MAGIC.len()).ok_or(Error::Malformed)?;
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }
    let kid_len = usize::from(*sealed.get(MAGIC.len() + 1).ok_or(Error::Malformed)?);
    if kid_len == 0 {
        return Err(Error::Malformed);
    }
    let kid_end = PREFIX_LEN + kid_len;
    let len = kid_end + FIXED_TAIL;
    if sealed.len() < len + TAG_LEN {
        return Err(Error::Malformed);
    }
    let kid = std::str::from_utf8(&sealed[PREFIX_LEN..kid_end]).map_err(|_| Error::Malformed)?;
    Ok(Header { kid, kid_end, len })
}

/// The payload's associated data: the whole header, then the caller's
/// context, length-prefixed.
fn payload_aad(header: &[u8], aad: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(header.len() + 8 + aad.len());
    out.extend_from_slice(header);
    out.extend_from_slice(&(aad.len() as u64).to_be_bytes());
    out.extend_from_slice(aad);
    out
}

fn wrap_aad(prefix: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(WRAP_DOMAIN.len() + prefix.len());
    out.extend_from_slice(WRAP_DOMAIN);
    out.extend_from_slice(prefix);
    out
}

fn seal_with(kek: &Kek, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, Error> {
    let kid = kek.id.as_bytes();
    let kid_end = PREFIX_LEN + kid.len();
    let header_len = kid_end + FIXED_TAIL;
    let mut out = Vec::with_capacity(header_len + plaintext.len() + TAG_LEN);
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    // from_bytes bounds the id to 255 bytes.
    out.push(u8::try_from(kid.len()).map_err(|_| Error::InvalidKeyId)?);
    out.extend_from_slice(kid);

    // Wrap a fresh DEK under the KEK.
    let mut wrap_nonce = [0u8; NONCE_LEN];
    random(&mut wrap_nonce)?;
    let mut dek = Zeroizing::new([0u8; KEY_LEN]);
    random(&mut dek[..])?;
    let mut wrapped = Zeroizing::new(*dek);
    let wrap_tag = kek
        .cipher
        .encrypt_in_place_detached(
            Nonce::from_slice(&wrap_nonce),
            &wrap_aad(&out[..kid_end]),
            &mut wrapped[..],
        )
        .map_err(|_| Error::Authentication)?;
    out.extend_from_slice(&wrap_nonce);
    out.extend_from_slice(&wrapped[..]);
    out.extend_from_slice(&wrap_tag);

    let mut nonce = [0u8; NONCE_LEN];
    random(&mut nonce)?;
    out.extend_from_slice(&nonce);
    debug_assert_eq!(out.len(), header_len);

    let dek_cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&dek[..]));
    drop(dek);
    let aad = payload_aad(&out, aad);
    out.extend_from_slice(plaintext);
    let tag = dek_cipher
        .encrypt_in_place_detached(Nonce::from_slice(&nonce), &aad, &mut out[header_len..])
        .map_err(|_| Error::Authentication)?;
    out.extend_from_slice(&tag);
    Ok(out)
}

fn open_with(kek: &Kek, h: &Header<'_>, aad: &[u8], sealed: &[u8]) -> Result<Vec<u8>, Error> {
    let mut at = h.kid_end;
    let wrap_nonce = &sealed[at..at + NONCE_LEN];
    at += NONCE_LEN;
    let mut dek = Zeroizing::new([0u8; KEY_LEN]);
    dek.copy_from_slice(&sealed[at..at + KEY_LEN]);
    at += KEY_LEN;
    let wrap_tag = &sealed[at..at + TAG_LEN];
    at += TAG_LEN;
    let nonce = &sealed[at..at + NONCE_LEN];
    kek.cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(wrap_nonce),
            &wrap_aad(&sealed[..h.kid_end]),
            &mut dek[..],
            Tag::from_slice(wrap_tag),
        )
        .map_err(|_| Error::Authentication)?;
    let dek_cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&dek[..]));
    drop(dek);

    let body = &sealed[h.len..];
    let (ct, tag) = body.split_at(body.len() - TAG_LEN);
    let mut out = ct.to_vec();
    if dek_cipher
        .decrypt_in_place_detached(
            Nonce::from_slice(nonce),
            &payload_aad(&sealed[..h.len], aad),
            &mut out,
            Tag::from_slice(tag),
        )
        .is_err()
    {
        out.zeroize();
        return Err(Error::Authentication);
    }
    Ok(out)
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
