// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ranks documents against a query by the words they share.
//!
//! BM25 is the ranking function most search engines were built on before
//! embeddings, and it remains the strongest thing you can run with no model, no
//! vector store, and no GPU. It scores a document higher when it contains the
//! query's rarer words, more often, in fewer total words.
//!
//! # When this beats an embedding search
//!
//! - Exact terms matter: identifiers, SKUs, error codes, names, version numbers.
//!   An embedding of "ERR-4021" is near the embedding of "ERR-4022", which is
//!   exactly wrong.
//! - You need to explain a result. [`Hit::terms`] reports which query terms
//!   matched and what each contributed, so a ranking can be justified rather
//!   than asserted.
//! - The corpus changes constantly. Indexing is a pass over the text; there is
//!   nothing to re-embed.
//! - There is no budget for a model in the request path.
//!
//! # When it does not
//!
//! BM25 matches words, not meaning. A query for "car" will not find a document
//! that only says "automobile". If your users paraphrase, BM25 alone will
//! disappoint them -- the usual answer is to run both and combine the rankings.
//!
//! # Scores are not probabilities
//!
//! A BM25 score is only meaningful compared with other scores for the SAME
//! query. It is unbounded above and depends on corpus statistics, so
//! "score > 0.8" is not a usable relevance threshold and a score from one query
//! cannot be compared with a score from another. Rank, then cut by position.
//!
//! # Agreement with the Go package
//!
//! This is a port of runi/bm25. Tokenising follows Go's `unicode` tables (the
//! generated [`unicode_tables`] module), and the logarithm in the IDF is Go's
//! own `math.Log` algorithm, so a corpus and a query produce the same ranking
//! and the same scores, to the bit, as the Go package does.
//!
//! # Concurrency
//!
//! An [`Index`] is immutable once built and is `Send + Sync`: any number of
//! threads may search it at once with no lock. Each search allocates only its
//! own scratch, so searches fan out across cores without contending.
#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fmt;
use std::sync::Arc;

mod unicode_tables;

#[cfg(test)]
mod bm25_test;
#[cfg(test)]
mod explain_test;
#[cfg(test)]
mod flatpostings_test;
#[cfg(test)]
mod golden_test;
#[cfg(test)]
mod golog_test;
#[cfg(test)]
mod property_test;
#[cfg(test)]
mod searchrank_test;
#[cfg(test)]
mod testutil;

/// Controls how quickly repeating a term stops helping. Higher values keep
/// rewarding repetition for longer.
pub const DEFAULT_K1: f64 = 1.2;
/// Controls how much a document's length is held against it, from 0 (not at
/// all) to 1 (fully). 0.75 is the usual compromise.
pub const DEFAULT_B: f64 = 0.75;

/// A tokeniser: splits text into terms. The same function is applied to
/// documents and to queries.
pub type Tokeniser = Arc<dyn Fn(&str) -> Vec<String> + Send + Sync>;

/// Configures an [`Index`]. The default value uses [`DEFAULT_K1`] and
/// [`DEFAULT_B`].
#[derive(Clone, Default)]
pub struct Options {
    /// Overrides [`DEFAULT_K1`]. Zero or less means "use the default".
    pub k1: f64,
    /// Overrides [`DEFAULT_B`]. Zero, less, or more than one means "use the
    /// default", which is why disabling length normalisation needs
    /// `no_length_norm` rather than `b: 0.0`: the default value of a struct
    /// must not quietly change behaviour.
    pub b: f64,
    /// Turns length normalisation off entirely, equivalent to b = 0. Use it
    /// when documents are all about the same size, or when a long document is
    /// genuinely no less relevant than a short one.
    pub no_length_norm: bool,
    /// Splits text into terms. `None` means [`simple_tokenise`], on an
    /// allocation-free fast path for ASCII text.
    ///
    /// The SAME function is applied to documents and to queries, so a custom
    /// one cannot put them out of step -- which is the most common way a
    /// search index silently stops matching anything.
    pub tokenise: Option<Tokeniser>,
    /// Terms ignored entirely, in documents and queries alike. BM25 already
    /// discounts common words through IDF, so a stopword list is usually
    /// unnecessary and occasionally harmful ("The Who").
    pub stopwords: Option<HashSet<String>>,
}

impl fmt::Debug for Options {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Options")
            .field("k1", &self.k1)
            .field("b", &self.b)
            .field("no_length_norm", &self.no_length_norm)
            .field("tokenise", &self.tokenise.as_ref().map(|_| "custom"))
            .field("stopwords", &self.stopwords)
            .finish()
    }
}

