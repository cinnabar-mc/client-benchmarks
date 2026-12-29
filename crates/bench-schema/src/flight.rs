use crate::*;
use serde::{Deserialize, Serialize};

/// Measurements from optical observations of the moving disc and a separate server qualification.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlightObservation {
    pub server_columns_per_s: u32,
    pub visible_columns: u32,
    pub min_complete_bp: u16,
    pub p99_visible_ms: u32,
}

impl FlightObservation {
    /// The initial and final positions can straddle one extra or one fewer column strip.
    pub(crate) fn plausible(self, rd: u16, speed: u16, wall_ms: u32) -> bool {
        if self.min_complete_bp > 10_000 || self.visible_columns == 0 {
            return false;
        }
        let strip = 2 * u64::from(rd) + 1;
        let disc = strip * strip;
        let demand = strip * u64::from(speed) * u64::from(wall_ms);
        // Completeness covers the whole disc, even when demand replaces only part of it.
        let discs = demand.div_ceil(16_000 * disc);
        let misses = discs * disc * u64::from(10_000 - self.min_complete_bp) / 10_000;
        let lower = (demand / 16_000).saturating_sub(misses + strip);
        let upper = demand.div_ceil(16_000) + strip;
        (lower..=upper).contains(&u64::from(self.visible_columns))
    }
}

pub fn demanded_columns_per_sec(rd: u16, speed_bps: u16) -> f64 {
    (2. * f64::from(rd) + 1.) * f64::from(speed_bps) / 16.
}

#[derive(Debug, Serialize)]
pub struct FlightStep {
    pub speed_bps: u16,
    pub demanded_columns_per_sec: f64,
    pub server_limited: bool,
    pub visible_columns_per_sec: Option<f64>,
    pub min_complete_bp: Option<u16>,
    pub p99_visible_ms: Option<u32>,
    pub frames: Option<Metrics>,
    pub sustainable: bool,
}

#[derive(Debug, Serialize)]
pub struct FlightLadder {
    pub client: Client,
    pub scene: Scene,
    pub max_sustainable_bps: Option<u16>,
    pub visible_columns_per_sec: Option<f64>,
    pub steps: Vec<FlightStep>,
}

impl FlightLadder {
    /// The weakest visit determines a step. Never estimate visible columns from network traffic.
    pub(crate) fn measure(
        m: &Manifest,
        results: &[VisitResult],
        scene: Scene,
        client: Client,
    ) -> Validation<Self> {
        let mut steps = vec![];
        let mut sustained = true;
        for speed in SUITE.flight_speeds {
            let demand = demanded_columns_per_sec(scene.rail().render_distance, speed);
            let group = m
                .visits
                .iter()
                .zip(results)
                .filter(|(v, _)| v.slot.scene == scene && v.slot.speed_bps == Some(speed));
            let server_limited = group.clone().any(|(v, _)| {
                v.observation
                    .flight
                    .is_some_and(|f| f64::from(f.server_columns_per_s) < 2. * demand)
            });
            let eligible = group
                .clone()
                .all(|(_, r)| r.gate.outcome == RunOutcome::Valid);
            let visits = group
                .filter(|(v, _)| v.slot.client == client)
                .map(|(v, _)| v);
            let observations = visits.clone().filter_map(|v| v.observation.flight);
            let complete = observations.clone().map(|f| f.min_complete_bp).min();
            let latency = observations.map(|f| f.p99_visible_ms).max();
            let visible = visits
                .clone()
                .filter_map(|v| {
                    let t = v.observation.wall_ms.filter(|&ms| ms > 0)?;
                    Some(f64::from(v.observation.flight?.visible_columns) * 1000. / f64::from(t))
                })
                .reduce(f64::min);
            sustained &= eligible
                && !server_limited
                && complete.is_some_and(|v| v >= 9900)
                && latency.is_some_and(|v| v <= 1000);
            let frames = if eligible {
                Some(FrameIntervals::pool(visits.filter_map(|v| v.frames.as_ref()))?.metrics())
            } else {
                None
            };
            steps.push(FlightStep {
                speed_bps: speed,
                demanded_columns_per_sec: demand,
                server_limited,
                min_complete_bp: complete,
                p99_visible_ms: latency,
                visible_columns_per_sec: visible,
                frames,
                sustainable: sustained,
            });
        }
        let best = steps.iter().rev().find(|s| s.sustainable);
        Ok(Self {
            client,
            scene,
            max_sustainable_bps: best.map(|s| s.speed_bps),
            visible_columns_per_sec: best.and_then(|s| s.visible_columns_per_sec),
            steps,
        })
    }
}
