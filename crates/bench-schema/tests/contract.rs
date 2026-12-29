use bench_schema::*;
use serde_json::{Value, json};

fn close(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-9, "{a} differs from {b}");
}

#[test]
fn interval_statistics_use_elapsed_time_nearest_rank_and_tail_means() {
    let m = FrameIntervals::try_from((1..=1000).rev().map(f64::from).collect::<Vec<_>>())
        .unwrap()
        .metrics();
    assert_eq!(m.frames, 1000);
    close(m.avg_fps, 1000. / 500.5);
    close(m.median_ms, 500.5);
    close(m.p95_ms, 950.);
    close(m.p99_ms, 990.);
    close(m.p999_ms, 999.);
    close(m.max_ms, 1000.);
    close(m.low_1_fps, 1000. / 995.5);
    assert_eq!(m.low_01_fps, None);
}
#[test]
fn fractional_tail_rounds_up() {
    let mut t = vec![10.; 100];
    t.push(30.);
    let m = FrameIntervals::try_from(t).unwrap().metrics();
    close(m.low_1_fps, 50.);
    close(m.median_ms, 10.);
}
#[test]
fn point_one_percent_low_requires_ten_thousand_pooled_intervals() {
    let a = FrameIntervals::try_from(vec![5.; 9999]).unwrap();
    let b = FrameIntervals::try_from(vec![15.]).unwrap();
    assert_eq!(a.metrics().low_01_fps, None);
    close(
        FrameIntervals::pool([&a, &b].into_iter())
            .unwrap()
            .metrics()
            .low_01_fps
            .unwrap(),
        1000. / 6.,
    );
}
#[test]
fn both_hitch_thresholds_are_strict() {
    for (base, boundary) in [(10., 33.), (20., 40.)] {
        let m = FrameIntervals::try_from(vec![base, base, base, boundary, boundary + 1.])
            .unwrap()
            .metrics();
        assert_eq!(m.hitches, 1);
        close(
            m.hitches_per_minute,
            60_000. / (3. * base + 2. * boundary + 1.),
        );
    }
}
#[test]
fn invalid_intervals_rejected_at_both_boundaries() {
    for ms in [f64::NAN, f64::INFINITY, -1., 0., 1e-100] {
        assert!(FrameIntervals::try_from(vec![ms]).is_err());
    }
    for json in ["[]", "[0]", "[-1]", "[null]", "[1e999]"] {
        assert!(serde_json::from_str::<FrameIntervals>(json).is_err());
    }
}
#[test]
fn four_visits_require_full_separation_and_three_percent() {
    for (left, right, verdict) in [
        ([103., 103.], [99., 101.], Verdict::Win),
        ([98., 102.], [103., 103.], Verdict::Loss),
        ([102.99, 102.99], [100., 100.], Verdict::Tie),
        ([102., 140.], [100., 102.], Verdict::Tie),
        ([110., 90.], [92., 94.], Verdict::Tie),
        ([100., 102.], [100., 102.], Verdict::Tie),
    ] {
        assert_eq!(compare(&left, &right).unwrap().verdict, verdict);
    }
    assert!(compare(&[120.], &[100.]).is_err());
    assert!(compare(&[120., 121.], &[100.]).is_err());
    assert!(compare(&[120., f64::NAN], &[100., 101.]).is_err());
}
fn observation() -> Observation {
    let s = Profile::Competitive1080.settings(Scene::Armor200);
    Observation {
        wall_ms: Some(60_000),
        settings: Some(s),
        census: Some(OpticalCensusReport {
            vertical_fov: s.vertical_fov,
            render_scale_percent: s.render_scale_percent,
            visible_actors: s.entity_cap,
            msaa_samples: s.msaa_samples,
            visible_nametags: 200,
            visible_items: 0,
            visible_particles: 0,
            distance_probes: [true; 4],
            detail_probes: [true; 4],
            image_diff_bp: None,
        }),
        join_ms: None,
        flight: None,
        generated_frames: Some(0),
        unfocused_frames: Some(0),
    }
}
fn session() -> Manifest {
    let plan = Plan {
        suite: SUITE.clone(),
        profile: Profile::Competitive1080,
        collector: Collector::Presentmon,
        clients: vec![Client::Cinnabar, Client::Perlin],
        scenes: vec![Scene::Armor200],
    };
    let visits = plan
        .schedule()
        .unwrap()
        .into_iter()
        .map(|slot| {
            let n = if slot.client == Client::Cinnabar {
                3000
            } else {
                3600
            };
            let mut ms = vec![60000. / n as f64; n];
            ms[0] += f64::from(slot.number);
            Visit {
                slot,
                presentmon: None,
                frames: Some(FrameIntervals::try_from(ms).unwrap()),
                observation: observation(),
            }
        })
        .collect();
    Manifest {
        plan,
        hardware: HardwareProfile {
            os: Platform::Windows,
            cpu: Cpu::Ryzen5_3600,
            gpu: Gpu::RadeonRx570,
            ram_gib: 32,
            refresh_hz: 144,
        },
        provenance: ProvenanceTier::Custom,
        synthetic: false,
        visits,
    }
}

