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
    let s = Profile::Competitive1080.settings();
    Observation {
        wall_ms: Some(60_000),
        settings: Some(s),
        census: Some(OpticalCensusReport {
            vertical_fov: s.vertical_fov,
            render_scale_percent: s.render_scale_percent,
            visible_actors: s.entity_cap,
            msaa_samples: s.msaa_samples,
            towers_visible: [true; 3],
        }),
        join_ms: None,
    }
}
fn session() -> Manifest {
    let plan = Plan {
        suite: SUITE.clone(),
        profile: Profile::Competitive1080,
        collector: Collector::Presentmon,
        clients: vec![Client::Cinnabar, Client::Perlin],
        scenes: vec![Scene::Vista],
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
    assert_eq!(SUITE.scenes.len(), 8);
    for s in &SUITE.scenes {
        assert_eq!(s.rail().id, *s);
    }
    assert_eq!(Profile::Competitive1440.settings().height, 1440);
    assert_eq!(Profile::Competitive1080.settings().height, 1080);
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
        i64::from(Profile::Competitive1080.settings().entity_cap)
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
    c.towers_visible[2] = false;
    c.render_scale_percent = 80;
    let g = ParityGateResult::check(Profile::Competitive1080, &obs);
    assert_eq!(g.outcome, RunOutcome::Unmatched);
    assert_eq!(g.issues.len(), 5);
    obs.census = None;
    assert_eq!(
        ParityGateResult::check(Profile::Competitive1080, &obs).issues,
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
