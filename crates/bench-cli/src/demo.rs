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
        scenes: vec![Armor200, DenseBase, Vista12, CaveSurface, Vista96Lod, Fly96],
    };
    let hardware = HardwareProfile {
        os: Platform::Windows,
        cpu: Cpu::Ryzen5_3600,
        gpu: Gpu::RadeonRx570,
        ram_gib: 32,
        refresh_hz: 144,
    };
    let mut visits = Vec::new();
    let mut diagnostics = BTreeMap::new();
    for slot in plan.schedule().map_err(anyhow::Error::msg)? {
        let rail = slot.scene.rail();
        let s = plan.profile.settings(slot.scene);
        let observation = Observation {
            wall_ms: Some(u32::from(SUITE.window_seconds) * 1000),
            settings: Some(s),
            census: Some(OpticalCensusReport {
                vertical_fov: s.vertical_fov,
                render_scale_percent: s.render_scale_percent,
                visible_actors: rail.actors,
                visible_nametags: rail.nametags,
                visible_items: rail.items,
                visible_particles: rail.particles,
                msaa_samples: s.msaa_samples,
                distance_probes: [true; 4],
                detail_probes: [true; 4],
                image_diff_bp: (rail.track == Track::Lod).then_some(
                    if slot.client == Client::Cinnabar {
                        420
                    } else {
                        365
                    },
                ),
            }),
            generated_frames: Some(0),
            unfocused_frames: Some(0),
            join_ms: None,
            flight: slot.speed_bps.map(|speed| {
                let sustainable = speed
                    <= if slot.client == Client::Cinnabar {
                        64
                    } else {
                        128
                    };
                let demand = demanded_columns_per_sec(rail.render_distance, speed);
                let visible_fraction = if sustainable { 0.997 } else { 0.925 };
                FlightObservation {
                    server_columns_per_s: 5000,
                    visible_columns: (demand * f64::from(SUITE.window_seconds) * visible_fraction)
                        as u32,
                    min_complete_bp: if sustainable { 9960 } else { 9230 },
                    p99_visible_ms: if sustainable { 590 } else { 1330 },
                }
            }),
        };
        let fps = match slot.scene {
            Armor200 => [54, 76, 75, 56],
            DenseBase => [71, 86, 88, 72],
            Vista12 => [123, 122, 125, 124],
            CaveSurface => [81, 73, 72, 80],
            Vista96Lod => [48, 55, 54, 49],
            Fly96 => [49, 52, 51, 50],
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
            observation,
            frames: Some(frames),
            presentmon: Some(PresentMonMetadata {
                modes: [FlipMode::IndependentFlip].into(),
                sync_intervals: [0].into(),
                frame_type_tracked: true,
                dropped: Some(u32::from(slot.number) % 5),
            }),
        });
        if slot.client == Client::Cinnabar && matches!(slot.scene, Armor200 | DenseBase) {
            let crowd = slot.scene == Armor200;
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
                    ..Default::default()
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