#[test]
fn suite_assets_and_both_profiles_parse() {
    assert_eq!(SUITE.scenes, Scene::ALL);
    for s in &SUITE.scenes {
        assert_eq!(s.rail().id, *s);
    }
    assert_eq!(
        Profile::Competitive1440.settings(Scene::Armor200).height,
        1440
    );
    assert_eq!(
        Profile::Competitive1080.settings(Scene::Armor200).height,
        1080
    );
    let census: toml::Value =
        toml::from_str(include_str!("../../../suites/v1/optical-census.toml")).unwrap();
    let count: i64 = census["actor_grid"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_integer().unwrap())
        .product();
    assert_eq!(
        count,
        i64::from(
            Profile::Competitive1080
                .settings(Scene::Armor200)
                .entity_cap
        )
    );
}

#[test]
fn abba_and_latin_squares_are_reconstructed() {
    use Client::*;
    let mut m = session();
    assert_eq!(
        m.visits.iter().map(|v| v.slot.client).collect::<Vec<_>>(),
        [Cinnabar, Perlin, Perlin, Cinnabar]
    );
    let r = m.reduce().unwrap();
    assert_eq!(r.pairs[0].result.verdict, Verdict::Loss);
    assert_eq!(r.pooled[0].metrics.frames, 6000);
    m.plan.clients.push(Retail);
    assert_eq!(
        m.plan
            .schedule()
            .unwrap()
            .iter()
            .map(|s| s.client)
            .collect::<Vec<_>>(),
        [
            Cinnabar, Perlin, Retail, Perlin, Retail, Cinnabar, Retail, Cinnabar, Perlin
        ]
    );
    assert!(m.reduce().is_err());
    assert_eq!(
        compare(&[150., 151., 152.], &[99., 100., 101.])
            .unwrap()
            .verdict,
        Verdict::Win
    );
    assert_eq!(
        compare(&[150., 151., 100.], &[99., 100., 101.])
            .unwrap()
            .verdict,
        Verdict::Tie
    );
}
#[test]
fn every_settings_mismatch_suppresses_the_scene() {
    use Issue::*;
    for (field, value, issue) in [
        ("vertical_fov", json!(75), Fov),
        ("render_scale_percent", json!(99), RenderScale),
        ("entity_cap", json!(128), EntityCap),
        ("msaa_samples", json!(4), Msaa),
        ("vsync", json!(true), Vsync),
        ("width", json!(1280), Resolution),
        ("fps_cap", json!(120), FrameCap),
        ("granted_chunks", json!(8), Distance),
        ("dynamic_resolution", json!(true), RenderScale),
        ("frame_generation", json!(true), FrameGeneration),
        ("shaders", json!(true), Shaders),
    ] {
        let mut m = session();
        let mut v = serde_json::to_value(observation()).unwrap();
        v["settings"][field] = value;
        m.visits[1].observation = serde_json::from_value(v).unwrap();
        let r = m.reduce().unwrap();
        assert!(r.pairs.is_empty() && r.pooled.is_empty());
        assert_eq!(r.visits[1].gate.outcome, RunOutcome::Unmatched);
        assert_eq!(r.visits[1].gate.issues, [issue]);
    }
}
#[test]
fn optical_evidence_catches_silent_caps_and_missing_objects() {
    let mut obs = observation();
    let c = obs.census.as_mut().unwrap();
    c.visible_actors = 128;
    c.vertical_fov = 90;
    c.msaa_samples = 2;
    c.distance_probes[0] = false;
    c.render_scale_percent = 80;
    let g = ParityGateResult::check(Profile::Competitive1080, Scene::Armor200, &obs);
    assert_eq!(g.outcome, RunOutcome::Unmatched);
    assert_eq!(g.issues.len(), 5);
    obs.census = None;
    assert_eq!(
        ParityGateResult::check(Profile::Competitive1080, Scene::Armor200, &obs).issues,
        [Issue::MissingCensus]
    );
}
#[test]
fn both_instances_of_a_replayed_capture_are_invalid() {
    let mut m = session();
    m.visits[2].frames = m.visits[0].frames.clone();
    let r = m.reduce().unwrap();
    for i in [0, 2] {
        assert_eq!(r.visits[i].gate.issues, [Issue::Duplicate]);
    }
    assert!(r.pairs.is_empty());
}
#[test]
fn suspicious_traces_and_missing_files_override_unmatched() {
    use Issue::*;
    for (trace, wall, issue) in [
        (Some(vec![10.; 6000]), Some(60_000), Flatline),
        (Some([9., 11.].repeat(3000)), Some(60_000), Duplicate),
        (Some(vec![15., 16.]), Some(60_000), WallTime),
        (Some(vec![15., 16.]), Some(31), WindowLength),
        (None, Some(60_000), MissingTrace),
        (None, None, MissingClock),
    ] {
        let mut m = session();
        let v = &mut m.visits[0];
        v.observation.census = None;
        v.observation.wall_ms = wall;
        v.frames = trace.map(|ms| FrameIntervals::try_from(ms).unwrap());
        let r = m.reduce().unwrap();
        assert!(r.pairs.is_empty());
        assert_eq!(r.visits[0].gate.outcome, RunOutcome::Invalid);
        assert!(r.visits[0].gate.issues.contains(&issue));
    }
}
#[test]
fn badges_order_collectors_and_server_pin_are_checked() {
    let baseline = session();
    for change in [
        ("/provenance", json!("verified_lab")),
        ("/provenance", json!("community_verified")),
        ("/plan/suite/edition", json!("java")),
        ("/plan/suite/server_revision", json!("other")),
        ("/visits/0/slot/number", json!(2)),
        ("/plan/clients/0", json!("perlin")),
        ("/hardware/os", json!("macos")),
        ("/hardware/ram_gib", json!(0)),
    ] {
        let mut v = serde_json::to_value(&baseline).unwrap();
        *v.pointer_mut(change.0).unwrap() = change.1;
        assert!(
            serde_json::from_value::<Manifest>(v)
                .unwrap()
                .validate()
                .is_err()
        );
    }
}
#[test]
fn no_free_form_identity_or_settings_fields() {
    let baseline = serde_json::to_value(session()).unwrap();
    for pointer in [
        "/hardware",
        "/plan",
        "/visits/1/observation/settings",
        "/visits/0/observation/census",
        "",
    ] {
        let mut v = baseline.clone();
        v.pointer_mut(pointer).unwrap()["hostname"] = Value::from("private");
        assert!(serde_json::from_value::<Manifest>(v).is_err());
    }
    let mut v = baseline["hardware"].clone();
    v["cpu"] = json!("/Users/alice");
    assert!(serde_json::from_value::<HardwareProfile>(v).is_err());
}

