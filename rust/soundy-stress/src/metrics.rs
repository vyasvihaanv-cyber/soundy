//! Latency / throughput collection for the stress harness.

use std::collections::BTreeMap;

#[derive(Default, Clone)]
pub struct Bucket {
    pub count: u64,
    pub errors: u64,
    pub micros: Vec<u64>,
}

impl Bucket {
    fn merge(&mut self, other: Bucket) {
        self.count += other.count;
        self.errors += other.errors;
        self.micros.extend(other.micros);
    }
}

#[derive(Default)]
pub struct Metrics {
    pub buckets: BTreeMap<String, Bucket>,
    /// First few error messages per category, for the failure report.
    pub error_samples: Vec<String>,
    max_error_samples: usize,
}

pub struct Summary {
    pub count: u64,
    pub errors: u64,
    pub p50_us: u64,
    pub p95_us: u64,
    pub p99_us: u64,
    pub max_us: u64,
    pub avg_us: u64,
}

fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[rank.min(sorted.len() - 1)]
}

impl Metrics {
    pub fn new() -> Self {
        Self {
            max_error_samples: 40,
            ..Default::default()
        }
    }

    pub fn record(&mut self, category: &str, ok: bool, micros: u64, error: Option<String>) {
        let bucket = self.buckets.entry(category.to_string()).or_default();
        bucket.count += 1;
        bucket.micros.push(micros);
        if !ok {
            bucket.errors += 1;
        }
        if let Some(message) = error {
            if self.error_samples.len() < self.max_error_samples {
                self.error_samples.push(format!("[{category}] {message}"));
            }
        }
    }

    pub fn merge(&mut self, other: Metrics) {
        for (category, bucket) in other.buckets {
            self.buckets.entry(category).or_default().merge(bucket);
        }
        for sample in other.error_samples {
            if self.error_samples.len() < self.max_error_samples {
                self.error_samples.push(sample);
            }
        }
    }

    pub fn summary(&self, category: &str) -> Option<Summary> {
        let bucket = self.buckets.get(category)?;
        let mut sorted = bucket.micros.clone();
        sorted.sort_unstable();
        let total: u64 = sorted.iter().sum();
        let avg = if sorted.is_empty() { 0 } else { total / sorted.len() as u64 };
        Some(Summary {
            count: bucket.count,
            errors: bucket.errors,
            p50_us: percentile(&sorted, 0.50),
            p95_us: percentile(&sorted, 0.95),
            p99_us: percentile(&sorted, 0.99),
            max_us: *sorted.last().unwrap_or(&0),
            avg_us: avg,
        })
    }

    pub fn total(&self) -> (u64, u64) {
        let mut count = 0;
        let mut errors = 0;
        for bucket in self.buckets.values() {
            count += bucket.count;
            errors += bucket.errors;
        }
        (count, errors)
    }
}

/// A tiny deterministic RNG so stress runs are reproducible via `--seed`.
pub struct Rng(pub u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9e37_79b9_7f4a_7c15)
    }

    pub fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            return 0;
        }
        (self.next() % n as u64) as usize
    }

    pub fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}
