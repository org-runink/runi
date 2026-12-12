// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! A raw DEFLATE (RFC 1951) compressor tuned for speed, in the spirit of a
//! "best speed" level: single-probe LZ77 hash matching with a skip heuristic
//! for incompressible runs, then per block the cheapest of a dynamic Huffman,
//! fixed Huffman or stored encoding. The level is a property of the encoder,
//! not the stream: any DEFLATE reader reads what this writes.

/// Tokens per block before the block is flushed with its own Huffman codes.
const BLOCK_TOKENS: usize = 1 << 14;
const HASH_BITS: u32 = 15;
const HASH_SIZE: usize = 1 << HASH_BITS;
const WINDOW: usize = 32 * 1024;
const MIN_MATCH: usize = 4;
const MAX_MATCH: usize = 258;
const MATCH_FLAG: u32 = 1 << 31;

pub(crate) const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
pub(crate) const LENGTH_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
pub(crate) const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
pub(crate) const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
/// The order code-length code lengths are transmitted in.
pub(crate) const CLEN_ORDER: [usize; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Length (minus 3) to length-code index (0..29).
const LEN_CODE: [u8; 256] = {
    let mut t = [0u8; 256];
    let mut code = 0;
    while code < 29 {
        let base = LENGTH_BASE[code] as usize - 3;
        let n = 1usize << LENGTH_EXTRA[code];
        let mut j = 0;
        while j < n && base + j < 256 {
            t[base + j] = code as u8;
            j += 1;
        }
        code += 1;
    }
    t[255] = 28; // 258 has its own code
    t
};

#[inline]
fn dist_code(dist: u32) -> usize {
    let d = dist - 1;
    if d < 4 {
        d as usize
    } else {
        let l = 31 - d.leading_zeros();
        (2 * l + ((d >> (l - 1)) & 1)) as usize
    }
}

/// Fixed Huffman code lengths (RFC 1951 3.2.6).
pub(crate) fn fixed_litlen_lengths() -> [u8; 288] {
    let mut l = [0u8; 288];
    for (i, v) in l.iter_mut().enumerate() {
        *v = match i {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
    }
    l
}

struct BitWriter<'a> {
    out: &'a mut Vec<u8>,
    acc: u64,
    n: u32,
}

impl BitWriter<'_> {
    #[inline]
    fn put(&mut self, v: u32, bits: u32) {
        self.acc |= u64::from(v) << self.n;
        self.n += bits;
        if self.n >= 32 {
            self.out.extend_from_slice(&(self.acc as u32).to_le_bytes());
            self.acc >>= 32;
            self.n -= 32;
        }
    }

    /// Pads to a byte boundary and flushes every whole byte.
    fn align(&mut self) {
        while self.n > 0 {
            self.out.push(self.acc as u8);
            self.acc >>= 8;
            self.n = self.n.saturating_sub(8);
        }
        self.acc = 0;
    }
}

/// Code lengths and bit-reversed canonical codes for one alphabet.
struct Code<const N: usize> {
    len: [u8; N],
    code: [u16; N],
}

impl<const N: usize> Code<N> {
    fn new() -> Self {
        Self {
            len: [0; N],
            code: [0; N],
        }
    }

    fn assign_codes(&mut self) {
        let mut count = [0u16; 16];
        for &l in &self.len {
            count[l as usize] += 1;
        }
        count[0] = 0;
        let mut next = [0u16; 16];
        let mut c = 0u16;
        for bits in 1..16 {
            c = (c + count[bits - 1]) << 1;
            next[bits] = c;
        }
        for (i, &l) in self.len.iter().enumerate() {
            if l != 0 {
                let v = next[l as usize];
                next[l as usize] += 1;
                self.code[i] = v.reverse_bits() >> (16 - l);
            }
        }
    }
}

