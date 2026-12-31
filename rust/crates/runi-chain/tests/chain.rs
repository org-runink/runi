// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's chain_test.go, plus Go-produced goldens and the checkpoint API.

use runi_chain::*;

/// Seals n synthetic records with h.
fn build(h: Hasher, n: usize) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    let mut prev = String::new();
    for i in 0..n {
        let l = seal(
            h,
            &prev,
            format!(r#"{{"seq":{},"note":"synthetic record {}"}}"#, i + 1, i + 1).into_bytes(),
        );
        prev.clone_from(&l.hash);
        out.push(l);
    }
    out
}

fn fault_of(r: Result<String, Break>) -> Break {
    r.expect_err("the chain verified")
}

// ports chain_test.go: TestAnIntactChainVerifiesToItsHead
#[test]
fn an_intact_chain_verifies_to_its_head() {
    let links = build(bound, 5);
    assert_eq!(verify(bound, &links), Ok(links[4].hash.clone()));
    assert_eq!(verify(bound, &[]), Ok(String::new()));
}

// ports chain_test.go: TestAnEditedBodyIsAltered
#[test]
fn an_edited_body_is_altered() {
    let mut links = build(bound, 4);
    links[2].body = br#"{"seq":3,"note":"edited"}"#.to_vec();
    assert_eq!(
        fault_of(verify(bound, &links)),
        Break {
            index: 2,
            fault: Fault::Altered
        }
    );
}

// ports chain_test.go: TestAnEditThatResealsItselfBreaksTheNextLink
#[test]
fn an_edit_that_reseals_itself_breaks_the_next_link() {
    let mut links = build(bound, 4);
    let prev = links[1].prev.clone();
    links[1] = seal(
        bound,
        &prev,
        br#"{"seq":2,"note":"edited and resealed"}"#.to_vec(),
    );
    assert_eq!(
        fault_of(verify(bound, &links)),
        Break {
            index: 2,
            fault: Fault::Replaced
        }
    );
}

// ports chain_test.go: TestSwappedRecordsAreReordered
#[test]
fn swapped_records_are_reordered() {
    let mut links = build(bound, 5);
    links.swap(1, 2);
    assert_eq!(
        fault_of(verify(bound, &links)),
        Break {
            index: 1,
            fault: Fault::Reordered
        }
    );
}

// ports chain_test.go: TestARemovedRecordIsReplaced
#[test]
fn a_removed_record_is_replaced() {
    let mut links = build(bound, 5);
    links.remove(2);
    assert_eq!(
        fault_of(verify(bound, &links)),
        Break {
            index: 2,
            fault: Fault::Replaced
        }
    );
}

// ports chain_test.go: TestAnInsertedForeignRecordIsReplaced
#[test]
fn an_inserted_foreign_record_is_replaced() {
    let mut links = build(bound, 3);
    links.insert(
        1,
        seal(
            bound,
            "not a hash in this chain",
            br#"{"note":"foreign"}"#.to_vec(),
        ),
    );
    assert_eq!(
        fault_of(verify(bound, &links)),
        Break {
            index: 1,
            fault: Fault::Replaced
        }
    );
}

// ports chain_test.go: TestTheFirstLinkMustFollowTheRoot
#[test]
fn the_first_link_must_follow_the_root() {
    let links = build(bound, 4);
    assert_eq!(
        fault_of(verify(bound, &links[1..])),
        Break {
            index: 0,
            fault: Fault::Replaced
        }
    );
    assert_eq!(
        verify_from(bound, &links[0].hash, &links[1..]),
        Ok(links[3].hash.clone())
    );
}

// ports chain_test.go: TestATruncatedHeadStillVerifies
#[test]
fn a_truncated_head_still_verifies() {
    let links = build(bound, 5);
    let head = verify(bound, &links[..3]).expect("prefix");
    assert_ne!(
        head, links[4].hash,
        "the truncated chain reports the original head"
    );
}

// ports chain_test.go: TestBoundBindsThePreviousHash
#[test]
fn bound_binds_the_previous_hash() {
    let body = b"same body";
    assert_ne!(bound("a", body), bound("b", body), "bound ignores prev");
    assert_eq!(
        body_only("a", body),
        body_only("b", body),
        "body_only depends on prev"
    );
    assert_ne!(
        bound("", body),
        body_only("", body),
        "bound is not domain-separated"
    );
}

