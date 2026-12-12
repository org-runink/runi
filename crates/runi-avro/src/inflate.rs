// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! A raw DEFLATE (RFC 1951) decompressor: stored, fixed and dynamic Huffman
//! blocks. Every length, code and distance is checked against the input and
//! the output so far, so corrupt input is an error and never a panic or an
//! out-of-bounds read.

use crate::Error;
use crate::deflate::{
    CLEN_ORDER, DIST_BASE, DIST_EXTRA, LENGTH_BASE, LENGTH_EXTRA, fixed_litlen_lengths,
};

const PRIMARY_BITS: u32 = 10;
const PRIMARY_SIZE: usize = 1 << PRIMARY_BITS;
const MAX_BITS: usize = 15;

fn corrupt(at: usize) -> Error {
    Error::Corrupt(format!("flate: corrupt input before offset {at}"))
}

/// One canonical Huffman decoder: a primary lookup table for codes up to
/// `PRIMARY_BITS` long, and the canonical counts for the rest.
struct Huffman {
    /// `sym << 4 | len`, or 0 where the code is longer than the table.
    table: Vec<u32>,
    count: [u16; MAX_BITS + 1],
    symbols: Vec<u16>,
    /// No codes at all (a block with literals only has no distance codes).
    empty: bool,
}

impl Huffman {
    fn new() -> Self {
        Self {
            table: vec![0; PRIMARY_SIZE],
            count: [0; MAX_BITS + 1],
            symbols: Vec::with_capacity(288),
            empty: true,
        }
    }

    /// Builds from code lengths. Rejects over-subscribed and incomplete codes,
    /// except the two shapes RFC 1951 decoders accept: no codes at all, and a
    /// single code of length one.
    fn build(&mut self, lens: &[u8]) -> bool {
        self.count = [0; MAX_BITS + 1];
        for &l in lens {
            self.count[l as usize] += 1;
        }
        self.count[0] = 0;
        let used: u32 = self.count.iter().map(|&c| u32::from(c)).sum();
        self.table.iter_mut().for_each(|e| *e = 0);
        self.symbols.clear();
        self.empty = used == 0;
        if self.empty {
            return true;
        }
        let mut left: i32 = 1;
        for len in 1..=MAX_BITS {
            left <<= 1;
            left -= i32::from(self.count[len]);
            if left < 0 {
                return false;
            }
        }
        if left > 0 && !(used == 1 && self.count[1] == 1) {
            return false;
        }
        let mut offs = [0u16; MAX_BITS + 2];
        for len in 1..=MAX_BITS {
            offs[len + 1] = offs[len] + self.count[len];
        }
        self.symbols.resize(used as usize, 0);
        for (sym, &l) in lens.iter().enumerate() {
            if l != 0 {
                self.symbols[offs[l as usize] as usize] = sym as u16;
                offs[l as usize] += 1;
            }
        }
        // Primary table: walk codes in canonical order.
        let mut code: u32 = 0;
        let mut idx = 0usize;
        for len in 1..=MAX_BITS as u32 {
            for _ in 0..self.count[len as usize] {
                if len <= PRIMARY_BITS {
                    let rev = (code.reverse_bits() >> (32 - len)) as usize;
                    let entry = u32::from(self.symbols[idx]) << 4 | len;
                    let mut j = rev;
                    while j < PRIMARY_SIZE {
                        self.table[j] = entry;
                        j += 1 << len;
                    }
                }
                code += 1;
                idx += 1;
            }
            code <<= 1;
        }
        true
    }
}

struct Bits<'a> {
    src: &'a [u8],
    pos: usize,
    acc: u64,
    n: u32,
}

impl Bits<'_> {
    #[inline]
    fn refill(&mut self) {
        while self.n <= 56 {
            match self.src.get(self.pos) {
                Some(&b) => {
                    self.acc |= u64::from(b) << self.n;
                    self.n += 8;
                    self.pos += 1;
                }
                None => break,
            }
        }
    }

    /// Byte offset of the next unread bit, for error messages.
    fn offset(&self) -> usize {
        self.pos - (self.n / 8) as usize
    }

    #[inline]
    fn take(&mut self, bits: u32) -> Result<u32, Error> {
        if self.n < bits {
            self.refill();
            if self.n < bits {
                return Err(Error::UnexpectedEof);
            }
        }
        let v = (self.acc & ((1u64 << bits) - 1)) as u32;
        self.acc >>= bits;
        self.n -= bits;
        Ok(v)
    }

    #[inline]
    fn decode(&mut self, h: &Huffman) -> Result<u16, Error> {
        if self.n < MAX_BITS as u32 {
            self.refill();
        }
        if h.empty {
            return Err(corrupt(self.offset()));
        }
        let e = h.table[(self.acc as usize) & (PRIMARY_SIZE - 1)];
        let (sym, len) = if e != 0 {
            ((e >> 4) as u16, e & 0xf)
        } else {
            // A code longer than the primary table: canonical decode.
            let mut code: i32 = 0;
            let mut first: i32 = 0;
            let mut index: i32 = 0;
            let mut found = None;
            for len in 1..=MAX_BITS {
                code |= ((self.acc >> (len - 1)) & 1) as i32;
                let count = i32::from(h.count[len]);
                if code - count < first {
                    found = Some((h.symbols[(index + code - first) as usize], len as u32));
                    break;
                }
                index += count;
                first += count;
                first <<= 1;
                code <<= 1;
            }
            match found {
                Some(f) => f,
                None => return Err(corrupt(self.offset())),
            }
        };
        if len > self.n {
            return Err(Error::UnexpectedEof);
        }
        self.acc >>= len;
        self.n -= len;
        Ok(sym)
    }
}

