// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports property_test.go: properties that hold for any corpus and any query.

use std::collections::HashMap;
use std::sync::Arc;

use crate::testutil::Rng;
use crate::{Document, Index, Options, ascii_words, simple_tokenise};

const VOCAB: [&str; 10] = [
    "alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta", "iota", "kappa",
];

fn rand_corpus(r: &mut Rng, docs: usize) -> Vec<Document> {
    (0..docs)
        .map(|i| {
            let n = 1 + r.n(30);
            let words: Vec<&str> = (0..n).map(|_| VOCAB[r.n(VOCAB.len())]).collect();
            Document::new(format!("d{i}"), words.join(" "))
        })
        .collect()
}

fn rand_query(r: &mut Rng) -> String {
    let n = 1 + r.n(3);
    (0..n)
        .map(|_| VOCAB[r.n(VOCAB.len())])
        .collect::<Vec<_>>()
        .join(" ")
}

// ports property_test.go: TestPropertyResultsAreOrderedBoundedAndFinite
#[test]
fn property_results_are_ordered_bounded_and_finite() {
    let mut r = Rng::new(61, 62);
    for _ in 0..1000 {
        let n = 1 + r.n(40);
        let ix = Index::new(&rand_corpus(&mut r, n), Options::default());
        let k = 1 + r.n(10);
        let res = ix.search(&rand_query(&mut r), k);
        assert!(res.len() <= k, "asked for {k}, got {}", res.len());
        for (j, got) in res.iter().enumerate() {
            assert!(got.score.is_finite(), "score {} is not a number", got.score);
            assert!(got.score > 0.0, "returned a hit scoring {}", got.score);
            if j > 0 {
                assert!(res[j - 1].score >= got.score, "out of order");
            }
        }
    }
}

// ports property_test.go: TestPropertyTermsSumToTheScore
#[test]
fn property_terms_sum_to_the_score() {
    let mut r = Rng::new(63, 64);
    for _ in 0..1000 {
        let n = 1 + r.n(40);
        let ix = Index::new(&rand_corpus(&mut r, n), Options::default());
        for got in ix.search(&rand_query(&mut r), 10) {
            let sum: f64 = got.terms.iter().map(|t| t.1).sum();
            assert!(
                (sum - got.score).abs() <= 1e-9,
                "terms sum to {sum} but score is {}",
                got.score
            );
        }
    }
}

// ports property_test.go: TestPropertyEveryHitSharesATermWithTheQuery
#[test]
fn property_every_hit_shares_a_term_with_the_query() {
    let mut r = Rng::new(65, 66);
    for _ in 0..1000 {
        let n = 1 + r.n(40);
        let docs = rand_corpus(&mut r, n);
        let by_id: HashMap<&str, &str> = docs
            .iter()
            .map(|d| (d.id.as_str(), d.text.as_str()))
            .collect();
        let ix = Index::new(&docs, Options::default());
        let q = rand_query(&mut r);
        let qterms = simple_tokenise(&q);
        for got in ix.search(&q, 10) {
            let found = simple_tokenise(by_id[got.id])
                .iter()
                .any(|t| qterms.contains(t));
            assert!(found, "{:?} matched {q:?} with no shared term", got.id);
        }
    }
}

// ports property_test.go: TestPropertyIdenticalDocumentsScoreIdentically
#[test]
fn property_identical_documents_score_identically() {
    let mut r = Rng::new(67, 68);
    for _ in 0..1000 {
        let n = 1 + r.n(20);
        let mut docs = rand_corpus(&mut r, n);
        let first_id = docs[0].id.clone();
        docs.push(Document::new("twin", docs[0].text.clone()));
        let ix = Index::new(&docs, Options::default());
        let q = rand_query(&mut r);
        let res = ix.search(&q, docs.len());
        let a = res.iter().find(|h| h.id == first_id).map(|h| h.score);
        let b = res.iter().find(|h| h.id == "twin").map(|h| h.score);
        assert_eq!(
            a.is_some(),
            b.is_some(),
            "one twin matched {q:?} and the other did not"
        );
        if let (Some(a), Some(b)) = (a, b) {
            assert!(
                (a - b).abs() <= 1e-12,
                "identical documents scored {a} and {b}"
            );
        }
    }
}

// ports property_test.go: TestPropertySearchIsDeterministic
#[test]
fn property_search_is_deterministic() {
    let mut r = Rng::new(69, 70);
    for _ in 0..500 {
        let n = 1 + r.n(30);
        let ix = Index::new(&rand_corpus(&mut r, n), Options::default());
        let q = rand_query(&mut r);
        let first = ix.search(&q, 8);
        for _ in 0..3 {
            let again = ix.search(&q, 8);
            assert_eq!(again.len(), first.len());
            for (a, b) in again.iter().zip(&first) {
                assert!(
                    a.id == b.id && a.score.to_bits() == b.score.to_bits(),
                    "{a:?} then {b:?}"
                );
            }
        }
    }
}

// ports property_test.go: TestPropertyPaddingNeverHelps
#[test]
fn property_padding_never_helps() {
    let mut r = Rng::new(71, 72);
    for _ in 0..1000 {
        let q = VOCAB[r.n(3)];
        let body = format!("{q} {} {}", VOCAB[3], VOCAB[4]);
        let pad = format!(" {}", VOCAB[9]).repeat(1 + r.n(30));
        let n = 1 + r.n(10);
        let mut docs = rand_corpus(&mut r, n);
        docs.push(Document::new("plain", body.clone()));
        docs.push(Document::new("padded", body + &pad));
        let ix = Index::new(&docs, Options::default());
        let res = ix.search(q, docs.len());
        let plain = res
            .iter()
            .find(|h| h.id == "plain")
            .map_or(0.0, |h| h.score);
        let padded = res
            .iter()
            .find(|h| h.id == "padded")
            .map_or(0.0, |h| h.score);
        assert!(
            padded <= plain + 1e-12,
            "padding raised the score: plain {plain}, padded {padded}"
        );
    }
}

