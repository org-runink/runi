// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use runi_chain::*;

// ports example_test.go: Example
#[test]
fn example() {
    let mut out = String::new();
    let mut links: Vec<Link> = Vec::new();
    let mut prev = String::new();
    for body in [
        r#"{"approve":"order 1"}"#,
        r#"{"approve":"order 2"}"#,
        r#"{"approve":"order 3"}"#,
    ] {
        let l = seal(bound, &prev, body.as_bytes().to_vec());
        prev.clone_from(&l.hash);
        links.push(l);
    }
    out += &format!("intact: {}\n", verify(bound, &links).is_ok());
    links.swap(0, 1);
    out += &format!("{}\n", verify(bound, &links).expect_err("swapped"));
    assert_eq!(
        out,
        "intact: true\nchain: link 0 is out of order: the link it was sealed after is elsewhere in the chain\n"
    );
}