/// One indexed item.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Document {
    /// The identifier a search returns for this document.
    pub id: String,
    /// The text that is tokenised and ranked.
    pub text: String,
}

impl Document {
    /// A document with the given ID and text.
    pub fn new(id: impl Into<String>, text: impl Into<String>) -> Self {
        Document {
            id: id.into(),
            text: text.into(),
        }
    }
}

/// One ranked hit. It borrows the document ID and the term text from the
/// [`Index`], so a search copies no strings.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit<'a> {
    /// The ID of the matching document.
    pub id: &'a str,
    /// The BM25 score; higher ranks first.
    pub score: f64,
    /// Each query term that matched and the score it contributed, in the order
    /// the query first named it, so a ranking can be explained rather than
    /// asserted. A term the query repeats appears once, with its
    /// contributions summed.
    pub terms: Vec<(&'a str, f64)>,
}

impl Hit<'_> {
    /// The contribution of one term, if it matched.
    pub fn term(&self, term: &str) -> Option<f64> {
        self.terms.iter().find(|(t, _)| *t == term).map(|&(_, c)| c)
    }
}

/// One document's frequency for one term. Both fields are 32-bit because the
/// slice is the thing that gets large: a corpus with four billion documents,
/// or a document containing a term four billion times, is not a case this
/// crate is for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Posting {
    pub(crate) doc: u32,
    pub(crate) tf: u32,
}

/// A searchable corpus. Build it with [`Index::new`]; it is read-only and safe
/// for concurrent use once built.
///
/// The default value is an empty index: `len` reports 0 and `search` returns
/// nothing.
#[derive(Clone, Default)]
pub struct Index {
    k1: f64,
    b: f64,
    tokenise: Option<Tokeniser>,

    // Document IDs, concatenated: id i is ids[id_end[i-1]..id_end[i]]. One
    // buffer instead of a String per document.
    ids: String,
    id_end: Vec<u32>,
    lengths: Vec<u32>,
    avg_len: f64,

    // The builder's own interning table, kept for queries: the token's hash is
    // computed in the same loop that finds it, so a query term costs one probe
    // and no allocation.
    table: Table,
    // Every term's postings are a window onto one arena: term id t is
    // arena[offs[t]..offs[t+1]], in ascending document order.
    arena: Vec<Posting>,
    offs: Vec<u32>,
}

impl fmt::Debug for Index {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Index")
            .field("docs", &self.len())
            .field("terms", &(self.offs.len().saturating_sub(1)))
            .field("k1", &self.k1)
            .field("b", &self.b)
            .finish()
    }
}

/// Lowercases text and splits it on anything that is not a letter or a digit,
/// as Go's `unicode.IsLetter` and `unicode.IsDigit` define them. It keeps digits
/// joined to letters, so "err-4021" yields "err" and "4021" while "v2" stays
/// "v2".
///
/// It does no stemming: "run" and "running" are different terms. Stemming helps
/// recall and costs precision, and which you want depends on the corpus, so it
/// is left to a custom tokeniser rather than imposed.
pub fn simple_tokenise(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        let l = to_lower(c);
        if is_letter(l) || is_digit(l) {
            cur.push(l);
        } else if !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn in_ranges(table: &[(u32, u32)], c: u32) -> bool {
    table
        .binary_search_by(|&(lo, hi)| {
            if hi < c {
                std::cmp::Ordering::Less
            } else if lo > c {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// Go's `unicode.IsLetter`.
pub(crate) fn is_letter(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_alphabetic();
    }
    in_ranges(unicode_tables::LETTER, c as u32)
}

/// Go's `unicode.IsDigit`.
pub(crate) fn is_digit(c: char) -> bool {
    if c.is_ascii() {
        return c.is_ascii_digit();
    }
    in_ranges(unicode_tables::DIGIT, c as u32)
}

/// Go's `unicode.ToLower`: one rune to one rune, with no context.
pub(crate) fn to_lower(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    match unicode_tables::LOWER.binary_search_by_key(&(c as u32), |&(r, _)| r) {
        Ok(i) => char::from_u32(unicode_tables::LOWER[i].1).unwrap_or(c),
        Err(_) => c,
    }
}

/// The token hash is a rotate-and-xor over the folded bytes: one instruction
/// per byte on a chain short enough not to stall the scan, and exact -- no two
/// distinct tokens of eight bytes or fewer collide. Longer tokens can collide,
/// which costs a probe and never a wrong answer, because a probe compares the
/// strings.
pub(crate) fn hash_bytes(s: &[u8]) -> u64 {
    let mut h = 0u64;
    for &c in s {
        h = h.rotate_left(8) ^ u64::from(c);
    }
    h
}

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric()
}

/// The word boundaries of ASCII text, each with the hash of its lower-cased
/// bytes: [`simple_tokenise`] for the ASCII text nearly all queries are, with
/// no allocation. Returns None for text that is not ASCII, so the caller falls
/// back to simple_tokenise and the two can never disagree about Unicode.
///
/// Splitting before lowercasing is safe HERE and only here: over ASCII,
/// lowercasing changes nothing about which bytes are letters or digits.
pub(crate) fn ascii_words(s: &str) -> Option<AsciiWords<'_>> {
    s.is_ascii().then_some(AsciiWords {
        b: s.as_bytes(),
        i: 0,
    })
}

pub(crate) struct AsciiWords<'a> {
    b: &'a [u8],
    i: usize,
}

impl Iterator for AsciiWords<'_> {
    /// (start, end, hash of the lower-cased word)
    type Item = (usize, usize, u64);

    fn next(&mut self) -> Option<Self::Item> {
        let b = self.b;
        while self.i < b.len() && !is_word_byte(b[self.i]) {
            self.i += 1;
        }
        if self.i == b.len() {
            return None;
        }
        let start = self.i;
        let mut h = 0u64;
        while self.i < b.len() && is_word_byte(b[self.i]) {
            h = h.rotate_left(8) ^ u64::from(b[self.i].to_ascii_lowercase());
            self.i += 1;
        }
        Some((start, self.i, h))
    }
}