fn workload(scene: Scene) -> Manifest {
    let mut m = session();
    m.plan.scenes = vec![scene];
    let rail = scene.rail();
    m.visits = m
        .plan
        .schedule()
        .unwrap()
        .into_iter()
        .map(|slot| {
            let mut obs = observation();
            obs.settings = Some(m.plan.profile.settings(scene));
            let c = obs.census.as_mut().unwrap();
            c.visible_actors = rail.actors;
            c.visible_nametags = rail.nametags;
            c.visible_items = rail.items;
            c.visible_particles = rail.particles;
            if rail.track == Track::Lod {
                c.detail_probes = [false; 4];
                c.image_diff_bp = Some(slot.number * 20);
                obs.settings.as_mut().unwrap().far_terrain = true;
            }
            if rail.join {
                obs.join_ms = Some(4100);
            }
            if let Some(speed) = slot.speed_bps {
                let demand = demanded_columns_per_sec(rail.render_distance, speed) as u32;
                obs.flight = Some(FlightObservation {
                    server_columns_per_s: demand * 2,
                    visible_columns: demand * 60,
                    min_complete_bp: 9900,
                    p99_visible_ms: 1000,
                });
            }
            let mut ms = vec![20.; 3000];
            ms[0] += f64::from(slot.number);
            Visit {
                slot,
                presentmon: None,
                observation: obs,
                frames: Some(FrameIntervals::try_from(ms).unwrap()),
            }
        })
        .collect();
    m
}

