use bench_schema::*;
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Command, Output},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_client-benchmarks"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}
fn ok(dir: &Path, args: &[&str]) -> String {
    let result = run(dir, args);
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    String::from_utf8(result.stdout).unwrap()
}
fn read_json(dir: &Path, args: &[&str]) -> Value {
    serde_json::from_str(&ok(dir, args)).unwrap()
}

fn setup(dir: &Path, collector: Collector) {
    let name = serde_json::to_value(collector).unwrap();
    ok(
        dir,
        &[
            "plan",
            "--clients",
            "cinnabar,perlin",
            "--scenes",
            "armor_200",
            "--collector",
            name.as_str().unwrap(),
            "--out",
            "input",
        ],
    );
    let root = dir.join("input");
    let hw = HardwareProfile {
        os: collector.platform(),
        cpu: Cpu::Other,
        gpu: Gpu::Other,
        ram_gib: 32,
        refresh_hz: 144,
    };
    fs::write(root.join("hardware.json"), serde_json::to_vec(&hw).unwrap()).unwrap();
    let plan: Plan = serde_json::from_slice(&fs::read(root.join("plan.json")).unwrap()).unwrap();
    let target: Value =
        serde_json::from_slice(&fs::read(root.join("target-armor_200.json")).unwrap()).unwrap();
    let obs = json!({"wall_ms":60000,"generated_frames":0,"unfocused_frames":0,"settings":target,"census":{
        "vertical_fov":70,"render_scale_percent":100,"msaa_samples":1,"visible_actors":200,
        "visible_nametags":200,"visible_items":0,"visible_particles":0,
        "distance_probes":[true,false,false,false],"detail_probes":[true,false,false,false]}});
    for slot in plan.schedule().unwrap() {
        let sub = root.join(slot.id());
        fs::write(
            sub.join("observation.json"),
            serde_json::to_vec(&obs).unwrap(),
        )
        .unwrap();
        let ms = if slot.client == Client::Cinnabar {
            20
        } else {
            15
        };
        let mut values = vec![ms; 60000 / ms];
        values[0] += usize::from(slot.number);
        let (file, contents) = match collector {
            Collector::Presentmon => (
                "presentmon.csv",
                format!(
                    "Application,MsBetweenPresents,FrameType\n{}",
                    values
                        .iter()
                        .map(|v| format!("PRIVATE,{v},Application\n"))
                        .collect::<String>()
                ),
            ),
            Collector::Mangohud => (
                "mangohud.csv",
                format!(
                    "os,cpu,gpu,ram,kernel,driver,cpuscheduler\nLinux,PRIVATE,PRIVATE,16,PRIVATE,PRIVATE,PRIVATE\nfps,frametime\n{}",
                    values
                        .iter()
                        .map(|v| format!("9999,{v}\n"))
                        .collect::<String>()
                ),
            ),
            Collector::MetalHud => (
                "metal.log",
                format!(
                    "PRIVATE metal-HUD: 1,0,0{}",
                    values.iter().map(|v| format!(",{v},5")).collect::<String>()
                ),
            ),
        };
        fs::write(sub.join(file), contents).unwrap();
        if slot.number == 1 {
            fs::write(sub.join("performance.txt"),"Cinnabar performance report\n[Hardware]\nCPU: PRIVATE\n[Last 60 seconds]\nFPS: 9999 average\nGPU: 10.25 ms median | 11.40 ms p99\nSlowest stages (mean per frame): actor_preparation 3.55 ms").unwrap();
        }
    }
}

