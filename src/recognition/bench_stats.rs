//! Latency statistics and the `NFR-008` budget check for the `FR-29`
//! `Kiosk` latency benchmark (`benches/kiosk_latency.rs`).
//!
//! The benchmark needs downloaded ONNX weights and PostgreSQL, so CI cannot
//! run it. This module holds its pure math so the unit tests below exercise
//! it offline:
//!
//! - [`percentile`] uses the nearest-rank method: the `p`th percentile of
//!   `n` sorted samples is the sample at rank `ceil(p / 100 * n)`. It always
//!   returns a measured sample, never an interpolated value.
//! - [`LatencySummary`] reports count, min, mean, p50, p95, p99, and max.
//! - [`LatencyBudget::NFR_008`] checks p95 at or under 500 ms over at least
//!   100 post-lock transactions, with zero dropped and zero failed
//!   transactions.

use std::fmt;
use std::time::Duration;

/// Post-lock p95 latency budget across 4 concurrent `Kiosks` (`NFR-008`).
pub const NFR_008_P95_BUDGET: Duration = Duration::from_millis(500);

/// Fewest timed post-lock transactions a run needs to count (`FR-29`).
pub const NFR_008_MIN_TRANSACTIONS: usize = 100;

/// The nearest-rank `pct` percentile of `sorted`, which must be sorted
/// ascending. `None` when `sorted` is empty or `pct` is not in `(0, 100]`.
pub fn percentile(sorted: &[Duration], pct: f64) -> Option<Duration> {
    if sorted.is_empty() || !(pct > 0.0 && pct <= 100.0) {
        return None;
    }
    let n = sorted.len();
    // Rounds the product first so 95.0 / 100.0 * 100.0 stays rank 95 despite
    // floating-point error, then takes the ceiling.
    let exact = (pct / 100.0 * n as f64 * 1e9).round() / 1e9;
    let rank = (exact.ceil() as usize).clamp(1, n);
    Some(sorted[rank - 1])
}

/// Summary of one set of latency samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LatencySummary {
    pub count: usize,
    pub min: Duration,
    pub mean: Duration,
    pub p50: Duration,
    pub p95: Duration,
    pub p99: Duration,
    pub max: Duration,
}

impl LatencySummary {
    /// Summarizes `samples` in any order. `None` when there are none.
    pub fn from_samples(samples: &[Duration]) -> Option<Self> {
        let mut sorted = samples.to_vec();
        sorted.sort_unstable();
        let count = sorted.len();
        let total: Duration = sorted.iter().sum();
        Some(Self {
            count,
            min: *sorted.first()?,
            mean: total / u32::try_from(count).ok()?,
            p50: percentile(&sorted, 50.0)?,
            p95: percentile(&sorted, 95.0)?,
            p99: percentile(&sorted, 99.0)?,
            max: *sorted.last()?,
        })
    }
}

/// Milliseconds with three decimals, for benchmark reports.
pub fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

impl fmt::Display for LatencySummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "n={} min={:.3} ms mean={:.3} ms p50={:.3} ms p95={:.3} ms p99={:.3} ms max={:.3} ms",
            self.count,
            millis(self.min),
            millis(self.mean),
            millis(self.p50),
            millis(self.p95),
            millis(self.p99),
            millis(self.max),
        )
    }
}

/// A latency budget a benchmark run must meet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LatencyBudget {
    /// Highest allowed p95.
    pub p95_limit: Duration,
    /// Fewest timed transactions that make the run count.
    pub min_transactions: usize,
}

/// One way a run missed its [`LatencyBudget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetViolation {
    /// Too few timed transactions completed.
    TooFewTransactions { measured: usize, required: usize },
    /// p95 is over the limit.
    P95OverBudget { p95: Duration, limit: Duration },
    /// Transactions never produced a result or never committed.
    Dropped(usize),
    /// Transactions finished without a genuine `CheckedIn` record.
    Failed(usize),
}

impl fmt::Display for BudgetViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooFewTransactions { measured, required } => write!(
                f,
                "only {measured} timed transactions, at least {required} required"
            ),
            Self::P95OverBudget { p95, limit } => write!(
                f,
                "p95 {:.3} ms is over the {:.3} ms budget",
                millis(*p95),
                millis(*limit)
            ),
            Self::Dropped(count) => write!(f, "{count} dropped transactions, 0 allowed"),
            Self::Failed(count) => write!(f, "{count} failed transactions, 0 allowed"),
        }
    }
}

impl LatencyBudget {
    /// p95 at or under 500 ms over at least 100 transactions (`NFR-008`).
    pub const NFR_008: Self = Self {
        p95_limit: NFR_008_P95_BUDGET,
        min_transactions: NFR_008_MIN_TRANSACTIONS,
    };