#[test]
fn full_detail_probes_and_memory_guard_cannot_be_bypassed() {
    let mut m = workload(Scene::Vista96Full);
    assert!(m.reduce().unwrap().pairs.len() == 1);
    for i in 0..4 {
        m.visits[i]
            .observation
            .census
            .as_mut()
            .unwrap()
            .detail_probes[i] = false;
    }
    m.visits[0]
        .observation
        .settings
        .as_mut()
        .unwrap()
        .streaming_memory_guard = true;
    m.visits[1]
        .observation
        .settings
        .as_mut()
        .unwrap()
        .far_terrain = true;
    let r = m.reduce().unwrap();
    assert!(r.pairs.is_empty());
    for v in &r.visits {
        assert!(v.gate.issues.contains(&Issue::Detail));
    }
    assert!(r.visits[0].gate.issues.contains(&Issue::MemoryGuard));
    assert!(r.visits[1].gate.issues.contains(&Issue::FarTerrain));
}
#[test]
fn lod_has_its_own_image_score_and_cannot_win_full_detail() {
    let mut m = workload(Scene::Vista96Lod);
    let r = m.reduce().unwrap();
    assert_eq!(r.lod[0].worst_image_diff_bp, 80);
    assert!(r.pairs.is_empty() && r.pooled.is_empty());
    m.visits[0]
        .observation
        .census
        .as_mut()
        .unwrap()
        .image_diff_bp = None;
    let r = m.reduce().unwrap();
    assert!(r.lod.is_empty());
    assert!(r.visits[0].gate.issues.contains(&Issue::ImageDiff));
}
#[test]
fn exactly_one_percent_short_is_allowed_and_drawn_counts_survive_rejection() {
    use Scene::*;
    for (scene, issue, count) in [
        (Mobs500, Issue::EntityCap, 495),
        (Armor200, Issue::Nametags, 198),
        (Items1024, Issue::Items, 1014),
        (Particles4000, Issue::Particles, 3960),
        (Particles8000, Issue::Particles, 7920),
    ] {
        let mut m = workload(scene);
        let set_count = |c: &mut OpticalCensusReport, n: u16| match scene {
            Mobs500 => c.visible_actors = n,
            Armor200 => c.visible_nametags = n,
            Items1024 => c.visible_items = n,
            _ => c.visible_particles = n,
        };
        set_count(m.visits[1].observation.census.as_mut().unwrap(), count);
        assert_eq!(m.reduce().unwrap().pairs.len(), 1);
        set_count(m.visits[1].observation.census.as_mut().unwrap(), count - 1);
        let r = m.reduce().unwrap();
        assert!(r.pairs.is_empty());
        assert_eq!(r.visits[1].gate.outcome, RunOutcome::Unmatched);
        assert!(r.visits[1].gate.issues.contains(&issue));
        assert_eq!(
            r.visits[1].observation.census,
            m.visits[1].observation.census
        );
    }
}
#[test]
fn generated_frames_fail_and_focus_loss_withholds_scores() {
    let mut m = session();
    m.visits[0].observation.generated_frames = Some(1);
    m.visits[1].observation.unfocused_frames = Some(1);
    m.visits[2].observation.generated_frames = None;
    let r = m.reduce().unwrap();
    assert!(r.pairs.is_empty());
    assert_eq!(r.visits[0].gate.outcome, RunOutcome::Invalid);
    assert_eq!(r.visits[1].gate.issues, [Issue::Unfocused]);
    assert_eq!(r.visits[2].gate.issues, [Issue::MissingFrameFlags]);
}
#[test]
fn flight_ladder_requires_optical_evidence_and_twice_the_demand() {
    close(demanded_columns_per_sec(96, 128), 1544.);
    close(demanded_columns_per_sec(96, 256), 3088.);
    let mut m = workload(Scene::Fly96);
    assert_eq!(m.visits.len(), 16);
    let r = m.reduce().unwrap();
    assert!(r.pairs.is_empty() && r.pooled.is_empty());
    assert_eq!(r.flights[0].max_sustainable_bps, Some(256));
    close(r.flights[0].visible_columns_per_sec.unwrap(), 3088.);
    m.visits[12]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .server_columns_per_s = 6175;
    m.visits[8]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .min_complete_bp = 9899;
    m.visits[4]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .p99_visible_ms = 1001;
    m.visits[0]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .visible_columns = 23_000;
    let r = m.reduce().unwrap();
    assert!(r.flights.iter().all(|l| l.steps[3].server_limited));
    assert_eq!(r.flights[0].max_sustainable_bps, Some(32));
    close(r.flights[0].visible_columns_per_sec.unwrap(), 23_000. / 60.);
    assert_eq!(r.flights[1].max_sustainable_bps, Some(128));
    assert!(r.flights[0].steps[0].frames.unwrap().p99_ms > 0.);
    m.visits[0].observation.flight = None;
    assert_eq!(m.reduce().unwrap().flights[0].max_sustainable_bps, None);
}
#[test]
fn all_flight_distances_expand_into_independent_ladders() {
    for (scene, rd) in [(Scene::Fly32, 32), (Scene::Fly64, 64), (Scene::Fly96, 96)] {
        assert_eq!(scene.rail().render_distance, rd);
        let m = workload(scene);
        let speeds: Vec<_> = m
            .visits
            .iter()
            .step_by(4)
            .map(|v| v.slot.speed_bps.unwrap())
            .collect();
        assert_eq!(speeds, [32, 64, 128, 256]);
    }
}
#[test]
fn cold_and_warm_joins_require_latency_and_never_decide_fps_wins() {
    for scene in [Scene::ColdJoin, Scene::WarmJoin] {
        let mut m = workload(scene);
        let r = m.reduce().unwrap();
        assert!(r.pairs.is_empty() && !r.pooled.is_empty());
        m.visits[1].observation.join_ms = None;
        assert_eq!(m.reduce().unwrap().visits[1].gate.issues, [Issue::JoinTime]);
    }
}

