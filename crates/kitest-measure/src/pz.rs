//! Rational transfer-function fitting (Vector Fitting) for extracting complex
//! poles, zeros, and closed-loop poles from an AC frequency response.

/// A complex root in frequency units (`s / 2π`, in Hz).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComplexHz {
    /// Real part `σ / 2π`, in Hz (negative is left-half plane / stable).
    pub re: f64,
    /// Imaginary part `ω / 2π`, in Hz.
    pub im: f64,
}

impl ComplexHz {
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    /// Natural frequency `|s| / 2π = sqrt(re^2 + im^2)`, in Hz.
    pub fn natural_hz(self) -> f64 {
        self.re.hypot(self.im)
    }

    /// Damping ratio `ζ = -re / |s|` (1.0 for real LHP poles, negative in RHP).
    pub fn damping_ratio(self) -> f64 {
        let mag = self.natural_hz();
        if mag == 0.0 { 1.0 } else { -self.re / mag }
    }

    /// Quality factor `Q = 1 / (2ζ)` for damped poles, or `f64::INFINITY` on
    /// the imaginary axis.
    pub fn q_factor(self) -> f64 {
        let zeta = self.damping_ratio();
        if zeta <= 0.0 {
            f64::INFINITY
        } else {
            0.5 / zeta
        }
    }

    /// Whether the root lies strictly in the stable left-half plane (`re < 0`).
    pub fn is_stable(self) -> bool {
        self.re < 0.0
    }
}

/// Extracted poles, zeros, and unity-feedback closed-loop poles (`1 + H(s) = 0`)
/// of a sampled frequency response, in Hz (`s / 2π`).
#[derive(Debug, Clone, PartialEq)]
pub struct PoleZero {
    pub poles: Vec<ComplexHz>,
    pub zeros: Vec<ComplexHz>,
    pub closed_loop_poles: Vec<ComplexHz>,
    /// Relative RMS error between the fitted rational model and the AC data.
    pub fit_error: f64,
}

impl PoleZero {
    /// Whether every closed-loop pole lies in the stable left-half plane.
    pub fn is_closed_loop_stable(&self) -> bool {
        !self.closed_loop_poles.is_empty()
            && self.closed_loop_poles.iter().all(|p| p.is_stable())
    }

    /// Smallest damping ratio among all closed-loop poles.
    pub fn min_damping(&self) -> Option<f64> {
        self.closed_loop_poles
            .iter()
            .map(|p| p.damping_ratio())
            .reduce(f64::min)
    }
}

/// Extracts open-loop poles, zeros, and closed-loop poles (`1 + H(s) = 0`)
/// from a complex frequency response `re[i] + j * im[i]` sampled at
/// `frequency[i]` (Hz).
///
/// When `order` is `None`, automatically selects the smallest rational order
/// in `1..=6` whose relative RMS fit error drops below 1%, or the best-fit
/// order otherwise.
pub fn pole_zero(
    frequency: &[f64],
    re: &[f64],
    im: &[f64],
    order: Option<usize>,
) -> Option<PoleZero> {
    let n_pts = frequency.len();
    if n_pts < 4 || re.len() != n_pts || im.len() != n_pts {
        return None;
    }
    let samples: Vec<(f64, C64)> = frequency
        .iter()
        .zip(re.iter().zip(im.iter()))
        .filter(|(f, (r, i))| **f > 0.0 && r.is_finite() && i.is_finite())
        .map(|(&f, (&r, &i))| (f, C64::new(r, i)))
        .collect();
    if samples.len() < 4 {
        return None;
    }
    let f_min = samples
        .iter()
        .map(|(f, _)| *f)
        .fold(f64::INFINITY, f64::min);
    let f_max = samples.iter().map(|(f, _)| *f).fold(0.0_f64, f64::max);
    let f_scale = (f_min * f_max).sqrt();
    if !f_scale.is_finite() || f_scale <= 0.0 {
        return None;
    }
    let norm: Vec<(f64, C64)> =
        samples.iter().map(|&(f, h)| (f / f_scale, h)).collect();
    let max_mag = norm.iter().map(|(_, h)| h.abs()).fold(0.0_f64, f64::max);
    if max_mag <= 1e-18 {
        return None;
    }

    if let Some(ord) = order {
        let ord = ord.clamp(1, (norm.len() / 2).min(8));
        return fit_order(&norm, f_min, f_max, f_scale, max_mag, ord);
    }

    let max_order = (norm.len() / 3).clamp(1, 6);
    let mut best: Option<PoleZero> = None;
    for ord in 1..=max_order {
        if let Some(candidate) =
            fit_order(&norm, f_min, f_max, f_scale, max_mag, ord)
        {
            if candidate.fit_error < 0.01 {
                return Some(candidate);
            }
            let replace = best
                .as_ref()
                .is_none_or(|prev| candidate.fit_error < prev.fit_error * 0.85);
            if replace {
                best = Some(candidate);
            }
        }
    }
    best
}

