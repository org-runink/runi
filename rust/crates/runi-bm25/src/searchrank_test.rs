// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports searchrank_test.go: scoring into a flat slice and building the
//! breakdown only for the documents returned must be indistinguishable from
//! the reference search -- same hits, same order, scores identical to the bit,
//! breakdowns identical key for key.

use crate::bm25_test::corpus;
use crate::testutil::{
    ALL_KS, Rng, docs_of, ids_of, reference_search, search_same_as_reference, stop, upper_fields,
};
use crate::{DENSE_WHEN, Document, Index, Options, Posting, find_posting};

fn optsets() -> Vec<(&'static str, Options)> {
    vec![
        ("defaults", Options::default()),
        (
            "no length norm",
            Options {
                no_length_norm: true,
                ..Options::default()
            },
        ),
        (
            "k1 and b set",
            Options {
                k1: 2.5,
                b: 0.3,
                ..Options::default()
            },
        ),
        (
            "stopwords",
            Options {
                stopwords: stop(&["alpha", "the"]),
                ..Options::default()
            },
        ),
        (
            "custom tokeniser",
            Options {
                tokenise: Some(upper_fields()),
                ..Options::default()
            },
        ),
    ]
}

// ports searchrank_test.go: TestSearchRankAgreesOnEdgeCasesXYZ
#[test]
fn search_rank_agrees_on_edge_cases() {
    let long = "alpha beta gamma ".repeat(2000).trim().to_string();
    let cases: Vec<(&str, Vec<Document>, Vec<&str>)> = vec![
        (
            "ordinary corpus",
            corpus(),
            vec![
                "cat",
                "cat mat",
                "the",
                "quantum",
                "cats dogs",
                "zzz",
                "cat zzz",
                "cat cat",
                "the the the",
                "cat cat mat",
                "",
                "  !!!  ",
            ],
        ),
        ("empty corpus", vec![], vec!["alpha", ""]),
        (
            "one document",
            docs_of(&["alpha beta"]),
            vec!["alpha", "beta alpha", "zzz"],
        ),
        ("one empty document", docs_of(&[""]), vec!["", "alpha"]),
        (
            "empty among real",
            docs_of(&["alpha", "", "beta", ""]),
            vec!["alpha", "alpha beta"],
        ),
        (
            "single term documents",
            docs_of(&["alpha", "beta", "gamma"]),
            vec!["alpha", "alpha beta gamma"],
        ),
        (
            "term in every document",
            docs_of(&["alpha", "alpha", "alpha", "alpha", "alpha"]),
            vec!["alpha", "alpha alpha"],
        ),
        (
            "term in exactly one document",
            docs_of(&["alpha", "beta", "beta", "beta"]),
            vec!["alpha", "beta", "alpha beta"],
        ),
        (
            "term in half",
            docs_of(&["alpha x", "alpha y", "beta x", "beta y"]),
            vec!["alpha", "x", "alpha x"],
        ),
        (
            "identical documents",
            docs_of(&["alpha beta", "alpha beta", "alpha beta", "alpha beta"]),
            vec!["alpha", "alpha beta"],
        ),
        (
            "very long document",
            docs_of(&[&long, "alpha", "gamma"]),
            vec!["alpha", "gamma", "alpha gamma"],
        ),
        (
            "repeated term in a document",
            docs_of(&["alpha alpha alpha alpha", "alpha", "beta"]),
            vec!["alpha", "alpha beta"],
        ),
        (
            "case only differences",
            docs_of(&["Alpha ALPHA", "alpha", "BETA"]),
            vec!["alpha", "ALPHA", "Beta", "AlPhA beta"],
        ),
        (
            "non-ASCII",
            docs_of(&["le café naïve", "日本語 テスト", "café quick"]),
            vec!["café", "日本語", "café quick", "café café"],
        ),
        (
            "ASCII and non-ASCII mixed",
            docs_of(&["the quick brown fox", "le café naïve", "quick café"]),
            vec!["quick", "café", "quick café"],
        ),
        (
            "one term matches, one does not",
            docs_of(&["alpha", "beta"]),
            vec!["alpha zzz", "zzz alpha"],
        ),
        (
            "no term matches",
            docs_of(&["alpha", "beta"]),
            vec!["zzz", "zzz yyy"],
        ),
    ];
    for (name, docs, queries) in &cases {
        for (oname, opts) in optsets() {
            let ix = Index::new(docs, opts.clone());
            search_same_as_reference(
                &format!("{name} / {oname}"),
                &ix,
                &opts.stopwords,
                queries,
                &ALL_KS,
            );
        }
    }
}

