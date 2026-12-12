// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Ports explain_test.go: TestExplainIsSizedByTheDocument. The breakdown is
//! sized by the terms a document matched, not by the query. The allocation
//! half of the Go test (testing.AllocsPerRun) is in tests/alloc.rs, which
//! counts with a global allocator.

use crate::{Document, Index, Options};

#[test]
fn explain_is_sized_by_the_document() {
    let query: Vec<String> = (0..20).map(|i| format!("q{i}")).collect();
    let docs: Vec<Document> = (0..50)
        .map(|i| {
            Document::new(
                i.to_string(),
                format!("{} filler words {}", query[i % 20], query[(i + 7) % 20]),
            )
        })
        .collect();
    let ix = Index::new(&docs, Options::default());
    let q = query.join(" ");
    let res = ix.search(&q, 0);
    assert_eq!(res.len(), docs.len());
    for r in &res {
        assert_eq!(
            r.terms.len(),
            2,
            "{}: Terms {:?}, want the two terms it holds",
            r.id,
            r.terms
        );
        assert!(
            r.terms.capacity() <= 4,
            "{}: breakdown sized {} for 2 terms",
            r.id,
            r.terms.capacity()
        );
    }
}
