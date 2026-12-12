// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! ln Γ(x) for x > 0. The standard library's `ln_gamma` is not stable, so this
//! is the textbook FreeBSD msun `e_lgamma_r` algorithm (Sun Microsystems
//! licence: "Permission to use, copy, modify, and distribute this software is
//! freely granted, provided that this notice is preserved"), restricted to the
//! positive half-line, which is the only one the incomplete beta reaches.
//!
//! Developed at SunPro, a Sun Microsystems, Inc. business.

const A: [f64; 12] = [
    f64::from_bits(0x3FB3C467E37DB0C8), // 7.72156649015328655494e-02
    f64::from_bits(0x3FD4A34CC4A60FAD), // 3.22467033424113591611e-01
    f64::from_bits(0x3FB13E001A5562A7), // 6.73523010531292681824e-02
    f64::from_bits(0x3F951322AC92547B), // 2.05808084325167332806e-02
    f64::from_bits(0x3F7E404FB68FEFE8), // 7.38555086081402883957e-03
    f64::from_bits(0x3F67ADD8CCB7926B), // 2.89051383673415629091e-03
    f64::from_bits(0x3F538A94116F3F5D), // 1.19270763183362067845e-03
    f64::from_bits(0x3F40B6C689B99C00), // 5.10069792153511336608e-04
    f64::from_bits(0x3F2CF2ECED10E54D), // 2.20862790713908385557e-04
    f64::from_bits(0x3F1C5088987DFB07), // 1.08011567247583939954e-04
    f64::from_bits(0x3EFA7074428CFA52), // 2.52144565451257326939e-05
    f64::from_bits(0x3F07858E90A45837), // 4.48640949618915160150e-05
];
const R: [f64; 7] = [
    1.0,
    f64::from_bits(0x3FF645A762C4AB74), // 1.39200533467621045958e+00
    f64::from_bits(0x3FE71A1893D3DCDC), // 7.21935547567138069525e-01
    f64::from_bits(0x3FC601EDCCFBDF27), // 1.71933865632803078993e-01
    f64::from_bits(0x3F9317EA742ED475), // 1.86459191715652901344e-02
    f64::from_bits(0x3F497DDACA41A95B), // 7.77942496381893596434e-04
    f64::from_bits(0x3EDEBAF7A5B38140), // 7.32668430744625636189e-06
];
const S: [f64; 7] = [
    f64::from_bits(0xBFB3C467E37DB0C8), // -7.72156649015328655494e-02
    f64::from_bits(0x3FCB848B36E20878), // 2.14982415960608852501e-01
    f64::from_bits(0x3FD4D98F4F139F59), // 3.25778796408930981787e-01
    f64::from_bits(0x3FC2BB9CBEE5F2F7), // 1.46350472652464452805e-01
    f64::from_bits(0x3F9B481C7E939961), // 2.66422703033638609560e-02
    f64::from_bits(0x3F5E26B67368F239), // 1.84028451407337715652e-03
    f64::from_bits(0x3F00BFECDD17E945), // 3.19475326584100867617e-05
];
const T: [f64; 15] = [
    f64::from_bits(0x3FDEF72BC8EE38A2), // 4.83836122723810047042e-01
    f64::from_bits(0xBFC2E4278DC6C509), // -1.47587722994593911752e-01
    f64::from_bits(0x3FB08B4294D5419B), // 6.46249402391333854778e-02
    f64::from_bits(0xBFA0C9A8DF35B713), // -3.27885410759859649565e-02
    f64::from_bits(0x3F9266E7970AF9EC), // 1.79706750811820387126e-02
    f64::from_bits(0xBF851F9FBA91EC6A), // -1.03142241298341437450e-02
    f64::from_bits(0x3F78FCE0E370E344), // 6.10053870246291332635e-03
    f64::from_bits(0xBF6E2EFFB3E914D7), // -3.68452016781138256760e-03
    f64::from_bits(0x3F6282D32E15C915), // 2.25964780900612472250e-03
    f64::from_bits(0xBF56FE8EBF2D1AF1), // -1.40346469989232843813e-03
    f64::from_bits(0x3F4CDF0CEF61A8E9), // 8.81081882437654011382e-04
    f64::from_bits(0xBF41A6109C73E0EC), // -5.38595305356740546715e-04
    f64::from_bits(0x3F34AF6D6C0EBBF7), // 3.15632070903625950361e-04
    f64::from_bits(0xBF347F24ECC38C38), // -3.12754168375120860518e-04
    f64::from_bits(0x3F35FD3EE8C2D3F4), // 3.35529192635519073543e-04
];
const U: [f64; 6] = [
    f64::from_bits(0xBFB3C467E37DB0C8), // -7.72156649015328655494e-02
    f64::from_bits(0x3FE4401E8B005DFF), // 6.32827064025093366517e-01
    f64::from_bits(0x3FF7475CD119BD6F), // 1.45492250137234768737e+00
    f64::from_bits(0x3FEF497644EA8450), // 9.77717527963372745603e-01
    f64::from_bits(0x3FCD4EAEF6010924), // 2.28963728064692451092e-01
    f64::from_bits(0x3F8B678BBF2BAB09), // 1.33810918536787660377e-02
];
const V: [f64; 6] = [
    1.0,
    f64::from_bits(0x4003A5D7C2BD619C), // 2.45597793713041134822e+00
    f64::from_bits(0x40010725A42B18F5), // 2.12848976379893395361e+00
    f64::from_bits(0x3FE89DFBE45050AF), // 7.69285150456672783825e-01
    f64::from_bits(0x3FBAAE55D6537C88), // 1.04222645593369134254e-01
    f64::from_bits(0x3F6A5ABB57D0CF61), // 3.21709242282423911810e-03
];
const W: [f64; 7] = [
    f64::from_bits(0x3FDACFE390C97D69), // 4.18938533204672725052e-01
    f64::from_bits(0x3FB555555555553B), // 8.33333333333329678849e-02
    f64::from_bits(0xBF66C16C16B02E5C), // -2.77777777728775536470e-03
    f64::from_bits(0x3F4A019F98CF38B6), // 7.93650558643019558500e-04
    f64::from_bits(0xBF4380CB8C0FE741), // -5.95187557450339963135e-04
    f64::from_bits(0x3F4B67BA4CDAD5D1), // 8.36339918996282139126e-04
    f64::from_bits(0xBF5AB89D0B9E43E4), // -1.63092934096575273989e-03
];

