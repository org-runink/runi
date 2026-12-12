// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! A dependency-free implementation of the Apache Avro binary encoding and the
//! Avro Object Container File (OCF) format: enough of the specification to
//! persist typed records in a self-describing, splittable, compressed
//! container.
//!
//! Apache Avro is a data serialisation format created and maintained by the
//! Apache Software Foundation, specified at <https://avro.apache.org>. This
//! crate is an independent implementation of that public specification; it is
//! not affiliated with or endorsed by the ASF.
//!
//! Implemented: the binary encoding for the primitive types, records, arrays,
//! maps, unions and enums; OCF read and write with the `null` and `deflate`
//! codecs (raw DEFLATE, RFC 1951, implemented here in std-only Rust); the sync
//! marker and block framing that make a file splittable.
//!
//! NOT implemented: schema resolution between a writer's and a reader's
//! schema, schema registries, RPC, and the snappy and zstd codecs. A file is
//! read with the schema it carries.
//!
//! ```
//! use runi_avro::{CODEC_DEFLATE, Decoder, Encoder, read_ocf_bytes, write_ocf};
//!
//! let rows = vec![(1i64, "a".to_string()), (2, "b".to_string())];
//! let mut file = Vec::new();
//! write_ocf(&mut file, r#"{"type":"record","name":"R","fields":[]}"#, CODEC_DEFLATE, &rows,
//!     |e: &mut Encoder, r: &(i64, String)| { e.long(r.0); e.string(&r.1); })?;
//! let (hdr, back) = read_ocf_bytes(&file, |d: &mut Decoder<'_>| Ok((d.long()?, d.string()?)))?;
//! assert_eq!(hdr.codec, "deflate");
//! assert_eq!(back, rows);
//! # Ok::<(), runi_avro::Error>(())
//! ```
#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::fmt;
use std::io::{self, Read};

mod deflate;
mod inflate;
mod ocf;

pub use ocf::{
    CODEC_DEFLATE, CODEC_NULL, OcfHeader, read_ocf, read_ocf_bytes, read_ocf_partial, write_ocf,
};

#[doc(hidden)]
pub use ocf::{compressors_built, decompressors_built};

#[cfg(test)]
mod tests;

/// Why encoding or decoding failed.
///
/// Only [`Error::Invalid`] is a bad argument; everything else is a problem
/// with the data or the I/O underneath it.
#[derive(Debug)]
pub enum Error {
    /// A bad argument, such as a codec `write_ocf` does not implement.
    Invalid(String),
    /// The input ended exactly on a value boundary.
    Eof,
    /// The input ended inside a value.
    UnexpectedEof,
    /// The reader kept returning zero bytes without an error or end of input.
    NoProgress,
    /// A varint ran past 64 bits.
    Overflow,
    /// The reader or writer failed.
    Io(io::Error),
    /// The data is corrupt: bad magic, unsupported codec, broken framing.
    Corrupt(String),
    /// Record `index` of a block failed to decode.
    Record(i64, Box<Error>),
    /// An error raised by caller code (a marshal/unmarshal function) or the
    /// random source.
    Custom(String),
}

impl Error {
    /// True only for a bad argument ([`Error::Invalid`]).
    pub fn is_invalid(&self) -> bool {
        matches!(self, Error::Invalid(_))
    }

    /// True for a clean end of input ([`Error::Eof`]).
    pub fn is_eof(&self) -> bool {
        matches!(self, Error::Eof)
    }

