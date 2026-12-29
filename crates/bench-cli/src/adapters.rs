use crate::{bundle::Bundle, capture};
use anyhow::{Context, Result, ensure};
use bench_schema::*;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::Path,
    process::Command,
    time::{Duration, Instant},
};

/// The operator drives the shipping build. An adapter can only describe a visit and read post-run evidence.
trait Adapter {
    fn edition(&self) -> Edition {
        Edition::Bedrock
    }
    fn instructions(&self) -> &'static str;
    fn diagnostic(&self, _dir: &Path) -> Result<Option<DiagnosticStageReport>> {
        Ok(None)
    }
}

struct Cinnabar;
struct Perlin;
struct Retail;
impl Adapter for Cinnabar {
    fn instructions(&self) -> &'static str {
        "Use the release build without mods. Copy the performance report only after capture stops."
    }
    fn diagnostic(&self, dir: &Path) -> Result<Option<DiagnosticStageReport>> {
        let path = dir.join("performance.txt");
        if !path.try_exists()? {
            return Ok(None);
        }
        let input = fs::read_to_string(path)?;
        Ok(Some(
            DiagnosticStageReport::redact(&input).map_err(anyhow::Error::msg)?,
        ))
    }
}
impl Adapter for Perlin {
    fn instructions(&self) -> &'static str {
        "Use the release build. Disable extra packs and verify the uncapped profile."
    }
}
impl Adapter for Retail {
    fn instructions(&self) -> &'static str {
        "Use Retail Bedrock. Verify local NetherNet join and camera response before recording."
    }
}

fn adapter(client: Client) -> &'static dyn Adapter {
    match client {
        Client::Cinnabar => &Cinnabar,
        Client::Perlin => &Perlin,
        Client::Retail => &Retail,
    }
}

fn capture_file(collector: Collector) -> &'static str {
    match collector {
        Collector::MetalHud => "metal.log",
        Collector::Presentmon => "presentmon.csv",
        Collector::Mangohud => "mangohud.csv",
    }
}

fn write_json(path: &Path, data: &impl serde::Serialize) -> Result<()> {
    serde_json::to_writer_pretty(File::create_new(path)?, data)?;
    Ok(())
}