/// Builds length-limited Huffman code lengths for `freq` into `lens`. Always
/// yields a complete code over at least two symbols, so every decoder accepts
/// it.
fn build_lengths(freq: &[u32], max_bits: usize, lens: &mut [u8], scratch: &mut HuffScratch) {
    lens.iter_mut().for_each(|l| *l = 0);
    let leaves = &mut scratch.leaves;
    leaves.clear();
    leaves.extend(
        freq.iter()
            .enumerate()
            .filter(|(_, f)| **f > 0)
            .map(|(s, f)| (*f, s as u16)),
    );
    // A one-symbol (or empty) alphabet still gets a complete two-code tree.
    let mut s = 0u16;
    while leaves.len() < 2 {
        if !leaves.iter().any(|&(_, x)| x == s) {
            leaves.push((1, s));
        }
        s += 1;
    }
    leaves.sort_unstable();
    let n = leaves.len();

    // Two-queue Huffman over the sorted leaves.
    let w = &mut scratch.weight;
    let parent = &mut scratch.parent;
    w.clear();
    w.extend(leaves.iter().map(|&(f, _)| u64::from(f)));
    w.resize(2 * n - 1, 0);
    parent.clear();
    parent.resize(2 * n - 1, 0);
    let (mut li, mut ii, mut next) = (0usize, n, n);
    let pick = |li: &mut usize, ii: &mut usize, next: usize, w: &[u64]| -> usize {
        if *li < n && (*ii >= next || w[*li] <= w[*ii]) {
            *li += 1;
            *li - 1
        } else {
            *ii += 1;
            *ii - 1
        }
    };
    while next < 2 * n - 1 {
        let a = pick(&mut li, &mut ii, next, w);
        let b = pick(&mut li, &mut ii, next, w);
        w[next] = w[a] + w[b];
        parent[a] = next;
        parent[b] = next;
        next += 1;
    }
    let depth = &mut scratch.depth;
    depth.clear();
    depth.resize(2 * n - 1, 0);
    let mut num = [0u32; 64];
    for node in (0..2 * n - 2).rev() {
        depth[node] = depth[parent[node]] + 1;
    }
    for &d in &depth[..n] {
        num[(d as usize).min(63)] += 1;
    }

    // Enforce the length limit and repair the Kraft sum.
    for i in max_bits + 1..64 {
        num[max_bits] += num[i];
        num[i] = 0;
    }
    let mut total: u64 = 0;
    for (i, &c) in num.iter().enumerate().take(max_bits + 1).skip(1) {
        total += u64::from(c) << (max_bits - i);
    }
    while total != 1u64 << max_bits {
        num[max_bits] -= 1;
        for i in (1..max_bits).rev() {
            if num[i] != 0 {
                num[i] -= 1;
                num[i + 1] += 2;
                break;
            }
        }
        total -= 1;
    }

    // Least frequent symbols take the longest codes.
    let mut k = 0;
    for bits in (1..=max_bits).rev() {
        for _ in 0..num[bits] {
            lens[leaves[k].1 as usize] = bits as u8;
            k += 1;
        }
    }
}

#[derive(Default)]
struct HuffScratch {
    leaves: Vec<(u32, u16)>,
    weight: Vec<u64>,
    parent: Vec<usize>,
    depth: Vec<u32>,
}

/// Reusable compressor state: the match table plus scratch. Building it is the
/// expensive part, so it is pooled.
pub(crate) struct Compressor {
    table: Vec<u32>,
    /// Table entries below `base` belong to earlier inputs.
    base: u32,
    tokens: Vec<u32>,
    huff: HuffScratch,
    clens: Vec<u8>,
}

impl Compressor {
    pub(crate) fn new() -> Self {
        Self {
            table: vec![0; HASH_SIZE],
            base: 1,
            tokens: Vec::with_capacity(BLOCK_TOKENS),
            huff: HuffScratch::default(),
            clens: Vec::with_capacity(320),
        }
    }

    #[inline]
    fn hash(v: u32) -> usize {
        (v.wrapping_mul(0x1e35_a7bd) >> (32 - HASH_BITS)) as usize
    }