    /// True for any form of input ending too early: a value cut in half, a
    /// truncated block, or (through [`Error::Record`]) a record cut short.
    pub fn is_truncation(&self) -> bool {
        match self {
            Error::UnexpectedEof => true,
            Error::Corrupt(m) => m.contains("truncated"),
            Error::Record(_, e) => e.is_truncation() || e.is_eof(),
            _ => false,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Invalid(m) => write!(f, "avro: invalid argument: {m}"),
            Error::Eof => f.write_str("EOF"),
            Error::UnexpectedEof => f.write_str("unexpected EOF"),
            Error::NoProgress => f.write_str("multiple Read calls return no data or error"),
            Error::Overflow => f.write_str("avro: varint overflow"),
            Error::Io(e) => write!(f, "avro: {e}"),
            Error::Corrupt(m) => write!(f, "avro: {m}"),
            Error::Record(i, e) => write!(f, "avro: decode record {i}: {e}"),
            Error::Custom(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Record(_, e) => Some(e.as_ref()),
            _ => None,
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

// ── binary primitives ────────────────────────────────────────────────────────

/// The most bytes a 64-bit varint can occupy.
const MAX_VARINT_LEN: usize = 10;
/// The smallest window a decoder refilling from a reader grows to.
pub(crate) const MIN_WINDOW: usize = 8192;
/// Bounds a reader that keeps returning `Ok(0)` without being at its end.
const MAX_EMPTY_READS: usize = 100;

/// Writes Avro binary primitives to a buffer. `Encoder::default()` is empty
/// and ready to use.
#[derive(Debug, Default, Clone)]
pub struct Encoder {
    buf: Vec<u8>,
}

impl Encoder {
    /// An empty encoder.
    pub fn new() -> Self {
        Self::default()
    }

    /// An empty encoder with room for `n` bytes.
    pub fn with_capacity(n: usize) -> Self {
        Self {
            buf: Vec::with_capacity(n),
        }
    }

    /// The accumulated encoding.
    pub fn bytes(&self) -> &[u8] {
        &self.buf
    }

    /// The accumulated encoding, by value.
    pub fn into_bytes(self) -> Vec<u8> {
        self.buf
    }

    /// Clears the buffer for reuse, keeping its capacity.
    pub fn reset(&mut self) {
        self.buf.clear();
    }

    /// Bytes encoded so far.
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    /// True when nothing has been encoded.
    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    /// Appends raw bytes with no framing (OCF magic, sync markers).
    pub fn raw(&mut self, b: &[u8]) {
        self.buf.extend_from_slice(b);
    }

    /// A variable-length zig-zag encoded 64-bit integer (Avro long/int).
    #[inline]
    pub fn long(&mut self, v: i64) {
        let mut u = ((v << 1) ^ (v >> 63)) as u64;
        let mut b = [0u8; MAX_VARINT_LEN];
        let mut n = 0;
        while u & !0x7f != 0 {
            b[n] = (u as u8 & 0x7f) | 0x80;
            u >>= 7;
            n += 1;
        }
        b[n] = u as u8;
        self.buf.extend_from_slice(&b[..=n]);
    }

    /// Avro int: the same wire form as long.
    #[inline]
    pub fn int(&mut self, v: i32) {
        self.long(i64::from(v));
    }

    /// A single 0/1 byte.
    #[inline]
    pub fn bool(&mut self, v: bool) {
        self.buf.push(u8::from(v));
    }

    /// A length-prefixed byte slice (Avro bytes).
    #[inline]
    pub fn blob(&mut self, b: &[u8]) {
        self.long(b.len() as i64);
        self.buf.extend_from_slice(b);
    }

    /// A length-prefixed UTF-8 string. The prefix is the byte length.
    #[inline]
    pub fn string(&mut self, s: &str) {
        self.blob(s.as_bytes());
    }

    /// An 8-byte little-endian IEEE-754 double.
    #[inline]
    pub fn double(&mut self, v: f64) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }

    /// A 4-byte little-endian IEEE-754 float.
    #[inline]
    pub fn float(&mut self, v: f32) {
        self.buf.extend_from_slice(&v.to_bits().to_le_bytes());
    }

    /// A union `{null, string}`: branch 0 for `None`, branch 1 then the value.
    pub fn optional_string(&mut self, s: Option<&str>) {
        match s {
            None => self.long(0),
            Some(s) => {
                self.long(1);
                self.string(s);
            }
        }
    }

    /// An `array<double>` as a single positive block plus terminator.
    pub fn float64_array(&mut self, xs: &[f64]) {
        if !xs.is_empty() {
            self.long(xs.len() as i64);
            self.buf.reserve(xs.len() * 8 + 1);
            for x in xs {
                self.double(*x);
            }
        }
        self.long(0);
    }

    /// An `array<array<double>>` as an outer block of inner arrays plus
    /// terminator.
    pub fn float64_matrix<R: AsRef<[f64]>>(&mut self, m: &[R]) {
        if !m.is_empty() {
            self.long(m.len() as i64);
            for row in m {
                self.float64_array(row.as_ref());
            }
        }
        self.long(0);
    }
}

/// Reads Avro binary primitives out of a window of bytes, refilling the window
/// from a reader when it runs dry. A decoder over a slice
/// ([`Decoder::from_slice`]) does no I/O and copies nothing up front.
///
/// Every string and blob it returns is a copy: the window is reused, and a
/// value that aliased it would change under its owner.
pub struct Decoder<'a> {
    buf: Cow<'a, [u8]>,
    pos: usize,
    /// The window's growth capacity in reader mode.
    cap: usize,
    src: Option<&'a mut dyn Read>,
}

impl fmt::Debug for Decoder<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decoder")
            .field("buffered", &(self.buf.len() - self.pos))
            .field("reader", &self.src.is_some())
            .finish()
    }
}

