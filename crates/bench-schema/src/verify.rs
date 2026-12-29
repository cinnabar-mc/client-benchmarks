use crate::*;
use serde::Serialize;

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Issue {
    MissingTrace,
    MissingClock,
    WallTime,
    WindowLength,
    Flatline,
    Duplicate,
    MissingSettings,
    MissingCensus,
    Resolution,
    Fov,
    RenderScale,
    Distance,
    EntityCap,
    Msaa,
    Vsync,
    FrameCap,
    FrameGeneration,
    Shaders,
    JoinTime,
    Detail,
    FarTerrain,
    MemoryGuard,
    Nametags,
    Items,
    Particles,
    ImageDiff,
    FlightEvidence,
    GeneratedFrames,
    Unfocused,
    MissingFrameFlags,
    SyncInterval,
}

#[derive(Clone, Debug, Serialize)]
pub struct ParityGateResult {
    pub outcome: RunOutcome,
    pub issues: Vec<Issue>,
}

fn shortfall(drawn: u16, expected: u16) -> bool {
    100 * u32::from(drawn) < 99 * u32::from(expected)
}
fn missing_probe(observed: [bool; 4], rd: u16) -> bool {
    SUITE
        .detail_chunks
        .iter()
        .zip(observed)
        .any(|(&distance, visible)| distance <= rd && !visible)
}
impl ParityGateResult {
    pub fn check(profile: Profile, scene: Scene, obs: &Observation) -> Self {
        use Issue::*;
        let mut issues = vec![];
        let target = profile.settings(scene);
        let rail = scene.rail();
        let full = rail.track == Track::FullDetail;
        if let Some(s) = obs.settings {
            for (fails, issue) in [
                (
                    (s.width, s.height) != (target.width, target.height),
                    Resolution,
                ),
                (s.vertical_fov != target.vertical_fov, Fov),
                (
                    s.render_scale_percent != target.render_scale_percent
                        || s.dynamic_resolution != target.dynamic_resolution,
                    RenderScale,
                ),
                (s.granted_chunks != target.granted_chunks, Distance),
                (s.entity_cap != target.entity_cap, EntityCap),
                (s.msaa_samples != target.msaa_samples, Msaa),
                (s.vsync != target.vsync, Vsync),
                (s.fps_cap != target.fps_cap, FrameCap),
                (
                    s.frame_generation != target.frame_generation,
                    FrameGeneration,
                ),
                (s.shaders != target.shaders, Shaders),
                (full && s.far_terrain, FarTerrain),
                (full && s.streaming_memory_guard, MemoryGuard),
            ] {
                if fails {
                    issues.push(issue);
                }
            }
        } else {
            issues.push(MissingSettings);
        }
        if let Some(c) = obs.census {
            for (fails, issue) in [
                (c.vertical_fov != target.vertical_fov, Fov),
                (
                    c.render_scale_percent != target.render_scale_percent,
                    RenderScale,
                ),
                (shortfall(c.visible_actors, rail.actors), EntityCap),
                (shortfall(c.visible_nametags, rail.nametags), Nametags),
                (shortfall(c.visible_items, rail.items), Items),
                (shortfall(c.visible_particles, rail.particles), Particles),
                (c.msaa_samples != target.msaa_samples, Msaa),
                (
                    missing_probe(c.distance_probes, rail.render_distance),
                    Distance,
                ),
                (
                    full && missing_probe(c.detail_probes, rail.render_distance),
                    Detail,
                ),
                (
                    !full && c.image_diff_bp.is_none_or(|n| n > 10000),
                    ImageDiff,
                ),
            ] {
                if fails && !issues.contains(&issue) {
                    issues.push(issue);
                }
            }
        } else {
            issues.push(MissingCensus);
        }
        if obs.generated_frames.is_none() || obs.unfocused_frames.is_none() {
            issues.push(MissingFrameFlags);
        }
        if obs.unfocused_frames.is_some_and(|n| n > 0) {
            issues.push(Unfocused);
        }
        if obs.generated_frames.is_some_and(|n| n > 0) {
            issues.push(GeneratedFrames);
            return Self {
                outcome: RunOutcome::Invalid,
                issues,
            };
        }
        Self {
            outcome: if issues.is_empty() {
                RunOutcome::Valid
            } else {
                RunOutcome::Unmatched
            },
            issues,
        }
    }
    fn invalidate(&mut self, issue: Issue) {
        self.outcome = RunOutcome::Invalid;
        self.issues.push(issue);
    }
}