/// The interning table: open addressing with linear probing. Each slot holds
/// an index into `ents`, plus one, so that zero means empty. Term text lives in
/// one byte buffer.
#[derive(Clone)]
struct Table {
    slots: Vec<u32>,
    mask: u32,
    ents: Vec<Entry>,
    bytes: String,
}

impl Default for Table {
    fn default() -> Self {
        Table::with_slots(1)
    }
}

/// One interned token. The hash is kept so that a probe rejects a collision
/// without touching the string.
#[derive(Clone, Copy)]
struct Entry {
    hash: u64,
    start: u32,
    len: u32,
    /// -1 for a stopword, which is interned so it is recognised once and
    /// skipped thereafter.
    id: i32,
}

enum Probe {
    Found(usize),
    Empty(u32),
}

impl Table {
    fn with_slots(n: usize) -> Self {
        Table {
            slots: vec![0; n],
            mask: (n - 1) as u32,
            ents: Vec::new(),
            bytes: String::new(),
        }
    }

    /// Fibonacci hashing: it folds the whole hash into the high bits, which is
    /// what the mask then keeps, so tokens sharing a suffix do not pile into
    /// neighbouring slots.
    fn slot(&self, h: u64) -> u32 {
        (h.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as u32 & self.mask
    }

    fn text(&self, e: &Entry) -> &str {
        &self.bytes[e.start as usize..(e.start + e.len) as usize]
    }

    /// Finds tok, comparing with `eq` (which lets a query compare an
    /// upper-case token against the lower-case entry without lowering it).
    fn probe(&self, h: u64, len: usize, eq: impl Fn(&[u8]) -> bool) -> Probe {
        let mut i = self.slot(h);
        loop {
            let e = self.slots[i as usize];
            if e == 0 {
                return Probe::Empty(i);
            }
            let en = &self.ents[(e - 1) as usize];
            if en.hash == h && en.len as usize == len {
                // Up to eight bytes the hash IS the bytes, one per lane, so equal
                // hashes of equal length are equal tokens and the compare is
                // skipped. Longer tokens can collide and are compared.
                if len <= 8 {
                    return Probe::Found((e - 1) as usize);
                }
                let b = &self.bytes.as_bytes()[en.start as usize..(en.start + en.len) as usize];
                if eq(b) {
                    return Probe::Found((e - 1) as usize);
                }
            }
            i = (i + 1) & self.mask;
        }
    }

    /// The term id of tok, if it was indexed and is not a stopword.
    fn lookup(&self, tok: &str) -> Option<(u32, &str)> {
        if self.ents.is_empty() {
            return None;
        }
        let b = tok.as_bytes();
        match self.probe(hash_bytes(b), b.len(), |e| e == b) {
            Probe::Found(k) => {
                let e = &self.ents[k];
                (e.id >= 0).then(|| (e.id as u32, self.text(e)))
            }
            Probe::Empty(_) => None,
        }
    }

    /// The same as lookup for an ASCII token, folding its case on the fly.
    fn lookup_ascii_folded(&self, h: u64, tok: &[u8]) -> Option<(u32, &str)> {
        if self.ents.is_empty() {
            return None;
        }
        let eq = |e: &[u8]| e.iter().zip(tok).all(|(a, b)| *a == b.to_ascii_lowercase());
        match self.probe(h, tok.len(), eq) {
            Probe::Found(k) => {
                let e = &self.ents[k];
                (e.id >= 0).then(|| (e.id as u32, self.text(e)))
            }
            Probe::Empty(_) => None,
        }
    }

    fn rehash(&mut self) {
        let n = self.slots.len() * 2;
        self.slots = vec![0; n];
        self.mask = (n - 1) as u32;
        for k in 0..self.ents.len() {
            let mut i = self.slot(self.ents[k].hash);
            while self.slots[i as usize] != 0 {
                i = (i + 1) & self.mask;
            }
            self.slots[i as usize] = (k + 1) as u32;
        }
    }
}

#[derive(Clone, Copy)]
struct Pair {
    id: u32,
    tf: u32,
}

/// Everything that exists only while an index is being built: the interning
/// table, the current document's term frequencies, and the (term, frequency)
/// pairs each document contributed.
///
/// One pass per token: its hash falls out of the same loop that finds its
/// boundaries, so a token is read once and hashed once, and the postings are
/// counted before they are placed rather than grown into.
struct Builder<'s> {
    table: Table,
    nterm: u32,
    tf: Vec<u32>,
    seen: Vec<u32>,
    df: Vec<u32>,
    pairs: Vec<Pair>,
    doc_end: Vec<u32>,
    ndocs: usize,
    stop: Option<&'s HashSet<String>>,
    lower: Vec<u8>,
}

