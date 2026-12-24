//! Summaries of measured times.

use std::fmt;
use std::time::Duration;

/// Times in ascending order.
#[derive(Debug, Default)]
pub struct Times(Vec<Duration>);

impl Times {
    pub fn new(mut times: Vec<Duration>) -> Self {
        times.sort_unstable();
        Self(times)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The smallest time that at least `percent` of all times do not exceed.
    pub fn percentile(&self, percent: usize) -> Option<Duration> {
        let rank = (self.0.len() * percent).div_ceil(100);
        self.0.get(rank.saturating_sub(1)).copied()
    }
}

impl fmt::Display for Times {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Some(p50), Some(p99), Some(max)) = (
            self.percentile(50),
            self.percentile(99),
            self.percentile(100),
        ) else {
            return f.write_str("nothing measured");
        };
        write!(f, "p50 {p50:.1?}, p99 {p99:.1?}, max {max:.1?}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_use_the_nearest_rank() {
        let times = Times::new((1..=200).rev().map(Duration::from_millis).collect());
        let percentile = |p| times.percentile(p).unwrap().as_millis();
        assert_eq!(
            (percentile(50), percentile(99), percentile(100)),
            (100, 198, 200)
        );
        assert_eq!(Times::default().percentile(99), None);
        let one = Times::new(vec![Duration::from_millis(7)]);
        assert_eq!(one.percentile(1), one.percentile(100));
    }
}