#[derive(Debug, Serialize)]
pub struct VisitResult {
    pub slot: Slot,
    pub gate: ParityGateResult,
    pub metrics: Option<Metrics>,
    pub presentmon: Option<PresentMonMetadata>,
    pub dropped_pct: Option<f64>,
    pub observation: Observation,
}
#[derive(Debug, Serialize)]
pub struct Summary {
    pub scene: Scene,
    pub client: Client,
    pub metrics: Metrics,
}
#[derive(Debug, Serialize)]
pub struct LodSummary {
    pub summary: Summary,
    pub worst_image_diff_bp: u16,
}
#[derive(Debug, Serialize)]
pub struct Pair {
    pub scene: Scene,
    pub left: Client,
    pub right: Client,
    pub result: Comparison,
}
#[derive(Debug, Serialize)]
pub struct Reduction {
    pub visits: Vec<VisitResult>,
    pub pooled: Vec<Summary>,
    pub pairs: Vec<Pair>,
    pub flights: Vec<FlightLadder>,
    pub lod: Vec<LodSummary>,
}

impl Manifest {
    /// Reject forged pins, badges, omitted slots and reordered visits before computing any comparisons.
    pub fn validate(&self) -> Validation<()> {
        let slots = self.plan.schedule()?;
        self.hardware.validate(self.plan.collector)?;
        if self.provenance != ProvenanceTier::Custom {
            return Err("local bundles cannot grant verification");
        }
        if slots.into_iter().ne(self.visits.iter().map(|v| v.slot)) {
            return Err("visit list does not match schedule");
        }
        for v in &self.visits {
            if let Some(pm) = &v.presentmon
                && (self.plan.collector != Collector::Presentmon
                    || v.frames
                        .as_ref()
                        .is_none_or(|t| pm.dropped.is_some_and(|n| n as usize > t.as_ms().len()))
                    || pm.sync_intervals.iter().any(|n| !(-1..=4).contains(n)))
            {
                return Err("invalid PresentMon metadata");
            }
        }
        Ok(())
    }

