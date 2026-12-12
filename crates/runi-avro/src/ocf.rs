// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Object Container Files: header, data blocks, sync markers, codecs.

use std::cell::RefCell;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::deflate::Compressor;
use crate::inflate::Inflater;
use crate::{Decoder, Encoder, Error};

/// OCF magic: "Obj" plus version 1.
const OCF_MAGIC: [u8; 4] = [b'O', b'b', b'j', 1];

/// The uncompressed codec.
pub const CODEC_NULL: &str = "null";
/// Raw DEFLATE (RFC 1951), the Avro-standard codec.
pub const CODEC_DEFLATE: &str = "deflate";

/// How many compressor / decompressor states this process had to build
/// because none was free to reuse. They exist because "it is pooled" is not a
/// property a test can read off the code.
static COMPRESSORS_BUILT: AtomicU64 = AtomicU64::new(0);
static DECOMPRESSORS_BUILT: AtomicU64 = AtomicU64::new(0);

/// Compressor states built so far (pool misses).
pub fn compressors_built() -> u64 {
    COMPRESSORS_BUILT.load(Ordering::Relaxed)
}

/// Decompressor states built so far (pool misses).
pub fn decompressors_built() -> u64 {
    DECOMPRESSORS_BUILT.load(Ordering::Relaxed)
}

/// Pools are per thread, so callers fanning out across cores never contend on
/// them. Values are taken out and put back (never borrowed across caller
/// code), so a marshal function that itself writes a container is safe.
struct Pools {
    encoders: Vec<Encoder>,
    compressors: Vec<Compressor>,
    inflaters: Vec<Inflater>,
}

/// More than this many of each kind idle per thread is waste.
const POOL_KEEP: usize = 4;

thread_local! {
    static POOLS: RefCell<Pools> = const {
        RefCell::new(Pools { encoders: Vec::new(), compressors: Vec::new(), inflaters: Vec::new() })
    };
}

fn borrow_encoder() -> Encoder {
    let mut e = POOLS
        .with(|p| p.borrow_mut().encoders.pop())
        .unwrap_or_default();
    e.reset();
    e
}

fn release_encoder(e: Encoder) {
    POOLS.with(|p| {
        let mut p = p.borrow_mut();
        if p.encoders.len() < POOL_KEEP {
            p.encoders.push(e);
        }
    });
}

/// Returns pooled encoders when the write ends, on every path.
struct Scratch(Vec<Encoder>);

impl Scratch {
    fn take(&mut self) -> usize {
        self.0.push(borrow_encoder());
        self.0.len() - 1
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for e in self.0.drain(..) {
            release_encoder(e);
        }
    }
}

fn deflate_to(dst: &mut Vec<u8>, src: &[u8]) {
    let mut c = POOLS
        .with(|p| p.borrow_mut().compressors.pop())
        .unwrap_or_else(|| {
            COMPRESSORS_BUILT.fetch_add(1, Ordering::Relaxed);
            Compressor::new()
        });
    c.compress(src, dst);
    POOLS.with(|p| {
        let mut p = p.borrow_mut();
        if p.compressors.len() < POOL_KEEP {
            p.compressors.push(c);
        }
    });
}

/// Inflates one block with a pooled decompressor. The state is returned to
/// the pool either way: it is reinitialised per stream, so one that stopped on
/// corrupt input is as good as new.
fn inflate(src: &[u8]) -> Result<Vec<u8>, Error> {
    let mut f = POOLS
        .with(|p| p.borrow_mut().inflaters.pop())
        .unwrap_or_else(|| {
            DECOMPRESSORS_BUILT.fetch_add(1, Ordering::Relaxed);
            Inflater::new()
        });
    // Start at a plausible decompressed size, capped so it stays a guess.
    let mut out = Vec::with_capacity((4 * src.len()).min(1 << 20));
    let r = f.inflate(src, &mut out);
    POOLS.with(|p| {
        let mut p = p.borrow_mut();
        if p.inflaters.len() < POOL_KEEP {
            p.inflaters.push(f);
        }
    });
    r.map(|()| out)
}

/// Supplies the per-file sync marker.
pub(crate) type RandFn = fn(&mut [u8]) -> Result<(), Error>;

fn os_random(b: &mut [u8]) -> Result<(), Error> {
    runi_seal::random(b).map_err(|e| Error::Custom(format!("avro: sync marker: {e}")))
}