impl<'s> Builder<'s> {
    fn new(docs: usize, stop: Option<&'s HashSet<String>>) -> Self {
        Builder {
            table: Table::with_slots(1024),
            nterm: 0,
            tf: Vec::new(),
            seen: Vec::new(),
            df: Vec::new(),
            pairs: Vec::new(),
            doc_end: Vec::with_capacity(docs),
            ndocs: docs,
            stop,
            lower: Vec::new(),
        }
    }

    /// Records one occurrence of tok, whose hash is h. Reports whether the
    /// token counts towards the document's length, which a stopword does not.
    fn add(&mut self, h: u64, tok: &[u8]) -> bool {
        match self.table.probe(h, tok.len(), |e| e == tok) {
            Probe::Found(k) => {
                let id = self.table.ents[k].id;
                self.count(id)
            }
            Probe::Empty(i) => self.insert(i, h, tok),
        }
    }

    fn count(&mut self, id: i32) -> bool {
        if id < 0 {
            return false; // a stopword: ignored entirely, and not part of the length
        }
        let id = id as u32;
        let t = &mut self.tf[id as usize];
        if *t == 0 {
            self.seen.push(id);
        }
        *t += 1;
        true
    }

    /// Interns tok at a slot a probe has just found empty.
    fn insert(&mut self, i: u32, h: u64, tok: &[u8]) -> bool {
        // Every token reaching here is a whole str (an ASCII run, or a
        // tokeniser's String), so this cannot fail; an invalid one would simply
        // never match.
        let s = std::str::from_utf8(tok).unwrap_or("");
        let stop = self.stop.is_some_and(|st| st.contains(s));
        let id = if stop {
            -1
        } else {
            let id = self.nterm as i32;
            self.nterm += 1;
            self.tf.push(0);
            self.df.push(0);
            id
        };
        let start = self.table.bytes.len() as u32;
        self.table.bytes.push_str(s);
        self.table.ents.push(Entry {
            hash: h,
            start,
            len: s.len() as u32,
            id,
        });
        // Keep the table under three-quarters full; past that linear probing
        // starts walking.
        if self.table.ents.len() * 4 >= self.table.slots.len() * 3 {
            self.table.rehash();
        } else {
            self.table.slots[i as usize] = self.table.ents.len() as u32;
        }
        self.count(id)
    }

