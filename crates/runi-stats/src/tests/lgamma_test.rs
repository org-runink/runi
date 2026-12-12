// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

// New for the Rust port: the Go package calls math.Lgamma, which Rust's
// stable std does not have, so the port carries its own. These goldens are Go
// math.Lgamma's own output (bit patterns), across every branch of the
// algorithm; the incomplete-beta and t-tail goldens in significance_test.rs
// then pin it end to end.

use crate::lgamma::ln_gamma;

#[test]
fn ln_gamma_matches_go_math_lgamma() {
    for (x, want) in [
        (1e-25, f64::from_bits(0x404cc845b54b54f2)),
        (1e-05, f64::from_bits(0x4027069d68f4ec83)),
        (0.1, f64::from_bits(0x4002058e35f3deed)),
        (0.25, f64::from_bits(0x3ff49bbd81c16efb)),
        (0.5, f64::from_bits(0x3fe250d048e7a1bd)),
        (0.75, f64::from_bits(0x3fca051c372609ed)),
        (0.95, f64::from_bits(0x3f9fb648aaf97604)),
        (1.0, f64::from_bits(0x0)),
        (1.25, f64::from_bits(0xbfb92857d38caf41)),
        (1.5, f64::from_bits(0xbfbeeb95b094c191)),
        (1.8, f64::from_bits(0xbfb2328d7d70b422)),
        (2.0, f64::from_bits(0x0)),
        (2.5, f64::from_bits(0x3fd2383e809a67e8)),
        (3.5, f64::from_bits(0x3ff3373018970a36)),
        (5.5, f64::from_bits(0x400fa99a5e94985a)),
        (7.9, f64::from_bits(0x4020a6062d049d21)),
        (8.0, f64::from_bits(0x40210ce1f32dcc2f)),
        (9.0, f64::from_bits(0x4025358e82fcb70d)),
        (10.0, f64::from_bits(0x40299a8921a7f7d0)),
        (50.5, f64::from_bits(0x4062509dbdb0dd3c)),
        (500000.5, f64::from_bits(0x41571f1fa6e39576)),
        (1e18, f64::from_bits(0x44018a77921997bd)),
        (3e17, f64::from_bits(0x43e46c28ba022bbc)),
    ] {
        let got = ln_gamma(x);
        // Go's Log and this platform's ln may differ in the last place; the
        // polynomial branches must otherwise be the same arithmetic.
        let rel = if want == 0.0 {
            got.abs()
        } else {
            ((got - want) / want).abs()
        };
        assert!(
            rel <= 4.0 * f64::EPSILON,
            "ln_gamma({x}) = {got:e}, Go gives {want:e}"
        );
    }
    assert!(ln_gamma(f64::NAN).is_nan());
    assert!(ln_gamma(-1.0).is_nan());
    assert_eq!(ln_gamma(0.0), f64::INFINITY);
    assert_eq!(ln_gamma(f64::INFINITY), f64::INFINITY);
}