/// Encodes `records` as a single-block Object Container File: the writer's
/// schema (JSON) in the header, then the (optionally DEFLATE-compressed)
/// record block and a fresh random sync marker. `codec` must be [`CODEC_NULL`]
/// or [`CODEC_DEFLATE`]; any other is refused with [`Error::Invalid`] before
/// anything is written.
pub fn write_ocf<T, W: Write + ?Sized>(
    w: &mut W,
    schema: &str,
    codec: &str,
    records: &[T],
    marshal: impl FnMut(&mut Encoder, &T),
) -> Result<(), Error> {
    write_ocf_with(os_random, w, schema, codec, records, marshal)
}

pub(crate) fn write_ocf_with<T, W: Write + ?Sized>(
    rand: RandFn,
    w: &mut W,
    schema: &str,
    codec: &str,
    records: &[T],
    mut marshal: impl FnMut(&mut Encoder, &T),
) -> Result<(), Error> {
    let deflate = match codec {
        CODEC_NULL => false,
        CODEC_DEFLATE => true,
        _ => return Err(Error::Invalid(format!("unsupported codec {codec:?}"))),
    };
    let mut sync = [0u8; 16];
    rand(&mut sync)?;

    let mut s = Scratch(Vec::with_capacity(4));
    let h = s.take();
    {
        let h = &mut s.0[h];
        h.raw(&OCF_MAGIC);
        h.long(2);
        h.string("avro.schema");
        h.blob(schema.as_bytes());
        h.string("avro.codec");
        h.blob(codec.as_bytes());
        h.long(0);
        h.raw(&sync);
    }
    w.write_all(s.0[h].bytes())?;
    if records.is_empty() {
        return Ok(()); // a header-only file is a valid, empty container
    }

    let body = s.take();
    for rec in records {
        marshal(&mut s.0[body], rec);
    }
    let payload = if deflate {
        let cb = s.take();
        let (head, tail) = s.0.split_at_mut(cb);
        deflate_to(&mut tail[0].buf, head[body].bytes());
        cb
    } else {
        body
    };

    let blk = s.take();
    let plen = s.0[payload].len() as i64;
    s.0[blk].long(records.len() as i64);
    s.0[blk].long(plen);
    w.write_all(s.0[blk].bytes())?;
    w.write_all(s.0[payload].bytes())?;
    w.write_all(&sync)?;
    Ok(())
}

/// The parsed self-describing header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OcfHeader {
    /// The writer's schema, verbatim.
    pub schema: String,
    /// `null` or `deflate`; an absent `avro.codec` reads as `null`.
    pub codec: String,
    pub(crate) sync: [u8; 16],
}