    /// Compresses `src` into `dst` as one complete raw DEFLATE stream.
    pub(crate) fn compress(&mut self, src: &[u8], dst: &mut Vec<u8>) {
        let mut bw = BitWriter {
            out: dst,
            acc: 0,
            n: 0,
        };
        if src.is_empty() {
            // A final fixed block holding only end-of-block.
            bw.put(0b011, 3);
            bw.put(0, 7);
            bw.align();
            return;
        }
        let n = src.len();
        if u64::from(self.base) + n as u64 + 2 > u64::from(u32::MAX) {
            self.table.iter_mut().for_each(|e| *e = 0);
            self.base = 1;
        }
        let base = self.base;
        self.tokens.clear();
        let mut block_start = 0usize;
        let mut i = 0usize;
        let mut misses = 0usize;
        let load = |p: usize| u32::from_le_bytes([src[p], src[p + 1], src[p + 2], src[p + 3]]);
        while i < n {
            if i + MIN_MATCH <= n {
                let cur = load(i);
                let h = Self::hash(cur);
                let cand = self.table[h];
                self.table[h] = base + i as u32;
                if cand >= base {
                    let c = (cand - base) as usize;
                    if i - c <= WINDOW && load(c) == cur {
                        let max = (n - i).min(MAX_MATCH);
                        let mut len = MIN_MATCH;
                        while len < max && src[c + len] == src[i + len] {
                            len += 1;
                        }
                        self.tokens
                            .push(MATCH_FLAG | ((len - 3) as u32) << 16 | (i - c - 1) as u32);
                        // Index the positions the match covers, so later data
                        // can refer back into it.
                        let end = (i + len).min(n.saturating_sub(MIN_MATCH - 1));
                        for p in i + 1..end {
                            self.table[Self::hash(load(p))] = base + p as u32;
                        }
                        i += len;
                        misses = 0;
                        if self.tokens.len() >= BLOCK_TOKENS {
                            self.flush(&mut bw, &src[block_start..i], false);
                            block_start = i;
                        }
                        continue;
                    }
                }
            }
            // A miss: emit literals, stepping faster through data that keeps
            // missing so incompressible input costs little.
            let step = (1 + (misses >> 5)).min(n - i);
            misses += 1;
            for &b in &src[i..i + step] {
                self.tokens.push(u32::from(b));
            }
            i += step;
            if self.tokens.len() >= BLOCK_TOKENS {
                self.flush(&mut bw, &src[block_start..i], false);
                block_start = i;
            }
        }
        if !self.tokens.is_empty() || block_start == 0 {
            self.flush(&mut bw, &src[block_start..n], true);
        } else {
            // The last flush consumed everything; close with an empty block.
            bw.put(0b011, 3);
            bw.put(0, 7);
        }
        bw.align();
        self.base = base + n as u32 + 1;
    }

