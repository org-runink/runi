// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Shared by the ported tests: a small PRNG (Go's tests use math/rand/v2's
//! PCG; only the properties matter, never the particular values), the
//! reference build and the reference search the Go tests keep verbatim, and the
//! comparisons between them.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::{Document, Entry, Hit, Index, Options, Posting, Probe, Table, Tokeniser};

/// splitmix64: tiny, fast and good enough for property tests.
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(a: u64, b: u64) -> Rng {
        Rng(a.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ b)
    }
    pub(crate) fn u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// A number in [0, n).
    pub(crate) fn n(&mut self, n: usize) -> usize {
        (self.u64() % n as u64) as usize
    }
    pub(crate) fn f64(&mut self) -> f64 {
        (self.u64() >> 11) as f64 / (1u64 << 53) as f64
    }
    /// A random string of up to max chars, reaching the places a generator of
    /// words does not: control characters, Unicode letters, digits and marks
    /// from all planes. Rust strings are always valid UTF-8, so the invalid
    /// UTF-8 Go's testing/quick produces has no counterpart.
    pub(crate) fn any_string(&mut self, max: usize) -> String {
        let n = self.n(max + 1);
        let mut s = String::new();
        for _ in 0..n {
            let c = match self.n(6) {
                0 => char::from(self.n(128) as u8),
                1 => char::from(b' ' + self.n(95) as u8),
                2 => [
                    'é',
                    'İ',
                    'ß',
                    'Ω',
                    '日',
                    '\u{0345}',
                    '\u{2160}',
                    'ǅ',
                    '١',
                    '\u{1d7d8}',
                ][self.n(10)],
                _ => loop {
                    let v = self.n(0x11_0000) as u32;
                    if let Some(c) = char::from_u32(v) {
                        break c;
                    }
                },
            };
            s.push(c);
        }
        s
    }
}

pub(crate) fn docs_of(texts: &[&str]) -> Vec<Document> {
    texts
        .iter()
        .enumerate()
        .map(|(i, s)| Document::new(format!("d{i}"), *s))
        .collect()
}

pub(crate) fn stop(words: &[&str]) -> Option<HashSet<String>> {
    Some(words.iter().map(|s| s.to_string()).collect())
}

/// strings.Fields(strings.ToUpper(s)): the custom tokeniser the Go tests use.
pub(crate) fn upper_fields() -> Tokeniser {
    Arc::new(|s: &str| {
        s.to_uppercase()
            .split_whitespace()
            .map(str::to_string)
            .collect()
    })
}

impl Index {
    /// Every indexed term (stopwords excluded) with its id.
    pub(crate) fn term_ids(&self) -> HashMap<String, u32> {
        self.table
            .ents
            .iter()
            .filter(|e| e.id >= 0)
            .map(|e| (self.table.text(e).to_string(), e.id as u32))
            .collect()
    }

    pub(crate) fn term_id(&self, term: &str) -> Option<u32> {
        self.table.lookup(term).map(|(id, _)| id)
    }

    pub(crate) fn lengths(&self) -> &[u32] {
        &self.lengths
    }

    pub(crate) fn avg_len(&self) -> f64 {
        self.avg_len
    }

    pub(crate) fn term_count(&self) -> usize {
        self.offs.len().saturating_sub(1)
    }

    /// ix.terms(query) in Go: the tokeniser's output with stopwords removed.
    pub(crate) fn terms_of(&self, query: &str, stopwords: &Option<HashSet<String>>) -> Vec<String> {
        let toks = match &self.tokenise {
            None => crate::simple_tokenise(query),
            Some(t) => t(query),
        };
        match stopwords {
            Some(st) if !st.is_empty() => toks.into_iter().filter(|t| !st.contains(t)).collect(),
            _ => toks,
        }
    }

    /// An index whose postings were built by something else -- the reference
    /// build -- searched by the real search code.
    pub(crate) fn from_parts(
        opts: &Options,
        docs: &[Document],
        lengths: Vec<u32>,
        avg_len: f64,
        terms: Vec<(String, Vec<Posting>)>,
    ) -> Index {
        let (k1, b) = crate::resolve_options(opts);
        let mut ids = String::new();
        let mut id_end = Vec::new();
        for d in docs {
            ids.push_str(&d.id);
            id_end.push(ids.len() as u32);
        }
        let mut table = Table::with_slots(1024);
        let mut arena = Vec::new();
        let mut offs = vec![0u32];
        for (id, (term, post)) in terms.into_iter().enumerate() {
            let h = crate::hash_bytes(term.as_bytes());
            let start = table.bytes.len() as u32;
            table.bytes.push_str(&term);
            table.ents.push(Entry {
                hash: h,
                start,
                len: term.len() as u32,
                id: id as i32,
            });
            if table.ents.len() * 4 >= table.slots.len() * 3 {
                table.rehash();
            } else {
                match table.probe(h, term.len(), |_| false) {
                    Probe::Empty(i) => table.slots[i as usize] = table.ents.len() as u32,
                    Probe::Found(_) => unreachable!(),
                }
            }
            arena.extend(post);
            offs.push(arena.len() as u32);
        }
        Index {
            k1,
            b,
            tokenise: opts.tokenise.clone(),
            ids,
            id_end,
            lengths,
            avg_len,
            table,
            arena,
            offs,
        }
    }
}