    /// Splits s into tokens and records them, hashing each as it goes. Returns
    /// None when s holds a byte outside ASCII, having first put back everything
    /// it recorded for this document, so the caller can hand the whole document
    /// to simple_tokenise and nothing is counted twice.
    ///
    /// Splitting before lowercasing is safe HERE and only here: over ASCII,
    /// lowercasing changes nothing about which bytes are letters or digits.
    fn scan_ascii(&mut self, s: &str) -> Option<u32> {
        let b = s.as_bytes();
        let mut lower = std::mem::take(&mut self.lower);
        let mut n = 0u32;
        let mut i = 0;
        let mut ok = true;
        'scan: while i < b.len() {
            let c = b[i];
            if c >= 0x80 {
                ok = false;
                break;
            }
            if !is_word_byte(c) {
                i += 1;
                continue;
            }
            let start = i;
            let mut h = 0u64;
            let mut upper = false;
            while i < b.len() {
                let mut c = b[i];
                if c >= 0x80 {
                    ok = false;
                    break 'scan;
                }
                if !is_word_byte(c) {
                    break;
                }
                if c.is_ascii_uppercase() {
                    c += b'a' - b'A';
                    upper = true;
                }
                h = h.rotate_left(8) ^ u64::from(c);
                i += 1;
            }
            let counted = if upper {
                lower.clear();
                lower.extend(b[start..i].iter().map(u8::to_ascii_lowercase));
                self.add(h, &lower)
            } else {
                self.add(h, &b[start..i])
            };
            if counted {
                n += 1;
            }
        }
        self.lower = lower;
        if !ok {
            self.rollback();
            return None;
        }
        Some(n)
    }

    /// Records tokens that something other than scan_ascii produced.
    fn add_tokens(&mut self, toks: &[String]) -> u32 {
        let mut n = 0;
        for t in toks {
            if self.add(hash_bytes(t.as_bytes()), t.as_bytes()) {
                n += 1;
            }
        }
        n
    }

    /// Discards the current document's term frequencies. Terms it interned stay
    /// interned: the document is about to be tokenised again, which produces
    /// those same terms again.
    fn rollback(&mut self) {
        for &id in &self.seen {
            self.tf[id as usize] = 0;
        }
        self.seen.clear();
    }

    /// Closes the document, turning its term frequencies into pairs.
    fn end_doc(&mut self) {
        self.reserve_pairs(self.pairs.len() + self.seen.len());
        for &id in &self.seen {
            let t = &mut self.tf[id as usize];
            self.pairs.push(Pair { id, tf: *t });
            self.df[id as usize] += 1;
            *t = 0;
        }
        self.seen.clear();
        self.doc_end.push(self.pairs.len() as u32);
    }

    /// Makes room for n pairs, projected from the documents read so far: one
    /// document is enough to size the whole corpus to within a few per cent,
    /// and a corpus whose documents grow as it goes still doubles at worst.
    fn reserve_pairs(&mut self, n: usize) {
        if n <= self.pairs.capacity() {
            return;
        }
        let mut size = n;
        let done = self.doc_end.len() + 1;
        if done < self.ndocs {
            let est = n / done * self.ndocs;
            if est > size {
                size = est + est / 8;
            }
        }
        size = size.max(2 * self.pairs.capacity());
        self.pairs.reserve_exact(size - self.pairs.len());
    }

    /// Lays the pairs out as postings by a counting sort over the document
    /// frequencies already counted: one allocation for the whole list, and
    /// each term's postings come out in ascending document order.
    fn finish(mut self) -> (Table, Vec<Posting>, Vec<u32>) {
        let n = self.nterm as usize;
        let mut offs = vec![0u32; n + 1];
        let mut acc = 0u32;
        for (off, df) in offs.iter_mut().zip(self.df.iter_mut()) {
            *off = acc;
            acc += *df;
            *df = *off; // df becomes the cursor into the term's run
        }
        offs[n] = acc;

        let mut arena = vec![Posting::default(); acc as usize];
        let mut k = 0usize;
        for (doc, &end) in self.doc_end.iter().enumerate() {
            while k < end as usize {
                let p = self.pairs[k];
                let cur = &mut self.df[p.id as usize];
                arena[*cur as usize] = Posting {
                    doc: doc as u32,
                    tf: p.tf,
                };
                *cur += 1;
                k += 1;
            }
        }
        (self.table, arena, offs)
    }
}

/// One query term the index knows, with everything scoring it needs looked up
/// once rather than once per document.
#[derive(Clone, Copy)]
pub(crate) struct Match<'a> {
    pub(crate) term: &'a str,
    pub(crate) idf: f64,
    pub(crate) post: &'a [Posting],
}

/// A document that matched at least one term, and its running score.
#[derive(Clone, Copy)]
struct Cand {
    doc: u32,
    score: f64,
}