    /// Every way `summary`, `dropped`, and `failed` miss this budget. Empty
    /// means the run passes. A p95 exactly at the limit passes.
    pub fn check(
        &self,
        summary: &LatencySummary,
        dropped: usize,
        failed: usize,
    ) -> Vec<BudgetViolation> {
        let mut violations = Vec::new();
        if summary.count < self.min_transactions {
            violations.push(BudgetViolation::TooFewTransactions {
                measured: summary.count,
                required: self.min_transactions,
            });
        }
        if summary.p95 > self.p95_limit {
            violations.push(BudgetViolation::P95OverBudget {
                p95: summary.p95,
                limit: self.p95_limit,
            });
        }
        if dropped > 0 {
            violations.push(BudgetViolation::Dropped(dropped));
        }
        if failed > 0 {
            violations.push(BudgetViolation::Failed(failed));
        }
        violations
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(values: impl IntoIterator<Item = u64>) -> Vec<Duration> {
        values.into_iter().map(Duration::from_millis).collect()
    }

    fn summary_with(count: usize, p95_ms: u64) -> LatencySummary {
        let p95 = Duration::from_millis(p95_ms);
        LatencySummary {
            count,
            min: p95,
            mean: p95,
            p50: p95,
            p95,
            p99: p95,
            max: p95,
        }
    }

    #[test]
    fn nfr_008_percentile_uses_nearest_rank_on_1_to_100() {
        let sorted = ms(1..=100);
        assert_eq!(percentile(&sorted, 50.0), Some(Duration::from_millis(50)));
        assert_eq!(percentile(&sorted, 95.0), Some(Duration::from_millis(95)));
        assert_eq!(percentile(&sorted, 99.0), Some(Duration::from_millis(99)));
        assert_eq!(percentile(&sorted, 100.0), Some(Duration::from_millis(100)));
        assert_eq!(percentile(&sorted, 0.5), Some(Duration::from_millis(1)));
    }

    #[test]
    fn nfr_008_percentile_rounds_rank_up_between_samples() {
        // 120 samples: p95 is rank ceil(114.0) = 114, p99 is ceil(118.8) = 119.
        let sorted = ms(1..=120);
        assert_eq!(percentile(&sorted, 95.0), Some(Duration::from_millis(114)));
        assert_eq!(percentile(&sorted, 99.0), Some(Duration::from_millis(119)));
        assert_eq!(percentile(&sorted, 50.0), Some(Duration::from_millis(60)));
        // 7 samples: p50 is rank ceil(3.5) = 4.
        assert_eq!(percentile(&ms(1..=7), 50.0), Some(Duration::from_millis(4)));
    }

    #[test]
    fn nfr_008_percentile_rejects_empty_input_and_bad_ranks() {
        assert_eq!(percentile(&[], 95.0), None);
        let sorted = ms([10]);
        assert_eq!(percentile(&sorted, 0.0), None);
        assert_eq!(percentile(&sorted, -1.0), None);
        assert_eq!(percentile(&sorted, 100.1), None);
        assert_eq!(percentile(&sorted, f64::NAN), None);
        assert_eq!(percentile(&sorted, 1.0), Some(Duration::from_millis(10)));
    }

    #[test]
    fn nfr_008_summary_sorts_samples_and_reports_every_statistic() {
        let mut samples = ms(1..=100);
        samples.reverse();
        let summary = LatencySummary::from_samples(&samples).unwrap();
        assert_eq!(summary.count, 100);
        assert_eq!(summary.min, Duration::from_millis(1));
        assert_eq!(summary.max, Duration::from_millis(100));
        assert_eq!(summary.mean, Duration::from_micros(50_500));
        assert_eq!(summary.p50, Duration::from_millis(50));
        assert_eq!(summary.p95, Duration::from_millis(95));
        assert_eq!(summary.p99, Duration::from_millis(99));
        assert_eq!(LatencySummary::from_samples(&[]), None);
        assert!(summary.to_string().contains("p95=95.000 ms"));
    }

    #[test]
    fn nfr_008_budget_passes_at_exactly_500_ms_with_no_losses() {
        let budget = LatencyBudget::NFR_008;
        assert_eq!(budget.p95_limit, Duration::from_millis(500));
        assert_eq!(budget.min_transactions, 100);
        assert!(budget.check(&summary_with(100, 500), 0, 0).is_empty());
        assert!(budget.check(&summary_with(120, 120), 0, 0).is_empty());
    }

    #[test]
    fn nfr_008_budget_flags_slow_p95_and_too_few_transactions() {
        let budget = LatencyBudget::NFR_008;
        let slow = budget.check(&summary_with(100, 501), 0, 0);
        assert_eq!(
            slow,
            vec![BudgetViolation::P95OverBudget {
                p95: Duration::from_millis(501),
                limit: Duration::from_millis(500),
            }]
        );
        assert_eq!(
            slow[0].to_string(),
            "p95 501.000 ms is over the 500.000 ms budget"
        );

        let short = budget.check(&summary_with(99, 100), 0, 0);
        assert_eq!(
            short,
            vec![BudgetViolation::TooFewTransactions {
                measured: 99,
                required: 100,
            }]
        );
    }

    #[test]
    fn nfr_008_budget_allows_zero_dropped_and_zero_failed_only() {
        let budget = LatencyBudget::NFR_008;
        let violations = budget.check(&summary_with(100, 100), 1, 2);
        assert_eq!(
            violations,
            vec![BudgetViolation::Dropped(1), BudgetViolation::Failed(2)]
        );
        assert_eq!(
            violations[0].to_string(),
            "1 dropped transactions, 0 allowed"
        );
        assert_eq!(
            violations[1].to_string(),
            "2 failed transactions, 0 allowed"
        );
    }
}