/// referenceIndexXYZ: the previous implementation of New, kept verbatim in the
/// Go tests so the comparison is against code rather than a memory of it.
pub(crate) fn reference_index(docs: &[Document], opts: &Options) -> Index {
    let mut term_id: HashMap<String, usize> = HashMap::new();
    let mut postings: Vec<(String, Vec<Posting>)> = Vec::new();
    let mut lengths = Vec::new();
    let mut tf: Vec<u32> = Vec::new();
    let mut seen: Vec<usize> = Vec::new();
    let mut total = 0usize;
    for (i, d) in docs.iter().enumerate() {
        let mut terms = match &opts.tokenise {
            None => crate::simple_tokenise(&d.text),
            Some(t) => t(&d.text),
        };
        if let Some(st) = &opts.stopwords
            && !st.is_empty()
        {
            terms.retain(|t| !st.contains(t));
        }
        lengths.push(terms.len() as u32);
        total += terms.len();
        for t in terms {
            let id = match term_id.get(&t) {
                Some(&id) => id,
                None => {
                    let id = postings.len();
                    term_id.insert(t.clone(), id);
                    postings.push((t, Vec::new()));
                    id
                }
            };
            while id >= tf.len() {
                tf.push(0);
            }
            if tf[id] == 0 {
                seen.push(id);
            }
            tf[id] += 1;
        }
        for &id in &seen {
            postings[id].1.push(Posting {
                doc: i as u32,
                tf: tf[id],
            });
            tf[id] = 0;
        }
        seen.clear();
    }
    let avg_len = if docs.is_empty() {
        0.0
    } else {
        total as f64 / docs.len() as f64
    };
    Index::from_parts(opts, docs, lengths, avg_len, postings)
}

/// One hit of the reference search: Go's Result, with its map of terms.
#[derive(Debug, Clone)]
pub(crate) struct RefHit {
    pub(crate) id: String,
    pub(crate) score: f64,
    pub(crate) terms: HashMap<String, f64>,
}

/// referenceSearchXYZ: the previous implementation of Search, a map of
/// document to score and a map of document to its per-term breakdown.
pub(crate) fn reference_search(
    ix: &Index,
    stopwords: &Option<HashSet<String>>,
    query: &str,
    k: usize,
) -> Vec<RefHit> {
    let terms = ix.terms_of(query, stopwords);
    if terms.is_empty() || ix.is_empty() {
        return Vec::new();
    }
    let mut scores: HashMap<u32, f64> = HashMap::new();
    let mut contrib: HashMap<u32, HashMap<String, f64>> = HashMap::new();
    for term in &terms {
        let Some(id) = ix.term_id(term) else {
            continue;
        };
        let idf = ix.idf(term);
        for p in ix.postings(id) {
            let f = f64::from(p.tf);
            let dl = f64::from(ix.lengths[p.doc as usize]);
            let mut norm = 1.0;
            if ix.avg_len > 0.0 {
                norm = 1.0 - ix.b + ix.b * dl / ix.avg_len;
            }
            let s = idf * (f * (ix.k1 + 1.0)) / (f + ix.k1 * norm);
            *scores.entry(p.doc).or_insert(0.0) += s;
            *contrib
                .entry(p.doc)
                .or_default()
                .entry(term.clone())
                .or_insert(0.0) += s;
        }
    }
    let mut out: Vec<RefHit> = scores
        .into_iter()
        .map(|(doc, s)| RefHit {
            id: ix.doc_id(doc).to_string(),
            score: s,
            terms: contrib.remove(&doc).unwrap_or_default(),
        })
        .collect();
    out.sort_by(|a, b| {
        if a.score != b.score {
            return b
                .score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal);
        }
        a.id.cmp(&b.id)
    });
    if k > 0 && out.len() > k {
        out.truncate(k);
    }
    out
}

fn terms_map(h: &Hit<'_>) -> HashMap<String, f64> {
    let mut m = HashMap::new();
    for &(t, c) in &h.terms {
        *m.entry(t.to_string()).or_insert(0.0) += c;
    }
    m
}

