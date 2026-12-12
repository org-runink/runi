// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Go's property_test.go: every tamper of each shape, over generated chains.

use runi_chain::*;

/// splitmix64.
struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn int_n(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn rand_chain(r: &mut Rng, n: usize) -> Vec<Link> {
    let mut links: Vec<Link> = Vec::with_capacity(n);
    let mut prev = String::new();
    for _ in 0..n {
        let body: Vec<u8> = (0..1 + r.int_n(40)).map(|_| r.next() as u8).collect();
        let l = seal(bound, &prev, body);
        prev.clone_from(&l.hash);
        links.push(l);
    }
    links
}

// ports property_test.go: TestPropertyASealedChainAlwaysVerifies
#[test]
fn property_a_sealed_chain_always_verifies() {
    let mut r = Rng(21);
    for _ in 0..2000 {
        let n = 1 + r.int_n(30);
        let links = rand_chain(&mut r, n);
        assert_eq!(
            verify(bound, &links),
            Ok(links[n - 1].hash.clone()),
            "n={n}"
        );
    }
}

// ports property_test.go: TestPropertyEverySingleBitFlipIsCaught
#[test]
fn property_every_single_bit_flip_is_caught() {
    let mut r = Rng(23);
    for _ in 0..2000 {
        let n = 1 + r.int_n(12);
        let mut bad = rand_chain(&mut r, n);
        let at = r.int_n(n);
        let pos = r.int_n(bad[at].body.len());
        bad[at].body[pos] ^= 1 << r.int_n(8);
        assert_eq!(
            verify(bound, &bad),
            Err(Break {
                index: at,
                fault: Fault::Altered
            }),
            "n={n}"
        );
    }
}

// ports property_test.go: TestPropertyEveryDeletionIsCaught
#[test]
fn property_every_deletion_is_caught() {
    let mut r = Rng(25);
    for _ in 0..2000 {
        let n = 2 + r.int_n(20);
        let mut bad = rand_chain(&mut r, n);
        let at = r.int_n(n - 1); // dropping the LAST link is a legal truncation
        bad.remove(at);
        assert!(
            verify(bound, &bad).is_err(),
            "n={n}: dropping link {at} verified"
        );
    }
}

// ports property_test.go: TestPropertyEverySwapIsCaught
#[test]
fn property_every_swap_is_caught() {
    let mut r = Rng(27);
    for _ in 0..2000 {
        let n = 2 + r.int_n(20);
        let mut bad = rand_chain(&mut r, n);
        let (a, b) = (r.int_n(n), r.int_n(n));
        if a == b {
            continue;
        }
        bad.swap(a, b);
        assert!(
            verify(bound, &bad).is_err(),
            "n={n}: swapping {a} and {b} verified"
        );
    }
}

// ports property_test.go: TestPropertyEveryPrefixVerifies
#[test]
fn property_every_prefix_verifies() {
    let mut r = Rng(29);
    for _ in 0..1000 {
        let n = 1 + r.int_n(25);
        let links = rand_chain(&mut r, n);
        for k in 0..=n {
            assert!(
                verify(bound, &links[..k]).is_ok(),
                "n={n}: prefix of {k} failed"
            );
        }
    }
}

// ports property_test.go: TestPropertyVerifyFromRejectsAnyOtherRoot
#[test]
fn property_verify_from_rejects_any_other_root() {
    let mut r = Rng(31);
    for _ in 0..1000 {
        let n = 1 + r.int_n(15);
        let links = rand_chain(&mut r, n);
        assert!(
            verify_from(bound, "", &links).is_ok(),
            "the true root was rejected"
        );
        let wrong = bound("", &[r.next() as u8]);
        assert!(
            verify_from(bound, &wrong, &links).is_err(),
            "n={n}: a foreign root verified"
        );
    }
}
