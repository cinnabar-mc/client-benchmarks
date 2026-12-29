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
}

#[derive(Clone, Debug, Serialize)]
pub struct ParityGateResult {
    pub outcome: RunOutcome,
    pub issues: Vec<Issue>,
}

impl ParityGateResult {
    pub fn check(profile: Profile, obs: &Observation) -> Self {
        use Issue::*;
        let mut issues = vec![];
        let target = profile.settings();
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
                (c.visible_actors != target.entity_cap, EntityCap),
                (c.msaa_samples != target.msaa_samples, Msaa),
                (!c.towers_visible.iter().all(|v| *v), Distance),
            ] {
                if fails && !issues.contains(&issue) {
                    issues.push(issue);
                }
            }
        } else {
            issues.push(MissingCensus);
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
}
#[derive(Debug, Serialize)]
pub struct Summary {
    pub scene: Scene,
    pub client: Client,
    pub metrics: Metrics,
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
        Ok(())
    }

    fn check_visit(&self, visit: &Visit) -> VisitResult {
        let mut gate = ParityGateResult::check(self.plan.profile, &visit.observation);
        let slot = visit.slot;
        let target = u32::from(SUITE.window_seconds) * 1000;
        let wall = visit.observation.wall_ms.unwrap_or(0);
        let join = visit.observation.join_ms;
        if (slot.scene == Scene::ColdJoin && !matches!(join,Some(t) if t>0 && t<wall))
            || (slot.scene != Scene::ColdJoin && join.is_some())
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
            };
        };
        let ms = trace.as_ms();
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
        }
    }

    /// A missing, unmatched or invalid visit withholds the whole scene from paired results.
    pub fn reduce(&self) -> Validation<Reduction> {
        self.validate()?;
        let visits: Vec<_> = self.visits.iter().map(|v| self.check_visit(v)).collect();
        let mut pooled = vec![];
        let mut pairs = vec![];
        for &scene in &self.plan.scenes {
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
                pooled.push(Summary {
                    scene,
                    client,
                    metrics: FrameIntervals::pool(traces)?.metrics(),
                });
                let fps = visits
                    .iter()
                    .filter(|v| v.slot.scene == scene && v.slot.client == client)
                    .filter_map(|v| v.metrics.map(|m| m.avg_fps))
                    .collect::<Vec<_>>();
                samples.push((client, fps));
            }
            // Cold joins measure a different workload. Keep their latency and frame data descriptive.
            if scene == Scene::ColdJoin {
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
        })
    }
}