#[derive(Debug, Clone, Copy)]
struct C64 {
    re: f64,
    im: f64,
}

impl C64 {
    const ZERO: Self = Self { re: 0.0, im: 0.0 };
    const ONE: Self = Self { re: 1.0, im: 0.0 };

    const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    fn abs(self) -> f64 {
        self.re.hypot(self.im)
    }

    fn add(self, other: Self) -> Self {
        Self::new(self.re + other.re, self.im + other.im)
    }

    fn sub(self, other: Self) -> Self {
        Self::new(self.re - other.re, self.im - other.im)
    }

    fn mul(self, other: Self) -> Self {
        Self::new(
            self.re * other.re - self.im * other.im,
            self.re * other.im + self.im * other.re,
        )
    }

    fn div(self, other: Self) -> Self {
        let denom = other.re * other.re + other.im * other.im;
        Self::new(
            (self.re * other.re + self.im * other.im) / denom,
            (self.im * other.re - self.re * other.im) / denom,
        )
    }

    fn scale(self, s: f64) -> Self {
        Self::new(self.re * s, self.im * s)
    }
}

/// Real-structured pole representation: either a real pole `a` or a complex
/// conjugate pair `re ± j * im` (`im > 0`).
#[derive(Debug, Clone, Copy)]
enum PoleGroup {
    Real(f64),
    Conj { re: f64, im: f64 },
}

fn group_poles(mut raw: Vec<C64>) -> Vec<PoleGroup> {
    let mut groups = Vec::new();
    let mut used = vec![false; raw.len()];
    // Sort by magnitude for deterministic ordering.
    raw.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
    for i in 0..raw.len() {
        if used[i] {
            continue;
        }
        let p = raw[i];
        if p.im.abs() <= 1e-6 * p.abs().max(1e-12) {
            used[i] = true;
            groups.push(PoleGroup::Real(p.re));
        } else {
            // Pair with closest conjugate partner.
            let mut best_j = None;
            let mut best_d = f64::INFINITY;
            for j in (i + 1)..raw.len() {
                if used[j] {
                    continue;
                }
                let q = raw[j];
                let d = (p.re - q.re).hypot(p.im + q.im);
                if d < best_d {
                    best_d = d;
                    best_j = Some(j);
                }
            }
            used[i] = true;
            if let Some(j) = best_j {
                used[j] = true;
                let re = 0.5 * (p.re + raw[j].re);
                let im = 0.5 * (p.im.abs() + raw[j].im.abs());
                groups.push(PoleGroup::Conj { re, im });
            } else {
                groups.push(PoleGroup::Real(p.re));
            }
        }
    }
    groups
}

/// Evaluate the `N` real basis functions at `s = j * u`.
fn eval_basis(groups: &[PoleGroup], u: f64) -> Vec<C64> {
    let s = C64::new(0.0, u);
    let mut out = Vec::new();
    for &g in groups {
        match g {
            PoleGroup::Real(a) => {
                out.push(C64::ONE.div(s.sub(C64::new(a, 0.0))));
            }
            PoleGroup::Conj { re, im } => {
                let p1 = C64::ONE.div(s.sub(C64::new(re, im)));
                let p2 = C64::ONE.div(s.sub(C64::new(re, -im)));
                out.push(p1.add(p2));
                let j = C64::new(0.0, 1.0);
                out.push(j.mul(p1).sub(j.mul(p2)));
            }
        }
    }
    out
}

/// Total number of real basis functions for `groups`.
fn basis_dim(groups: &[PoleGroup]) -> usize {
    groups
        .iter()
        .map(|g| match g {
            PoleGroup::Real(_) => 1,
            PoleGroup::Conj { .. } => 2,
        })
        .sum()
}

/// Build the block-diagonal real state matrix `A` and column vector `b` for
/// pole relocation / root extraction.
fn state_space(groups: &[PoleGroup]) -> (Vec<Vec<f64>>, Vec<f64>) {
    let n = basis_dim(groups);
    let mut a = vec![vec![0.0; n]; n];
    let mut b = vec![0.0; n];
    let mut idx = 0;
    for &g in groups {
        match g {
            PoleGroup::Real(p) => {
                a[idx][idx] = p;
                b[idx] = 1.0;
                idx += 1;
            }
            PoleGroup::Conj { re, im } => {
                a[idx][idx] = re;
                a[idx][idx + 1] = im;
                a[idx + 1][idx] = -im;
                a[idx + 1][idx + 1] = re;
                b[idx] = 2.0;
                b[idx + 1] = 0.0;
                idx += 2;
            }
        }
    }
    (a, b)
}