#[test]
fn flight_cannot_exceed_demand_by_more_than_one_strip() {
    let mut m = workload(Scene::Fly32);
    m.visits[0]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .visible_columns += 66;
    let r = m.reduce().unwrap();
    assert!(r.visits[0].gate.issues.contains(&Issue::FlightEvidence));
    assert!(r.flights.iter().all(|l| !l.steps[0].sustainable));
}

#[test]
fn exact_three_percent_is_a_win_in_both_directions() {
    let a = [61.8; 2];
    let b = [60.; 2];
    assert_eq!(compare(&a, &b).unwrap().verdict, Verdict::Win);
    assert_eq!(compare(&b, &a).unwrap().verdict, Verdict::Loss);
    assert_eq!(compare(&[61.799999; 2], &b).unwrap().verdict, Verdict::Tie);
}

#[test]
fn near_full_disc_cannot_hide_most_of_the_demand() {
    let mut m = workload(Scene::Fly96);
    for complete in [9900, 9960] {
        let flight = m.visits[0].observation.flight.as_mut().unwrap();
        flight.min_complete_bp = complete;
        flight.visible_columns = 101;
        let r = m.reduce().unwrap();
        assert!(r.visits[0].gate.issues.contains(&Issue::FlightEvidence));
        assert!(!r.flights[0].steps[0].sustainable);
    }
}
#[test]
fn two_seconds_of_lag_cannot_disqualify_the_faster_client() {
    for scene in [Scene::Fly96, Scene::Fly64] {
        let mut m = workload(scene);
        let strip = 2 * u32::from(scene.rail().render_distance) + 1;
        for v in &mut m.visits {
            if v.slot.client == Client::Perlin && v.slot.speed_bps == Some(32) {
                // Two seconds at 32 blocks/s leaves four leading strips unseen.
                let f = v.observation.flight.as_mut().unwrap();
                f.visible_columns -= 4 * strip;
                f.min_complete_bp = ((strip - 4) * 10_000 / strip) as u16;
                f.p99_visible_ms = 2000;
            }
        }
        let r = m.reduce().unwrap();
        assert_eq!(r.flights[0].max_sustainable_bps, Some(256), "{scene:?}");
        assert_eq!(r.flights[1].max_sustainable_bps, None);
        assert!(r.visits.iter().all(|v| v.gate.outcome == RunOutcome::Valid));
    }
}
#[test]
fn partial_final_disc_gets_a_full_disc_loss_allowance() {
    let mut m = workload(Scene::Fly96);
    // At 64 blocks/s, 46,320 columns span two discs. At 99%, allow 744 misses plus one strip.
    for (visible, outcome) in [(45_383, RunOutcome::Valid), (45_382, RunOutcome::Invalid)] {
        m.visits[4]
            .observation
            .flight
            .as_mut()
            .unwrap()
            .visible_columns = visible;
        assert_eq!(m.reduce().unwrap().visits[4].gate.outcome, outcome);
    }
}
#[test]
fn crossing_a_chunk_edge_allows_one_strip_of_rounding() {
    let mut m = workload(Scene::Fly96);
    m.visits[0].observation.wall_ms = Some(59_999);
    let f = m.visits[0].observation.flight.as_mut().unwrap();
    f.visible_columns += 192;
    f.min_complete_bp = 10000;
    assert_eq!(
        m.reduce().unwrap().visits[0].gate.outcome,
        RunOutcome::Valid
    );
    m.visits[0]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .visible_columns += 2;
    assert_eq!(
        m.reduce().unwrap().visits[0].gate.outcome,
        RunOutcome::Invalid
    );
}
#[test]
fn a_failed_step_breaks_the_ladder_for_that_client() {
    let mut m = workload(Scene::Fly32);
    m.visits[0]
        .observation
        .flight
        .as_mut()
        .unwrap()
        .p99_visible_ms = 1001;
    let r = m.reduce().unwrap();
    assert_eq!(r.flights[0].max_sustainable_bps, None);
    assert!(r.flights[0].steps.iter().all(|s| !s.sustainable));
    assert_eq!(r.flights[1].max_sustainable_bps, Some(256));
}
#[test]
fn missing_flight_observations_cannot_prove_a_server_limit() {
    let mut m = workload(Scene::Fly64);
    m.visits[0].observation.flight = None;
    let r = m.reduce().unwrap();
    assert!(
        r.flights
            .iter()
            .all(|l| !l.steps[0].server_limited && l.steps[0].frames.is_none())
    );
}
#[test]
fn timed_hud_depends_on_the_scene_and_census_states_stay_fixed() {
    let spec: toml::Value = toml::from_str(OPTICAL_CENSUS_TOML).unwrap();
    for &scene in Scene::ALL {
        assert_eq!(
            scene.timed_hud_visible(),
            matches!(scene, Scene::HudUi | Scene::Armor200),
            "{scene:?}"
        );
    }
    assert_eq!(
        spec.get("calibration_hud_visible")
            .and_then(toml::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        spec.get("nametag_hud_visible")
            .and_then(toml::Value::as_bool),
        Some(true)
    );
    let mut m = workload(Scene::Armor200);
    m.visits[0]
        .observation
        .census
        .as_mut()
        .unwrap()
        .visible_nametags = 128;
    assert_eq!(
        m.reduce().unwrap().visits[0].gate.outcome,
        RunOutcome::Unmatched
    );
    assert_eq!(workload(Scene::Vista12).reduce().unwrap().pairs.len(), 1);
}
#[test]
fn every_optical_feature_resolves_at_least_two_pixels_at_1080p() {
    let spec: toml::Value =
        toml::from_str(include_str!("../../../suites/v1/optical-census.toml")).unwrap();
    let widths = spec
        .get("detail_unit_blocks")
        .and_then(toml::Value::as_array)
        .unwrap();
    assert_eq!(widths.len(), SUITE.detail_chunks.len());
    let target = Profile::Competitive1080.settings(Scene::Vista96Full);
    let focal =
        f64::from(target.height) / 2. / (f64::from(target.vertical_fov).to_radians() / 2.).tan();
    for (distance, width) in SUITE.detail_chunks.into_iter().zip(widths) {
        assert!(focal * width.as_integer().unwrap() as f64 / (16. * f64::from(distance)) >= 2.);
    }
}