/// Decides between the two ways of finding a document's running score. A slice
/// indexed by document number is a handful of instructions per posting, but it
/// costs one zeroed entry for every document in the corpus, so it only pays
/// when the query reaches enough of them.
pub(crate) const DENSE_WHEN: usize = 64;

fn resolve_options(opts: &Options) -> (f64, f64) {
    let k1 = if opts.k1 <= 0.0 || opts.k1.is_nan() {
        DEFAULT_K1
    } else {
        opts.k1
    };
    let b = if opts.no_length_norm {
        0.0
    } else if opts.b <= 0.0 || opts.b > 1.0 || opts.b.is_nan() {
        DEFAULT_B
    } else {
        opts.b
    };
    (k1, b)
}

impl Index {
    /// Builds an index over docs. Documents with empty text are indexed with
    /// length zero and can never match, which is deliberate: dropping them
    /// would make the corpus size disagree with the input.
    pub fn new(docs: &[Document], opts: Options) -> Index {
        let (k1, b) = resolve_options(&opts);
        let mut ids = String::with_capacity(docs.iter().map(|d| d.id.len()).sum());
        let mut id_end = Vec::with_capacity(docs.len());
        let mut lengths = Vec::with_capacity(docs.len());

        let mut bld = Builder::new(docs.len(), opts.stopwords.as_ref());
        let mut total = 0u64;
        for d in docs {
            ids.push_str(&d.id);
            id_end.push(ids.len() as u32);
            let n = match &opts.tokenise {
                None => match bld.scan_ascii(&d.text) {
                    Some(n) => n,
                    // Not ASCII: simple_tokenise has the last word on what a
                    // letter is. scan_ascii has put back everything it counted
                    // before giving up.
                    None => bld.add_tokens(&simple_tokenise(&d.text)),
                },
                Some(t) => bld.add_tokens(&t(&d.text)),
            };
            lengths.push(n);
            total += u64::from(n);
            bld.end_doc();
        }
        let (table, arena, offs) = bld.finish();
        let avg_len = if docs.is_empty() {
            0.0
        } else {
            total as f64 / docs.len() as f64
        };
        Index {
            k1,
            b,
            tokenise: opts.tokenise,
            ids,
            id_end,
            lengths,
            avg_len,
            table,
            arena,
            offs,
        }
    }

    /// Reports how many documents are indexed.
    pub fn len(&self) -> usize {
        self.id_end.len()
    }

    /// Reports whether the index holds no documents.
    pub fn is_empty(&self) -> bool {
        self.id_end.is_empty()
    }

    /// The k1 in effect, after defaults were applied.
    pub fn k1(&self) -> f64 {
        self.k1
    }

    /// The b in effect, after defaults were applied (0 with no_length_norm).
    pub fn b(&self) -> f64 {
        self.b
    }

    pub(crate) fn doc_id(&self, doc: u32) -> &str {
        let end = self.id_end[doc as usize] as usize;
        let start = if doc == 0 {
            0
        } else {
            self.id_end[doc as usize - 1] as usize
        };
        &self.ids[start..end]
    }

    pub(crate) fn postings(&self, id: u32) -> &[Posting] {
        &self.arena[self.offs[id as usize] as usize..self.offs[id as usize + 1] as usize]
    }

    /// Calls f with each query term the index knows, in query order, repeats
    /// included. Unknown terms and stopwords are skipped, which is what Go's
    /// terms-then-lookup does: a stopword is either interned as one or was
    /// never seen.
    fn each_known_term<'a>(&'a self, query: &str, mut f: impl FnMut(u32, &'a str)) {
        match &self.tokenise {
            None => match ascii_words(query) {
                Some(words) => {
                    let b = query.as_bytes();
                    for (start, end, h) in words {
                        if let Some((id, term)) = self.table.lookup_ascii_folded(h, &b[start..end])
                        {
                            f(id, term);
                        }
                    }
                }
                None => {
                    for t in simple_tokenise(query) {
                        if let Some((id, term)) = self.table.lookup(&t) {
                            f(id, term);
                        }
                    }
                }
            },
            Some(tok) => {
                for t in tok(query) {
                    if let Some((id, term)) = self.table.lookup(&t) {
                        f(id, term);
                    }
                }
            }
        }
    }

    /// The inverse document frequency of a term id, with the standard BM25+
    /// smoothing: the +1 inside the logarithm keeps it positive, so matching a
    /// term never hurts.
    fn idf_of(&self, df: usize) -> f64 {
        let n = df as f64;
        let big_n = self.len() as f64;
        go_log(1.0 + (big_n - n + 0.5) / (n + 0.5))
    }