    fn check_visit(&self, visit: &Visit) -> VisitResult {
        let mut gate =
            ParityGateResult::check(self.plan.profile, visit.slot.scene, &visit.observation);
        let slot = visit.slot;
        let target = u32::from(SUITE.window_seconds) * 1000;
        let observation = visit.observation.clone();
        let rail = slot.scene.rail();
        let wall = observation.wall_ms.unwrap_or(0);
        let valid_flight = match (slot.speed_bps, observation.flight) {
            (Some(speed), Some(f)) => f.plausible(rail.render_distance, speed, wall),
            (None, None) => true,
            _ => false,
        };
        if !valid_flight {
            gate.invalidate(Issue::FlightEvidence);
        }
        let join = visit.observation.join_ms;
        if (rail.join && !matches!(join,Some(t) if t>0 && t<wall)) || (!rail.join && join.is_some())
        {
            gate.invalidate(Issue::JoinTime);
        }
        if wall == 0 {
            gate.invalidate(Issue::MissingClock);
        } else if wall.abs_diff(target) > target / 50 {
            gate.invalidate(Issue::WindowLength);
        }
        let Some(trace) = &visit.frames else {
            gate.invalidate(Issue::MissingTrace);
            return VisitResult {
                slot,
                gate,
                metrics: None,
                presentmon: None,
                dropped_pct: None,
                observation,
            };
        };
        let ms = trace.as_ms();
        let presentmon = visit.presentmon.clone();
        let dropped_pct = presentmon
            .as_ref()
            .and_then(|p| p.dropped)
            .map(|d| 100. * f64::from(d) / ms.len() as f64);
        if presentmon
            .as_ref()
            .is_some_and(|p| p.sync_intervals.iter().any(|&n| n > 0))
            && observation.settings.is_some_and(|s| !s.vsync)
        {
            gate.issues.push(Issue::SyncInterval);
            if gate.outcome == RunOutcome::Valid {
                gate.outcome = RunOutcome::Unmatched;
            }
        }
        if ms.iter().all(|&t| t == ms[0]) {
            gate.invalidate(Issue::Flatline);
        }
        let repeated =
            ms.len() >= 8 && ms.len().is_multiple_of(2) && ms[..ms.len() / 2] == ms[ms.len() / 2..];
        if repeated
            || self
                .visits
                .iter()
                .any(|v| v.slot != slot && v.frames.as_ref() == Some(trace))
        {
            gate.invalidate(Issue::Duplicate);
        }
        if wall > 0 && (ms.iter().sum::<f64>() - f64::from(wall)).abs() > 0.02 * f64::from(wall) {
            gate.invalidate(Issue::WallTime);
        }
        VisitResult {
            slot,
            gate,
            metrics: Some(trace.metrics()),
            presentmon,
            dropped_pct,
            observation,
        }
    }

    /// A missing, unmatched or invalid visit withholds the whole scene from paired results.
    pub fn reduce(&self) -> Validation<Reduction> {
        self.validate()?;
        let visits: Vec<_> = self.visits.iter().map(|v| self.check_visit(v)).collect();
        let mut pooled = vec![];
        let mut pairs = vec![];
        let mut flights = vec![];
        let mut lod = vec![];
        for &scene in &self.plan.scenes {
            let rail = scene.rail();
            if rail.flight {
                for &client in &self.plan.clients {
                    flights.push(FlightLadder::measure(self, &visits, scene, client)?);
                }
                continue;
            }
            if visits
                .iter()
                .any(|v| v.slot.scene == scene && v.gate.outcome != RunOutcome::Valid)
            {
                continue;
            }
            let mut samples = vec![];
            for &client in &self.plan.clients {
                let traces = self
                    .visits
                    .iter()
                    .filter(|v| v.slot.scene == scene && v.slot.client == client)
                    .filter_map(|v| v.frames.as_ref());
                let summary = Summary {
                    scene,
                    client,
                    metrics: FrameIntervals::pool(traces)?.metrics(),
                };
                if rail.track == Track::Lod {
                    let worst_image_diff_bp = self
                        .visits
                        .iter()
                        .filter(|v| v.slot.scene == scene && v.slot.client == client)
                        .filter_map(|v| v.observation.census?.image_diff_bp)
                        .max()
                        .ok_or("missing LOD reference")?;
                    lod.push(LodSummary {
                        summary,
                        worst_image_diff_bp,
                    });
                    continue;
                }
                pooled.push(summary);
                let fps = visits
                    .iter()
                    .filter(|v| v.slot.scene == scene && v.slot.client == client)
                    .filter_map(|v| v.metrics.map(|m| m.avg_fps))
                    .collect::<Vec<_>>();
                samples.push((client, fps));
            }
            // Join latency and frame data are descriptive for both cache states.
            if rail.join {
                continue;
            }
            for (i, (left, a)) in samples.iter().enumerate() {
                for (right, b) in &samples[i + 1..] {
                    pairs.push(Pair {
                        scene,
                        left: *left,
                        right: *right,
                        result: compare(a, b)?,
                    });
                }
            }
        }
        Ok(Reduction {
            visits,
            pooled,
            pairs,
            flights,
            lod,
        })
    }
}
