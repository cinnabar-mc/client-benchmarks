use bench_schema::*;

fn result(case: ServerCase) -> ServerBenchmarkResult {
    let bds = case == ServerCase::GenBds;
    ServerBenchmarkResult {
        generator_mode: None,
        tick_source: None,
        comparable: None,
        cpu_below_resolution: false,
        implementation: if bds {
            ServerImplementation::Bds
        } else {
            ServerImplementation::Unastar
        },
        revision: if bds {
            SUITE.bedrock_version.clone()
        } else {
            SUITE.server_revision.clone()
        },
        hardware: ServerHardware {
            os: Platform::Linux,
            cpu: Cpu::Other,
            logical_cpus: 8,
            ram_gib: 32,
        },
        case,
        seed: SERVER_SUITE.seed,
        wall_ms: 2_000,
        cpu_ms: 8_000,
        peak_rss_bytes: 123456789,
        chunks: None,
        pipeline: Pipeline {
            lighting: true,
            saved_to_tmpfs: false,
            entity_spawning: true,
        },
        parity: None,
        players: None,
        mobs: None,
        worst_tick_ms: Some(81),
        tnt: None,
    }
}

#[test]
fn generation_matches_square_workloads_and_distinguishes_cpu_from_wall_time() {
    assert_eq!(SERVER_SUITE.seed, 8500081009970950196);
    for (case, n) in [
        (ServerCase::Gen101, 10201),
        (ServerCase::Gen301, 90601),
        (ServerCase::GenBds, 10201),
    ] {
        let mut sample = result(case);
        sample.chunks = Some(n);
        sample.parity = Some(ParityDigest {
            chunks: 7500,
            exact_matches: 7425,
        });
        let rates = sample.reduce().unwrap();
        assert_eq!(rates.chunks_per_s, Some(f64::from(n) / 2.));
        assert_eq!(rates.chunks_per_cpu_s, Some(f64::from(n) / 8.));
        assert_eq!(rates.exact_match_pct, Some(99.));
        sample.parity.as_mut().unwrap().chunks = 7499;
        assert!(sample.reduce().is_err());
        sample.parity.as_mut().unwrap().chunks = 7500;
        sample.parity.as_mut().unwrap().exact_matches = 7501;
        assert!(sample.reduce().is_err());
        sample.parity.as_mut().unwrap().exact_matches = 7500;
        sample.chunks = Some(42);
        assert!(sample.reduce().is_err());
    }
}
#[test]
fn server_workloads_require_matching_parameters() {
    use ServerCase::*;
    assert_eq!(SERVER_SUITE.cases.len(), 8);
    let mut spread = result(Spread100);
    spread.players = Some(100);
    assert!(spread.reduce().is_ok());
    spread.players = Some(99);
    assert!(spread.reduce().is_err());
    for n in [500, 1000, 2000, 1001] {
        let mut sample = result(Mobs);
        sample.mobs = Some(n);
        assert_eq!(sample.reduce().is_ok(), n != 1001);
    }
    for case in [StreamStored, StreamFresh] {
        let mut sample = result(case);
        sample.chunks = Some(128);
        assert_eq!(sample.reduce().unwrap().chunks_per_s, Some(64.));
        sample.seed += 1;
        assert!(sample.reduce().is_err());
    }
}
#[test]
fn tnt_requires_the_entire_cube_and_clear_time() {
    let mut sample = result(ServerCase::Tnt10164);
    sample.tnt = Some(TntResult {
        dimensions: [22, 21, 22],
        blocks_destroyed: 52171,
        leftover_tnt: 0,
        total_clear_ms: 1845,
    });
    assert!(sample.reduce().is_ok());
    sample.tnt.as_mut().unwrap().leftover_tnt = 10165;
    assert!(sample.reduce().is_err());
    sample.tnt.as_mut().unwrap().leftover_tnt = 1;
    sample.worst_tick_ms = None;
    assert!(sample.reduce().is_err());
}

#[test]
fn tick_workloads_need_measured_tick_time() {
    for case in [ServerCase::Mobs, ServerCase::Spread100] {
        let mut s = result(case);
        if case == ServerCase::Mobs {
            s.mobs = Some(500);
        } else {
            s.players = Some(100);
        }
        for tick in [None, Some(0)] {
            s.worst_tick_ms = tick;
            assert!(s.reduce().is_err());
        }
    }
}
#[test]
fn server_evidence_requires_implementation_revision_and_hardware() {
    let mut sample = result(ServerCase::StreamStored);
    sample.chunks = Some(42);
    for field in ["implementation", "revision", "hardware"] {
        let mut v = serde_json::to_value(&sample).unwrap();
        v.as_object_mut().unwrap().remove(field);
        assert!(serde_json::from_value::<ServerBenchmarkResult>(v).is_err());
    }
}

#[test]
fn server_hardware_and_revisions_are_constrained() {
    let mut sample = result(ServerCase::Mobs);
    sample.mobs = Some(1000);
    assert_eq!(sample.reduce().unwrap().worst_tick_ms, Some(81));
    sample.hardware.logical_cpus = 0;
    assert!(sample.reduce().is_err());
    sample.hardware.logical_cpus = 8;
    sample.revision = "/Users/private".into();
    assert!(sample.reduce().is_err());
}

#[test]
fn short_streams_distinguish_unresolved_cpu_and_invalid_counters() {
    let mut s = result(ServerCase::StreamFresh);
    s.chunks = Some(25);
    s.wall_ms = 4;
    s.worst_tick_ms = None;
    s.cpu_ms = 0;
    assert!(s.reduce().is_err());
    s.cpu_below_resolution = true;
    assert_eq!(s.reduce().unwrap().chunks_per_cpu_s, None);
    s.cpu_ms = 10;
    assert!(s.reduce().is_err());
}

#[test]
fn reject_wrong_timing_sources_and_comparable_fallbacks() {
    let mut s = result(ServerCase::Mobs);
    s.mobs = Some(500);
    s.tick_source = Some(TickSource::BdsPacedInterval);
    assert!(s.reduce().is_err());
    s.tick_source = Some(TickSource::UnastarProcessingMspt);
    for mode in [
        GeneratorMode::UnastarStandaloneBds,
        GeneratorMode::UnastarPlainsFallback,
    ] {
        s.generator_mode = Some(mode);
        s.comparable = Some(true);
        assert!(s.reduce().is_err());
        s.comparable = Some(false);
        assert!(s.reduce().is_ok());
    }
}