impl<'a> Decoder<'a> {
    /// A decoder that refills its window from `r`.
    pub fn new(r: &'a mut dyn Read) -> Self {
        Self {
            buf: Cow::Owned(Vec::new()),
            pos: 0,
            cap: 0,
            src: Some(r),
        }
    }

    /// A decoder over bytes already in memory: no copy, no I/O.
    pub fn from_slice(b: &'a [u8]) -> Self {
        Self {
            buf: Cow::Borrowed(b),
            pos: 0,
            cap: b.len(),
            src: None,
        }
    }

    /// Bytes buffered and not yet read.
    pub(crate) fn buffered(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Makes `n` unread bytes available at `buf[pos..]`. The window grows
    /// geometrically rather than straight to `n`, because `n` is often a length
    /// taken verbatim from the input: a corrupt length must not be able to
    /// demand its own allocation before one byte of it has been read.
    fn fill(&mut self, n: u64) -> Result<(), Error> {
        let Some(src) = self.src.take() else {
            return Err(self.short_err());
        };
        let v = self.buf.to_mut();
        if self.pos > 0 {
            v.drain(..self.pos);
            self.pos = 0;
        }
        let mut empty = 0;
        while (v.len() as u64) < n {
            if v.len() >= self.cap {
                self.cap = (2 * self.cap).max(MIN_WINDOW);
            }
            let old = v.len();
            v.resize(self.cap, 0);
            let got = src.read(&mut v[old..]);
            match got {
                Ok(0) => {
                    // End of input: there will be no more bytes, ever.
                    v.truncate(old);
                    return Err(self.short_err());
                }
                Ok(m) => v.truncate(old + m),
                Err(e) => {
                    v.truncate(old);
                    match e.kind() {
                        io::ErrorKind::Interrupted => {}
                        // A reader that never fails and never delivers. A reader
                        // that returns Ok(0) means end of input, so the std signal for it is
                        // WouldBlock. Either way it is bounded.
                        io::ErrorKind::WouldBlock => {
                            empty += 1;
                            if empty == MAX_EMPTY_READS {
                                self.src = Some(src);
                                return Err(Error::NoProgress);
                            }
                        }
                        _ => {
                            self.src = Some(src);
                            return Err(Error::Io(e));
                        }
                    }
                }
            }
        }
        self.src = Some(src);
        Ok(())
    }

    /// Tells a clean end of input from a value cut in half.
    fn short_err(&self) -> Error {
        if self.pos == self.buf.len() {
            Error::Eof
        } else {
            Error::UnexpectedEof
        }
    }

    /// The next `n` bytes as a window into the decoder's own buffer, valid
    /// until the next read. `n` is a u64 so a huge length from the input cannot
    /// wrap into a valid-looking bound.
    #[inline]
    pub(crate) fn raw(&mut self, n: u64) -> Result<&[u8], Error> {
        if n > self.buffered() as u64 {
            self.fill(n)?;
        }
        let n = n as usize;
        let start = self.pos;
        self.pos += n;
        Ok(&self.buf[start..start + n])
    }

    /// A zig-zag varint.
    #[inline]
    pub fn long(&mut self) -> Result<i64, Error> {
        let buf = &self.buf[self.pos..];
        if buf.len() >= MAX_VARINT_LEN {
            let mut u = 0u64;
            for (i, &b) in buf[..MAX_VARINT_LEN].iter().enumerate() {
                u |= u64::from(b & 0x7f) << (7 * i);
                if b & 0x80 == 0 {
                    self.pos += i + 1;
                    return Ok((u >> 1) as i64 ^ -((u & 1) as i64));
                }
            }
            return Err(Error::Overflow);
        }
        self.long_slow()
    }

    fn long_slow(&mut self) -> Result<i64, Error> {
        let mut u = 0u64;
        let mut shift = 0u32;
        loop {
            if self.pos == self.buf.len() {
                self.fill(1)?;
            }
            let b = self.buf[self.pos];
            self.pos += 1;
            u |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok((u >> 1) as i64 ^ -((u & 1) as i64));
            }
            if shift >= 57 {
                return Err(Error::Overflow);
            }
            shift += 7;
        }
    }