    /// Writes the pending tokens as one block, choosing the cheapest of
    /// dynamic Huffman, fixed Huffman and stored.
    fn flush(&mut self, bw: &mut BitWriter<'_>, raw: &[u8], last: bool) {
        let mut lit_freq = [0u32; 286];
        let mut dist_freq = [0u32; 30];
        let mut extra_bits: u64 = 0;
        for &t in &self.tokens {
            if t & MATCH_FLAG == 0 {
                lit_freq[t as usize] += 1;
            } else {
                let lc = LEN_CODE[((t >> 16) & 0xff) as usize] as usize;
                lit_freq[257 + lc] += 1;
                let dc = dist_code((t & 0xffff) + 1);
                dist_freq[dc] += 1;
                extra_bits += u64::from(LENGTH_EXTRA[lc]) + u64::from(DIST_EXTRA[dc]);
            }
        }
        lit_freq[256] = 1;

        let mut lit = Code::<286>::new();
        let mut dist = Code::<30>::new();
        build_lengths(&lit_freq, 15, &mut lit.len, &mut self.huff);
        build_lengths(&dist_freq, 15, &mut dist.len, &mut self.huff);

        // Run-length encode the code lengths for the dynamic header.
        let hlit = 257
            + lit.len[257..]
                .iter()
                .rposition(|&l| l != 0)
                .map_or(0, |p| p + 1);
        let hdist = 1 + dist.len.iter().rposition(|&l| l != 0).unwrap_or(0);
        let mut all = [0u8; 286 + 30];
        all[..hlit].copy_from_slice(&lit.len[..hlit]);
        all[hlit..hlit + hdist].copy_from_slice(&dist.len[..hdist]);
        rle_lengths(&all[..hlit + hdist], &mut self.clens);
        let mut cl_freq = [0u32; 19];
        let mut k = 0;
        while k < self.clens.len() {
            let s = self.clens[k] as usize;
            cl_freq[s] += 1;
            k += if s >= 16 { 2 } else { 1 };
        }
        let mut cl = Code::<19>::new();
        build_lengths(&cl_freq, 7, &mut cl.len, &mut self.huff);
        let hclen = 4 + CLEN_ORDER
            .iter()
            .rposition(|&s| cl.len[s] != 0)
            .map_or(0, |p| p + 1)
            .saturating_sub(4);

        let mut dyn_bits: u64 = 3 + 5 + 5 + 4 + 3 * hclen as u64 + extra_bits;
        let mut k = 0;
        while k < self.clens.len() {
            let s = self.clens[k] as usize;
            dyn_bits += u64::from(cl.len[s]);
            dyn_bits += match s {
                16 => 2,
                17 => 3,
                18 => 7,
                _ => 0,
            };
            k += if s >= 16 { 2 } else { 1 };
        }
        let fixed = fixed_litlen_lengths();
        let mut fixed_bits: u64 = 3 + extra_bits;
        for (s, &f) in lit_freq.iter().enumerate() {
            dyn_bits += u64::from(f) * u64::from(lit.len[s]);
            fixed_bits += u64::from(f) * u64::from(fixed[s]);
        }
        for (s, &f) in dist_freq.iter().enumerate() {
            dyn_bits += u64::from(f) * u64::from(dist.len[s]);
            fixed_bits += u64::from(f) * 5;
        }
        let stored_bits = (raw.len() as u64 + 5 * (raw.len() as u64 / 65535 + 1)) * 8 + 7;

        if stored_bits <= dyn_bits.min(fixed_bits) {
            let mut chunks = raw.chunks(65535).peekable();
            if raw.is_empty() {
                write_stored(bw, &[], last);
            }
            while let Some(c) = chunks.next() {
                write_stored(bw, c, last && chunks.peek().is_none());
            }
        } else if fixed_bits <= dyn_bits {
            bw.put(u32::from(last) | 0b01 << 1, 3);
            let mut flit = Code::<288>::new();
            flit.len = fixed;
            flit.assign_codes();
            let mut fdist = Code::<30>::new();
            fdist.len = [5; 30];
            fdist.assign_codes();
            self.write_tokens(bw, &flit.len, &flit.code, &fdist.len, &fdist.code);
        } else {
            bw.put(u32::from(last) | 0b10 << 1, 3);
            bw.put((hlit - 257) as u32, 5);
            bw.put((hdist - 1) as u32, 5);
            bw.put((hclen - 4) as u32, 4);
            for &s in &CLEN_ORDER[..hclen] {
                bw.put(u32::from(cl.len[s]), 3);
            }
            cl.assign_codes();
            let mut k = 0;
            while k < self.clens.len() {
                let s = self.clens[k] as usize;
                bw.put(u32::from(cl.code[s]), u32::from(cl.len[s]));
                match s {
                    16 => bw.put(u32::from(self.clens[k + 1]), 2),
                    17 => bw.put(u32::from(self.clens[k + 1]), 3),
                    18 => bw.put(u32::from(self.clens[k + 1]), 7),
                    _ => {}
                }
                k += if s >= 16 { 2 } else { 1 };
            }
            lit.assign_codes();
            dist.assign_codes();
            self.write_tokens(bw, &lit.len, &lit.code, &dist.len, &dist.code);
        }
        self.tokens.clear();
    }