fn fit_order(
    norm: &[(f64, C64)],
    f_min: f64,
    f_max: f64,
    f_scale: f64,
    max_mag: f64,
    order: usize,
) -> Option<PoleZero> {
    let u_min = f_min / f_scale;
    let u_max = f_max / f_scale;

    // Initial log-spaced real/lightly-damped starting poles across [u_min, u_max].
    let mut poles: Vec<C64> = if order == 1 {
        vec![C64::new(-1.0, 0.0)]
    } else {
        (0..order)
            .map(|k| {
                let t = k as f64 / (order - 1) as f64;
                let u = u_min * (u_max / u_min).powf(t);
                C64::new(-u, 0.0)
            })
            .collect()
    };

    let floor = max_mag * 1e-4;
    let weights: Vec<f64> = norm
        .iter()
        .map(|&(_, h)| 1.0 / h.abs().max(floor))
        .collect();

    // 8 Vector-Fitting pole relocation iterations.
    let mut groups = group_poles(poles);
    for _ in 0..8 {
        let n_cols = basis_dim(&groups);
        let cols = 2 * n_cols + 1;
        let rows = 2 * norm.len();
        let mut mat = vec![vec![0.0; cols]; rows];
        let mut rhs = vec![0.0; rows];

        for (i, &(u, h)) in norm.iter().enumerate() {
            let w = weights[i];
            let phi = eval_basis(&groups, u);
            let r_re = 2 * i;
            let r_im = 2 * i + 1;
            for k in 0..n_cols {
                mat[r_re][k] = w * phi[k].re;
                mat[r_im][k] = w * phi[k].im;
                let mh = phi[k].mul(h);
                mat[r_re][n_cols + 1 + k] = -w * mh.re;
                mat[r_im][n_cols + 1 + k] = -w * mh.im;
            }
            mat[r_re][n_cols] = w;
            mat[r_im][n_cols] = 0.0;
            rhs[r_re] = w * h.re;
            rhs[r_im] = w * h.im;
        }

        let x = solve_least_squares(&mat, &rhs)?;
        let c_tilde = &x[(n_cols + 1)..];
        let (mut m, b) = state_space(&groups);
        for i in 0..n_cols {
            for j in 0..n_cols {
                m[i][j] -= b[i] * c_tilde[j];
            }
        }
        let mut next_poles = real_eigenvalues(&m)?;
        // Keep poles finite and prevent runaway reflection during relocation.
        for p in &mut next_poles {
            if !p.re.is_finite() || !p.im.is_finite() {
                return None;
            }
            // Standard Gustavsen stabilization for passive/LHP open-loop poles
            // when tiny numerical overshoot pushes a pole marginally positive.
            if p.re > 0.0 && p.re < 1e-4 * p.abs().max(1.0) {
                p.re = -p.re;
            }
        }
        poles = next_poles;
        groups = group_poles(poles);
    }

    // Final residue fit: H(s) = d + sum_k r_k * phi_k(s)
    let n_cols = basis_dim(&groups);
    let cols = n_cols + 1;
    let rows = 2 * norm.len();
    let mut mat = vec![vec![0.0; cols]; rows];
    let mut rhs = vec![0.0; rows];
    for (i, &(u, h)) in norm.iter().enumerate() {
        let w = weights[i];
        let phi = eval_basis(&groups, u);
        let r_re = 2 * i;
        let r_im = 2 * i + 1;
        for k in 0..n_cols {
            mat[r_re][k] = w * phi[k].re;
            mat[r_im][k] = w * phi[k].im;
        }
        mat[r_re][n_cols] = w;
        mat[r_im][n_cols] = 0.0;
        rhs[r_re] = w * h.re;
        rhs[r_im] = w * h.im;
    }
    let coeffs = solve_least_squares(&mat, &rhs)?;
    let r_vec = &coeffs[..n_cols];
    let d_val = coeffs[n_cols];

    // Relative RMS fit error across all points.
    let mut err_sq = 0.0;
    for (i, &(u, h)) in norm.iter().enumerate() {
        let phi = eval_basis(&groups, u);
        let mut h_hat = C64::new(d_val, 0.0);
        for k in 0..n_cols {
            h_hat = h_hat.add(phi[k].scale(r_vec[k]));
        }
        let rel = h_hat.sub(h).abs() * weights[i];
        err_sq += rel * rel;
    }
    let fit_error = (err_sq / norm.len() as f64).sqrt();

    // Expand pole/residue list into complex (p_k, res_k) pairs.
    let mut cp_res: Vec<(C64, C64)> = Vec::with_capacity(n_cols);
    let mut idx = 0;
    for &g in &groups {
        match g {
            PoleGroup::Real(a) => {
                cp_res.push((C64::new(a, 0.0), C64::new(r_vec[idx], 0.0)));
                idx += 1;
            }
            PoleGroup::Conj { re, im } => {
                let r1 = r_vec[idx];
                let r2 = r_vec[idx + 1];
                cp_res.push((C64::new(re, im), C64::new(r1, r2)));
                cp_res.push((C64::new(re, -im), C64::new(r1, -r2)));
                idx += 2;
            }
        }
    }

    // Closed-loop poles: roots of 1 + H(s) = (1 + d) + sum_k r_k / (s - p_k) = 0.
    let cl_raw = if (1.0 + d_val).abs() > 1e-6 {
        let (mut m, b) = state_space(&groups);
        let inv = 1.0 / (1.0 + d_val);
        for i in 0..n_cols {
            for j in 0..n_cols {
                m[i][j] -= inv * b[i] * r_vec[j];
            }
        }
        real_eigenvalues(&m).unwrap_or_default()
    } else {
        roots_from_residues(&cp_res, 1.0 + d_val)
    };

    // Open-loop zeros: roots of H(s) = d + sum_k r_k / (s - p_k) = 0.
    let z_raw = roots_from_residues(&cp_res, d_val);

    // Filter out out-of-band spurious roots and near pole-zero cancellations.
    let max_u = 25.0 * u_max;
    let min_u = 1e-3 * u_min;
    let mut ol_poles: Vec<C64> = cp_res
        .iter()
        .map(|&(p, _)| p)
        .filter(|p| p.abs() <= max_u && p.abs() >= min_u)
        .collect();
    let mut ol_zeros: Vec<C64> = z_raw
        .into_iter()
        .filter(|z| z.abs() <= max_u && z.abs() >= min_u)
        .collect();

    // Cancel phantom pole-zero pairs that sit within 2% of each other.
    let mut pi = 0;
    while pi < ol_poles.len() {
        let p = ol_poles[pi];
        if let Some(zi) = ol_zeros.iter().position(|&z| {
            let scale = p.abs().max(z.abs()).max(1e-12);
            p.sub(z).abs() / scale < 0.02
        }) {
            ol_poles.remove(pi);
            ol_zeros.remove(zi);
        } else {
            pi += 1;
        }
    }

    let cl_poles: Vec<C64> = cl_raw
        .into_iter()
        .filter(|p| p.abs() <= max_u * 4.0 && p.abs() >= min_u)
        .collect();

    let to_hz = |list: Vec<C64>| -> Vec<ComplexHz> {
        let mut v: Vec<ComplexHz> = list
            .into_iter()
            .map(|c| {
                let im = if c.im.abs() < 1e-6 * c.abs() {
                    0.0
                } else {
                    c.im
                };
                ComplexHz::new(c.re * f_scale, im * f_scale)
            })
            .collect();
        v.sort_by(|a, b| {
            a.natural_hz()
                .total_cmp(&b.natural_hz())
                .then_with(|| a.im.total_cmp(&b.im))
        });
        v
    };

    Some(PoleZero {
        poles: to_hz(ol_poles),
        zeros: to_hz(ol_zeros),
        closed_loop_poles: to_hz(cl_poles),
        fit_error,
    })
}

