use crate::Validation;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Free-form labels would let account or machine names through the redactor.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    ActorPreparation,
    ActorPublication,
    ActorAnimation,
    ActorEquipment,
    ActorLayers,
    ActorRigBuild,
    RenderTail,
    RenderSubmit,
    RenderPresent,
    RenderFrame,
    RenderHandoffWait,
    InputPacingWait,
    MainFrame,
    MainUpdate,
    MainPreUpdate,
    MainPostUpdate,
    MainFirst,
    MainLast,
    MainFixedUpdate,
    WorldStream,
    WorldPoll,
    WorldService,
    SurfacePreparation,
    RenderSubmission,
    ChunkExtraction,
    GpuPreparation,
    GpuFrame,
    GpuOpaque,
    GpuTransparent,
    GpuUi,
    GpuActors,
    NetworkIngestion,
    UpdateWorld,
    UpdateActors,
    UpdateInput,
    UpdateUi,
    UpdateGameplay,
    UiPublication,
    UiFrameBuild,
    UiPreparation,
    UiNametags,
    Particles,
    Audio,
    BlockEntities,
    FarTerrain,
    CaveVisibility,
    OpaqueQueue,
    TransparentQueue,
    MeshDependencyWait,
    MeshReadyQueueWait,
    MeshDispatchWait,
    RenderExtract,
    RenderPrepare,
    RenderSetup,
    FramePacingLateness,
    ActorSessionSetup,
    PackReload,
    ActorGeometrySetup,
    ActorArtworkSetup,
    ActorEquipmentSetup,
    WorldServiceReclaim,
    RenderQueueApplication,
    IndirectPreparation,
    TransparentPreparation,
    TransparentWorker,
    OpaqueDiagnostics,
    OpaqueBatchPlanning,
    AcceptanceTelemetry,
    UpdateMaintenance,
    ActorBodySampling,
    ActorPoseSampling,
    ActorBodyPlacement,
    ActorEffects,
    ActorInputs,
    ActorHandReadiness,
    ShaderpackGeometry,
    ShaderpackUniforms,
    ShaderpackRecord,
    RenderDevicePoll,
    RenderExtractCommands,
    RenderPrepareAssets,
    RenderPrepareViews,
    RenderCreateSurfaces,
    RenderFinish,
    RenderHandoff,
    InputAge,
    GpuFrameCompletionLatency,
    GpuIdle,
    GpuShadows,
    GpuUiRaster,
    GpuUiModel,
    GpuUiComposite,
    GpuUiInvert,
    GpuUiBackdrop,
    GpuHand,
    GpuPost,
    GpuTonemapping,
    GpuFxaa,
    GpuBlit,
    GpuCullEarly,
    GpuCullHiz,
    GpuCullRaster,
    GpuCullLate,
    GpuTerrainLate,
    GpuTerrainOpaque,
    GpuTerrainTransparent,
    GpuTerrainSolid,
    GpuTerrainCutout,
    GpuTerrainModel,
    GpuTerrainDepthLiquid,
    GpuOpaqueOther,
    GpuParticles,
    GpuSky,
    GpuPanorama,
    GpuModPrimitives,
    GpuFarTerrain,
    GpuShaderpackExpansion,
    GpuShaderpackShadow,
    GpuShaderpackOpaque,
    GpuShaderpackDeferred,
    GpuShaderpackTranslucent,
    GpuShaderpackComposite,
    Opaque,
    Transparent,
}

