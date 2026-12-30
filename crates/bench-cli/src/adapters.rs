use crate::{
    bundle::Bundle,
    capture, interrupt,
    stage::{self, StagedRun},
    unastar,
};
use anyhow::{Context, Result, ensure};
use bench_scenes::{camera_ease, camera_set};
use bench_schema::*;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, Metadata},
    io::{Read, Seek, SeekFrom, Write},
    ops::Range,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant, SystemTime},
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

pub fn write_json(path: &Path, data: &impl serde::Serialize) -> Result<()> {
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
        // `serve` replaces this with the settings of its visit.
        fs::write(
            server.join("unastar.toml"),
            unastar::config(max_rd, unastar::NO_AUTOSAVE, None, false),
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
            if let Some(task) = &rail.operator {
                println!("Operator · {task}");
            }
            for limit in &rail.limits {
                if plan.clients.contains(&limit.client) {
                    println!("Limit · {} · {}", limit.client.name(), limit.reason);
                }
            }
            if rail.join {
                println!("Record from connect, measure join_ms separately.");
            } else {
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
                    "Start pose · /{}",
                    camera_set("@s", rail.start, rail.pitch, rail.yaw)
                );
                println!(
                    "Warm up {} s. Start capture and rail together.",
                    SUITE.warmup_seconds
                );
                if [ex, ey, ez] != rail.start {
                    let end = [ex, ey, ez];
                    println!(
                        "Rail · /{}",
                        camera_ease("@s", SUITE.window_seconds, end, rail.pitch, rail.yaw)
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

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_reader(File::open(path)?)
        .map_err(|_| anyhow::anyhow!("invalid input JSON or unknown field"))
}

/// Find a planned visit by its number.
pub fn find_slot(root: &Path, visit: u16) -> Result<Slot> {
    let plan: Plan = read_json(&root.join("plan.json")).context("plan.json")?;
    let slots = plan.schedule().map_err(anyhow::Error::msg)?;
    let slot = slots.into_iter().find(|slot| slot.number == visit);
    slot.context("unknown visit number")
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
    /// A file that already receives the client's stdout and stderr. See `tail_metal_log`.
    Log {
        path: &'a Path,
        tick: &'a mut dyn FnMut(Duration) -> bool,
    },
}

/// Time the external tool independently. Leave the collector's raw output in the private input tree.
pub fn record(
    root: &Path,
    visit: u16,
    pid: u32,
    host: Collector,
    metal_log: Option<&Path>,
    mangohud_logs: Option<&Path>,
) -> Result<()> {
    ensure!(
        mangohud_logs.is_none() || host == Collector::Mangohud,
        "--mangohud-logs needs the mangohud collector"
    );
    if let Some(path) = metal_log {
        ensure!(
            host == Collector::MetalHud,
            "--metal-log needs the metal_hud collector"
        );
        const POLL: Duration = Duration::from_millis(100);
        let window = Duration::from_secs(SUITE.window_seconds.into());
        let mut tick = |elapsed| {
            let left = window.saturating_sub(elapsed);
            std::thread::sleep(left.min(POLL));
            left > POLL
        };
        let source = Source::Log {
            path,
            tick: &mut tick,
        };
        return record_with(root, visit, pid, host, source);
    }
    let executable = match host {
        Collector::Presentmon => "PresentMon.exe",
        Collector::MetalHud => "/usr/bin/log",
        Collector::Mangohud => {
            let folder = mangohud_logs
                .context("supply --mangohud-logs with the output_folder of MangoHud")?;
            return start_with_mangohud(root, visit, folder);
        }
    };
    record_with(
        root,
        visit,
        pid,
        host,
        Source::Tool(Command::new(executable)),
    )
}

/// The visit, if the plan uses this machine's collector.
fn planned_slot(root: &Path, visit: u16, host: Collector) -> Result<Slot> {
    let plan: Plan = read_json(&root.join("plan.json"))?;
    ensure!(
        plan.collector == host,
        "capture must run on the planned collector's OS"
    );
    find_slot(root, visit)
}

/// Start the served scene as soon as MangoHud logs its first frame. MangoHud then records alone.
fn start_with_mangohud(root: &Path, visit: u16, folder: &Path) -> Result<()> {
    let slot = planned_slot(root, visit, Collector::Mangohud)?;
    ensure!(
        !slot.scene.rail().join,
        "nobody can start a MangoHud log exactly when the client connects, so {} has no capture on Linux",
        slot.scene.name()
    );
    let logs = || -> Result<BTreeSet<PathBuf>> {
        let entries = fs::read_dir(folder).context("--mangohud-logs")?;
        let paths = entries.map(|entry| Ok(entry?.path()));
        // MangoHud writes a summary when a log ends, which may be an earlier one.
        let csv = |path: &PathBuf| {
            let name = path.to_string_lossy();
            name.ends_with(".csv") && !name.ends_with("_summary.csv")
        };
        paths
            .filter(|path| path.as_ref().map_or(true, csv))
            .collect()
    };
    let before = logs()?;
    let mut told = false;
    let mut log = None;
    let run = stage::begin(root, slot, || {
        let new = logs()?.difference(&before).next().cloned();
        if !told {
            told = true;
            ensure!(
                new.is_none(),
                "MangoHud logged before the scene was ready. Stop its log, then capture again"
            );
            println!("Start logging in the game now, by default with Shift_L+F2.");
        } else if let Some(path) = new {
            log = Some((first_frame_ms(&path)?, path));
        }
        Ok(log.is_some())
    })?;
    let run = run.context(
        "no server is staging this visit. Run `serve`, or start the log and the scene by hand",
    )?;
    let (first, path) = log.context("no log")?;
    run.meets(first)?;
    println!(
        "The scene runs. After {} s, copy {} to {}/{} and set wall_ms in observation.json.",
        SUITE.window_seconds,
        path.display(),
        slot.id(),
        capture_file(Collector::Mangohud)
    );
    Ok(())
}

/// When MangoHud logged its first frame, which creates the file. Every later frame changes it, so
/// where the file system keeps no creation time, this is no earlier than the truth.
fn first_frame_ms(log: &Path) -> Result<u64> {
    let file = fs::metadata(log)?;
    let times = [file.created(), file.modified()];
    let first = times.into_iter().flatten().min();
    Ok(stage::unix_ms(first.unwrap_or_else(SystemTime::now)))
}

#[cfg(unix)]
fn same_file(a: &Metadata, b: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// Metal HUD captures only run on macOS.
#[cfg(not(unix))]
fn same_file(_: &Metadata, _: &Metadata) -> bool {
    true
}

/// Append the log's bytes from the end of `seen` up to `end`, and nothing written after `end`.
fn read_log_to(log: &mut File, seen: &mut Vec<u8>, end: u64) -> Result<()> {
    let start = seen.len() as u64;
    let added = end.checked_sub(start);
    log.seek(SeekFrom::Start(start))?;
    let read = log.take(added.unwrap_or(0)).read_to_end(seen)?;
    ensure!(
        added == Some(read as u64),
        "--metal-log was truncated during capture"
    );
    Ok(())
}

/// Read part of the log again and compare it with what was read before.
fn log_still_has(log: &mut File, seen: &[u8], part: Range<usize>) -> Result<bool> {
    let mut buffer = [0; 1 << 16];
    log.seek(SeekFrom::Start(part.start as u64))?;
    Ok(seen[part].chunks(buffer.len()).all(|expected| {
        let now = &mut buffer[..expected.len()];
        log.read_exact(now).is_ok() && now == expected
    }))
}

/// The client's redirected output, with every byte read so far to compare them at the end.
struct MetalLog {
    log: File,
    seen: Vec<u8>,
}

impl MetalLog {
    /// Read what is there already. This can take a while, so do it before the scene starts.
    fn open(path: &Path) -> Result<Self> {
        let mut log = File::open(path).context("could not open --metal-log")?;
        let mut seen = vec![];
        log.read_to_end(&mut seen)?;
        Ok(Self { log, seen })
    }
}

/// Call this when a recording starts. This process may have been held up since its scene did.
fn check_start(run: Option<StagedRun>) -> Result<()> {
    run.map_or(Ok(()), |run| run.meets(stage::now_ms()))
}

/// Follow the client's redirected output for one window and copy its complete HUD lines.
/// `tick` gets the elapsed time, waits until the next read and returns false once the window ends.
/// Return the length of the window.
fn tail_metal_log(
    path: &Path,
    MetalLog { mut log, mut seen }: MetalLog,
    run: Option<StagedRun>,
    pid: u32,
    tick: &mut dyn FnMut(Duration) -> bool,
    out: &mut impl Write,
) -> Result<Duration> {
    const GLANCE: usize = 64;
    let opened_file = log.metadata()?;
    // What the client wrote while the server warmed up came before the window too.
    read_log_to(&mut log, &mut seen, opened_file.len())?;
    // A line already in progress belongs to the time before the window.
    let mut skip_line = seen.last().is_some_and(|&byte| byte != b'\n');
    let mut next_line = seen.len();
    let (mut kept, mut others) = (0, 0);
    let opened = Instant::now();
    check_start(run)?;
    loop {
        interrupt::check()?;
        let more = tick(opened.elapsed());
        // Fix the end before reading, because the client keeps writing.
        let end = log.metadata()?.len();
        let window = opened.elapsed();
        let before = seen.len();
        read_log_to(&mut log, &mut seen, end)?;
        // Check after reading, so that a change during the read cannot go unnoticed. A glance at
        // both ends stops most bad captures early. Only the full comparison accepts one.
        let unchanged = if more {
            log_still_has(&mut log, &seen, 0..before.min(GLANCE))?
                && log_still_has(&mut log, &seen, before.saturating_sub(GLANCE)..before)?
        } else {
            log_still_has(&mut log, &seen, 0..seen.len())?
        };
        ensure!(
            unchanged,
            "--metal-log was truncated or rewritten during capture"
        );
        ensure!(
            fs::metadata(path).is_ok_and(|now| same_file(&now, &opened_file)),
            "--metal-log was replaced during capture"
        );

        // Leave out an unterminated last line, which is still being written.
        let unread = &seen[next_line..];
        let complete = unread
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |i| i + 1);
        for line in unread[..complete].split_inclusive(|&b| b == b'\n') {
            if std::mem::take(&mut skip_line) {
                continue;
            }
            let line = String::from_utf8_lossy(line);
            if let Some(owner) = capture::metal_line_pid(&line) {
                if owner == Some(pid) {
                    out.write_all(line.as_bytes())?;
                    kept += 1;
                } else {
                    others += 1;
                }
            }
        }
        next_line += complete;
        if !more {
            ensure!(
                kept > 0,
                "--metal-log gained no Metal HUD lines from process {pid} during capture ({others} from other processes)"
            );
            return Ok(window);
        }
    }
}

/// Complete the command line of the external collector.
fn aim(command: &mut Command, host: Collector, pid: u32, pending: &Path) -> Result<()> {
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
        Collector::Mangohud => unreachable!("MangoHud logs by itself"),
    };
    Ok(())
}

fn run_tool(mut command: Command, run: Option<StagedRun>) -> Result<Duration> {
    let start = Instant::now();
    let mut tool = command
        .spawn()
        .context("external collector could not start")?;
    if let Err(error) = check_start(run) {
        let _ = tool.kill();
        let _ = tool.wait();
        return Err(error);
    }
    let status = tool.wait()?;
    let wall = start.elapsed();
    ensure!(status.success(), "collector failed");
    Ok(wall)
}

fn record_with(
    root: &Path,
    visit: u16,
    pid: u32,
    host: Collector,
    mut source: Source<'_>,
) -> Result<()> {
    let slot = planned_slot(root, visit, host)?;
    ensure!(pid > 0, "choose the client process ID");
    let dir = root.join(slot.id());
    let output = dir.join(capture_file(host));
    let observations = dir.join("observation.json");
    let mut obs: Observation = read_json(&observations)?;
    // Find a read-only observation before spending a window on it.
    File::options()
        .write(true)
        .open(&observations)
        .context("observation.json is not writable")?;
    ensure!(!output.try_exists()?, "visit already has a capture");
    // Finish everything slow first, because the scene does not wait for the collector.
    let temp = tempfile::tempdir_in(&dir)?;
    let pending = temp.path().join(capture_file(host));
    let mut log = None;
    match &mut source {
        Source::Tool(command) => aim(command, host, pid, &pending)?,
        Source::Log { path, .. } => {
            log = Some((MetalLog::open(path)?, File::create_new(&pending)?));
        }
    }
    let run = stage::begin(root, slot, || Ok(true))?;
    if run.is_none() {
        println!("No server is staging this visit, so start the scene by hand.");
    }
    println!(
        "{} · {} s · {}",
        slot.id(),
        SUITE.window_seconds,
        host.name()
    );
    let wall = match source {
        Source::Tool(command) => run_tool(command, run)?,
        Source::Log { path, tick } => {
            let (log, mut out) = log.context("no log")?;
            tail_metal_log(path, log, run, pid, tick, &mut out)?
        }
    };
    interrupt::check()?;
    if let Some(run) = run {
        run.confirm(root)?;
    }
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
    let staged = temp.path().join("observation.json");
    write_json(&staged, &obs)?;
    fs::hard_link(&pending, &output).context("could not publish capture")?;
    // A capture without its duration would block a retry, so withdraw it if the save fails.
    if let Err(error) = fs::rename(&staged, &observations) {
        fs::remove_file(&output)
            .context("could not save observation.json or withdraw the capture")?;
        return Err(error).context("could not save observation.json");
    }
    println!("Recorded {wall} ms. Check the observation and copy any Cinnabar report now.");
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use stage::{
        Phase,
        tests::{pretend, started},
    };

    fn prepare(host: Collector) -> tempfile::TempDir {
        prepare_scene(host, Scene::Vista12)
    }
    fn prepare_scene(host: Collector, scene: Scene) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let p = Plan {
            suite: SUITE.clone(),
            profile: Profile::Competitive1080,
            collector: host,
            clients: vec![Client::Cinnabar, Client::Perlin],
            scenes: vec![scene],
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
    fn append(log: &Path, data: impl AsRef<[u8]>) {
        let mut file = File::options().append(true).open(log).unwrap();
        file.write_all(data.as_ref()).unwrap();
    }
    /// Record process 48887 while each step changes the log between two reads.
    fn record_steps(root: &Path, log: &Path, steps: &[&dyn Fn()]) -> Result<()> {
        let mut steps = steps.iter();
        let mut tick = |_| match steps.next() {
            Some(step) => {
                step();
                true
            }
            None => {
                std::thread::sleep(Duration::from_millis(20));
                false
            }
        };
        let source = Source::Log {
            path: log,
            tick: &mut tick,
        };
        record_with(root, 1, 48887, Collector::MetalHud, source)
    }
    fn tail(root: &Path, log: &Path, lines: &[u8]) -> Result<()> {
        record_steps(root, log, &[&|| append(log, lines)])
    }

    #[test]
    fn a_metal_log_contributes_only_the_clients_lines_from_the_window() {
        // The window opens inside batch 423 and closes inside batch 603. Try the date, the process
        // name, the process ID, the thread ID, the values and the missing line break.
        let length = batch(48887, 423, "15.01").len();
        for cut in [10, 26, 34, 42, 150, length - 1] {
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
        let missing = record_steps(&root, &log, &[]).unwrap_err();
        assert!(missing.to_string().contains("--metal-log"));
        fs::write(&log, batch(48887, 423, "16.69")).unwrap();
        let gap = batch(48887, 483, "16.53") + &batch(48887, 604, "16.66");
        for lines in ["", &batch(7, 483, "16.53"), &gap] {
            assert!(tail(&root, &log, lines.as_bytes()).is_err());
            assert!(!visit.join("metal.log").exists());
            assert_eq!(fs::read_dir(&visit).unwrap().count(), 1);
        }
        // The opening line never ends, so nothing in the window is whole.
        let line = batch(48887, 483, "16.53");
        append(&log, &line[..10]);
        assert!(tail(&root, &log, &line.as_bytes()[10..line.len() - 1]).is_err());
        assert!(!visit.join("metal.log").exists());
    }

    #[test]
    fn a_metal_log_line_may_arrive_in_pieces() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        fs::write(&log, "started\n").unwrap();
        let lines = batch(48887, 483, "16.53") + &batch(48887, 543, "16.70");
        let (a, rest) = lines.split_at(34);
        let (b, c) = rest.split_at(700);
        record_steps(
            &root,
            &log,
            &[&|| append(&log, a), &|| append(&log, b), &|| {
                append(&log, c)
            }],
        )
        .unwrap();
        let saved = fs::read_to_string(root.join("01-cinnabar-vista_12/metal.log")).unwrap();
        assert_eq!(saved, lines);
    }

    #[test]
    fn a_metal_log_truncated_during_capture_fails_even_after_it_grows_back() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        let old = batch(48887, 423, "16.69");
        let lost = || append(&log, batch(48887, 483, "16.53"));
        let regrown: String = (0..4)
            .map(|i| batch(48887, 543 + i * 60, "16.70"))
            .collect();
        let empty = || fs::write(&log, "").unwrap();
        let regrow = || append(&log, &regrown);
        let both = || fs::write(&log, &regrown).unwrap();
        // A plain `>` redirect keeps its own offset, so its next write leaves a hole of zeros.
        let hole = || {
            let mut file = File::options().write(true).open(&log).unwrap();
            let end = file.metadata().unwrap().len();
            file.set_len(0).unwrap();
            file.seek(SeekFrom::Start(end)).unwrap();
            file.write_all(regrown.as_bytes()).unwrap();
        };
        let cases: [&[&dyn Fn()]; 5] = [
            &[&lost, &empty],
            &[&lost, &empty, &regrow],
            &[&lost, &both],
            &[&both],
            &[&lost, &hole],
        ];
        for (i, steps) in cases.into_iter().enumerate() {
            fs::write(&log, &old).unwrap();
            let error = record_steps(&root, &log, steps).expect_err(&format!("case {i}"));
            assert!(error.to_string().contains("truncated"), "case {i}: {error}");
            assert!(!root.join("01-cinnabar-vista_12/metal.log").exists());
        }
    }

    #[test]
    fn a_metal_log_rewritten_with_the_same_ending_fails() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        // Same length and same interval pairs, but another time, frame index and memory use.
        let old = batch(48887, 423, "16.53");
        let new = batch(48887, 999, "16.53")
            .replace("10:12:07.188", "10:12:09.205")
            .replace("461.62,1425.11", "453.53,1334.45");
        assert_eq!(old.len(), new.len());
        assert_eq!(old[old.len() - 64..], new[new.len() - 64..]);
        assert_ne!(old, new);
        let next = batch(48887, 483, "16.53");
        let last = batch(48887, 543, "16.53");
        // With a banner, the first and last 64 bytes both survive the rewrite.
        for banner in ["", &format!("{}\n", "=".repeat(80))] {
            let write_old = || append(&log, &old);
            let rewrite = || fs::write(&log, format!("{banner}{new}{next}")).unwrap();
            let finish = || append(&log, &last);
            let before_window: [&dyn Fn(); 2] = [&rewrite, &finish];
            let inside_window: [&dyn Fn(); 3] = [&write_old, &rewrite, &finish];
            for (start, steps) in [
                (format!("{banner}{old}"), &before_window[..]),
                (banner.to_owned(), &inside_window[..]),
            ] {
                fs::write(&log, start).unwrap();
                let error = record_steps(&root, &log, steps).unwrap_err();
                assert!(error.to_string().contains("rewritten"), "{error}");
                assert!(!root.join("01-cinnabar-vista_12/metal.log").exists());
            }
        }
    }

    #[test]
    fn output_after_the_window_ends_is_not_read() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("game.log");
        let inside = batch(48887, 423, "16.69");
        fs::write(&path, &inside).unwrap();
        let mut log = File::open(&path).unwrap();
        let mut seen = inside.as_bytes()[..20].to_vec();
        let end = log.metadata().unwrap().len();
        append(&path, batch(48887, 483, "16.53"));
        read_log_to(&mut log, &mut seen, end).unwrap();
        assert_eq!(String::from_utf8(seen.clone()).unwrap(), inside);
        // The later output does not count as a change either.
        assert!(log_still_has(&mut log, &seen, 0..seen.len()).unwrap());
        // A file that is shorter than expected fails, before or after its length is taken.
        assert!(read_log_to(&mut log, &mut seen.clone(), end - 1).is_err());
        assert!(read_log_to(&mut log, &mut seen, end * 3).is_err());
    }

    #[test]
    fn a_metal_log_replaced_during_capture_fails() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        let rotated = tmp.path().join("game.log.1");
        let start = || append(&log, batch(48887, 483, "16.53"));
        let rotate = || fs::rename(&log, &rotated).unwrap();
        // Same bytes at the same offsets, so only the file's identity differs.
        let swap = || {
            rotate();
            fs::copy(&rotated, &log).unwrap();
            append(&log, batch(48887, 543, "16.70"));
        };
        for steps in [[&start as &dyn Fn(), &rotate], [&start, &swap]] {
            fs::write(&log, batch(48887, 423, "16.69")).unwrap();
            let error = record_steps(&root, &log, &steps).unwrap_err();
            assert!(error.to_string().contains("replaced"), "{error}");
            assert!(!root.join("01-cinnabar-vista_12/metal.log").exists());
        }
    }

    #[test]
    fn a_failed_observation_write_withdraws_the_capture_and_allows_a_retry() {
        for (host, file, script) in [
            (
                Collector::MetalHud,
                "metal.log",
                "echo 'metal-HUD: 1,2,3,4,5'",
            ),
            (
                Collector::Presentmon,
                "presentmon.csv",
                r#"while [ "$1" != --output_file ]; do shift || exit 4; done
printf 'FrameType,MsBetweenPresents\nApplication,12\n' > "$2""#,
            ),
        ] {
            let tmp = prepare(host);
            let root = tmp.path().join("input");
            let visit = root.join("01-cinnabar-vista_12");
            let observation = visit.join("observation.json");
            let original = fs::read(&observation).unwrap();
            // A directory in its place stops the save for every user, including root.
            let mut blocked = Command::new("sh");
            blocked
                .args([
                    "-c",
                    &format!("rm observation.json; mkdir observation.json; {script}"),
                    "collector",
                ])
                .current_dir(&visit);
            assert!(record_with(&root, 1, 42, host, Source::Tool(blocked)).is_err());
            assert!(!visit.join(file).exists());
            assert_eq!(fs::read_dir(&visit).unwrap().count(), 1);

            fs::remove_dir(&observation).unwrap();
            fs::write(&observation, original).unwrap();
            record_with(&root, 1, 42, host, fake(script)).unwrap();
            assert!(visit.join(file).is_file());
            let obs: Observation = read_json(&observation).unwrap();
            assert!(obs.wall_ms.is_some());
            assert_eq!(fs::read_dir(&visit).unwrap().count(), 2);
        }
    }

    /// Answer the start request of a capture that runs at the same time. Look at its folder first.
    fn stage_beside(
        root: &Path,
        look: impl FnOnce() + Send,
        run: impl FnOnce() -> Result<()>,
    ) -> Result<()> {
        pretend(root, 1, Phase::Ready, false);
        std::thread::scope(|scope| {
            let stage = scope.spawn(|| {
                let start = Instant::now();
                while !root.join("server/start-request").exists() {
                    assert!(
                        start.elapsed() < Duration::from_secs(10),
                        "no start request"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                look();
                pretend(root, 1, Phase::Running, true);
            });
            let result = run();
            stage.join().unwrap();
            result
        })
    }

    #[test]
    fn a_collector_is_ready_before_the_scene_starts() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let visit = root.join("01-cinnabar-vista_12");
        let log = tmp.path().join("game.log");
        fs::write(&log, batch(48887, 423, "15.01")).unwrap();
        let ready = || {
            let folders = fs::read_dir(&visit).unwrap().map(|e| e.unwrap().path());
            let temp: Vec<_> = folders.filter(|path| path.is_dir()).collect();
            assert_eq!(temp.len(), 1, "no temporary folder yet");
            assert!(temp[0].join("metal.log").exists());
            // Written during the warmup, so it is no part of the window.
            append(&log, batch(48887, 483, "15.02"));
        };
        let inside = batch(48887, 543, "16.53");
        stage_beside(&root, ready, || tail(&root, &log, inside.as_bytes())).unwrap();
        assert_eq!(fs::read_to_string(visit.join("metal.log")).unwrap(), inside);
    }

    #[test]
    fn a_capture_whose_run_ended_early_is_not_published() {
        let tmp = prepare(Collector::MetalHud);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        fs::write(&log, "started\n").unwrap();
        for (attempt, phase, expected) in [
            (1, Phase::Failed, "left during the capture"),
            (1, Phase::Loading, "did not join"),
            // The operator already tries again.
            (2, Phase::Warmup, "started again"),
            (2, Phase::Running, "started again"),
        ] {
            let run = || {
                let lines = batch(48887, 483, "16.53");
                let end = || pretend(&root, attempt, phase, true);
                record_steps(&root, &log, &[&|| append(&log, &lines), &end])
            };
            let error = stage_beside(&root, || (), run).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
            assert!(!root.join("01-cinnabar-vista_12/metal.log").exists());
            fs::remove_file(root.join("server/start-request")).unwrap();
        }
    }

    /// Between the handshake and the window, the system can suspend this process.
    #[test]
    fn a_recording_that_starts_late_fails_although_its_scene_was_on_time() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("game.log");
        fs::write(&path, "started\n").unwrap();
        let tail = |run| {
            let mut ticks = 0;
            let mut tick = |_| {
                ticks += 1;
                false
            };
            let log = MetalLog::open(&path).unwrap();
            let error = tail_metal_log(&path, log, Some(run), 1, &mut tick, &mut vec![]);
            (error.unwrap_err().to_string(), ticks)
        };
        let (error, ticks) = tail(started(6_000));
        assert!(error.contains("ms apart") && ticks == 0, "{error}");
        let (error, ticks) = tail(started(0));
        assert!(error.contains("gained no") && ticks == 1, "{error}");

        let tool = |script: &str, run| {
            let mut command = Command::new("sh");
            command.args(["-c", script]);
            run_tool(command, Some(run))
        };
        let start = Instant::now();
        let error = tool("exec sleep 60", started(6_000))
            .unwrap_err()
            .to_string();
        assert!(error.contains("ms apart"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(20), "it kept running");
        tool("exit 0", started(0)).unwrap();
    }

    /// Record with MangoHud while `game` runs beside it. Then answer a start request for a while.
    fn log_beside(root: &Path, logs: &Path, game: impl FnOnce() + Send) -> Result<()> {
        let ended = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                game();
                while !ended.load(std::sync::atomic::Ordering::Relaxed) {
                    if root.join("server/start-request").exists() {
                        return pretend(root, 1, Phase::Running, true);
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
            let result = record(root, 1, 0, Collector::Mangohud, None, Some(logs));
            ended.store(true, std::sync::atomic::Ordering::Relaxed);
            result
        })
    }

    #[test]
    fn a_mangohud_log_from_the_warmup_never_starts_the_scene() {
        let tmp = prepare(Collector::Mangohud);
        let root = tmp.path().join("input");
        let logs = tmp.path().join("logs");
        fs::create_dir(&logs).unwrap();
        pretend(&root, 1, Phase::Warmup, false);
        let early = || {
            std::thread::sleep(Duration::from_secs(1));
            fs::write(logs.join("game.csv"), "os,cpu\n").unwrap();
            pretend(&root, 1, Phase::Ready, false);
        };
        let error = log_beside(&root, &logs, early).unwrap_err().to_string();
        assert!(error.contains("before the scene was ready"), "{error}");
        assert!(!root.join("server/start-request").exists());
    }

    #[test]
    fn a_join_is_refused_for_mangohud_before_anyone_connects() {
        let tmp = prepare_scene(Collector::Mangohud, Scene::ColdJoin);
        let root = tmp.path().join("input");
        pretend(&root, 1, Phase::Ready, false);
        let error = record(&root, 1, 0, Collector::Mangohud, None, Some(tmp.path()));
        let error = error.unwrap_err().to_string();
        assert!(error.contains("cold_join"), "{error}");
        assert!(!root.join("server/start-request").exists());
    }

    /// The file tells when, however late this process looks.
    #[test]
    fn a_mangohud_log_that_began_long_before_the_scene_fails() {
        let tmp = prepare(Collector::Mangohud);
        let root = tmp.path().join("input");
        let logs = tmp.path().join("logs");
        fs::create_dir(&logs).unwrap();
        pretend(&root, 1, Phase::Ready, false);
        let old = || {
            std::thread::sleep(Duration::from_secs(1));
            let file = File::create(tmp.path().join("game.csv")).unwrap();
            let then = SystemTime::now() - Duration::from_secs(10);
            file.set_modified(then).unwrap();
            fs::rename(tmp.path().join("game.csv"), logs.join("game.csv")).unwrap();
        };
        let error = log_beside(&root, &logs, old).unwrap_err().to_string();
        assert!(error.contains("ms apart"), "{error}");
    }

    #[test]
    fn a_new_mangohud_log_starts_the_scene() {
        let tmp = prepare(Collector::Mangohud);
        let root = tmp.path().join("input");
        let logs = tmp.path().join("logs");
        fs::create_dir(&logs).unwrap();
        fs::write(logs.join("old.csv"), "").unwrap();
        let capture = || record(&root, 1, 0, Collector::Mangohud, None, Some(&logs));
        // It cannot start a scene that no server runs.
        let error = capture().unwrap_err().to_string();
        assert!(error.contains("no server"), "{error}");
        let request = root.join("server/start-request");
        pretend(&root, 1, Phase::Ready, false);
        let game = || {
            std::thread::sleep(Duration::from_secs(1));
            assert!(!request.exists(), "nothing is logged yet");
            fs::write(logs.join("old_summary.csv"), "").unwrap();
            std::thread::sleep(Duration::from_millis(100));
            assert!(!request.exists(), "an earlier log ended");
            fs::write(logs.join("game_2026.csv"), "os,cpu\n").unwrap();
        };
        log_beside(&root, &logs, game).unwrap();
        let error = record(&root, 1, 0, Collector::Mangohud, None, None).unwrap_err();
        assert!(error.to_string().contains("--mangohud-logs"), "{error}");
    }

    #[test]
    fn a_metal_log_is_refused_for_other_collectors() {
        let tmp = prepare(Collector::Presentmon);
        let root = tmp.path().join("input");
        let log = tmp.path().join("game.log");
        for host in [Collector::Presentmon, Collector::Mangohud] {
            let error = record(&root, 1, 42, host, Some(&log), None).unwrap_err();
            assert!(error.to_string().contains("metal_hud"));
        }
        let error = record(&root, 1, 42, Collector::Presentmon, None, Some(&root)).unwrap_err();
        assert!(error.to_string().contains("mangohud collector"));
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