// ports chain_test.go: TestBodyOnlyWorksWhenTheBodyCarriesThePrevHash
#[test]
fn body_only_works_when_the_body_carries_the_prev_hash() {
    let mut links: Vec<Link> = Vec::new();
    let mut prev = String::new();
    for i in 1..=3 {
        let l = seal(
            body_only,
            &prev,
            format!(r#"{{"seq":{i},"prev_hash":"{prev}"}}"#).into_bytes(),
        );
        prev.clone_from(&l.hash);
        links.push(l);
    }
    verify(body_only, &links).expect("verifies");
    links.swap(0, 1);
    assert_eq!(fault_of(verify(body_only, &links)).fault, Fault::Reordered);
}

// ports chain_test.go: TestBreakAndFaultSayWhatHappened
// Go's Fault(9) cannot exist: Fault is an enum.
#[test]
fn break_and_fault_say_what_happened() {
    for (f, want) in [
        (Fault::Altered, "altered"),
        (Fault::Reordered, "out of order"),
        (Fault::Replaced, "replaced or removed"),
    ] {
        let msg = Break { index: 3, fault: f }.to_string();
        assert!(msg.contains(want) && msg.contains("link 3"), "{f}: {msg}");
    }
    for (f, want) in [
        (Fault::Altered, "altered"),
        (Fault::Reordered, "reordered"),
        (Fault::Replaced, "replaced"),
    ] {
        assert_eq!(f.to_string(), want);
    }
    assert_eq!(
        (
            Fault::Altered as i32,
            Fault::Reordered as i32,
            Fault::Replaced as i32
        ),
        (1, 2, 3)
    );
}

// Goldens from Go's chain.Bound and chain.BodyOnly (Go 1.27), so a chain
// sealed by one verifies in the other.
#[test]
fn hashes_match_go() {
    assert_eq!(
        bound("", br#"{"approve":"order 1"}"#),
        "4d83d5067f3f7fdb4dfd29544cf38677128c36c915a73878844a7498d06ff366"
    );
    assert_eq!(
        bound("abc", b"same body"),
        "7a03b3ea16ac8b82c810ba150807a04c33855fe90585066809f81ec60378fa90"
    );
    assert_eq!(
        body_only("", b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

// No Go counterpart: the append/checkpoint API riverd uses.
#[test]
fn chain_appends_and_checkpoints_round_trip() {
    let mut c = Chain::new(bound);
    let links: Vec<Link> = (0..10)
        .map(|i| c.append(format!("event {i}").into_bytes()))
        .collect();
    assert_eq!(links, build_plain(10));
    let head = c.head().clone();
    assert_eq!(head.len, 10);
    assert_eq!(Ok(head.hash.clone()), verify(bound, &links));

    // A checkpoint taken at 6 verifies the rest without the first six.
    let mid = Checkpoint {
        len: 6,
        hash: links[5].hash.clone(),
    };
    let text = mid.to_string();
    let back: Checkpoint = text.parse().expect("parses");
    assert_eq!(back, mid);
    assert_eq!(back.verify(bound, &links[6..]), Ok(head.clone()));
    // ...and refuses a tampered continuation, and a wrong checkpoint.
    let mut bad = links[6..].to_vec();
    bad[1].body.push(b'!');
    assert_eq!(
        back.verify(bound, &bad),
        Err(Break {
            index: 1,
            fault: Fault::Altered
        })
    );
    let wrong = Checkpoint {
        len: 5,
        hash: links[4].hash.clone(),
    };
    assert_eq!(
        wrong.verify(bound, &links[6..]).map_err(|b| b.fault),
        Err(Fault::Replaced)
    );

    // A writer that restarts from its checkpoint continues the same chain.
    let mut resumed = Chain::resume(bound, mid);
    for l in &links[6..] {
        assert_eq!(&resumed.append(l.body.clone()), l);
    }
    assert_eq!(resumed.head(), &head);

    assert_eq!("0:".parse::<Checkpoint>(), Ok(Checkpoint::default()));
    for bad in ["", "x:ab", "3", "0:ab", "2:", "2:AB", "-1:ab"] {
        assert!(bad.parse::<Checkpoint>().is_err(), "{bad:?} parsed");
    }
}

fn build_plain(n: usize) -> Vec<Link> {
    let mut out: Vec<Link> = Vec::new();
    let mut prev = String::new();
    for i in 0..n {
        let l = seal(bound, &prev, format!("event {i}").into_bytes());
        prev.clone_from(&l.hash);
        out.push(l);
    }
    out
}