pub fn plan(plan: &Plan, out: Option<&Path>) -> Result<()> {
    let slots = plan.schedule().map_err(anyhow::Error::msg)?;
    if let Some(dir) = out {
        fs::create_dir(dir).context("choose a fresh input directory under an existing parent")?;
        write_json(&dir.join("plan.json"), plan)?;
        let max_rd = plan
            .scenes
            .iter()
            .map(|scene| scene.rail().render_distance)
            .max()
            .context("no scenes")?;
        let server = dir.join("server");
        fs::create_dir(&server)?;
        fs::write(
            server.join("unastar.toml"),
            format!(
                "[server]\ntransport = \"{}\"\nbind_address = \"{}\"\nmax_chunk_radius = {max_rd}\nlan_visibility = false\n",
                SUITE.transport, SUITE.endpoint
            ),
        )?;
        let hardware = HardwareProfile {
            os: plan.collector.platform(),
            cpu: Cpu::Other,
            gpu: Gpu::Other,
            ram_gib: 0,
            refresh_hz: 0,
        };
        write_json(&dir.join("hardware.json"), &hardware)?;
        for &scene in &plan.scenes {
            write_json(
                &dir.join(format!("target-{}.json", scene.name())),
                &plan.profile.settings(scene),
            )?;
        }
        fs::write(dir.join("optical-census.toml"), OPTICAL_CENSUS_TOML)?;
    }
    println!(
        "Unastar {} @ {} · {} · {} · {}",
        SUITE.bedrock_version,
        SUITE.server_revision,
        SUITE.endpoint,
        SUITE.transport,
        plan.collector.name()
    );
    for &client in &plan.clients {
        let a = adapter(client);
        ensure!(a.edition() == SUITE.edition, "different edition");
        println!("{} · {}", client.name(), a.instructions());
    }
    let mut last = None;
    for slot in slots {
        if last != Some((slot.scene, slot.speed_bps)) {
            let rail = slot.scene.rail();
            println!("\n{} · {}", slot.scene.name(), rail.description);
            let hud = if slot.scene.timed_hud_visible() {
                "visible"
            } else {
                "hidden"
            };
            println!("Timed HUD · {hud}");
            println!(
                "Track {:?} · RD {} · {} actors · {} name tags · {} items · {} particles",
                rail.track,
                rail.render_distance,
                rail.actors,
                rail.nametags,
                rail.items,
                rail.particles
            );
            println!(
                "Target settings {}",
                serde_json::to_string(&plan.profile.settings(slot.scene))?
            );
            if rail.join {
                println!("Record from connect, measure join_ms separately.");
            } else {
                let [x, y, z] = rail.start;
                let [ex, ey, mut ez] = rail.end;
                if let Some(speed) = slot.speed_bps {
                    ez += i32::from(speed) * i32::from(SUITE.window_seconds);
                    let demand = demanded_columns_per_sec(rail.render_distance, speed);
                    println!(
                        "{speed} blocks/s · {demand} columns/s · prequalify at {} columns/s",
                        2. * demand
                    );
                }
                println!(
                    "Start pose · /camera @s set minecraft:free pos {x} {y} {z} rot {} {}",
                    rail.pitch, rail.yaw
                );
                println!(
                    "Warm up {} s. Start capture and rail together.",
                    SUITE.warmup_seconds
                );
                if [ex, ey, ez] != rail.start {
                    println!(
                        "Rail · /camera @s set minecraft:free ease {} linear pos {ex} {ey} {ez} rot {} {}",
                        SUITE.window_seconds, rail.pitch, rail.yaw
                    );
                }
                if rail.flight {
                    println!("Move the player anchor along the rail.");
                }
            }
            last = Some((slot.scene, slot.speed_bps));
        }
        println!(
            "  {}/{} · {} s",
            slot.id(),
            capture_file(plan.collector),
            SUITE.window_seconds
        );
        if let Some(root) = out {
            let dir = root.join(slot.id());
            fs::create_dir(&dir)?;
            write_json(&dir.join("observation.json"), &Observation::default())?;
        }
    }
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_reader(File::open(path)?)
        .map_err(|_| anyhow::anyhow!("invalid input JSON or unknown field"))
}

/// Import once the collector has stopped. Missing captures retain their planned slot.
pub fn import(root: &Path, attach: bool) -> Result<Bundle> {
    let plan: Plan = read_json(&root.join("plan.json")).context("plan.json")?;
    let hardware: HardwareProfile =
        read_json(&root.join("hardware.json")).context("hardware.json")?;
    hardware
        .validate(plan.collector)
        .map_err(anyhow::Error::msg)?;
    let mut visits = vec![];
    let mut diagnostics = BTreeMap::new();
    for slot in plan.schedule().map_err(anyhow::Error::msg)? {
        let dir = root.join(slot.id());
        let path = dir.join(capture_file(plan.collector));
        let (frames, presentmon, observation) = if path.try_exists()? {
            let captured =
                capture::parse(plan.collector, File::open(path)?).with_context(|| slot.id())?;
            let obs = read_json(&dir.join("observation.json")).with_context(|| slot.id())?;
            if attach
                && let Some(report) = adapter(slot.client)
                    .diagnostic(&dir)
                    .with_context(|| slot.id())?
            {
                diagnostics.insert(slot.number, report);
            }
            (Some(captured.frames), captured.presentmon, obs)
        } else {
            (None, None, Observation::default())
        };
        visits.push(Visit {
            slot,
            frames,
            presentmon,
            observation,
        });
    }
    ensure!(
        visits.iter().any(|v| v.frames.is_some()),
        "no recordings found in planned visits"
    );
    Ok(Bundle {
        manifest: Manifest {
            plan,
            hardware,
            provenance: ProvenanceTier::Custom,
            synthetic: false,
            visits,
        },
        diagnostics,
    })
}

/// Where a timed recording comes from.
enum Source<'a> {
    Tool(Command),
    /// A file that already receives the client's stdout and stderr. `wait` lasts one window.
    Log {
        path: &'a Path,
        wait: &'a dyn Fn(),
    },
}