/// Computes finite roots of `d_const + sum_k r_k / (s - p_k) = 0` by forming
/// the exact real numerator polynomial `P(s)` and finding its companion-matrix
/// eigenvalues. Drops leading terms smaller than `1e-4 * max_coeff` (zeros at
/// infinity for strictly proper transfer functions).
fn roots_from_residues(cp_res: &[(C64, C64)], d_const: f64) -> Vec<C64> {
    let n = cp_res.len();
    if n == 0 {
        return Vec::new();
    }
    // poly_mul computes product of (s - p_j) in ascending power order c[0] + c[1] s + ...
    let poly_prod = |skip: Option<usize>| -> Vec<C64> {
        let mut poly = vec![C64::ONE];
        for (j, &(p, _)) in cp_res.iter().enumerate() {
            if Some(j) == skip {
                continue;
            }
            let mut next = vec![C64::ZERO; poly.len() + 1];
            for (k, &c) in poly.iter().enumerate() {
                next[k] = next[k].sub(c.mul(p));
                next[k + 1] = next[k + 1].add(c);
            }
            poly = next;
        }
        poly
    };

    let full = poly_prod(None);
    let mut num = vec![C64::ZERO; n + 1];
    for (k, &c) in full.iter().enumerate() {
        num[k] = c.scale(d_const);
    }
    for (i, &(_, res)) in cp_res.iter().enumerate() {
        let term = poly_prod(Some(i));
        for (k, &c) in term.iter().enumerate() {
            num[k] = num[k].add(c.mul(res));
        }
    }

    // Real polynomial coefficients (imaginary parts cancel by conjugate symmetry).
    let mut coeffs: Vec<f64> = num.into_iter().map(|c| c.re).collect();
    let max_c = coeffs.iter().map(|c| c.abs()).fold(0.0_f64, f64::max);
    if max_c <= 1e-18 {
        return Vec::new();
    }
    // Trim near-zero leading coefficients (zeros at infinity).
    while coeffs.len() > 1 && coeffs.last().unwrap().abs() < 1e-4 * max_c {
        coeffs.pop();
    }
    let deg = coeffs.len() - 1;
    if deg == 0 {
        return Vec::new();
    }
    if deg == 1 {
        return vec![C64::new(-coeffs[0] / coeffs[1], 0.0)];
    }

    // Monic companion matrix of size `deg x deg`.
    let lead = coeffs[deg];
    let mut comp = vec![vec![0.0; deg]; deg];
    for i in 1..deg {
        comp[i][i - 1] = 1.0;
    }
    for i in 0..deg {
        comp[i][deg - 1] = -coeffs[i] / lead;
    }
    real_eigenvalues(&comp).unwrap_or_default()
}

