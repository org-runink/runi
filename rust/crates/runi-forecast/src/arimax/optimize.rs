// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

//! Nelder–Mead.

/// Minimises `f` over a simplex built around `start`; derivative free and
/// deterministic. `step` is the relative offset of the initial simplex (a zero
/// component gets `step` itself). `start` is always a vertex of the initial
/// simplex, so the result is never worse than `start`.
pub(super) fn nelder_mead<F: FnMut(&[f64]) -> f64>(
    mut f: F,
    start: &[f64],
    max_iter: usize,
    step: f64,
) -> (Vec<f64>, f64) {
    let n = start.len();
    if n == 0 {
        return (Vec::new(), f(&[]));
    }
    const ALPHA: f64 = 1.0;
    const GAMMA: f64 = 2.0;
    const RHO: f64 = 0.5;
    const SIGMA: f64 = 0.5;
    let mut pts: Vec<Vec<f64>> = Vec::with_capacity(n + 1);
    let mut val = Vec::with_capacity(n + 1);
    for i in 0..=n {
        let mut p = start.to_vec();
        if i > 0 {
            if p[i - 1] != 0.0 {
                p[i - 1] *= 1.0 + step;
            } else {
                p[i - 1] = step;
            }
        }
        val.push(f(&p));
        pts.push(p);
    }
    let order = |pts: &mut Vec<Vec<f64>>, val: &mut Vec<f64>| {
        for i in 1..val.len() {
            let mut j = i;
            while j > 0 && val[j] < val[j - 1] {
                val.swap(j, j - 1);
                pts.swap(j, j - 1);
                j -= 1;
            }
        }
    };
    let mut cent = vec![0.0; n];
    let mut refl = vec![0.0; n];
    let mut trial = vec![0.0; n];
    for _ in 0..max_iter {
        order(&mut pts, &mut val);
        if (val[n] - val[0]).abs() <= 1e-12 * (val[0].abs() + 1e-12) {
            break;
        }
        cent.iter_mut().for_each(|c| *c = 0.0);
        for p in &pts[..n] {
            for j in 0..n {
                cent[j] += p[j];
            }
        }
        for c in cent.iter_mut() {
            *c /= n as f64;
        }
        for j in 0..n {
            refl[j] = cent[j] + ALPHA * (cent[j] - pts[n][j]);
        }
        let fr = f(&refl);
        if fr < val[0] {
            for j in 0..n {
                trial[j] = cent[j] + GAMMA * (refl[j] - cent[j]);
            }
            let fe = f(&trial);
            if fe < fr {
                pts[n].copy_from_slice(&trial);
                val[n] = fe;
            } else {
                pts[n].copy_from_slice(&refl);
                val[n] = fr;
            }
        } else if fr < val[n - 1] {
            pts[n].copy_from_slice(&refl);
            val[n] = fr;
        } else {
            for j in 0..n {
                trial[j] = cent[j] + RHO * (pts[n][j] - cent[j]);
            }
            let fc = f(&trial);
            if fc < val[n] {
                pts[n].copy_from_slice(&trial);
                val[n] = fc;
            } else {
                for i in 1..=n {
                    for j in 0..n {
                        let p0 = pts[0][j];
                        pts[i][j] = p0 + SIGMA * (pts[i][j] - p0);
                    }
                    val[i] = f(&pts[i]);
                }
            }
        }
    }
    order(&mut pts, &mut val);
    let best = pts.swap_remove(0);
    (best, val[0])
}