/// Time the external tool independently. Leave the collector's raw output in the private input tree.
pub fn record(
    root: &Path,
    visit: u16,
    pid: u32,
    host: Collector,
    metal_log: Option<&Path>,
) -> Result<()> {
    if let Some(path) = metal_log {
        ensure!(
            host == Collector::MetalHud,
            "--metal-log needs the metal_hud collector"
        );
        let wait = || std::thread::sleep(Duration::from_secs(SUITE.window_seconds.into()));
        return record_with(root, visit, pid, host, Source::Log { path, wait: &wait });
    }
    let executable = match host {
        Collector::Presentmon => "PresentMon.exe",
        Collector::MetalHud => "/usr/bin/log",
        Collector::Mangohud => anyhow::bail!(
            "enable MangoHud at launch with log_interval=0 and import mangohud.csv using run"
        ),
    };
    record_with(
        root,
        visit,
        pid,
        host,
        Source::Tool(Command::new(executable)),
    )
}

/// Copy the client's HUD lines that were appended while `wait` ran. Return how long it ran.
fn tail_metal_log(
    path: &Path,
    pid: u32,
    wait: &dyn Fn(),
    out: &mut impl Write,
) -> Result<Duration> {
    let mut log = File::open(path).context("could not open --metal-log")?;
    let start = log.metadata()?.len();
    log.seek(SeekFrom::Start(start))?;
    let opened = Instant::now();
    wait();
    let window = opened.elapsed();
    let appended = log
        .metadata()?
        .len()
        .checked_sub(start)
        .context("--metal-log was truncated during capture")?;
    let mut lines = BufReader::new(log.take(appended));
    let mut line = vec![];
    let (mut kept, mut others) = (0, 0);
    // A first line cut after its process ID has no owner and is skipped. An unterminated last line
    // is still being written, so leave it out.
    while lines.read_until(b'\n', &mut line)? > 0 && line.ends_with(b"\n") {
        let text = String::from_utf8_lossy(&line);
        if let Some(owner) = capture::metal_line_pid(&text) {
            if owner == Some(pid) {
                out.write_all(text.as_bytes())?;
                kept += 1;
            } else {
                others += 1;
            }
        }
        line.clear();
    }
    ensure!(
        kept > 0,
        "--metal-log gained no Metal HUD lines from process {pid} during capture ({others} from other processes)"
    );
    Ok(window)
}

fn run_tool(mut command: Command, host: Collector, pid: u32, pending: &Path) -> Result<Duration> {
    let pid = pid.to_string();
    let seconds = SUITE.window_seconds.to_string();
    match host {
        Collector::Presentmon => {
            command
                .args([
                    "--track_frame_type",
                    "--process_id",
                    &pid,
                    "--timed",
                    &seconds,
                    "--terminate_after_timed",
                    "--output_file",
                ])
                .arg(pending);
        }
        Collector::MetalHud => {
            command
                .args([
                    "stream",
                    "--style",
                    "compact",
                    "--level",
                    "info",
                    "--process",
                    &pid,
                    "--timeout",
                    &seconds,
                    "--predicate",
                    r#"eventMessage CONTAINS "metal-HUD:""#,
                ])
                .stdout(File::create_new(pending)?);
        }
        Collector::Mangohud => unreachable!("MangoHud logs at launch"),
    };
    let start = Instant::now();
    let status = command
        .status()
        .context("external collector could not start")?;
    let wall = start.elapsed();
    ensure!(status.success(), "collector failed");
    Ok(wall)
}

