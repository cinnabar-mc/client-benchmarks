use bench_schema::{SERVER_SUITE, ServerBenchmarkResult, ServerCase, ServerSuite};
use clap::Parser;

#[derive(Parser)]
struct Cli {
    #[command(flatten)]
    options: bench_server::Options,
}

#[test]
fn every_catalog_case_is_selectable_and_the_seed_round_trips() {
    let suite: ServerSuite =
        toml::from_str(include_str!("../../../suites/v1/server.toml")).unwrap();
    assert_eq!(suite.seed, 8500081009970950196);
    assert_eq!(suite.parity_chunks, 7500);
    assert_eq!(suite.mob_counts, [500, 1000, 2000]);
    assert_eq!(suite.cases, SERVER_SUITE.cases);
    for case in suite.cases {
        let name = serde_json::to_value(case).unwrap();
        Cli::try_parse_from(["runner", "--case", name.as_str().unwrap(), "--out", "new"]).unwrap();
    }
}

#[test]
fn invalid_workloads_fail_before_starting_a_server() {
    for args in [
        ["--case", "mobs", "--mobs", "501"],
        ["--case", "gen_bds", "--implementation", "unastar"],
        ["--case", "stream_stored", "--mobs", "500"],
    ] {
        let cli = Cli::parse_from(["runner", "--out", "unused"].into_iter().chain(args));
        assert!(bench_server::run(cli.options).is_err());
    }
}

#[test]
fn a_local_mob_run_reopens_as_a_standalone_schema_result() {
    let Some(exe) = std::env::var_os("BENCH_TEST_UNASTAR") else {
        eprintln!("missing fixture BENCH_TEST_UNASTAR");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("measurement");
    let cli = Cli::parse_from([
        "runner",
        "--case",
        "mobs",
        "--mobs",
        "500",
        "--ticks",
        "1",
        "--work-dir",
        tmp.path().to_str().unwrap(),
        "--unastar",
        exe.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
    ]);
    bench_server::run(cli.options).unwrap();
    let sample: ServerBenchmarkResult =
        serde_json::from_slice(&std::fs::read(dir.join("result.json")).unwrap()).unwrap();
    assert_eq!(sample.case, ServerCase::Mobs);
    assert_eq!(sample.mobs, Some(500));
    assert!(sample.reduce().is_ok());
    assert_eq!(
        sample.tick_source,
        Some(bench_schema::TickSource::UnastarProcessingMspt)
    );
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["window"]["ticks"], 1);
    assert!(dir.join("report.html").is_file());
    if sample.comparable == Some(false) {
        assert_eq!(report["complete"], false);
        assert!(
            std::fs::read_to_string(dir.join("report.html"))
                .unwrap()
                .contains("Non-comparable")
        );
    }
}

#[cfg(unix)]
#[test]
fn failed_launch_leaves_output_free_for_retry() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().unwrap();
    let out = root.path().join("failed");
    let server = root.path().join("bedrock_server");
    std::fs::write(&server, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o700)).unwrap();
    let cli = Cli::parse_from([
        "runner",
        "--case",
        "mobs",
        "--implementation",
        "bds",
        "--bds",
        server.to_str().unwrap(),
        "--out",
        out.to_str().unwrap(),
    ]);
    assert!(bench_server::run(cli.options).is_err());
    assert!(!out.exists());
}

#[test]
fn bds_one_tick_is_a_paced_interval() {
    let Some(exe) = std::env::var_os("BENCH_TEST_BDS") else {
        eprintln!("missing fixture BENCH_TEST_BDS");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("one");
    let cli = Cli::parse_from([
        "runner",
        "--case",
        "mobs",
        "--mobs",
        "500",
        "--ticks",
        "1",
        "--implementation",
        "bds",
        "--bds",
        exe.to_str().unwrap(),
        "--out",
        dir.to_str().unwrap(),
        "--timeout",
        "45",
    ]);
    bench_server::run(cli.options).unwrap();
    let sample: ServerBenchmarkResult =
        serde_json::from_slice(&std::fs::read(dir.join("result.json")).unwrap()).unwrap();
    assert_eq!(
        sample.tick_source,
        Some(bench_schema::TickSource::BdsPacedInterval)
    );
    assert!(sample.reduce().is_ok());
    let report: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.join("report.json")).unwrap()).unwrap();
    assert_eq!(report["window"]["ticks"], 1);
    assert!(report["window"].get("over_50_ms").is_none());
    let html = std::fs::read_to_string(dir.join("report.html")).unwrap();
    assert!(html.contains("BDS paced tick intervals"));
    assert!(!html.contains("processing ticks over"));
}
