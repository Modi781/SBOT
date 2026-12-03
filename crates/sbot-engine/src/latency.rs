//! Fixed-bucket latency histograms for engine runs, tool calls and model calls.
//!
//! Buckets are upper bounds in milliseconds. A sample is counted in the first
//! bucket whose bound is `>=` the sample; samples above the largest finite
//! bound contribute only to `count` and `sum_ms`. The Prometheus renderer adds
//! the `+Inf` bucket from `count`, so snapshots never store an infinite bound
//! themselves.

use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

/// Fixed finite upper bounds (milliseconds) for engine latency histograms.
pub const LATENCY_BUCKETS_MS: [u64; 10] = [
    50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000, 30_000, 60_000,
];

/// One finite histogram bucket.
///
/// `count` is non-cumulative: it counts samples in `(previous_le, le]`. The
/// server makes buckets cumulative at render time.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatencyBucket {
    pub le_ms: u64,
    pub count: u64,
}

/// Serializable point-in-time histogram snapshot.
///
/// `buckets` lists only finite bounds and `count` includes every recorded
/// sample, including samples above the largest bucket. A Prometheus renderer
/// therefore emits `+Inf = count` without double counting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LatencySnapshot {
    pub buckets: Vec<LatencyBucket>,
    pub sum_ms: u64,
    pub count: u64,
}

/// Lock-free recorder with one counter per fixed bucket plus sum and count.
#[derive(Debug)]
pub struct LatencyRecorder {
    buckets: [AtomicU64; LATENCY_BUCKETS_MS.len()],
    sum_ms: AtomicU64,
    count: AtomicU64,
}

impl Default for LatencyRecorder {
    fn default() -> Self {
        Self {
            buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            sum_ms: AtomicU64::new(0),
            count: AtomicU64::new(0),
        }
    }
}

impl LatencyRecorder {
    /// Record one sample in milliseconds.
    ///
    /// `count` is incremented before the bucket so a concurrent [`snapshot`]
    /// can never observe more bucket samples than the total count; the
    /// rendered `+Inf` bucket therefore always covers the finite buckets.
    ///
    /// [`snapshot`]: LatencyRecorder::snapshot
    pub fn record(&self, ms: u64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        if let Some(index) = LATENCY_BUCKETS_MS.iter().position(|&le| ms <= le) {
            self.buckets[index].fetch_add(1, Ordering::Relaxed);
        }
        self.sum_ms.fetch_add(ms, Ordering::Relaxed);
    }

    /// Current histogram state. Buckets are non-cumulative.
    pub fn snapshot(&self) -> LatencySnapshot {
        LatencySnapshot {
            buckets: LATENCY_BUCKETS_MS
                .iter()
                .zip(self.buckets.iter())
                .map(|(&le_ms, count)| LatencyBucket {
                    le_ms,
                    count: count.load(Ordering::Relaxed),
                })
                .collect(),
            sum_ms: self.sum_ms.load(Ordering::Relaxed),
            count: self.count.load(Ordering::Relaxed),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buckets_are_upper_bounds_and_overflow_only_counts() {
        let recorder = LatencyRecorder::default();
        for sample in [49, 50, 51, 60_000, 60_001] {
            recorder.record(sample);
        }
        let snapshot = recorder.snapshot();
        let counts: Vec<u64> = snapshot.buckets.iter().map(|bucket| bucket.count).collect();
        assert_eq!(
            counts,
            vec![2, 1, 0, 0, 0, 0, 0, 0, 0, 1],
            "49 and 50 share the <=50 bucket, 51 lands in <=100"
        );
        assert_eq!(snapshot.buckets[0].le_ms, 50);
        assert_eq!(snapshot.buckets[9].le_ms, 60_000);
        assert_eq!(snapshot.count, 5);
        assert_eq!(snapshot.sum_ms, 49 + 50 + 51 + 60_000 + 60_001);
    }

    #[test]
    fn default_snapshot_has_finite_buckets_and_zero_counts() {
        let snapshot = LatencyRecorder::default().snapshot();
        assert_eq!(snapshot.buckets.len(), LATENCY_BUCKETS_MS.len());
        assert_eq!(snapshot.count, 0);
        assert_eq!(snapshot.sum_ms, 0);
        assert!(snapshot.buckets.iter().all(|bucket| bucket.count == 0));
    }
}
