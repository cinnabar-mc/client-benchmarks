use crate::Validation;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Vec<f64>")]
pub struct FrameIntervals(Vec<f64>);

impl TryFrom<Vec<f64>> for FrameIntervals {
    type Error = &'static str;
    fn try_from(ms: Vec<f64>) -> Validation<Self> {
        if ms.is_empty()
            || ms
                .iter()
                .any(|&v| !v.is_finite() || !(0.000001..=3_600_000.).contains(&v))
        {
            return Err("expected positive finite intervals in milliseconds");
        }
        Ok(Self(ms))
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq)]
pub struct Metrics {
    pub frames: usize,
    pub avg_fps: f64,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub p999_ms: f64,
    pub max_ms: f64,
    pub low_1_fps: f64,
    pub low_01_fps: Option<f64>,
    pub hitches: usize,
    pub hitches_per_minute: f64,
}

fn median(sorted: &[f64]) -> f64 {
    let mid = sorted.len() / 2;
    sorted[(sorted.len() - 1) / 2].midpoint(sorted[mid])
}

impl FrameIntervals {
    pub fn as_ms(&self) -> &[f64] {
        &self.0
    }

    /// Pool intervals only within the same client and scene.
    pub fn pool<'a>(visits: impl Iterator<Item = &'a Self>) -> Validation<Self> {
        Self::try_from(visits.flat_map(|v| v.0.iter().copied()).collect::<Vec<_>>())
    }

    pub fn metrics(&self) -> Metrics {
        let mut sorted = self.0.clone();
        sorted.sort_unstable_by(f64::total_cmp);
        let n = sorted.len();
        let seconds = self.0.iter().sum::<f64>() / 1000.;
        let quantile = |per_mille: usize| sorted[(n * per_mille).div_ceil(1000) - 1];
        let low = |divisor: usize| {
            let count = n.div_ceil(divisor);
            1000. * count as f64 / sorted[n - count..].iter().sum::<f64>()
        };
        let median_ms = median(&sorted);
        let hitches = sorted
            .iter()
            .filter(|&&t| t > 2. * median_ms && t > 33.)
            .count();
        Metrics {
            frames: n,
            avg_fps: n as f64 / seconds,
            median_ms,
            p95_ms: quantile(950),
            p99_ms: quantile(990),
            p999_ms: quantile(999),
            max_ms: sorted[n - 1],
            low_1_fps: low(100),
            low_01_fps: (n >= 10_000).then(|| low(1000)),
            hitches,
            hitches_per_minute: hitches as f64 * 60. / seconds,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Win,
    Tie,
    Loss,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Comparison {
    pub verdict: Verdict,
    pub left_median_fps: f64,
    pub right_median_fps: f64,
    pub lead_percent: f64,
}

/// Compare per-visit average FPS after the full ABBA or three-way Latin square.
pub fn compare(left: &[f64], right: &[f64]) -> Validation<Comparison> {
    if !matches!(left.len(), 2 | 3)
        || left.len() != right.len()
        || left.iter().chain(right).any(|&v| !v.is_finite() || v <= 0.)
    {
        return Err("incomplete or invalid paired observations");
    }
    let mut a = left.to_vec();
    let mut b = right.to_vec();
    a.sort_unstable_by(f64::total_cmp);
    b.sort_unstable_by(f64::total_cmp);
    let (x, y) = (median(&a), median(&b));
    let faster = x.max(y);
    let slower = x.min(y);
    let lead_percent = (faster - slower) * 100. / slower;
    let verdict = if faster / slower < 1.03 {
        Verdict::Tie
    } else if a[0] > b[b.len() - 1] {
        Verdict::Win
    } else if b[0] > a[a.len() - 1] {
        Verdict::Loss
    } else {
        Verdict::Tie
    };
    Ok(Comparison {
        verdict,
        left_median_fps: x,
        right_median_fps: y,
        lead_percent,
    })
}