#[test]
fn attachments_are_opt_in_redacted_and_cannot_change_a_score() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    setup(root, Collector::Presentmon);
    ok(root, &["run", "input", "--out", "bare.cbench.zip"]);
    ok(
        root,
        &["run", "input", "--diagnostics", "--out", "with.cbench.zip"],
    );
    assert_eq!(
        ok(root, &["reduce", "bare.cbench.zip"]),
        ok(root, &["reduce", "with.cbench.zip"])
    );
    assert_eq!(
        read_json(root, &["inspect", "bare.cbench.zip"])["diagnostics"],
        json!({})
    );
    let view = read_json(root, &["inspect", "with.cbench.zip"]);
    assert_eq!(view["diagnostics"]["1"]["actor_preparation"], 3.55);
    let mut zip = ZipArchive::new(fs::File::open(root.join("with.cbench.zip")).unwrap()).unwrap();
    assert_eq!(zip.len(), 2);
    for name in [
        "manifest.json",
        "diagnostics/01-cinnabar-armor_200/cinnabar_perf_report.json",
    ] {
        let mut text = String::new();
        zip.by_name(name)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        for private in ["PRIVATE", "9999", "performance.txt"] {
            assert!(!text.contains(private));
        }
    }
    ok(root, &["report", "with.cbench.zip", "--out", "result.html"]);
    let html = fs::read_to_string(root.join("result.html")).unwrap();
    for text in [
        "Where each client loses",
        "<details id=diagnostic-1>",
        "actor_preparation",
        "Perlin +",
        "3.55 ms",
    ] {
        assert!(html.contains(text));
    }
    for text in ["PRIVATE", "9999", "<script", "http://", "https://"] {
        assert!(!html.contains(text));
    }
}

#[test]
fn mac_and_linux_use_external_intervals_only() {
    for collector in [Collector::MetalHud, Collector::Mangohud] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        setup(root, collector);
        ok(root, &["run", "input", "--out", "result.cbench.zip"]);
        let v = read_json(root, &["reduce", "result.cbench.zip"]);
        let result = &v["results"]["pairs"][0]["result"];
        assert_eq!(result["verdict"], "loss");
        assert!((result["left_median_fps"].as_f64().unwrap() - 50.).abs() < 0.01);
    }
}

#[test]
fn partial_plan_keeps_failures_and_cannot_claim_a_win() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    setup(root, Collector::Presentmon);
    fs::remove_file(root.join("input/03-perlin-armor_200/presentmon.csv")).unwrap();
    ok(root, &["run", "input", "--out", "result.cbench.zip"]);
    let v = read_json(root, &["reduce", "result.cbench.zip"]);
    assert_eq!(v["results"]["visits"][2]["gate"]["outcome"], "invalid");
    assert_eq!(v["results"]["pairs"], json!([]));
}

#[test]
fn unexpected_archive_members_and_identity_fields_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    setup(root, Collector::Presentmon);
    ok(root, &["run", "input", "--out", "out.zip"]);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.join("out.zip"))
        .unwrap();
    let mut zip = ZipWriter::new_append(file).unwrap();
    zip.start_file("notes.txt", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"PRIVATE").unwrap();
    zip.finish().unwrap();
    assert!(!run(root, &["inspect", "out.zip"]).status.success());
    fs::write(
        root.join("input/hardware.json"),
        r#"{"hostname":"PRIVATE"}"#,
    )
    .unwrap();
    assert!(
        !run(root, &["run", "input", "--out", "unsafe.zip"])
            .status
            .success()
    );
    assert!(!root.join("unsafe.zip").exists());
}

#[test]
fn demo_is_reproducible_and_separates_lod_flights_and_fps() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    ok(root, &["demo", "--out", "sample.zip"]);
    let v = read_json(root, &["reduce", "sample.zip"]);
    assert_eq!(v["synthetic"], true);
    assert_eq!(v["results"]["lod"].as_array().unwrap().len(), 2);
    assert_eq!(v["results"]["flights"][0]["max_sustainable_bps"], 64);
    assert_eq!(v["results"]["pairs"].as_array().unwrap().len(), 4);
    ok(root, &["report", "sample.zip", "--out", "result.html"]);
    let report = fs::read_to_string(root.join("result.html")).unwrap();
    for text in [
        "Synthetic example",
        "LOD track",
        "Chunk loading",
        "Server limited",
        "Cinnabar diagnostics",
    ] {
        assert!(report.contains(text));
    }
}

#[test]
fn planning_pins_local_server_and_capture_refuses_overwrite() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    setup(root, Collector::Presentmon);
    let server = fs::read_to_string(root.join("input/server/unastar.toml")).unwrap();
    assert!(server.contains("max_chunk_radius = 12"));
    assert!(server.contains(&SUITE.endpoint) && server.contains(&SUITE.transport));
    let file = root.join("input/01-cinnabar-armor_200/presentmon.csv");
    let before = fs::read(&file).unwrap();
    assert!(
        !run(
            root,
            &["capture", "input", "--visit", "1", "--pid", "12345"]
        )
        .status
        .success()
    );
    assert_eq!(fs::read(file).unwrap(), before);
}