    /// An Avro int ((truncated from the long on the wire)).
    #[inline]
    pub fn int(&mut self) -> Result<i32, Error> {
        Ok(self.long()? as i32)
    }

    /// A single byte; any non-zero byte is true.
    #[inline]
    pub fn bool(&mut self) -> Result<bool, Error> {
        if self.pos == self.buf.len() {
            self.fill(1)?;
        }
        let b = self.buf[self.pos];
        self.pos += 1;
        Ok(b != 0)
    }

    #[inline]
    fn span(&mut self) -> Result<&[u8], Error> {
        let n = self.long()?;
        if n < 0 {
            return Err(Error::Corrupt(format!("negative length {n}")));
        }
        self.raw(n as u64)
    }

    /// A length-prefixed byte slice, copied out of the window.
    #[inline]
    pub fn blob(&mut self) -> Result<Vec<u8>, Error> {
        Ok(self.span()?.to_vec())
    }

    /// A length-prefixed string. Avro strings are UTF-8; bytes that are not
    /// are an error here (read them with [`Decoder::blob`]).
    #[inline]
    pub fn string(&mut self) -> Result<String, Error> {
        let b = self.span()?;
        match std::str::from_utf8(b) {
            Ok(s) => Ok(s.to_owned()),
            Err(_) => Err(Error::Corrupt("string is not valid UTF-8".into())),
        }
    }

    /// An 8-byte little-endian double.
    #[inline]
    pub fn double(&mut self) -> Result<f64, Error> {
        if self.pos + 8 > self.buf.len() {
            self.fill(8)?;
        }
        let mut b = [0u8; 8];
        b.copy_from_slice(&self.buf[self.pos..self.pos + 8]);
        self.pos += 8;
        Ok(f64::from_bits(u64::from_le_bytes(b)))
    }

    /// A 4-byte little-endian float.
    #[inline]
    pub fn float(&mut self) -> Result<f32, Error> {
        if self.pos + 4 > self.buf.len() {
            self.fill(4)?;
        }
        let mut b = [0u8; 4];
        b.copy_from_slice(&self.buf[self.pos..self.pos + 4]);
        self.pos += 4;
        Ok(f32::from_bits(u32::from_le_bytes(b)))
    }

    /// A union `{null, string}`: branch 0 is `None`.
    pub fn optional_string(&mut self) -> Result<Option<String>, Error> {
        if self.long()? == 0 {
            return Ok(None);
        }
        self.string().map(Some)
    }

    /// Reads a block count, handling the negative block-with-size form.
    #[inline]
    pub(crate) fn block_count(&mut self) -> Result<u64, Error> {
        let count = self.long()?;
        if count < 0 {
            self.long()?; // the block's byte size, skipped
            return Ok(count.unsigned_abs());
        }
        Ok(count as u64)
    }

    /// An `array<double>` written as blocks plus terminator. The output is
    /// sized only to doubles demonstrably present, never to the count alone.
    pub fn float64_array(&mut self) -> Result<Vec<f64>, Error> {
        let mut out = Vec::new();
        loop {
            let mut count = self.block_count()?;
            if count == 0 {
                return Ok(out);
            }
            while count > 0 {
                let mut ready = (self.buffered() / 8) as u64;
                if ready == 0 {
                    self.fill(8)?;
                    ready = (self.buffered() / 8) as u64;
                }
                let n = count.min(ready) as usize;
                out.reserve(n);
                let chunk = &self.buf[self.pos..self.pos + n * 8];
                out.extend(
                    chunk
                        .as_chunks::<8>()
                        .0
                        .iter()
                        .map(|c| f64::from_bits(u64::from_le_bytes(*c))),
                );
                self.pos += n * 8;
                count -= n as u64;
            }
        }
    }

    /// An `array<array<double>>`.
    pub fn float64_matrix(&mut self) -> Result<Vec<Vec<f64>>, Error> {
        let mut out = Vec::new();
        loop {
            let count = self.block_count()?;
            if count == 0 {
                return Ok(out);
            }
            for _ in 0..count {
                out.push(self.float64_array()?);
            }
        }
    }
}

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