/// Applies a Householder reflector `(I - beta * v * v^T)` from the left to
/// `rows[..]` across columns `col_range`.
fn apply_left_reflector(
    rows: &mut [Vec<f64>],
    col_range: std::ops::Range<usize>,
    v: &[f64],
    beta: f64,
) {
    for j in col_range {
        let dot: f64 = rows.iter().zip(v).map(|(row, &vi)| vi * row[j]).sum();
        let scale = beta * dot;
        for (row, &vi) in rows.iter_mut().zip(v) {
            row[j] -= scale * vi;
        }
    }
}

/// Solves `min ||A x - b||_2` using column-normalized Householder QR.
fn solve_least_squares(a_in: &[Vec<f64>], b_in: &[f64]) -> Option<Vec<f64>> {
    let m = a_in.len();
    let n = a_in.first()?.len();
    if m < n || b_in.len() != m {
        return None;
    }

    // Column L2 scaling dramatically improves conditioning across wide sweeps.
    let mut col_scale = vec![1.0; n];
    let mut a = a_in.to_vec();
    for (j, scale) in col_scale.iter_mut().enumerate() {
        let norm: f64 = a.iter().map(|row| row[j] * row[j]).sum::<f64>().sqrt();
        if norm > 1e-30 {
            *scale = norm;
            for row in &mut a {
                row[j] /= norm;
            }
        }
    }
    let mut b = b_in.to_vec();

    for k in 0..n {
        let norm = a
            .iter()
            .skip(k)
            .map(|row| row[k] * row[k])
            .sum::<f64>()
            .sqrt();
        if norm <= 1e-30 {
            continue;
        }
        let sign = if a[k][k] >= 0.0 { 1.0 } else { -1.0 };
        let u0 = a[k][k] + sign * norm;
        let mut v = vec![0.0; m - k];
        v[0] = 1.0;
        for (vi, row) in v[1..].iter_mut().zip(&a[(k + 1)..]) {
            *vi = row[k] / u0;
        }
        let beta = 2.0 / v.iter().map(|x| x * x).sum::<f64>();

        apply_left_reflector(&mut a[k..], k..n, &v, beta);
        let dot_b: f64 = v.iter().zip(&b[k..]).map(|(&vi, &bi)| vi * bi).sum();
        let sb = beta * dot_b;
        for (bi, &vi) in b[k..].iter_mut().zip(&v) {
            *bi -= sb * vi;
        }
    }

    // Back-substitution with Tikhonov guard on tiny pivots.
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let sum = b[i]
            - a[i][(i + 1)..]
                .iter()
                .zip(&x[(i + 1)..])
                .map(|(&aij, &xj)| aij * xj)
                .sum::<f64>();
        let diag = a[i][i];
        x[i] = if diag.abs() < 1e-14 { 0.0 } else { sum / diag };
    }
    for (xj, &scale) in x.iter_mut().zip(&col_scale) {
        *xj /= scale;
        if !xj.is_finite() {
            return None;
        }
    }
    Some(x)
}

