use crate::bundle::Bundle;
use anyhow::Result;
use bench_schema::*;
use std::collections::BTreeMap;

/// Fictional RX 570 timings for exercising each outcome and the optional sidecar.
pub fn build() -> Result<Bundle> {
    use Scene::*;
    let plan = Plan {
        suite: SUITE.clone(),
        profile: Profile::Competitive1080,
        collector: Collector::Presentmon,
        clients: vec![Client::Cinnabar, Client::Perlin],
        scenes: vec![Crowd200, DenseBase, Vista, StreamingFlight],
    };
    let hardware = HardwareProfile {
        os: Platform::Windows,
        cpu: Cpu::Ryzen5_3600,
        gpu: Gpu::RadeonRx570,
        ram_gib: 32,
        refresh_hz: 144,
    };
    let s = plan.profile.settings();
    let observation = Observation {
        wall_ms: Some(u32::from(SUITE.window_seconds) * 1000),
        settings: Some(s),
        census: Some(OpticalCensusReport {
            vertical_fov: s.vertical_fov,
            render_scale_percent: s.render_scale_percent,
            visible_actors: s.entity_cap,
            msaa_samples: s.msaa_samples,
            towers_visible: [true; 3],
        }),
        join_ms: None,
    };
    let mut visits = Vec::new();
    let mut diagnostics = BTreeMap::new();
    for slot in plan.schedule().map_err(anyhow::Error::msg)? {
        let fps = match slot.scene {
            Crowd200 => [54, 76, 75, 56],
            DenseBase => [71, 86, 88, 72],
            Vista => [123, 122, 125, 124],
            StreamingFlight => [81, 73, 72, 80],
            _ => unreachable!(),
        }[usize::from(slot.number - 1) % 4];
        let count = fps * usize::from(SUITE.window_seconds);
        let mut seed = u32::from(slot.number);
        let mut samples: Vec<f64> = (0..count)
            .map(|i| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = f64::from(seed) / f64::from(u32::MAX);
                let spike = if i % 347 == 0 {
                    42.
                } else if i % 89 == 0 {
                    12.
                } else {
                    0.
                };
                1000. / fps as f64 * (0.88 + 0.24 * noise) + spike
            })
            .collect();
        let ratio = f64::from(observation.wall_ms.unwrap()) / samples.iter().sum::<f64>();
        for ms in &mut samples {
            *ms = (*ms * ratio * 1000.).round() / 1000.;
        }
        let frames = FrameIntervals::try_from(samples).map_err(anyhow::Error::msg)?;
        visits.push(Visit {
            slot,
            observation: observation.clone(),
            frames: Some(frames),
        });
        if slot.client == Client::Cinnabar && matches!(slot.scene, Crowd200 | DenseBase) {
            let crowd = slot.scene == Crowd200;
            let actor = if crowd { 8.42 } else { 2.15 };
            let render = if crowd { 9.36 } else { 12.95 };
            let main = if crowd { 17.81 } else { 10.37 };
            let lane = |median_ms| {
                Some(LaneTiming {
                    median_ms,
                    p99_ms: median_ms * 1.60,
                })
            };
            diagnostics.insert(
                slot.number,
                DiagnosticStageReport {
                    main_thread: lane(main),
                    render_thread: lane(render),
                    gpu: lane(if crowd { 11.25 } else { 13.47 }),
                    slowest_stages: BTreeMap::from([
                        (Stage::ActorPreparation, actor),
                        (Stage::RenderTail, 2.13),
                        (Stage::BlockEntities, if crowd { 0.15 } else { 4.15 }),
                    ]),
                    hard_hitch_stages: BTreeMap::from([(Stage::ActorPreparation, actor * 3.)]),
                    actor_preparation: Some(actor),
                    render_tail: Some(2.13),
                    input_pacing_wait: Some(0.16),
                    present_mode: Some(PresentMode::Immediate),
                    hitches: Some(9),
                    hard_hitches: Some(2),
                    chunks: Some(441),
                    ui_draws: Some(28),
                },
            );
        }
    }
    Ok(Bundle {
        manifest: Manifest {
            plan,
            hardware,
            provenance: ProvenanceTier::Custom,
            synthetic: true,
            visits,
        },
        diagnostics,
    })
}