// ports searchrank_test.go: TestSearchRankBreaksTiesByIDXYZ
#[test]
fn search_rank_breaks_ties_by_id() {
    const N: usize = 40;
    // d39, d38, ... d00: document order is the reverse of ID order.
    let docs: Vec<Document> = (0..N)
        .map(|i| Document::new(format!("d{:02}", N - 1 - i), "alpha beta"))
        .collect();
    let ix = Index::new(&docs, Options::default());
    for k in ALL_KS {
        let got = ix.search("alpha", k);
        let want = reference_search(&ix, &None, "alpha", k);
        assert_eq!(got.len(), want.len(), "k={k}");
        for (g, w) in got.iter().zip(&want) {
            assert_eq!(g.id, w.id, "k={k}");
            assert_eq!(g.score.to_bits(), w.score.to_bits(), "k={k}");
        }
        for i in 1..got.len() {
            assert!(
                got[i - 1].id < got[i].id,
                "k={k}: ties are not in ID order: {}",
                ids_of(&got)
            );
        }
    }

    let mut mixed = vec![Document::new("zwinner", "alpha alpha alpha")];
    mixed.extend(docs);
    mixed.push(Document::new(
        "aloser",
        format!("alpha {}", "pad ".repeat(50)),
    ));
    let mi = Index::new(&mixed, Options::default());
    search_same_as_reference(
        "ties with a winner",
        &mi,
        &None,
        &["alpha", "alpha beta", "beta"],
        &ALL_KS,
    );
    let top = mi.search("alpha", 1);
    assert_eq!(top.len(), 1);
    assert_eq!(
        top[0].id, "zwinner",
        "want zwinner despite the ID sorting last"
    );
}

// ports searchrank_test.go: TestSearchRankBothAccumulatorsXYZ
#[test]
fn search_rank_both_accumulators() {
    const N: usize = 4000;
    let mut docs: Vec<Document> = (0..N)
        .map(|i| Document::new(format!("d{i:05}"), "filler words here"))
        .collect();
    docs[1234].text = "needle filler".into();
    docs[3999].text = "needle haystack filler words".into();
    let ix = Index::new(&docs, Options::default());
    assert_eq!(ix.search("needle", 10).len(), 2);
    search_same_as_reference(
        "sparse accumulator",
        &ix,
        &None,
        &[
            "needle",
            "haystack",
            "needle haystack",
            "needle zzz",
            "needle needle",
        ],
        &ALL_KS,
    );
    search_same_as_reference(
        "dense accumulator",
        &ix,
        &None,
        &["filler", "filler words", "filler needle"],
        &ALL_KS,
    );
    for hits in [N / DENSE_WHEN - 1, N / DENSE_WHEN, N / DENSE_WHEN + 1] {
        let mut sub: Vec<Document> = (0..N)
            .map(|i| Document::new(format!("s{i:05}"), "filler"))
            .collect();
        for d in sub.iter_mut().take(hits) {
            d.text = "needle filler".into();
        }
        let si = Index::new(&sub, Options::default());
        search_same_as_reference(
            &format!("threshold at {hits} hits"),
            &si,
            &None,
            &["needle", "filler", "needle filler"],
            &ALL_KS,
        );
    }
}