/// Client order of a one-scene plan created with the given extra arguments.
fn planned_order(args: &[&str]) -> Vec<Client> {
    let dir = tempfile::tempdir().unwrap();
    let base = ["plan", "--scenes", "vista_12", "--out", "input"];
    ok(dir.path(), &[&base, args].concat());
    let plan = fs::read(dir.path().join("input/plan.json")).unwrap();
    let plan: Plan = serde_json::from_slice(&plan).unwrap();
    let slots = plan.schedule().unwrap();
    slots.iter().map(|slot| slot.client).collect()
}

#[test]
fn default_plan_compares_cinnabar_and_perlin() {
    use Client::*;
    assert_eq!(planned_order(&[]), [Cinnabar, Perlin, Perlin, Cinnabar]);
}

#[test]
fn with_retail_adds_retail_once() {
    use Client::*;
    let square = [
        Cinnabar, Perlin, Retail, Perlin, Retail, Cinnabar, Retail, Cinnabar, Perlin,
    ];
    let all = "cinnabar,perlin,retail";
    for args in [
        &["--with-retail"][..],
        &["--clients", all],
        &["--clients", all, "--with-retail"],
    ] {
        assert_eq!(planned_order(args), square, "{args:?}");
    }
}

#[test]
fn explicit_clients_override_the_default() {
    use Client::*;
    assert_eq!(
        planned_order(&["--clients", "retail,cinnabar"]),
        [Retail, Cinnabar, Cinnabar, Retail]
    );
    assert_eq!(
        planned_order(&["--clients", "perlin", "--with-retail"]),
        [Perlin, Retail, Retail, Perlin]
    );
}

fn report_from_input(root: &Path) -> String {
    ok(
        root,
        &["run", "input", "--diagnostics", "--out", "sample.zip"],
    );
    ok(root, &["report", "sample.zip", "--out", "report.html"]);
    fs::read_to_string(root.join("report.html")).unwrap()
}

#[test]
fn custom_runs_disclose_provenance_and_link_the_expandable_visit() {
    let tmp = tempfile::tempdir().unwrap();
    setup(tmp.path(), Collector::Presentmon);
    let html = report_from_input(tmp.path());
    assert!(html.contains("self-reported, not verified"));
    assert!(html.contains("<details id=diagnostic-1>"));
}

#[test]
fn visit_log_shows_actual_rd_independently_of_census() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    setup(root, Collector::Presentmon);
    for i in [2, 3] {
        let path = root.join(format!("input/{i:02}-perlin-armor_200/observation.json"));
        let mut obs: Observation = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        if i == 2 {
            obs.settings.as_mut().unwrap().granted_chunks = 7;
            obs.census = None;
        } else {
            obs.settings = None;
        }
        fs::write(path, serde_json::to_vec(&obs).unwrap()).unwrap();
    }
    let html = report_from_input(root);
    assert!(html.contains("<td>7<td colspan=4>Missing census"));
    assert!(html.contains("<td>—<td>200<td>200<td>0<td>0"));
}

#[test]
fn presentmon_metadata_is_redacted_counted_and_checked() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    setup(root, Collector::Presentmon);
    let path = root.join("input/01-cinnabar-armor_200/presentmon.csv");
    let mut csv = String::from(
        "FrameType,MsBetweenPresents,PresentMode,SyncInterval,MsUntilDisplayed\nNA,0,Other,0,NA\n",
    );
    csv.push_str("Application,20.5,Composed: Flip,1,NA\n");
    csv.push_str(&"Application,20,PRIVATE,0,NA\n".repeat(749));
    csv.push_str(&"Application,20,Hardware: Independent Flip,0,8.4\n".repeat(2250));
    fs::write(path, csv).unwrap();
    let html = report_from_input(root);
    let result = read_json(root, &["reduce", "sample.zip"]);
    let first = &result["results"]["visits"][0];
    assert_eq!(first["dropped_pct"], 25.);
    assert_eq!(first["gate"]["outcome"], "unmatched");
    assert_eq!(first["presentmon"]["sync_intervals"], json!([0, 1]));
    assert!(result["results"]["pairs"].as_array().unwrap().is_empty());
    for text in [
        "25.00%",
        "Composed: Flip",
        "Hardware: Independent Flip",
        "SyncInterval",
        "VSync",
    ] {
        assert!(html.contains(text), "{text}");
    }
    assert!(!html.contains("PRIVATE") && !result.to_string().contains("PRIVATE"));
}