    /// The IDF of a term, as a query would see it (0 postings when unknown).
    #[cfg(test)]
    pub(crate) fn idf(&self, term: &str) -> f64 {
        let df = self
            .table
            .lookup(term)
            .map_or(0, |(id, _)| self.postings(id).len());
        self.idf_of(df)
    }

    /// Returns the top-k documents for a query, highest score first. A k of
    /// zero returns every document that matched at least one term.
    ///
    /// Ties are broken by document ID so that the same corpus and query always
    /// produce the same order. A document's contributions are summed in the
    /// order the query listed its terms, which is what makes a score identical
    /// to the bit rather than merely close.
    pub fn search(&self, query: &str, k: usize) -> Vec<Hit<'_>> {
        if self.is_empty() {
            return Vec::new();
        }
        let mut matches: Vec<Match<'_>> = Vec::with_capacity(8);
        let mut hits = 0usize;
        self.each_known_term(query, |id, term| {
            let post = self.postings(id);
            hits += post.len();
            matches.push(Match {
                term,
                idf: self.idf_of(post.len()),
                post,
            });
        });
        if hits == 0 {
            return Vec::new();
        }

        let mut cands = self.accumulate(&matches, hits);
        if k > 0 && k < cands.len() {
            self.keep_best(&mut cands, k);
        }
        cands.sort_unstable_by(|a, b| self.compare(a, b));