/// Computes all real and complex conjugate eigenvalues of a small real `n x n`
/// matrix via Hessenberg reduction + Francis implicit double-shift QR.
fn real_eigenvalues(mat: &[Vec<f64>]) -> Option<Vec<C64>> {
    let n = mat.len();
    if n == 0 {
        return Some(Vec::new());
    }
    if n == 1 {
        return Some(vec![C64::new(mat[0][0], 0.0)]);
    }

    // Copy and balance (Parlett-Reinsch diagonal similarity scaling).
    let mut h = mat.to_vec();
    for _ in 0..8 {
        let mut converged = true;
        for i in 0..n {
            let mut r = 0.0;
            let mut c = 0.0;
            for (j, row) in h.iter().enumerate() {
                if i != j {
                    c += row[i].abs();
                    r += h[i][j].abs();
                }
            }
            if c == 0.0 || r == 0.0 {
                continue;
            }
            let mut g = r / 2.0;
            let mut f = 1.0;
            let s = c + r;
            while c < g {
                f *= 2.0;
                c *= 4.0;
            }
            g = r * 2.0;
            while c > g {
                f /= 2.0;
                c /= 4.0;
            }
            if (c + r) / f < 0.95 * s {
                converged = false;
                let inv_f = 1.0 / f;
                for cell in &mut h[i] {
                    *cell *= inv_f;
                }
                for row in &mut h {
                    row[i] *= f;
                }
            }
        }
        if converged {
            break;
        }
    }

    // Householder reduction to upper Hessenberg form.
    for k in 0..n.saturating_sub(2) {
        let norm = h
            .iter()
            .skip(k + 1)
            .map(|row| row[k] * row[k])
            .sum::<f64>()
            .sqrt();
        if norm <= 1e-30 {
            continue;
        }
        let sign = if h[k + 1][k] >= 0.0 { 1.0 } else { -1.0 };
        let u0 = h[k + 1][k] + sign * norm;
        let len = n - k - 1;
        let mut v = vec![0.0; len];
        v[0] = 1.0;
        for (vi, row) in v[1..].iter_mut().zip(&h[(k + 2)..]) {
            *vi = row[k] / u0;
        }
        let beta = 2.0 / v.iter().map(|x| x * x).sum::<f64>();

        apply_left_reflector(&mut h[(k + 1)..], k..n, &v, beta);
        // Right multiply: H[.., k+1..] -= beta * (H[.., k+1..] * v) * v^T
        for row in &mut h {
            let dot: f64 = row[(k + 1)..]
                .iter()
                .zip(&v)
                .map(|(&rij, &vi)| rij * vi)
                .sum();
            let s = beta * dot;
            for (cell, &vi) in row[(k + 1)..].iter_mut().zip(&v) {
                *cell -= s * vi;
            }
        }
        for row in h.iter_mut().skip(k + 2) {
            row[k] = 0.0;
        }
    }

    // Francis implicit double-shift QR iterations.
    let mut eigs = Vec::with_capacity(n);
    let mut m = n;
    let eps = 1e-13;
    let mut iter_count = 0;

    while m > 0 {
        if m == 1 {
            eigs.push(C64::new(h[0][0], 0.0));
            break;
        }
        // Check deflation at bottom subdiagonal.
        let mut l = m - 1;
        while l > 0 {
            let scale = h[l - 1][l - 1].abs() + h[l][l].abs();
            let thresh = eps * if scale > 0.0 { scale } else { 1.0 };
            if h[l][l - 1].abs() <= thresh {
                h[l][l - 1] = 0.0;
                break;
            }
            l -= 1;
        }
        if l == m - 1 {
            // 1x1 block deflated.
            eigs.push(C64::new(h[m - 1][m - 1], 0.0));
            m -= 1;
            iter_count = 0;
            continue;
        }
        if l == m - 2 {
            // 2x2 block deflated.
            let (e1, e2) = eig_2x2(
                h[m - 2][m - 2],
                h[m - 2][m - 1],
                h[m - 1][m - 2],
                h[m - 1][m - 1],
            );
            eigs.push(e1);
            eigs.push(e2);
            m -= 2;
            iter_count = 0;
            continue;
        }

        iter_count += 1;
        if iter_count > 120 {
            return None;
        }

        // Exceptional shift every 10 iterations to break symmetry cycles.
        let (s, t) = if iter_count % 10 == 0 {
            let ex = h[m - 1][m - 2].abs() + h[m - 2][m - 3].abs();
            let shift = 0.75 * ex;
            (2.0 * shift, shift * shift + 0.25 * ex * ex)
        } else {
            let a = h[m - 2][m - 2];
            let b = h[m - 2][m - 1];
            let c = h[m - 1][m - 2];
            let d = h[m - 1][m - 1];
            (a + d, a * d - b * c)
        };

        // First column of (H - sI)H + tI in active block [l..m].
        let h00 = h[l][l];
        let h10 = h[l + 1][l];
        let h01 = h[l][l + 1];
        let h11 = h[l + 1][l + 1];
        let h21 = h[l + 2][l + 1];
        let mut x = h00 * h00 + h01 * h10 - s * h00 + t;
        let mut y = h10 * (h00 + h11 - s);
        let mut z = h10 * h21;

        for k in l..(m - 1) {
            let r_len = (m - k).min(3);
            let mut v = [x, y, if r_len == 3 { z } else { 0.0 }];
            let norm = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
            if norm > 1e-30 {
                if v[0] >= 0.0 {
                    v[0] += norm;
                } else {
                    v[0] -= norm;
                }
                let beta = 2.0 / (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);

                // Apply reflector on the left to rows k..k+r_len, cols max(l, k-1)..m.
                let col_start = if k > l { k - 1 } else { l };
                apply_left_reflector(
                    &mut h[k..(k + r_len)],
                    col_start..m,
                    &v[..r_len],
                    beta,
                );
                // Apply reflector on the right to rows l..min(k+4, m), cols k..k+r_len.
                let row_end = (k + 4).min(m);
                for row in h.iter_mut().take(row_end).skip(l) {
                    let dot: f64 = row[k..(k + r_len)]
                        .iter()
                        .zip(&v[..r_len])
                        .map(|(&rij, &vi)| rij * vi)
                        .sum();
                    let sc = beta * dot;
                    for (cell, &vi) in
                        row[k..(k + r_len)].iter_mut().zip(&v[..r_len])
                    {
                        *cell -= sc * vi;
                    }
                }
            }
            if k + 2 < m {
                x = h[k + 1][k];
                y = h[k + 2][k];
                z = if k + 3 < m { h[k + 3][k] } else { 0.0 };
            }
        }
    }
    Some(eigs)
}

