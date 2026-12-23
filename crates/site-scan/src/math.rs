//! Small fixed-size linear algebra, robust statistics and a seeded generator.

pub type V3 = [f64; 3];
/// Row-major 3x3.
pub type M3 = [[f64; 3]; 3];

pub fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}

pub fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// Unit vector, or `None` when the input has no direction.
pub fn unit(a: V3) -> Option<V3> {
    let n = norm(a);
    (n > 1e-12 && n.is_finite()).then(|| scale(a, 1.0 / n))
}

pub fn mat_vec(m: &M3, v: V3) -> V3 {
    [dot(m[0], v), dot(m[1], v), dot(m[2], v)]
}

pub fn transpose(m: &M3) -> M3 {
    [
        [m[0][0], m[1][0], m[2][0]],
        [m[0][1], m[1][1], m[2][1]],
        [m[0][2], m[1][2], m[2][2]],
    ]
}

pub fn mat_mul(a: &M3, b: &M3) -> M3 {
    let bt = transpose(b);
    [mat_vec(&bt, a[0]), mat_vec(&bt, a[1]), mat_vec(&bt, a[2])]
}

pub fn inverse(m: &M3) -> Option<M3> {
    let c0 = cross(m[1], m[2]);
    let c1 = cross(m[2], m[0]);
    let c2 = cross(m[0], m[1]);
    let det = dot(m[0], c0);
    let size = norm(m[0]) * norm(m[1]) * norm(m[2]);
    if !det.is_finite() || det.abs() <= 1e-12 * size.max(1e-300) {
        return None;
    }
    let d = 1.0 / det;
    Some(transpose(&[scale(c0, d), scale(c1, d), scale(c2, d)]))
}

/// Rotation closest to `m` (polar decomposition by Newton iteration).
pub fn nearest_rotation(m: &M3) -> Option<M3> {
    let mut r = *m;
    for _ in 0..50 {
        let it = transpose(&inverse(&r)?);
        let mut moved = 0.0_f64;
        for (row, inv) in r.iter_mut().zip(it.iter()) {
            for (x, y) in row.iter_mut().zip(inv.iter()) {
                let next = 0.5 * (*x + y);
                moved = moved.max((next - *x).abs());
                *x = next;
            }
        }
        if moved < 1e-14 {
            break;
        }
    }
    (dot(r[0], cross(r[1], r[2])) > 0.0).then_some(r)
}

/// Solves `a x = b` for a small dense system. `None` when it is singular.
pub fn solve<const N: usize>(mut a: [[f64; N]; N], mut b: [f64; N]) -> Option<[f64; N]> {
    let size = a.iter().flatten().fold(0.0_f64, |m, x| m.max(x.abs()));
    for col in 0..N {
        let pivot = (col..N).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[pivot][col].abs() <= 1e-13 * size {
            return None;
        }
        a.swap(col, pivot);
        b.swap(col, pivot);
        for row in col + 1..N {
            let f = a[row][col] / a[col][col];
            let top = a[col];
            for (x, t) in a[row].iter_mut().zip(top.iter()).skip(col) {
                *x -= f * t;
            }
            b[row] -= f * b[col];
        }
    }
    let mut x = [0.0; N];
    for row in (0..N).rev() {
        let tail: f64 = (row + 1..N).map(|k| a[row][k] * x[k]).sum();
        x[row] = (b[row] - tail) / a[row][row];
    }
    x.iter().all(|v| v.is_finite()).then_some(x)
}

/// The misses at one place, and one row of slopes per miss: how it changes with each
/// of the `N` ways of moving there.
pub(crate) type Slopes<const N: usize> = (Vec<f64>, Vec<[f64; N]>);

/// Slopes by small trial steps. `None` when a miss can't be worked out there.
pub(crate) fn slopes<T, const N: usize>(
    at: &T,
    step: &impl Fn(&T, &[f64; N]) -> T,
    misses: &impl Fn(&T) -> Option<Vec<f64>>,
) -> Option<Slopes<N>> {
    const TRIAL: f64 = 1e-6;
    let now = misses(at)?;
    let mut rows = vec![[0.0; N]; now.len()];
    for i in 0..N {
        let mut d = [0.0; N];
        d[i] = TRIAL;
        for ((row, moved), miss) in rows.iter_mut().zip(misses(&step(at, &d))?).zip(&now) {
            row[i] = (moved - miss) / TRIAL;
        }
    }
    Some((now, rows))
}