fn record_with(
    root: &Path,
    visit: u16,
    pid: u32,
    host: Collector,
    source: Source<'_>,
) -> Result<()> {
    let plan: Plan = read_json(&root.join("plan.json"))?;
    ensure!(
        plan.collector == host,
        "capture must run on the planned collector's OS"
    );
    ensure!(pid > 0, "choose the client process ID");
    let slot = plan
        .schedule()
        .map_err(anyhow::Error::msg)?
        .into_iter()
        .find(|s| s.number == visit)
        .context("unknown visit number")?;
    let dir = root.join(slot.id());
    let output = dir.join(capture_file(host));
    let observations = dir.join("observation.json");
    let mut obs: Observation = read_json(&observations)?;
    ensure!(!output.try_exists()?, "visit already has a capture");
    let temp = tempfile::tempdir_in(&dir)?;
    let pending = temp.path().join(capture_file(host));
    println!(
        "{} · {} s · {}",
        slot.id(),
        SUITE.window_seconds,
        host.name()
    );
    let wall = match source {
        Source::Tool(command) => run_tool(command, host, pid, &pending)?,
        Source::Log { path, wait } => {
            tail_metal_log(path, pid, wait, &mut File::create_new(&pending)?)?
        }
    };
    let wall = u32::try_from(wall.as_millis())?;
    let captured =
        capture::parse(host, File::open(&pending)?).context("no usable external capture")?;
    if let Some(metadata) = captured.presentmon {
        ensure!(
            metadata.frame_type_tracked,
            "PresentMon did not export FrameType"
        );
    }
    obs.wall_ms = Some(wall);
    fs::hard_link(&pending, &output).context("could not publish capture")?;
    fs::write(observations, serde_json::to_vec_pretty(&obs)?)?;
    println!("Recorded {wall} ms. Check the observation and copy any Cinnabar report now.");
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    fn prepare(host: Collector) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = Plan {
            suite: SUITE.clone(),
            profile: Profile::Competitive1080,
            collector: host,
            clients: vec![Client::Cinnabar, Client::Perlin],
            scenes: vec![Scene::Vista12],
        };
        plan(&p, Some(&dir.path().join("input"))).unwrap();
        dir
    }
    fn fake(script: &str) -> Source<'static> {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", script, "collector"]);
        Source::Tool(cmd)
    }
    #[test]
    fn metal_failures_never_block_a_retry() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let visit = root.join("01-cinnabar-vista_12");
        for cmd in [
            Source::Tool(Command::new(tmp.path().join("absent"))),
            fake("echo failed; exit 1"),
            fake("echo 'metal-HUD: 1,2'"),
        ] {
            assert!(record_with(&root, 1, 42, Collector::MetalHud, cmd).is_err());
            assert!(!visit.join("metal.log").exists());
            assert_eq!(fs::read_dir(&visit).unwrap().count(), 1);
        }
        record_with(
            &root,
            1,
            42,
            Collector::MetalHud,
            fake("echo 'metal-HUD: 1,2,3,4,5'"),
        )
        .unwrap();
        assert!(visit.join("metal.log").exists());
    }
    #[test]
    fn publishing_a_conflicting_capture_leaves_the_observation_untouched() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let visit = root.join("01-cinnabar-vista_12");
        let observation = visit.join("observation.json");
        let original = fs::read(&observation).unwrap();
        let mut cmd = Command::new("sh");
        cmd.args([
            "-c",
            "echo competing > metal.log && echo 'metal-HUD: 1,2,3,4,5'",
        ])
        .current_dir(&visit);
        assert!(record_with(&root, 1, 42, Collector::MetalHud, Source::Tool(cmd)).is_err());
        assert_eq!(
            fs::read_to_string(visit.join("metal.log")).unwrap(),
            "competing\n"
        );
        assert_eq!(fs::read(observation).unwrap(), original);
    }

    #[test]
    fn a_metal_preamble_alone_cannot_commit_a_recording() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let visit = root.join("01-cinnabar-vista_12");
        let cmd = fake(
            "echo 'Filtering the log data using \"composedMessage CONTAINS \"metal-HUD:\"\"'; echo 'Timestamp               Ty Process[PID:TID]'",
        );
        assert!(record_with(&root, 1, 42, Collector::MetalHud, cmd).is_err());
        assert!(!visit.join("metal.log").exists());
        assert!(
            read_json::<Observation>(&visit.join("observation.json"))
                .unwrap()
                .wall_ms
                .is_none()
        );
    }

    fn batch(pid: u32, index: u32, interval: &str) -> String {
        let pairs = format!(",{interval},16.54").repeat(60);
        format!(
            "2026-12-29 10:12:07.188 cinnabar[{pid}:44498464] metal-HUD: {index},461.62,1425.11{pairs}\n"
        )
    }
    /// Append `lines` inside the window of a recording of process 48887.
    fn tail(root: &Path, log: &Path, lines: &[u8]) -> Result<()> {
        let wait = || {
            let mut file = File::options().append(true).open(log).unwrap();
            file.write_all(lines).unwrap();
            std::thread::sleep(Duration::from_millis(20));
        };
        let source = Source::Log {
            path: log,
            wait: &wait,
        };
        record_with(root, 1, 48887, Collector::MetalHud, source)
    }

    #[test]
    fn a_metal_log_contributes_only_the_clients_lines_from_the_window() {
        // The window opens inside the process ID or the values of batch 423 and closes in batch 603.
        for cut in [34, 150] {
            let tmp = prepare(Collector::MetalHud);
            let root = tmp.path().join("input");
            let visit = root.join("01-cinnabar-vista_12");
            let log = tmp.path().join("game.log");
            let straddling = batch(48887, 423, "15.01");
            let (before, after) = straddling.split_at(cut);
            fs::write(&log, batch(48887, 363, "15.02") + before).unwrap();
            let (first, second) = (batch(48887, 483, "16.53"), batch(48887, 543, "16.70"));
            let mut lines = after.as_bytes().to_vec();
            lines.extend(first.as_bytes());
            lines.extend(b"PRIVATE player joined\n\xff\xfe not UTF-8\n");
            lines.extend(batch(148887, 9, "7.01").as_bytes());
            lines.extend(batch(4888, 9, "7.02").as_bytes());
            lines.extend(b"metal-HUD: 484,1,2,7.03,1 [48887:1]\n");
            lines.extend(second.as_bytes());
            lines.extend(&batch(48887, 603, "15.03").as_bytes()[..150]);
            tail(&root, &log, &lines).unwrap();
            assert_eq!(
                fs::read_to_string(visit.join("metal.log")).unwrap(),
                first + &second
            );
            let obs: Observation = read_json(&visit.join("observation.json")).unwrap();
            assert!((20..10_000).contains(&obs.wall_ms.unwrap()));
        }
    }

    #[test]
    fn a_metal_log_without_usable_client_lines_leaves_the_visit_free() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let visit = root.join("01-cinnabar-vista_12");
        let log = tmp.path().join("game.log");
        let missing = tail_metal_log(&log, 48887, &|| {}, &mut vec![]).unwrap_err();
        assert!(missing.to_string().contains("--metal-log"));
        fs::write(&log, batch(48887, 423, "16.69")).unwrap();
        let gap = batch(48887, 483, "16.53") + &batch(48887, 604, "16.66");
        for lines in ["", &batch(7, 483, "16.53"), &gap] {
            assert!(tail(&root, &log, lines.as_bytes()).is_err());
            assert!(!visit.join("metal.log").exists());
            assert_eq!(fs::read_dir(&visit).unwrap().count(), 1);
        }
        let truncate = || fs::write(&log, "").unwrap();
        let error = tail_metal_log(&log, 48887, &truncate, &mut vec![]).unwrap_err();
        assert!(error.to_string().contains("truncated"));
    }

    #[test]
    fn a_metal_log_is_refused_for_other_collectors() {
        let tmp = prepare(Collector::Presentmon);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        let error = record(&root, 1, 42, Collector::Presentmon, Some(&log)).unwrap_err();
        assert!(error.to_string().contains("metal_hud"));
    }

    #[test]
    fn presentmon_tracks_frame_types_with_default_metrics() {
        let tmp = prepare(Collector::Presentmon);
        let root = tmp.path().join("input");
        let cmd = fake(
            r#"case " $* " in *" --v1_metrics "*|*" --v2_metrics "*) exit 2;; *" --track_frame_type "*) ;; *) exit 3;; esac
while [ "$1" != --output_file ]; do shift || exit 4; done
printf 'FrameType,MsBetweenPresents\nApplication,12\n' > "$2""#,
        );
        record_with(&root, 1, 42, Collector::Presentmon, cmd).unwrap();
        assert!(root.join("01-cinnabar-vista_12/presentmon.csv").is_file());
    }
}