    fn write_tokens(&self, bw: &mut BitWriter<'_>, ll: &[u8], lc: &[u16], dl: &[u8], dc: &[u16]) {
        for &t in &self.tokens {
            if t & MATCH_FLAG == 0 {
                bw.put(u32::from(lc[t as usize]), u32::from(ll[t as usize]));
            } else {
                let l = ((t >> 16) & 0xff) as usize;
                let c = LEN_CODE[l] as usize;
                bw.put(u32::from(lc[257 + c]), u32::from(ll[257 + c]));
                let eb = u32::from(LENGTH_EXTRA[c]);
                if eb > 0 {
                    bw.put((l + 3 - LENGTH_BASE[c] as usize) as u32, eb);
                }
                let d = (t & 0xffff) + 1;
                let c = dist_code(d);
                bw.put(u32::from(dc[c]), u32::from(dl[c]));
                let eb = u32::from(DIST_EXTRA[c]);
                if eb > 0 {
                    bw.put(d - u32::from(DIST_BASE[c]), eb);
                }
            }
        }
        bw.put(u32::from(lc[256]), u32::from(ll[256]));
    }
}

fn write_stored(bw: &mut BitWriter<'_>, chunk: &[u8], last: bool) {
    bw.put(u32::from(last), 3);
    bw.align();
    let len = chunk.len() as u16;
    bw.out.extend_from_slice(&len.to_le_bytes());
    bw.out.extend_from_slice(&(!len).to_le_bytes());
    bw.out.extend_from_slice(chunk);
}

/// Encodes a run of code lengths with the code-length alphabet: each symbol,
/// followed (for 16/17/18) by its repeat-count extra value.
fn rle_lengths(lens: &[u8], out: &mut Vec<u8>) {
    out.clear();
    let mut i = 0;
    while i < lens.len() {
        let v = lens[i];
        let mut run = 1;
        while i + run < lens.len() && lens[i + run] == v {
            run += 1;
        }
        i += run;
        if v == 0 {
            while run >= 11 {
                let r = run.min(138);
                out.extend_from_slice(&[18, (r - 11) as u8]);
                run -= r;
            }
            if run >= 3 {
                out.extend_from_slice(&[17, (run - 3) as u8]);
                run = 0;
            }
        } else {
            out.push(v);
            run -= 1;
            while run >= 3 {
                let r = run.min(6);
                out.extend_from_slice(&[16, (r - 3) as u8]);
                run -= r;
            }
        }
        for _ in 0..run {
            out.push(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn length_and_distance_codes_match_rfc1951() {
        for len in 3..=258usize {
            let c = LEN_CODE[len - 3] as usize;
            let lo = LENGTH_BASE[c] as usize;
            let hi = if c == 28 {
                258
            } else {
                lo + (1 << LENGTH_EXTRA[c]) - 1
            };
            assert!(lo <= len && len <= hi, "len {len} -> code {c}");
        }
        for d in 1..=32768u32 {
            let c = dist_code(d);
            let lo = u32::from(DIST_BASE[c]);
            let hi = lo + (1 << DIST_EXTRA[c]) - 1;
            assert!(lo <= d && d <= hi, "dist {d} -> code {c}");
        }
    }

    #[test]
    fn huffman_lengths_are_complete_and_limited() {
        let mut s = HuffScratch::default();
        // Fibonacci frequencies force a deep tree that must be limited.
        let mut f = [0u32; 30];
        let (mut a, mut b) = (1u32, 1u32);
        for x in f.iter_mut() {
            *x = a;
            (a, b) = (b, a.saturating_add(b));
        }
        let mut lens = [0u8; 30];
        build_lengths(&f, 7, &mut lens, &mut s);
        let kraft: u32 = lens
            .iter()
            .filter(|&&l| l > 0)
            .map(|&l| 1u32 << (7 - l))
            .sum();
        assert_eq!(kraft, 1 << 7);
        assert!(lens.iter().all(|&l| (1..=7).contains(&l)));
    }
}