/// Parses a container from `r` and returns its header and every record, across
/// any number of data blocks, so it reads files from any spec-conformant
/// writer using the null or deflate codec.
pub fn read_ocf<T, R: Read>(
    mut r: R,
    unmarshal: impl FnMut(&mut Decoder<'_>) -> Result<T, Error>,
) -> Result<(OcfHeader, Vec<T>), Error> {
    let (hdr, out, err) = read_ocf_inner(Decoder::new(&mut r), unmarshal);
    match err {
        None => Ok((hdr, out)),
        Some(e) => Err(e),
    }
}

/// [`read_ocf`] for a container already in memory, decoded in place. The
/// records never alias `b`.
pub fn read_ocf_bytes<T>(
    b: &[u8],
    unmarshal: impl FnMut(&mut Decoder<'_>) -> Result<T, Error>,
) -> Result<(OcfHeader, Vec<T>), Error> {
    let (hdr, out, err) = read_ocf_inner(Decoder::from_slice(b), unmarshal);
    match err {
        None => Ok((hdr, out)),
        Some(e) => Err(e),
    }
}

/// Like [`read_ocf`], but hands back the records decoded before an error as
/// well as the error.
pub fn read_ocf_partial<T, R: Read>(
    mut r: R,
    unmarshal: impl FnMut(&mut Decoder<'_>) -> Result<T, Error>,
) -> (OcfHeader, Vec<T>, Option<Error>) {
    read_ocf_inner(Decoder::new(&mut r), unmarshal)
}

fn empty_header() -> OcfHeader {
    OcfHeader {
        schema: String::new(),
        codec: String::new(),
        sync: [0; 16],
    }
}

fn read_ocf_inner<T>(
    mut d: Decoder<'_>,
    mut unmarshal: impl FnMut(&mut Decoder<'_>) -> Result<T, Error>,
) -> (OcfHeader, Vec<T>, Option<Error>) {
    let mut hdr = empty_header();
    let mut out = Vec::new();
    match read_header(&mut d, &mut hdr) {
        Ok(()) => {}
        Err(e) => return (hdr, out, Some(e)),
    }
    let deflate = hdr.codec == CODEC_DEFLATE;
    let mut sized = false;
    loop {
        let count = match d.long() {
            Ok(c) => c,
            Err(Error::Eof) => return (hdr, out, None), // clean end of container
            Err(e) => return (hdr, out, Some(e)),
        };
        let r = (|| -> Result<(), Error> {
            let size = d.long()?;
            // Both numbers come straight from the file. Reject the
            // negatives and let the window grow into the block, so memory grows
            // only with bytes that exist.
            if count < 0 {
                return Err(Error::Corrupt(format!(
                    "negative block record count {count} (corrupt block)"
                )));
            }
            if size < 0 {
                return Err(Error::Corrupt(format!(
                    "negative block size {size} (corrupt block)"
                )));
            }
            let inflated;
            let payload = match d.raw(size as u64) {
                Ok(p) => p,
                Err(Error::Eof | Error::UnexpectedEof) => {
                    return Err(Error::Corrupt(format!(
                        "block truncated: {} of {size} bytes: unexpected EOF",
                        d.buffered()
                    )));
                }
                Err(e) => return Err(e),
            };
            let payload = if deflate {
                inflated =
                    inflate(payload).map_err(|e| Error::Corrupt(format!("inflate block: {e}")))?;
                &inflated[..]
            } else {
                payload
            };
            if !sized {
                // One allocation for the records, the hint clamped to the
                // bytes actually read: no record encodes in fewer than one byte.
                out.reserve((count as u64).min(payload.len() as u64) as usize);
                sized = true;
            }
            let mut bd = Decoder::from_slice(payload);
            for i in 0..count {
                match unmarshal(&mut bd) {
                    Ok(rec) => out.push(rec),
                    Err(e) => return Err(Error::Record(i, Box::new(e))),
                }
            }
            // A block whose payload holds more bytes than its record count
            // accounts for is framing corruption, not a short read.
            if bd.buffered() != 0 {
                return Err(Error::Corrupt(format!(
                    "block count {count} understated: {} trailing payload bytes",
                    bd.buffered()
                )));
            }
            let block_sync = d.raw(16)?;
            if block_sync != hdr.sync {
                return Err(Error::Corrupt(
                    "sync marker mismatch (corrupt block)".into(),
                ));
            }
            Ok(())
        })();
        if let Err(e) = r {
            return (hdr, out, Some(e));
        }
    }
}

fn read_header(d: &mut Decoder<'_>, hdr: &mut OcfHeader) -> Result<(), Error> {
    if d.raw(4)? != OCF_MAGIC {
        return Err(Error::Corrupt("bad OCF magic".into()));
    }
    let mut schema = None;
    let mut codec = None;
    read_meta_map(d, |k, v| match k {
        "avro.schema" => schema = Some(v),
        "avro.codec" => codec = Some(v),
        _ => {}
    })?;
    hdr.schema = bytes_to_string(schema.unwrap_or_default());
    hdr.codec = bytes_to_string(codec.unwrap_or_default());
    if hdr.codec.is_empty() {
        hdr.codec = CODEC_NULL.into();
    }
    if hdr.codec != CODEC_NULL && hdr.codec != CODEC_DEFLATE {
        return Err(Error::Corrupt(format!("unsupported codec {:?}", hdr.codec)));
    }
    hdr.sync.copy_from_slice(d.raw(16)?);
    Ok(())
}

fn bytes_to_string(b: Vec<u8>) -> String {
    String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Decodes the header's `map<bytes>`, handling multi-block maps. Later keys
/// overwrite earlier ones, as a map does.
fn read_meta_map(d: &mut Decoder<'_>, mut put: impl FnMut(&str, Vec<u8>)) -> Result<(), Error> {
    loop {
        let count = d.block_count()?;
        if count == 0 {
            return Ok(());
        }
        for _ in 0..count {
            let k = d.string()?;
            let v = d.blob()?;
            put(&k, v);
        }
    }
}