/// ln Γ(x) for x > 0. NaN for NaN or x < 0 (never reached by this crate),
/// +∞ at 0 and +∞.
pub(crate) fn ln_gamma(x: f64) -> f64 {
    const YMIN: f64 = 1.461_632_144_968_362_2;
    const TWO58: f64 = (1u64 << 58) as f64;
    const TINY: f64 = 1.0 / (1u128 << 70) as f64;
    const TC: f64 = f64::from_bits(0x3FF762D86356BE3F); // 1.46163214496836224576e+00
    const TF: f64 = f64::from_bits(0xBFBF19B9BCC38A42); // -1.21486290535849611461e-01
    const TT: f64 = f64::from_bits(0xBC50C7CAA48A971F); // -3.63867699703950536541e-18

    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x.is_infinite() || x == 0.0 {
        return f64::INFINITY;
    }
    if x < TINY {
        return -x.ln();
    }
    if x == 1.0 || x == 2.0 {
        return 0.0;
    }
    if x < 2.0 {
        let (mut lg, y, i);
        if x <= 0.9 {
            lg = -x.ln();
            if x >= YMIN - 1.0 + 0.27 {
                y = 1.0 - x;
                i = 0;
            } else if x >= YMIN - 1.0 - 0.27 {
                y = x - (TC - 1.0);
                i = 1;
            } else {
                y = x;
                i = 2;
            }
        } else {
            lg = 0.0;
            if x >= YMIN + 0.27 {
                y = 2.0 - x;
                i = 0;
            } else if x >= YMIN - 0.27 {
                y = x - TC;
                i = 1;
            } else {
                y = x - 1.0;
                i = 2;
            }
        }
        match i {
            0 => {
                let z = y * y;
                let p1 = A[0] + z * (A[2] + z * (A[4] + z * (A[6] + z * (A[8] + z * A[10]))));
                let p2 = z * (A[1] + z * (A[3] + z * (A[5] + z * (A[7] + z * (A[9] + z * A[11])))));
                let p = y * p1 + p2;
                lg += p - 0.5 * y;
            }
            1 => {
                let z = y * y;
                let w = z * y;
                let p1 = T[0] + w * (T[3] + w * (T[6] + w * (T[9] + w * T[12])));
                let p2 = T[1] + w * (T[4] + w * (T[7] + w * (T[10] + w * T[13])));
                let p3 = T[2] + w * (T[5] + w * (T[8] + w * (T[11] + w * T[14])));
                let p = z * p1 - (TT - w * (p2 + y * p3));
                lg += TF + p;
            }
            _ => {
                let p1 = y * (U[0] + y * (U[1] + y * (U[2] + y * (U[3] + y * (U[4] + y * U[5])))));
                let p2 = 1.0 + y * (V[1] + y * (V[2] + y * (V[3] + y * (V[4] + y * V[5]))));
                lg += -0.5 * y + p1 / p2;
            }
        }
        return lg;
    }
    if x < 8.0 {
        let i = x as u32;
        let y = x - f64::from(i);
        let p =
            y * (S[0] + y * (S[1] + y * (S[2] + y * (S[3] + y * (S[4] + y * (S[5] + y * S[6]))))));
        let q = 1.0 + y * (R[1] + y * (R[2] + y * (R[3] + y * (R[4] + y * (R[5] + y * R[6])))));
        let mut lg = 0.5 * y + p / q;
        // ln Γ(1+s) = ln s + ln Γ(s), unrolled from the top.
        let mut z = 1.0;
        if i >= 7 {
            z *= y + 6.0;
        }
        if i >= 6 {
            z *= y + 5.0;
        }
        if i >= 5 {
            z *= y + 4.0;
        }
        if i >= 4 {
            z *= y + 3.0;
        }
        if i >= 3 {
            z *= y + 2.0;
            lg += z.ln();
        }
        return lg;
    }
    if x < TWO58 {
        let t = x.ln();
        let z = 1.0 / x;
        let y = z * z;
        let w = W[0] + z * (W[1] + y * (W[2] + y * (W[3] + y * (W[4] + y * (W[5] + y * W[6])))));
        return (x - 0.5) * (t - 1.0) + w;
    }
    x * (x.ln() - 1.0)
}