// ports searchrank_test.go: TestSearchRankContributionsStayPositiveXYZ
#[test]
fn search_rank_contributions_stay_positive() {
    for n in [1usize, 2, 3, 17, 500] {
        let docs: Vec<Document> = (0..n)
            .map(|i| Document::new(format!("d{i:04}"), "ubiquitous term"))
            .collect();
        let ix = Index::new(&docs, Options::default());
        assert!(ix.idf("ubiquitous") > 0.0, "n={n}");
        let got = ix.search("ubiquitous", 0);
        assert_eq!(got.len(), n);
        for r in &got {
            assert!(r.score > 0.0, "n={n}: {:?} scored {}", r.id, r.score);
            for &(term, c) in &r.terms {
                assert!(c > 0.0, "n={n}: {:?} term {term:?} contributed {c}", r.id);
            }
        }
    }
    let docs = [
        Document::new("huge", format!("needle {}", "pad ".repeat(20000))),
        Document::new("tiny", "needle"),
    ];
    let ix = Index::new(&docs, Options::default());
    for r in ix.search("needle", 0) {
        assert!(r.score > 0.0, "{:?} scored {}", r.id, r.score);
    }
    search_same_as_reference(
        "extreme lengths",
        &ix,
        &None,
        &["needle", "pad", "needle pad"],
        &ALL_KS,
    );
}

// ports searchrank_test.go: TestSearchRankFindPostingXYZ
#[test]
fn search_rank_find_posting() {
    for n in [0u32, 1, 2, 3, 7, 8, 9, 64, 65] {
        let post: Vec<Posting> = (0..n)
            .map(|i| Posting {
                doc: i * 2,
                tf: i + 1,
            })
            .collect();
        for doc in -1i64..=i64::from(2 * n + 1) {
            if doc < 0 {
                continue; // a u32 document number cannot be negative
            }
            let doc = doc as u32;
            let got = find_posting(&post, doc);
            let want = doc.is_multiple_of(2) && doc / 2 < n;
            assert_eq!(got.is_some(), want, "n={n}: find_posting({doc})");
            if let Some(p) = got {
                assert!(p.doc == doc && p.tf == doc / 2 + 1, "n={n}: {p:?}");
            }
        }
    }
}

// ports searchrank_test.go: TestSearchRankAgreesOnRandomCorporaXYZ
#[test]
fn search_rank_agrees_on_random_corpora() {
    let mut r = Rng::new(907, 908);
    let words = [
        "alpha", "beta", "gamma", "ALPHA", "a", "1", "café", "the", "zzz",
    ];
    for i in 0..1500 {
        let n = 1 + r.n(25);
        let docs: Vec<Document> = (0..n)
            .map(|j| {
                let w = r.n(12);
                let parts: Vec<&str> = (0..w).map(|_| words[r.n(words.len())]).collect();
                Document::new(format!("d{j:03}"), parts.join(" "))
            })
            .collect();
        let mut opts = Options::default();
        match r.n(4) {
            1 => opts.no_length_norm = true,
            2 => opts.stopwords = stop(&["the", "alpha"]),
            3 => {
                opts.k1 = 0.5 + r.f64() * 2.0;
                opts.b = 0.05 + r.f64() * 0.9;
            }
            _ => {}
        }
        let ix = Index::new(&docs, opts.clone());
        let queries: Vec<String> = (0..3)
            .map(|_| {
                let qn = 1 + r.n(4);
                (0..qn)
                    .map(|_| words[r.n(words.len())])
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        let qs: Vec<&str> = queries.iter().map(String::as_str).collect();
        let ks = [0, 1, 2, r.n(n + 2), n, n + 5];
        search_same_as_reference(&format!("random {i}"), &ix, &opts.stopwords, &qs, &ks);
    }
}

// ports searchrank_test.go: TestSearchRankQuickAgreesWithReferenceXYZ
// (testing/quick's arbitrary strings and int8 k become generated ones; a
// negative k is Go's "every hit", which is 0 here).
#[test]
fn search_rank_quick_agrees_with_reference() {
    let mut r = Rng::new(3, 4);
    for _ in 0..1500 {
        let n = r.n(17);
        let docs: Vec<Document> = (0..n)
            .map(|i| Document::new(format!("d{i:03}"), r.any_string(20)))
            .collect();
        let q = r.any_string(10);
        let k = r.n(256) as i64 - 128;
        let k = k.max(0) as usize;
        for opts in [
            Options::default(),
            Options {
                no_length_norm: true,
                ..Options::default()
            },
            Options {
                stopwords: stop(&["a"]),
                ..Options::default()
            },
        ] {
            let ix = Index::new(&docs, opts.clone());
            search_same_as_reference("quick", &ix, &opts.stopwords, &[&q], &[k]);
        }
    }
}