// ports property_test.go: TestPropertyScoresStayPositiveAsATermSaturates
#[test]
fn property_scores_stay_positive_as_a_term_saturates() {
    for n in 1..=40usize {
        for hits in 1..=n {
            let docs: Vec<Document> = (0..n)
                .map(|i| {
                    let text = if i < hits {
                        "alpha beta"
                    } else {
                        "gamma delta"
                    };
                    Document::new(format!("d{i}"), text)
                })
                .collect();
            let ix = Index::new(&docs, Options::default());
            for got in ix.search("alpha", n) {
                assert!(
                    got.score >= 0.0,
                    "n={n} hits={hits}: negative score {}",
                    got.score
                );
            }
        }
    }
}

fn check_fast_tokeniser(s: &str) {
    let want = simple_tokenise(s);
    match ascii_words(s) {
        None => assert!(!s.is_ascii(), "declined pure-ASCII input {s:?}"),
        Some(words) => {
            let got: Vec<String> = words
                .map(|(a, b, _)| s[a..b].to_ascii_lowercase())
                .collect();
            assert_eq!(got, want, "{s:?}");
            for (a, b, h) in ascii_words(s).into_iter().flatten() {
                assert_eq!(
                    h,
                    crate::hash_bytes(s[a..b].to_ascii_lowercase().as_bytes())
                );
            }
        }
    }
}

// ports property_test.go: TestPropertyFastTokeniserMatchesSimpleTokenise
#[test]
fn property_fast_tokeniser_matches_simple_tokenise() {
    let fixed = [
        "",
        " ",
        "a",
        "A",
        "ABC def",
        "Hello, World!",
        "  spaced  out  ",
        "MiXeD123case",
        "999",
        "a1b2c3",
        "---",
        "a--b",
        "trailing-",
        "-leading",
        "UPPER lower MiXeD",
        "tabs\tand\nnewlines",
        "über",
        "naïve café",
        "日本語",
        "Ω",
        "İstanbul",
        "ß",
    ];
    for s in fixed {
        check_fast_tokeniser(s);
    }
    let mut r = Rng::new(901, 902);
    let alphabet: Vec<char> = "aAzZ09 ,.-_\t\n!/'\"é日".chars().collect();
    for _ in 0..20000 {
        let n = r.n(24);
        let s: String = (0..n).map(|_| alphabet[r.n(alphabet.len())]).collect();
        check_fast_tokeniser(&s);
    }
}

// ports property_test.go: TestPropertyFastPathIndexRanksIdentically
#[test]
fn property_fast_path_index_ranks_identically() {
    let mut r = Rng::new(903, 904);
    for _ in 0..300 {
        let n = 1 + r.n(40);
        let docs = rand_corpus(&mut r, n);
        let fast = Index::new(&docs, Options::default());
        // Supplying the tokeniser explicitly forces the general route.
        let slow = Index::new(
            &docs,
            Options {
                tokenise: Some(Arc::new(simple_tokenise)),
                ..Options::default()
            },
        );
        let q = rand_query(&mut r);
        let a = fast.search(&q, 10);
        let b = slow.search(&q, 10);
        assert_eq!(a.len(), b.len(), "{q:?}");
        for (x, y) in a.iter().zip(&b) {
            assert!(
                x.id == y.id && x.score.to_bits() == y.score.to_bits(),
                "{q:?}: {x:?} vs {y:?}"
            );
        }
    }
}

// ports property_test.go: TestMixedASCIIAndUnicodeCorpus
#[test]
fn mixed_ascii_and_unicode_corpus() {
    let docs = [
        Document::new("ascii", "the quick brown fox"),
        Document::new("unicode", "le café naïve über"),
        Document::new("mixed", "quick café"),
    ];
    let ix = Index::new(&docs, Options::default());
    assert_eq!(ix.search("café", 5).len(), 2);
    assert_eq!(ix.search("quick", 5).len(), 2);
}

// The PARALLELISM rule: one index, searched from every core at once, gives
// every thread the answer a single thread gets.
#[test]
fn concurrent_searches_agree() {
    let mut r = Rng::new(5, 6);
    let docs = rand_corpus(&mut r, 300);
    let ix = Index::new(&docs, Options::default());
    let queries: Vec<String> = (0..64).map(|_| rand_query(&mut r)).collect();
    let want: Vec<Vec<(String, u64)>> = queries
        .iter()
        .map(|q| {
            ix.search(q, 10)
                .iter()
                .map(|h| (h.id.to_string(), h.score.to_bits()))
                .collect()
        })
        .collect();
    std::thread::scope(|s| {
        for t in 0..8 {
            let (ix, queries, want) = (&ix, &queries, &want);
            s.spawn(move || {
                for (i, q) in queries.iter().enumerate().skip(t) {
                    let got: Vec<(String, u64)> = ix
                        .search(q, 10)
                        .iter()
                        .map(|h| (h.id.to_string(), h.score.to_bits()))
                        .collect();
                    assert_eq!(got, want[i]);
                }
            });
        }
    });
}