fn eig_2x2(a: f64, b: f64, c: f64, d: f64) -> (C64, C64) {
    let tr = 0.5 * (a + d);
    let diff = 0.5 * (a - d);
    let disc = diff * diff + b * c;
    if disc >= 0.0 {
        let root = disc.sqrt();
        (C64::new(tr + root, 0.0), C64::new(tr - root, 0.0))
    } else {
        let im = (-disc).sqrt();
        (C64::new(tr, im), C64::new(tr, -im))
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use super::*;

    fn eval_rational(
        freqs: &[f64],
        gain: f64,
        zeros: &[ComplexHz],
        poles: &[ComplexHz],
    ) -> (Vec<f64>, Vec<f64>) {
        let mut re = Vec::with_capacity(freqs.len());
        let mut im = Vec::with_capacity(freqs.len());
        for &f in freqs {
            let s = C64::new(0.0, f);
            let mut num = C64::new(gain, 0.0);
            for z in zeros {
                num = num.mul(s.sub(C64::new(z.re, z.im)));
            }
            let mut den = C64::ONE;
            for p in poles {
                den = den.mul(s.sub(C64::new(p.re, p.im)));
            }
            let h = num.div(den);
            re.push(h.re);
            im.push(h.im);
        }
        (re, im)
    }

    fn logspace(f0: f64, f1: f64, n: usize) -> Vec<f64> {
        (0..n)
            .map(|i| f0 * (f1 / f0).powf(i as f64 / (n - 1) as f64))
            .collect()
    }

    #[test]
    fn extracts_first_order_rc_lowpass_pole() {
        let freqs = logspace(1.0, 1e5, 100);
        let fc = 1000.0;
        let (re, im) =
            eval_rational(&freqs, fc, &[], &[ComplexHz::new(-fc, 0.0)]);
        let pz = pole_zero(&freqs, &re, &im, None).expect("fit succeeds");
        assert!(pz.fit_error < 1e-4, "fit_error={}", pz.fit_error);
        assert_eq!(pz.poles.len(), 1);
        assert!(pz.zeros.is_empty(), "zeros={:?}", pz.zeros);
        assert!((pz.poles[0].re + fc).abs() / fc < 1e-3, "{:?}", pz.poles);
        assert!(pz.poles[0].im.abs() < 1e-3);
    }

    #[test]
    fn extracts_underdamped_rlc_complex_conjugate_poles() {
        let freqs = logspace(100.0, 1e6, 160);
        let f0 = 10_000.0_f64;
        let zeta = 0.25_f64;
        let re_p = -zeta * f0;
        let im_p = f0 * (1.0 - zeta * zeta).sqrt();
        let (re, im) = eval_rational(
            &freqs,
            f0 * f0,
            &[],
            &[ComplexHz::new(re_p, im_p), ComplexHz::new(re_p, -im_p)],
        );
        let pz = pole_zero(&freqs, &re, &im, None).expect("fit succeeds");
        assert!(pz.fit_error < 1e-3, "fit_error={}", pz.fit_error);
        assert_eq!(pz.poles.len(), 2, "{:?}", pz.poles);
        for p in &pz.poles {
            assert!((p.natural_hz() - f0).abs() / f0 < 1e-2, "{p:?}");
            assert!((p.damping_ratio() - zeta).abs() < 1e-2, "{p:?}");
        }
    }

    #[test]
    fn extracts_type_ii_buck_open_and_closed_loop_poles_and_zeros() {
        // Exact TPS54160 Type-II loop transfer function:
        //   p0 = -4.78 Hz, p1 = -795.8 Hz, p2 = -197.0 kHz, z1 = -945.7 Hz
        let freqs = logspace(10.0, 1e6, 200);
        let beta = 5.1 / (27.0 + 5.1);
        let gm_ea = 97e-6;
        let r_ea = 10e6;
        let c_ea = 6e-12;
        let gm_ps = 6.0;
        let r_comp = 51e3;
        let c_comp = 3.3e-9;
        let c_p = 10e-12 + c_ea;
        let c_out = 20e-6;
        let r_load = 10.0;

        let mut re = Vec::with_capacity(freqs.len());
        let mut im = Vec::with_capacity(freqs.len());
        for &f in &freqs {
            let s = C64::new(0.0, 2.0 * PI * f);
            let num = C64::new(1.0, 0.0).add(s.scale(r_comp * c_comp));
            let den_ea = C64::ONE
                .add(s.scale(r_ea * (c_comp + c_p) + r_comp * c_comp))
                .add(s.mul(s).scale(r_ea * r_comp * c_comp * c_p));
            let den_ps = C64::ONE.add(s.scale(r_load * c_out));
            let k = beta * gm_ea * r_ea * gm_ps * r_load;
            let t = num.scale(k).div(den_ea.mul(den_ps));
            re.push(t.re);
            im.push(t.im);
        }

        let pz = pole_zero(&freqs, &re, &im, None).expect("fit succeeds");
        assert!(pz.fit_error < 1e-2, "fit_error={}", pz.fit_error);
        assert!(pz.is_closed_loop_stable());
        assert_eq!(pz.poles.len(), 3, "poles={:?}", pz.poles);
        assert_eq!(pz.zeros.len(), 1, "zeros={:?}", pz.zeros);
        assert_eq!(
            pz.closed_loop_poles.len(),
            3,
            "cl={:?}",
            pz.closed_loop_poles
        );

        // Verify open-loop poles (-4.8 Hz, -796 Hz, -197 kHz) and zero (-946 Hz).
        assert!((pz.poles[0].re + 4.78).abs() < 0.5, "{:?}", pz.poles);
        assert!(
            (pz.poles[1].re + 795.8).abs() / 795.8 < 0.05,
            "{:?}",
            pz.poles
        );
        assert!(
            (pz.poles[2].re + 197_000.0).abs() / 197_000.0 < 0.05,
            "{:?}",
            pz.poles
        );
        assert!(
            (pz.zeros[0].re + 945.7).abs() / 945.7 < 0.05,
            "{:?}",
            pz.zeros
        );

        // Verify closed-loop poles (-950 Hz, -49.5 kHz, -147 kHz).
        assert!(
            (pz.closed_loop_poles[0].re + 950.0).abs() / 950.0 < 0.05,
            "{:?}",
            pz.closed_loop_poles
        );
        assert!(
            (pz.closed_loop_poles[1].re + 49_500.0).abs() / 49_500.0 < 0.05,
            "{:?}",
            pz.closed_loop_poles
        );
        assert!(
            (pz.closed_loop_poles[2].re + 147_000.0).abs() / 147_000.0 < 0.05,
            "{:?}",
            pz.closed_loop_poles
        );
    }

    #[test]
    fn detects_unstable_rhp_closed_loop_poles() {
        // Classic unstable 3-pole loop: T(s) = 20 / (1 + s/1k)^3 (gain margin < 0 dB!)
        let freqs = logspace(10.0, 1e5, 160);
        let p = ComplexHz::new(-1000.0, 0.0);
        let (re, im) =
            eval_rational(&freqs, 20.0 * 1000.0_f64.powi(3), &[], &[p, p, p]);
        let pz = pole_zero(&freqs, &re, &im, Some(3)).expect("fit succeeds");
        assert!(
            !pz.is_closed_loop_stable(),
            "expected RHP closed-loop pole, got {:?}",
            pz.closed_loop_poles
        );
        assert!(pz.closed_loop_poles.iter().any(|pole| pole.re > 0.0));
    }
}