#[test]
fn excess_archive_entries_are_rejected_before_the_manifest() {
    let tmp = tempfile::tempdir().unwrap();
    let mut zip = ZipWriter::new(fs::File::create(tmp.path().join("bad.zip")).unwrap());
    zip.start_file("manifest.json", SimpleFileOptions::default())
        .unwrap();
    zip.write_all(b"malformed").unwrap();
    for i in 0..512 {
        zip.start_file(format!("{i}.txt"), SimpleFileOptions::default())
            .unwrap();
    }
    zip.finish().unwrap();
    let result = run(tmp.path(), &["inspect", "bad.zip"]);
    assert!(
        String::from_utf8(result.stderr)
            .unwrap()
            .contains("too many bundle members")
    );
}

#[test]
fn plans_name_confirmed_limits_and_what_the_operator_does() {
    let dir = tempfile::tempdir().unwrap();
    let plan = |clients: &str, scenes: &str| {
        let args = [
            "plan",
            "--collector",
            "presentmon",
            "--clients",
            clients,
            "--scenes",
            scenes,
        ];
        ok(dir.path(), &args)
    };
    let text = plan("cinnabar,perlin", "armor_200,hud_ui");
    assert!(
        text.contains("Limit · Cinnabar · Draws at most 128 name tags"),
        "{text}"
    );
    assert!(
        text.contains("Operator · Press the inventory key every five seconds"),
        "{text}"
    );
    // Another client's limit says nothing about these two.
    assert!(!plan("perlin,retail", "armor_200").contains("Limit ·"));
}

#[test]
fn stages_and_recordings_check_their_inputs_before_starting_anything() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    fs::write(root.join("server"), "").unwrap();
    fs::create_dir(root.join("data")).unwrap();
    let runtime = [
        "--unastar",
        "./server",
        "--game-data",
        "data",
        "--java-jar",
        "server",
    ];
    let fail = |args: &[&str], expected: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_client-benchmarks"))
            .args(args)
            .current_dir(root)
            .env_remove("UNASTAR_SERVER")
            .env_remove("UNASTAR_BDS_DIR")
            .env("PATH", "")
            .env_remove("UNASTAR_JAVA_SERVER_JAR")
            .output()
            .unwrap();
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && error.contains(expected),
            "{args:?}: {error}"
        );
    };
    fail(&["prepare", "--worlds", "worlds"], "set UNASTAR_SERVER");
    fail(
        &["prepare", "--worlds", "worlds", "--unastar", "missing"],
        "--unastar does not exist",
    );
    fail(
        &["prepare", "--worlds", "worlds", "--unastar", "./server"],
        "set UNASTAR_BDS_DIR",
    );
    fail(
        &["prepare", "--worlds", "worlds", "--scenes", "vista_13"],
        "vista_13",
    );
    ok(
        root,
        &[
            "plan",
            "--collector",
            "presentmon",
            "--scenes",
            "overdraw",
            "--out",
            "input",
        ],
    );
    let serve = ["serve", "input", "--worlds", "worlds", "--visit"];
    fail(
        &[&serve[..], &["9"], &runtime].concat(),
        "unknown visit number",
    );
    fail(
        &[&serve[..], &["1"], &runtime].concat(),
        "prepare --scenes overdraw",
    );
    let record = [
        "record",
        "--worlds",
        "worlds",
        "--out",
        "videos",
        "--checkout",
    ];
    fail(&[&record[..], &["none"], &runtime].concat(), "--checkout");
    fail(
        &[&record[..], &["data"], &runtime].concat(),
        "cinnabar not found",
    );
    fail(
        &[&record[..], &["data", "--speed", "33"], &runtime].concat(),
        "flight speeds",
    );
    fail(
        &[&record[..], &["data", "--seconds", "90"], &runtime].concat(),
        "5..=60",
    );
    assert!(!root.join("videos").exists());
}