        cands
            .iter()
            .map(|c| Hit {
                id: self.doc_id(c.doc),
                score: c.score,
                terms: self.explain(&matches, c.doc),
            })
            .collect()
    }

    fn accumulate(&self, matches: &[Match<'_>], hits: usize) -> Vec<Cand> {
        let n = self.len();
        let size = hits.min(n); // a document scores once however many terms reach it
        let mut cands: Vec<Cand> = Vec::with_capacity(size);

        // Written out twice: what has to be identical between the two is the
        // ORDER the contributions are summed in.
        if n / DENSE_WHEN <= hits {
            // at[doc] is the candidate's index plus one, so zero means "not
            // scored yet".
            let mut at = vec![0u32; n];
            for m in matches {
                for p in m.post {
                    let s = self.contribution(m.idf, *p);
                    let j = at[p.doc as usize];
                    if j != 0 {
                        cands[(j - 1) as usize].score += s;
                        continue;
                    }
                    cands.push(Cand {
                        doc: p.doc,
                        score: s,
                    });
                    at[p.doc as usize] = cands.len() as u32;
                }
            }
            return cands;
        }

        let mut at: std::collections::HashMap<u32, u32> =
            std::collections::HashMap::with_capacity(size);
        for m in matches {
            for p in m.post {
                let s = self.contribution(m.idf, *p);
                if let Some(&j) = at.get(&p.doc) {
                    cands[j as usize].score += s;
                    continue;
                }
                at.insert(p.doc, cands.len() as u32);
                cands.push(Cand {
                    doc: p.doc,
                    score: s,
                });
            }
        }
        cands
    }

    /// The ranking order: highest score first, then by document ID. It is the
    /// only statement of that order -- the top-k selection and the final sort
    /// both read it.
    fn compare(&self, a: &Cand, b: &Cand) -> std::cmp::Ordering {
        if a.score != b.score {
            return if a.score > b.score {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Greater
            };
        }
        self.doc_id(a.doc).cmp(self.doc_id(b.doc))
    }

    /// Reduces cands to its k best, in no particular order. The first k become
    /// a heap with the WORST at the root, so every later candidate is rejected
    /// on one comparison unless it beats the worst one kept.
    fn keep_best(&self, cands: &mut Vec<Cand>, k: usize) {
        for i in (0..k / 2).rev() {
            self.sift_down(&mut cands[..k], i);
        }
        for j in k..cands.len() {
            let c = cands[j];
            if self.compare(&c, &cands[0]).is_lt() {
                cands[0] = c;
                self.sift_down(&mut cands[..k], 0);
            }
        }
        cands.truncate(k);
    }

    fn sift_down(&self, heap: &mut [Cand], mut i: usize) {
        loop {
            let mut worst = i;
            let l = 2 * i + 1;
            if l < heap.len() && self.compare(&heap[worst], &heap[l]).is_lt() {
                worst = l;
            }
            let r = 2 * i + 2;
            if r < heap.len() && self.compare(&heap[worst], &heap[r]).is_lt() {
                worst = r;
            }
            if worst == i {
                return;
            }
            heap.swap(i, worst);
            i = worst;
        }
    }

    /// What one term in one document adds to that document's score: the term's
    /// rarity, damped by how often it occurs and by how long the document is.
    pub(crate) fn contribution(&self, idf: f64, p: Posting) -> f64 {
        let f = f64::from(p.tf);
        let dl = f64::from(self.lengths[p.doc as usize]);
        let mut norm = 1.0;
        if self.avg_len > 0.0 {
            norm = 1.0 - self.b + self.b * dl / self.avg_len;
        }
        idf * (f * (self.k1 + 1.0)) / (f + self.k1 * norm)
    }

    /// Rebuilds one document's per-term breakdown by looking each matched term
    /// up again in its postings, so only the k documents returned pay for one.
    /// A term the query repeats adds to its entry twice, in query order,
    /// exactly as scoring it did.
    fn explain<'a>(&'a self, matches: &[Match<'a>], doc: u32) -> Vec<(&'a str, f64)> {
        let mut terms: Vec<(&'a str, f64)> = Vec::new();
        for m in matches {
            if let Some(p) = find_posting(m.post, doc) {
                let c = self.contribution(m.idf, p);
                match terms.iter_mut().find(|(t, _)| std::ptr::eq(*t, m.term)) {
                    Some(e) => e.1 += c,
                    None => terms.push((m.term, c)),
                }
            }
        }
        terms
    }
}

/// A binary search for one document in a term's postings, which the builder
/// leaves in ascending document order.
pub(crate) fn find_posting(post: &[Posting], doc: u32) -> Option<Posting> {
    let i = post.partition_point(|p| p.doc < doc);
    post.get(i).filter(|p| p.doc == doc).copied()
}

/// Go's `math.Log`, the FreeBSD `e_log.c` algorithm it uses on every
/// architecture, ported so that an IDF is the same float64 here as there.
/// The platform logarithm is usually, but not always, the same in the last bit.
///
/// The constants and the reduction are those of Go's src/math/log.go
/// (BSD-3-Clause, The Go Authors), itself from FreeBSD's e_log.c
/// (Sun Microsystems, freely redistributable with its notice).
#[allow(clippy::excessive_precision)] // the constants are Go's, verbatim
pub(crate) fn go_log(x: f64) -> f64 {
    const LN2_HI: f64 = 6.931_471_803_691_238_164_90e-01;
    const LN2_LO: f64 = 1.908_214_929_270_587_700_02e-10;
    const L1: f64 = 6.666_666_666_666_735_130e-01;
    const L2: f64 = 3.999_999_999_940_941_908e-01;
    const L3: f64 = 2.857_142_874_366_239_149e-01;
    const L4: f64 = 2.222_219_843_214_978_396e-01;
    const L5: f64 = 1.818_357_216_161_805_012e-01;
    const L6: f64 = 1.531_383_769_920_937_332e-01;
    const L7: f64 = 1.479_819_860_511_658_591e-01;

    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 {
        return f64::NEG_INFINITY;
    }
    let (mut f1, mut ki) = frexp(x);
    if f1 < std::f64::consts::SQRT_2 / 2.0 {
        f1 *= 2.0;
        ki -= 1;
    }
    let f = f1 - 1.0;
    let k = f64::from(ki);

    let s = f / (2.0 + f);
    let s2 = s * s;
    let s4 = s2 * s2;
    let t1 = s2 * (L1 + s4 * (L3 + s4 * (L5 + s4 * L7)));
    let t2 = s4 * (L2 + s4 * (L4 + s4 * L6));
    let r = t1 + t2;
    let hfsq = 0.5 * f * f;
    k * LN2_HI - ((hfsq - (s * (hfsq + r) + k * LN2_LO)) - f)
}

/// Go's `math.Frexp` for finite, positive, non-zero x: x = frac * 2^exp with
/// frac in [0.5, 1).
fn frexp(x: f64) -> (f64, i32) {
    let mut x = x;
    let mut exp = 0i32;
    // Normalise a subnormal, as Go does.
    if x.abs() < f64::MIN_POSITIVE {
        x *= (1u64 << 52) as f64;
        exp = -52;
    }
    let bits = x.to_bits();
    exp += ((bits >> 52) & 0x7ff) as i32 - 1022;
    let frac = f64::from_bits((bits & !(0x7ff << 52)) | (1022 << 52));
    (frac, exp)
}
