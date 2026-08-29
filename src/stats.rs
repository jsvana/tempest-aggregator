use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Distribution {
    pub metric: String,
    pub window_secs: i64,
    pub count: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub stddev: f64,
    pub p50: f64,
    pub p90: f64,
    pub p95: f64,
    pub p99: f64,
    pub histogram: Vec<Bucket>,
}

#[derive(Debug, Serialize)]
pub struct Bucket {
    pub lo: f64,
    pub hi: f64,
    pub count: usize,
}

pub fn compute(
    metric: &str,
    window_secs: i64,
    mut samples: Vec<f64>,
    bucket_count: usize,
) -> Option<Distribution> {
    samples.retain(|v| v.is_finite());
    if samples.is_empty() {
        return None;
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());

    let count = samples.len();
    let min = samples[0];
    let max = samples[count - 1];
    let mean = samples.iter().sum::<f64>() / count as f64;
    let variance = samples.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / count as f64;

    Some(Distribution {
        metric: metric.to_string(),
        window_secs,
        count,
        min,
        max,
        mean,
        stddev: variance.sqrt(),
        p50: percentile(&samples, 0.50),
        p90: percentile(&samples, 0.90),
        p95: percentile(&samples, 0.95),
        p99: percentile(&samples, 0.99),
        histogram: histogram(&samples, min, max, bucket_count),
    })
}

/// Linear-interpolation percentile over pre-sorted samples.
fn percentile(sorted: &[f64], q: f64) -> f64 {
    let n = sorted.len();
    if n == 1 {
        return sorted[0];
    }
    let rank = q * (n - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    let frac = rank - lo as f64;
    sorted[lo] + (sorted[hi] - sorted[lo]) * frac
}

fn histogram(sorted: &[f64], min: f64, max: f64, bucket_count: usize) -> Vec<Bucket> {
    if min == max {
        return vec![Bucket {
            lo: min,
            hi: max,
            count: sorted.len(),
        }];
    }
    let bucket_count = bucket_count.max(1);
    let width = (max - min) / bucket_count as f64;
    let mut buckets: Vec<Bucket> = (0..bucket_count)
        .map(|i| Bucket {
            lo: min + width * i as f64,
            hi: min + width * (i + 1) as f64,
            count: 0,
        })
        .collect();
    for &value in sorted {
        let index = (((value - min) / width) as usize).min(bucket_count - 1);
        buckets[index].count += 1;
    }
    buckets
}

/// Parse a window like "90s", "15m", "24h", "7d", "2w" into seconds.
pub fn parse_window(raw: &str) -> Option<i64> {
    let raw = raw.trim();
    // Split off the final *character*, not the final byte: a byte-offset
    // `split_at` panics when the input ends in a multi-byte UTF-8 sequence
    // (e.g. "1°"), which is remotely reachable via the `?window=` query param.
    let mut chars = raw.chars();
    let unit = chars.next_back()?;
    let digits = chars.as_str();
    let quantity: i64 = digits.parse().ok()?;
    if quantity <= 0 {
        return None;
    }
    let multiplier = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        'd' => 86_400,
        'w' => 604_800,
        _ => return None,
    };
    // checked_mul: a huge quantity would otherwise wrap to a negative window.
    quantity.checked_mul(multiplier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_window_units() {
        assert_eq!(parse_window("90s"), Some(90));
        assert_eq!(parse_window("15m"), Some(900));
        assert_eq!(parse_window("24h"), Some(86_400));
        assert_eq!(parse_window("7d"), Some(604_800));
        assert_eq!(parse_window("2w"), Some(1_209_600));
        assert_eq!(parse_window("24"), None);
        assert_eq!(parse_window("-1h"), None);
        assert_eq!(parse_window(""), None);
    }

    #[test]
    fn parse_window_rejects_bad_input_without_panicking() {
        // Multi-byte trailing char must not panic on a non-char-boundary split.
        assert_eq!(parse_window("1°"), None);
        assert_eq!(parse_window("°"), None);
        assert_eq!(parse_window("1😀"), None);
        // Overflow must saturate to None rather than wrap negative.
        assert_eq!(parse_window("9223372036854775807w"), None);
    }

    #[test]
    fn distribution_basics() {
        let dist = compute("t", 3600, vec![1.0, 2.0, 3.0, 4.0, 5.0], 5).unwrap();
        assert_eq!(dist.count, 5);
        assert_eq!(dist.min, 1.0);
        assert_eq!(dist.max, 5.0);
        assert_eq!(dist.mean, 3.0);
        assert_eq!(dist.p50, 3.0);
        assert_eq!(dist.histogram.len(), 5);
        assert_eq!(dist.histogram.iter().map(|b| b.count).sum::<usize>(), 5);
    }

    #[test]
    fn distribution_empty_and_constant() {
        assert!(compute("t", 3600, vec![], 10).is_none());
        assert!(compute("t", 3600, vec![f64::NAN], 10).is_none());
        let dist = compute("t", 3600, vec![2.5, 2.5], 10).unwrap();
        assert_eq!(dist.histogram.len(), 1);
        assert_eq!(dist.stddev, 0.0);
    }
}