impl Stage {
    pub fn name(self) -> String {
        serde_json::to_value(self).unwrap().as_str().unwrap().into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LaneTiming {
    pub median_ms: f64,
    pub p99_ms: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresentMode {
    Immediate,
    Mailbox,
    Fifo,
    FifoRelaxed,
    AutoVsync,
    AutoNoVsync,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticStageReport {
    pub main_thread: Option<LaneTiming>,
    pub render_thread: Option<LaneTiming>,
    pub gpu: Option<LaneTiming>,
    #[serde(default)]
    pub slowest_stages: BTreeMap<Stage, f64>,
    #[serde(default)]
    pub hard_hitch_stages: BTreeMap<Stage, f64>,
    #[serde(default)]
    pub frame_map: BTreeMap<Stage, f64>,
    #[serde(default)]
    pub gpu_passes: BTreeMap<Stage, f64>,
    pub actor_preparation: Option<f64>,
    pub render_tail: Option<f64>,
    pub input_pacing_wait: Option<f64>,
    pub present_mode: Option<PresentMode>,
    pub hitches: Option<u32>,
    pub hard_hitches: Option<u32>,
    pub chunks: Option<u32>,
    pub ui_draws: Option<u32>,
}

impl DiagnosticStageReport {
    pub fn validate(&self) -> Validation<()> {
        let valid = |v: f64| (0.0..=60_000.).contains(&v);
        let mut measured = false;
        for lane in [self.main_thread, self.render_thread, self.gpu]
            .into_iter()
            .flatten()
        {
            if !valid(lane.median_ms) || !valid(lane.p99_ms) || lane.p99_ms < lane.median_ms {
                return Err("invalid diagnostic percentiles");
            }
            measured = true;
        }
        for &ms in self
            .slowest_stages
            .values()
            .chain(self.hard_hitch_stages.values())
            .chain(self.frame_map.values())
            .chain(self.gpu_passes.values())
            .chain(
                [
                    self.actor_preparation,
                    self.render_tail,
                    self.input_pacing_wait,
                ]
                .iter()
                .flatten(),
            )
        {
            if !valid(ms) {
                return Err("invalid diagnostic stage time");
            }
            measured = true;
        }
        if !measured {
            return Err("report contains no recognized timings");
        }
        Ok(())
    }

    /// Project Cinnabar's copyable report or strict summary JSON onto public timing fields.
    pub fn redact(input: &str) -> Validation<Self> {
        let input = input.trim_start_matches('\u{feff}').trim();
        if input.starts_with('{') {
            let report: Self =
                serde_json::from_str(input).map_err(|_| "invalid structured diagnostic report")?;
            report.validate()?;
            return Ok(report);
        }
        let mut lines = input.lines().map(str::trim);
        if lines.next() != Some("Cinnabar performance report") {
            return Err("expected a Cinnabar performance report");
        }
        let mut report = Self::default();
        let mut section = "";
        for line in lines {
            if line.starts_with('[') {
                section = line;
                continue;
            }
            if section == "[Critical-path frame map]" {
                if let Some(row) = line.strip_prefix("- ") {
                    report.stage(row, Group::FrameMap)?;
                }
                continue;
            }
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            match (section, key) {
                ("[Display]", "Present mode") => {
                    report.present_mode = match value.split(" | ").next().unwrap_or_default() {
                        "Immediate" => Some(PresentMode::Immediate),
                        "Mailbox" => Some(PresentMode::Mailbox),
                        "Fifo" => Some(PresentMode::Fifo),
                        "FifoRelaxed" => Some(PresentMode::FifoRelaxed),
                        "AutoVsync" => Some(PresentMode::AutoVsync),
                        "AutoNoVsync" => Some(PresentMode::AutoNoVsync),
                        _ => None,
                    };
                }
                ("[Last 60 seconds]", "Main thread") => report.main_thread = lane(value)?,
                ("[Last 60 seconds]", "Render thread") => report.render_thread = lane(value)?,
                ("[Last 60 seconds]", "GPU") => report.gpu = lane(value)?,
                ("[Last 60 seconds]", "Slowest stages (mean per frame)") => {
                    for row in value.split(", ") {
                        report.stage(row, Group::Slowest)?;
                    }
                }
                ("[Last 60 seconds]", "Slowest stages before main ended (mean per hard hitch)") => {
                    for row in value.split(", ") {
                        report.stage(row, Group::HardHitch)?;
                    }
                }
                (
                    "[Last 60 seconds]",
                    "GPU passes (last timed frame)"
                    | "GPU passes (last timed frame, overlapping on Metal)",
                ) => {
                    for row in value.split(", ") {
                        report.stage(row, Group::Gpu)?;
                    }
                }
                ("[Last 60 seconds]", "Slow frames") => {
                    for field in value.split(" | ") {
                        if let Some(count) = field.strip_prefix("hitches ") {
                            report.hitches =
                                Some(count.parse().map_err(|_| "invalid hitch count")?);
                        }
                        if let Some(count) = field.strip_prefix("hard hitches ") {
                            report.hard_hitches =
                                Some(count.parse().map_err(|_| "invalid hard hitch count")?);
                        }
                    }
                }
                _ => {}
            }
        }
        report.validate()?;
        Ok(report)
    }

    fn stage(&mut self, row: &str, group: Group) -> Validation<()> {
        let Some((name, value)) = row.split_once(' ') else {
            return Ok(());
        };
        let Ok(stage) = Stage::deserialize(serde::de::value::StrDeserializer::<
            serde::de::value::Error,
        >::new(name)) else {
            return Ok(());
        };
        let ms = millis(value)?;
        match group {
            Group::HardHitch => {
                self.hard_hitch_stages.insert(stage, ms);
                return Ok(());
            }
            Group::Gpu => {
                self.gpu_passes.insert(stage, ms);
                return Ok(());
            }
            Group::Slowest => {
                self.slowest_stages.insert(stage, ms);
            }
            Group::FrameMap => {
                self.frame_map.insert(stage, ms);
            }
        }
        match stage {
            Stage::ActorPreparation => self.actor_preparation = Some(ms),
            Stage::RenderTail => self.render_tail = Some(ms),
            Stage::InputPacingWait => self.input_pacing_wait = Some(ms),
            _ => {}
        }
        Ok(())
    }
}

enum Group {
    FrameMap,
    Slowest,
    HardHitch,
    Gpu,
}

fn millis(s: &str) -> Validation<f64> {
    s.strip_suffix(" ms")
        .and_then(|v| v.parse().ok())
        .ok_or("invalid millisecond value")
}

fn lane(s: &str) -> Validation<Option<LaneTiming>> {
    if s == "not measured" {
        return Ok(None);
    }
    let (median, p99) = s
        .strip_suffix(" p99")
        .and_then(|v| v.split_once(" median | "))
        .ok_or("invalid lane timing")?;
    Ok(Some(LaneTiming {
        median_ms: millis(median)?,
        p99_ms: millis(p99)?,
    }))
}
