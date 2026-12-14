//! A sample summary of per-case scores: mean, sample stdev, standard error, n. The one-vector
//! statistic every significance test in [`super`] is built from.

/// z for a ~95% two-sided normal confidence interval.
pub const Z_95: f64 = 1.959_963_984_540_054;

/// The float slack that keeps pure float noise from tripping a comparison.
pub const EPS: f64 = 1e-9;

/// Sample summary of a set of per-case scores.
#[derive(Debug, Clone, Copy)]
pub struct Summary {
    pub n: usize,
    pub mean: f64,
    /// Sample standard deviation (Bessel's correction); 0 when `n < 2`.
    pub stdev: f64,
    /// Standard error of the mean = stdev / √n; 0 when `n < 2`.
    pub stderr: f64,
}

impl Summary {
    /// Summarize a slice of scores. Empty → all-zero; `n == 1` → mean only (no spread).
    pub fn of(xs: &[f64]) -> Summary {
        let n = xs.len();
        if n == 0 {
            return Summary {
                n: 0,
                mean: 0.0,
                stdev: 0.0,
                stderr: 0.0,
            };
        }
        let mean = xs.iter().sum::<f64>() / n as f64;
        if n < 2 {
            return Summary {
                n,
                mean,
                stdev: 0.0,
                stderr: 0.0,
            };
        }
        let var = xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n as f64 - 1.0);
        let stdev = var.sqrt();
        Summary {
            n,
            mean,
            stdev,
            stderr: stdev / (n as f64).sqrt(),
        }
    }

    /// Lower/upper bound of the ~95% CI on the mean (mean ± 1.96·stderr).
    pub fn ci95(&self) -> (f64, f64) {
        let h = Z_95 * self.stderr;
        (self.mean - h, self.mean + h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6
    }

    #[test]
    fn summary_edge_cases() {
        let s0 = Summary::of(&[]);
        assert_eq!(s0.n, 0);
        assert!(approx(s0.mean, 0.0) && approx(s0.stderr, 0.0));
        let s1 = Summary::of(&[0.7]);
        assert_eq!(s1.n, 1);
        assert!(approx(s1.mean, 0.7) && approx(s1.stderr, 0.0) && approx(s1.stdev, 0.0));
        // n=2 known vector: mean 0.5, sample stdev sqrt(0.5·... )
        let s2 = Summary::of(&[0.0, 1.0]);
        assert_eq!(s2.n, 2);
        assert!(approx(s2.mean, 0.5));
        assert!(approx(s2.stdev, (0.5f64).sqrt())); // var = (0.25+0.25)/1 = 0.5
        assert!(approx(s2.stderr, (0.5f64).sqrt() / 2.0_f64.sqrt()));
    }

    #[test]
    fn summary_known_vector() {
        // 2,4,4,4,5,5,7,9 → mean 5, sample stdev 2.138... (classic example, n-1 denominator).
        let s = Summary::of(&[2., 4., 4., 4., 5., 5., 7., 9.]);
        assert!(approx(s.mean, 5.0));
        assert!(approx(s.stdev, (32.0f64 / 7.0).sqrt()));
    }
}