/// Reusable decompressor state: the fixed tables and the dynamic tables'
/// storage.
pub(crate) struct Inflater {
    fixed_lit: Huffman,
    fixed_dist: Huffman,
    lit: Huffman,
    dist: Huffman,
    clen: Huffman,
}

impl Inflater {
    pub(crate) fn new() -> Self {
        let mut fixed_lit = Huffman::new();
        let mut fixed_dist = Huffman::new();
        // The fixed codes are complete by construction (distance codes 30 and 31
        // take part in the code but never occur in valid data).
        let ok = fixed_lit.build(&fixed_litlen_lengths()) && fixed_dist.build(&[5; 32]);
        debug_assert!(ok);
        Self {
            fixed_lit,
            fixed_dist,
            lit: Huffman::new(),
            dist: Huffman::new(),
            clen: Huffman::new(),
        }
    }

    /// Inflates one complete raw DEFLATE stream from `src`, appending to `out`.
    /// Bytes after the final block are ignored, as every DEFLATE reader does.
    pub(crate) fn inflate(&mut self, src: &[u8], out: &mut Vec<u8>) -> Result<(), Error> {
        let mut br = Bits {
            src,
            pos: 0,
            acc: 0,
            n: 0,
        };
        loop {
            let last = br.take(1)? == 1;
            match br.take(2)? {
                0 => self.stored(&mut br, out)?,
                1 => Self::codes(&mut br, out, &self.fixed_lit, &self.fixed_dist)?,
                2 => {
                    self.dynamic_tables(&mut br)?;
                    Self::codes(&mut br, out, &self.lit, &self.dist)?;
                }
                _ => return Err(corrupt(br.offset())),
            }
            if last {
                return Ok(());
            }
        }
    }

    fn stored(&mut self, br: &mut Bits<'_>, out: &mut Vec<u8>) -> Result<(), Error> {
        // Drop to the byte boundary, then read straight from the slice.
        let drop = br.n % 8;
        br.acc >>= drop;
        br.n -= drop;
        let at = br.offset();
        br.pos = at;
        br.acc = 0;
        br.n = 0;
        let hdr = br.src.get(at..at + 4).ok_or(Error::UnexpectedEof)?;
        let len = u16::from_le_bytes([hdr[0], hdr[1]]);
        let nlen = u16::from_le_bytes([hdr[2], hdr[3]]);
        if len != !nlen {
            return Err(corrupt(at));
        }
        let start = at + 4;
        let body = br
            .src
            .get(start..start + len as usize)
            .ok_or(Error::UnexpectedEof)?;
        out.extend_from_slice(body);
        br.pos = start + len as usize;
        Ok(())
    }

    fn dynamic_tables(&mut self, br: &mut Bits<'_>) -> Result<(), Error> {
        let hlit = br.take(5)? as usize + 257;
        let hdist = br.take(5)? as usize + 1;
        let hclen = br.take(4)? as usize + 4;
        if hlit > 286 || hdist > 30 {
            return Err(corrupt(br.offset()));
        }
        let mut cl = [0u8; 19];
        for &s in &CLEN_ORDER[..hclen] {
            cl[s] = br.take(3)? as u8;
        }
        if !self.clen.build(&cl) {
            return Err(corrupt(br.offset()));
        }
        let mut lens = [0u8; 286 + 30];
        let total = hlit + hdist;
        let mut i = 0;
        while i < total {
            let sym = br.decode(&self.clen)?;
            let (val, rep) = match sym {
                0..=15 => {
                    lens[i] = sym as u8;
                    i += 1;
                    continue;
                }
                16 => {
                    if i == 0 {
                        return Err(corrupt(br.offset()));
                    }
                    (lens[i - 1], 3 + br.take(2)? as usize)
                }
                17 => (0, 3 + br.take(3)? as usize),
                _ => (0, 11 + br.take(7)? as usize),
            };
            if i + rep > total {
                return Err(corrupt(br.offset()));
            }
            lens[i..i + rep].iter_mut().for_each(|l| *l = val);
            i += rep;
        }
        if lens[256] == 0 {
            return Err(corrupt(br.offset()));
        }
        if !self.lit.build(&lens[..hlit]) || !self.dist.build(&lens[hlit..total]) {
            return Err(corrupt(br.offset()));
        }
        Ok(())
    }

    fn codes(
        br: &mut Bits<'_>,
        out: &mut Vec<u8>,
        lit: &Huffman,
        dist: &Huffman,
    ) -> Result<(), Error> {
        loop {
            let sym = br.decode(lit)?;
            if sym < 256 {
                out.push(sym as u8);
                continue;
            }
            if sym == 256 {
                return Ok(());
            }
            let li = (sym - 257) as usize;
            if li >= 29 {
                return Err(corrupt(br.offset()));
            }
            let len = LENGTH_BASE[li] as usize + br.take(u32::from(LENGTH_EXTRA[li]))? as usize;
            let ds = br.decode(dist)? as usize;
            if ds >= 30 {
                return Err(corrupt(br.offset()));
            }
            let d = DIST_BASE[ds] as usize + br.take(u32::from(DIST_EXTRA[ds]))? as usize;
            if d > out.len() {
                return Err(corrupt(br.offset()));
            }
            let start = out.len() - d;
            if d >= len {
                out.extend_from_within(start..start + len);
            } else {
                out.reserve(len);
                for k in 0..len {
                    let b = out[start + k];
                    out.push(b);
                }
            }
        }
    }
}