/// Normal matrix of a least-squares problem, and the pull of a set of misses.
pub(crate) fn normal_equations<const N: usize>(
    rows: &[[f64; N]],
    misses: &[f64],
) -> ([[f64; N]; N], [f64; N]) {
    let (mut a, mut b) = ([[0.0; N]; N], [0.0; N]);
    for (g, miss) in rows.iter().zip(misses) {
        for i in 0..N {
            b[i] -= g[i] * miss;
            for j in 0..N {
                a[i][j] += g[i] * g[j];
            }
        }
    }
    (a, b)
}

/// Moves `start` until the sum of squared misses is as small as it gets
/// (Levenberg-Marquardt). `step` applies a small move.
pub(crate) fn least_squares<T, const N: usize>(
    start: T,
    step: impl Fn(&T, &[f64; N]) -> T,
    misses: impl Fn(&T) -> Option<Vec<f64>>,
) -> T {
    let cost = |at: &T| misses(at).map_or(f64::INFINITY, |m| m.iter().map(|e| e * e).sum::<f64>());
    let mut best = start;
    let mut least = cost(&best);
    let mut damping = 1e-3;
    'moving: for _ in 0..50 {
        let Some((now, rows)) = slopes(&best, &step, &misses) else {
            break;
        };
        let (a, b) = normal_equations(&rows, &now);
        loop {
            let mut damped = a;
            for (i, row) in damped.iter_mut().enumerate() {
                row[i] *= 1.0 + damping;
            }
            let Some(d) = solve(damped, b) else {
                break 'moving;
            };
            let next = step(&best, &d);
            let reached = cost(&next);
            let gain = least - reached;
            if gain > 0.0 {
                best = next;
                least = reached;
                damping *= 0.2;
            }
            if d.iter().all(|x| x.abs() < 1e-10) || (gain >= 0.0 && gain <= 1e-12 * least) {
                break 'moving;
            }
            if gain > 0.0 {
                break;
            }
            damping *= 10.0;
            if damping > 1e9 {
                break 'moving;
            }
        }
    }
    best
}

/// Eigenvalues (ascending) and matching unit eigenvectors of a symmetric matrix,
/// by cyclic Jacobi rotations.
pub fn symmetric_eigen<const N: usize>(mut a: [[f64; N]; N]) -> ([f64; N], [[f64; N]; N]) {
    let mut v = [[0.0; N]; N];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..60 {
        let off: f64 = (0..N)
            .flat_map(|i| (0..i).map(move |j| (i, j)))
            .map(|(i, j)| a[i][j] * a[i][j])
            .sum();
        let diag: f64 = (0..N).map(|i| a[i][i] * a[i][i]).sum();
        if off <= 1e-30 * diag {
            break;
        }
        for p in 0..N {
            for q in p + 1..N {
                if a[p][q] == 0.0 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in a.iter_mut() {
                    let (x, y) = (row[p], row[q]);
                    row[p] = c * x - s * y;
                    row[q] = s * x + c * y;
                }
                let (upper, lower) = a.split_at_mut(q);
                for (up, low) in upper[p].iter_mut().zip(lower[0].iter_mut()) {
                    let (x, y) = (*up, *low);
                    *up = c * x - s * y;
                    *low = s * x + c * y;
                }
                for row in v.iter_mut() {
                    let (x, y) = (row[p], row[q]);
                    row[p] = c * x - s * y;
                    row[q] = s * x + c * y;
                }
            }
        }
    }
    let mut order: [usize; N] = std::array::from_fn(|i| i);
    order.sort_by(|&i, &j| a[i][i].total_cmp(&a[j][j]));
    let values = std::array::from_fn(|k| a[order[k]][order[k]]);
    let vectors = std::array::from_fn(|k| std::array::from_fn(|i| v[i][order[k]]));
    (values, vectors)
}

/// Value below which the share `q` (0..=1) of the data lies. Reorders the input.
pub fn quantile(data: &mut [f64], q: f64) -> Option<f64> {
    if data.is_empty() {
        return None;
    }
    let k = ((data.len() - 1) as f64 * q.clamp(0.0, 1.0)).round() as usize;
    Some(*data.select_nth_unstable_by(k, f64::total_cmp).1)
}

pub fn median(data: &mut [f64]) -> Option<f64> {
    quantile(data, 0.5)
}

/// Median of `(value, weight)` pairs. Reorders the input.
pub fn weighted_median(data: &mut [(f64, f64)]) -> Option<f64> {
    data.sort_by(|a, b| a.0.total_cmp(&b.0));
    let half = 0.5 * data.iter().map(|d| d.1).sum::<f64>();
    let mut run = 0.0;
    for &(value, weight) in data.iter() {
        run += weight;
        if run >= half {
            return Some(value);
        }
    }
    None
}