/// Write an executable script from another process, so that no parallel test keeps it busy.
#[cfg(unix)]
fn script(path: &Path, text: &str) {
    let mut writer = Command::new("sh")
        .args(["-c", "cat > \"$0\" && chmod +x \"$0\""])
        .arg(path)
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = writer.stdin.take().unwrap();
    input.write_all(text.as_bytes()).unwrap();
    drop(input);
    assert!(writer.wait().unwrap().success());
}

#[cfg(unix)]
#[test]
fn an_interrupted_build_stops_its_server_and_removes_its_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let pid = root.join("pid");
    // It takes players but never answers a command.
    script(
        &root.join("server"),
        &format!(
            "#!/bin/sh\necho 't INFO unastar::server::runtime: Server ready'\n\
             echo $$ > '{0}.new'; mv '{0}.new' '{0}'\nexec sleep 60\n",
            pid.display()
        ),
    );
    fs::create_dir(root.join("data")).unwrap();
    let args = [
        "prepare",
        "--scenes",
        "hud_ui",
        "--worlds",
        "worlds",
        "--unastar",
        "./server",
        "--game-data",
        "data",
        "--java-jar",
        "server",
    ];
    let mut build = Command::new(env!("CARGO_BIN_EXE_client-benchmarks"))
        .args(args)
        .current_dir(root)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    while !pid.exists() {
        assert!(start.elapsed().as_secs() < 20);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let server = fs::read_to_string(&pid).unwrap();
    let kill = |signal: &str, pid: &str| {
        let kill = Command::new("kill").args([signal, pid.trim()]).output();
        kill.unwrap().status.success()
    };
    assert!(kill("-INT", &build.id().to_string()));
    let status = build.wait().unwrap();
    let alive = kill("-0", &server);
    if alive {
        kill("-KILL", &server);
    }
    assert!(!alive, "the server still runs");
    let mut error = String::new();
    build.stderr.unwrap().read_to_string(&mut error).unwrap();
    assert!(
        !status.success() && error.contains("interrupted"),
        "{error}"
    );
    let left: Vec<_> = fs::read_dir(root.join("worlds"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(left, ["hud_ui.log"]);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_starts_a_served_scene_with_a_new_mangohud_log() {
    use std::{io::BufRead, thread::sleep, time::Duration};
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    setup(root, Collector::Mangohud);
    fs::create_dir(root.join("logs")).unwrap();
    let enter = |phase: &str| {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
        let state = json!({
            "attempt": 1, "visit": 1, "phase": phase, "beat_ms": now, "started_ms": now,
        });
        // In place, as replacing a file can wait for the disk.
        let mut file = fs::File::options();
        file.create(true).truncate(false).write(true);
        let mut file = file.open(root.join("input/server/stage.json")).unwrap();
        write!(file, "{state:<160}").unwrap();
    };
    enter("ready");
    let mut capture = Command::new(env!("CARGO_BIN_EXE_client-benchmarks"))
        .args(["capture", "input", "--visit", "1"])
        .args(["--mangohud-logs", "logs"])
        .current_dir(root)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut output = std::io::BufReader::new(capture.stdout.take().unwrap());
    let mut text = String::new();
    output.read_line(&mut text).unwrap();
    assert!(text.contains("Start logging"), "{text}");
    let request = root.join("input/server/start-request");
    assert!(!request.exists());
    fs::write(root.join("logs/game.csv"), "os,cpu\n").unwrap();
    for _ in 0..500 {
        if request.exists() {
            break;
        }
        sleep(Duration::from_millis(10));
    }
    assert!(request.exists());
    enter("running");
    output.read_to_string(&mut text).unwrap();
    assert!(capture.wait().unwrap().success(), "{text}");
    assert!(
        text.contains("game.csv") && text.contains("mangohud.csv"),
        "{text}"
    );
}