fn same_hits(what: &str, q: &str, k: usize, a: &[Hit<'_>], b: &[Hit<'_>]) {
    assert_eq!(a.len(), b.len(), "{what}: query {q:?} k={k} hit counts");
    for (x, y) in a.iter().zip(b) {
        assert_eq!(x.id, y.id, "{what}: query {q:?} k={k}");
        // Identical arithmetic in an identical order: bit equality.
        assert_eq!(
            x.score.to_bits(),
            y.score.to_bits(),
            "{what}: query {q:?} k={k} hit {}",
            x.id
        );
        assert_eq!(
            terms_map(x),
            terms_map(y),
            "{what}: query {q:?} hit {}",
            x.id
        );
    }
}

/// sameAsReferenceXYZ: the two builds must agree about the corpus and about
/// every query put to them.
pub(crate) fn same_as_reference(what: &str, docs: &[Document], opts: &Options, queries: &[&str]) {
    let got = Index::new(docs, opts.clone());
    let want = reference_index(docs, opts);

    assert_eq!(got.len(), want.len(), "{what}: Len");
    assert_eq!(
        got.avg_len.to_bits(),
        want.avg_len.to_bits(),
        "{what}: avgLen"
    );
    for (i, (g, w)) in got.lengths.iter().zip(&want.lengths).enumerate() {
        assert_eq!(g, w, "{what}: document {i} length ({:?})", docs[i].text);
    }

    let gids = got.term_ids();
    let wids = want.term_ids();
    for (term, &wid) in &wids {
        let gid = *gids
            .get(term)
            .unwrap_or_else(|| panic!("{what}: term {term:?} is missing"));
        assert_eq!(
            got.postings(gid),
            want.postings(wid),
            "{what}: term {term:?} postings"
        );
        assert_eq!(
            got.idf(term).to_bits(),
            want.idf(term).to_bits(),
            "{what}: term {term:?} idf"
        );
    }
    for term in gids.keys() {
        assert!(
            wids.contains_key(term),
            "{what}: term {term:?} was indexed and should not have been"
        );
    }

    for q in queries {
        for k in [0, 1, 3, docs.len() + 1] {
            same_hits(what, q, k, &got.search(q, k), &want.search(q, k));
        }
    }
}

/// searchSameAsReferenceXYZ: the new search and the old one cannot be told
/// apart.
pub(crate) fn search_same_as_reference(
    what: &str,
    ix: &Index,
    stopwords: &Option<HashSet<String>>,
    queries: &[&str],
    ks: &[usize],
) {
    for q in queries {
        for &k in ks {
            let got = ix.search(q, k);
            let want = reference_search(ix, stopwords, q, k);
            assert_eq!(
                got.len(),
                want.len(),
                "{what}: query {q:?} k={k} hit counts"
            );
            for (g, w) in got.iter().zip(&want) {
                assert_eq!(
                    g.id,
                    w.id,
                    "{what}: query {q:?} k={k}: {} vs {}",
                    ids_of(&got),
                    ids_of_ref(&want)
                );
                assert_eq!(
                    g.score.to_bits(),
                    w.score.to_bits(),
                    "{what}: query {q:?} k={k} hit {:?} scored {} reference {}",
                    g.id,
                    g.score,
                    w.score
                );
                let gm = terms_map(g);
                assert_eq!(
                    gm.len(),
                    w.terms.len(),
                    "{what}: query {q:?} hit {:?} explains",
                    g.id
                );
                for (term, c) in &w.terms {
                    let gc = gm
                        .get(term)
                        .unwrap_or_else(|| panic!("{what}: {:?} missing {term:?}", g.id));
                    assert_eq!(
                        gc.to_bits(),
                        c.to_bits(),
                        "{what}: hit {:?} term {term:?}",
                        g.id
                    );
                }
                let sum: f64 = g.terms.iter().map(|t| t.1).sum();
                assert!(
                    (sum - g.score).abs() <= 1e-9,
                    "{what}: terms sum to {sum} but score is {}",
                    g.score
                );
            }
        }
    }
}

pub(crate) fn ids_of(rs: &[Hit<'_>]) -> String {
    rs.iter().map(|r| r.id).collect::<Vec<_>>().join(",")
}

fn ids_of_ref(rs: &[RefHit]) -> String {
    rs.iter()
        .map(|r| r.id.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

/// Go's allKsXYZ, with -1 and 0 both meaning "every hit" (k is a usize here).
pub(crate) const ALL_KS: [usize; 8] = [0, 0, 1, 2, 3, 5, 10, 1000];