/// Probability that a standard normal value is below `x` (error < 1e-7,
/// Abramowitz & Stegun 26.2.17).
pub fn normal_cdf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.231_641_9 * x.abs());
    let poly = t
        * (0.319_381_530
            + t * (-0.356_563_782
                + t * (1.781_477_937 + t * (-1.821_255_978 + t * 1.330_274_429))));
    let tail = (-0.5 * x * x).exp() / (2.0 * std::f64::consts::PI).sqrt() * poly;
    if x > 0.0 { 1.0 - tail } else { tail }
}

/// splitmix64. Same seed, same numbers, on every machine.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in `[0, 1)`.
    pub fn uniform(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }

    /// Uniform index below `n`. `n` must not be 0.
    pub fn below(&mut self, n: usize) -> usize {
        ((self.uniform() * n as f64) as usize).min(n.saturating_sub(1))
    }

    /// Standard normal (Box-Muller).
    pub fn normal(&mut self) -> f64 {
        let u = 1.0 - self.uniform();
        let v = self.uniform();
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn solves_a_system_worked_by_hand() {
        // 2x + y = 5, x - 3y = -1  ->  x = 2, y = 1
        let x = solve([[2.0, 1.0], [1.0, -3.0]], [5.0, -1.0]).unwrap();
        assert!((x[0] - 2.0).abs() < 1e-12 && (x[1] - 1.0).abs() < 1e-12);
        assert_eq!(solve([[1.0, 2.0], [2.0, 4.0]], [1.0, 2.0]), None);
    }

    #[test]
    fn eigenvalues_of_a_known_matrix() {
        // [[2,1],[1,2]] has eigenvalues 1 and 3, vectors (1,-1) and (1,1).
        let (values, vectors) = symmetric_eigen([[2.0, 1.0], [1.0, 2.0]]);
        assert!((values[0] - 1.0).abs() < 1e-12 && (values[1] - 3.0).abs() < 1e-12);
        assert!((vectors[0][0] + vectors[0][1]).abs() < 1e-12);
        assert!((vectors[1][0] - vectors[1][1]).abs() < 1e-12);
    }

    #[test]
    fn nearest_rotation_undoes_a_small_stretch() {
        let (s, c) = 0.3_f64.sin_cos();
        let rot = [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]];
        let stretched = [
            scale(rot[0], 1.02),
            scale(rot[1], 1.02),
            scale(rot[2], 1.02),
        ];
        let back = nearest_rotation(&stretched).unwrap();
        for (a, b) in back.iter().flatten().zip(rot.iter().flatten()) {
            assert!((a - b).abs() < 1e-12);
        }
        let mirror = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, -1.0]];
        assert_eq!(nearest_rotation(&mirror), None);
    }

    #[test]
    fn inverse_times_matrix_is_identity() {
        let m = [[2.0, 0.0, 1.0], [0.0, 3.0, -1.0], [1.0, 1.0, 1.0]];
        let id = mat_mul(&inverse(&m).unwrap(), &m);
        for (i, row) in id.iter().enumerate() {
            for (j, x) in row.iter().enumerate() {
                assert!((x - f64::from(u8::from(i == j))).abs() < 1e-12);
            }
        }
        assert_eq!(inverse(&[[1.0, 2.0, 3.0]; 3]), None);
    }

    #[test]
    fn normal_cdf_matches_the_table() {
        assert!((normal_cdf(0.0) - 0.5).abs() < 1e-7);
        assert!((normal_cdf(1.96) - 0.975_002).abs() < 1e-5);
        assert!((normal_cdf(-1.0) - 0.158_655).abs() < 1e-5);
    }

    #[test]
    fn generator_has_the_right_spread_and_repeats() {
        let mut rng = Rng::new(7);
        let xs: Vec<f64> = (0..20_000).map(|_| rng.normal()).collect();
        let mean = xs.iter().sum::<f64>() / xs.len() as f64;
        let var = xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / xs.len() as f64;
        assert!(mean.abs() < 0.03 && (var - 1.0).abs() < 0.03);
        assert_eq!(Rng::new(7).next_u64(), Rng::new(7).next_u64());
    }

    #[test]
    fn weighted_median_follows_the_heavy_value() {
        let mut data = vec![(1.0, 1.0), (5.0, 10.0), (2.0, 1.0)];
        assert_eq!(weighted_median(&mut data), Some(5.0));
        assert_eq!(median(&mut [3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&mut []), None);
    }
}
