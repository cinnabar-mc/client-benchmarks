use crate::install::Install;
use anyhow::{Context, Result, bail, ensure};
use bench_schema::{Cpu, Platform, ServerHardware, ServerImplementation};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// A timeout or a failed check must not leave a server running.
pub struct Process {
    pub child: Child,
    pub lines: Receiver<String>,
}

impl Process {
    /// Drain stdout concurrently so command bursts cannot fill both pipes.
    pub fn start(cmd: &mut Command) -> Result<Self> {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {:?}", cmd.get_program()))?;
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self { child, lines })
    }

    pub fn send(&mut self, s: &str) -> Result<()> {
        writeln!(
            self.child.stdin.as_mut().context("closed command stream")?,
            "{s}"
        )?;
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[derive(Deserialize, Default, Debug)]
pub struct Tick {
    pub tick: u64,
    pub mspt_ms: f64,
    pub players_online: u16,
    pub entities_total: u64,
    pub stages_ms: std::collections::BTreeMap<String, f64>,
    pub wire_bytes_out: u64,
    pub chunks_sent: u64,
    pub packets_dropped: u64,
    pub skipped_ticks: u64,
}

impl Tick {
    /// BDS emits a paced interval, a tick number and a live player census.
    fn bds(line: &str) -> Result<Option<Self>> {
        let Some((_, data)) = line.split_once("CB_TICK ") else {
            return Ok(None);
        };
        let (tick, mspt_ms, players_online) = serde_json::from_str(data.trim())?;
        Ok(Some(Self {
            tick,
            mspt_ms,
            players_online,
            ..Self::default()
        }))
    }
}

/// Keep generator limitations visible without copying paths or raw server logs.
fn terrain_warning(line: &str) -> Option<&'static str> {
    if line.contains("No Overworld climate report supplied") {
        Some("No climate report. Base terrain uses the plains biome.")
    } else if line.contains("BDS definitions without runtime bindings") {
        Some("Some BDS definitions have no Unastar runtime bindings.")
    } else {
        None
    }
}

/// Preserve partial lines when the writer and reader cross in the middle of a tick.
struct Log {
    input: BufReader<File>,
    partial: Vec<u8>,
}

impl Log {
    fn read(&mut self) -> Result<Option<Tick>> {
        if self.input.read_until(b'\n', &mut self.partial)? == 0 || !self.partial.ends_with(b"\n") {
            return Ok(None);
        }
        let tick = serde_json::from_slice(&self.partial).context("malformed Unastar tick")?;
        self.partial.clear();
        Ok(Some(tick))
    }
}

#[derive(Serialize)]
pub struct Window {
    pub wall_ms: u64,
    pub cpu_ms: u64,
    pub peak_rss_bytes: u64,
    pub tick_source: &'static str,
    pub terrain_warnings: Vec<&'static str>,
    pub ticks: usize,
    pub tps: f64,
    pub mean_tick_ms: f64,
    pub p99_tick_ms: f64,
    pub max_tick_ms: f64,
    pub worst_tick_stages_ms: Option<std::collections::BTreeMap<String, f64>>,
    pub over_50_ms: usize,
    pub skipped_ticks: Option<u64>,
    pub wire_bytes_out: Option<u64>,
    pub chunks_sent: Option<u64>,
    pub packets_dropped: Option<u64>,
}

impl Window {
    fn new(
        ticks: &[Tick],
        wall: Duration,
        cpu_ms: u64,
        peak_rss_bytes: u64,
        native: bool,
    ) -> Result<Self> {
        ensure!(!ticks.is_empty(), "no ticks in measurement window");
        let mut times: Vec<_> = ticks.iter().map(|t| t.mspt_ms).collect();
        times.sort_by(f64::total_cmp);
        let n = times.len();
        Ok(Self {
            wall_ms: (wall.as_secs_f64() * 1000.).ceil() as u64,
            cpu_ms,
            peak_rss_bytes,
            terrain_warnings: vec![],
            tick_source: if native {
                "Unastar processing time (MSPT)"
            } else {
                "BDS elapsed interval (includes pacing)"
            },
            ticks: n,
            tps: n as f64 / wall.as_secs_f64(),
            mean_tick_ms: times.iter().sum::<f64>() / n as f64,
            p99_tick_ms: times[(99 * n).div_ceil(100) - 1],
            max_tick_ms: times[n - 1],
            worst_tick_stages_ms: native.then(|| {
                ticks
                    .iter()
                    .max_by(|a, b| a.mspt_ms.total_cmp(&b.mspt_ms))
                    .unwrap()
                    .stages_ms
                    .clone()
            }),
            over_50_ms: times.iter().filter(|&&t| t > 50.).count(),
            skipped_ticks: native.then(|| ticks.iter().map(|t| t.skipped_ticks).sum()),
            wire_bytes_out: native.then(|| ticks.iter().map(|t| t.wire_bytes_out).sum()),
            chunks_sent: native.then(|| ticks.iter().map(|t| t.chunks_sent).sum()),
            packets_dropped: native.then(|| ticks.iter().map(|t| t.packets_dropped).sum()),
        })
    }
}

pub fn hardware() -> Result<ServerHardware> {
    let mut system = System::new();
    system.refresh_memory();
    system.refresh_cpu_all();
    let brand = system.cpus().first().context("missing CPU")?.brand();
    let cpu = match brand {
        "Apple M1" => Cpu::AppleM1,
        "Apple M2" => Cpu::AppleM2,
        "Apple M3" => Cpu::AppleM3,
        "Apple M4" => Cpu::AppleM4,
        name if name.starts_with("AMD Ryzen 5 3600 ") => Cpu::Ryzen5_3600,
        _ => Cpu::Other,
    };
    Ok(ServerHardware {
        cpu,
        logical_cpus: system.cpus().len().try_into()?,
        ram_gib: system.total_memory().div_ceil(1 << 30).try_into()?,
        os: serde_json::from_value::<Platform>(std::env::consts::OS.into())?,
    })
}

pub struct Server {
    pub process: Process,
    pub revision: String,
    pub native: bool,
    pub ticks: Vec<Tick>,
    terrain_warnings: Vec<&'static str>,
    log: Option<Log>,
    deadline: Instant,
    system: System,
    peak: u64,
    sampled: Instant,
    last_line: String,
    cows: Option<u64>,
}

pub struct Start {
    time: Instant,
    cpu: u64,
    index: usize,
}

impl Server {
    /// Require live tick telemetry before issuing any workload commands.
    pub fn launch(install: &Install, dir: &Path, deadline: Instant) -> Result<Self> {
        let mut server = Self {
            process: Process::start(&mut install.command(dir))?,
            revision: install.revision.clone().unwrap_or_default(),
            native: install.kind == ServerImplementation::Unastar,
            ticks: vec![],
            terrain_warnings: vec![],
            log: None,
            deadline,
            system: System::new(),
            peak: 0,
            sampled: Instant::now(),
            last_line: String::new(),
            cows: None,
        };
        loop {
            let line = server.line_wait()?;
            if !server.native
                && let Some((_, version)) = line.split_once("INFO] Version: ")
            {
                server.revision = version.trim().to_string();
            }
            if line.contains("Server ready, entering tick loop")
                || line.contains("INFO] Server started")
            {
                break;
            }
        }
        ensure!(!server.revision.is_empty(), "missing server release");
        if !server.native {
            ensure!(
                crate::bds_version(&server.revision),
                "BDS {} does not match suite {}",
                server.revision,
                bench_schema::SUITE.bedrock_version
            );
        }
        if server.native {
            server.log = Some(Log {
                input: BufReader::new(
                    File::open(dir.join("ticks.jsonl")).context("missing --bench-out log")?,
                ),
                partial: vec![],
            });
        }
        server
            .advance(2)
            .context("waiting for server tick telemetry")?;
        server.commands(concat!(
            "gamerule domobspawning false\ngamerule dodaylightcycle false\n",
            "gamerule doweathercycle false\ngamerule randomtickspeed 0\n",
            "gamerule dotiledrops false\ntime set noon\nweather clear"
        ))?;
        Ok(server)
    }

    /// Accumulated CPU includes all server threads and excludes the runner and network clients.
    fn sample(&mut self) -> Result<u64> {
        let pid = Pid::from_u32(self.process.child.id());
        self.system.refresh_processes_specifics(
            ProcessesToUpdate::Some(&[pid]),
            true,
            ProcessRefreshKind::nothing()
                .with_memory()
                .with_cpu()
                .without_tasks(),
        );
        let p = self
            .system
            .process(pid)
            .context("server exited while sampling CPU/RSS")?;
        self.peak = self.peak.max(p.memory());
        self.sampled = Instant::now();
        Ok(p.accumulated_cpu_time())
    }

    /// Missing records invalidate every aggregate that follows them.
    fn accept(&mut self, t: Tick) -> Result<()> {
        ensure!(
            t.mspt_ms.is_finite() && t.mspt_ms >= 0.,
            "invalid tick duration"
        );
        if let Some(prev) = self.ticks.last() {
            ensure!(
                t.tick == prev.tick + 1,
                "gap in server tick log at {}",
                t.tick
            );
        }
        self.ticks.push(t);
        Ok(())
    }

    /// A bounded receive also samples a server stalled inside one long tick.
    pub fn poll(&mut self) -> Result<Option<String>> {
        ensure!(
            Instant::now() < self.deadline,
            "server timed out at tick {:?}, last output: {}",
            self.ticks.last().map(|t| t.tick),
            self.last_line
        );
        if self.sampled.elapsed() >= Duration::from_millis(25) {
            self.sample()?;
        }
        if self.native {
            while let Some(t) = self.log.as_mut().map(Log::read).transpose()?.flatten() {
                self.accept(t)?;
            }
        }
        match self.process.lines.recv_timeout(Duration::from_millis(4)) {
            Ok(line) => {
                if std::env::var_os("CB_SERVER_LOG").is_some() {
                    eprintln!("{line}");
                }
                if self.native {
                    if let Some(warning) = terrain_warning(&line)
                        && !self.terrain_warnings.contains(&warning)
                    {
                        self.terrain_warnings.push(warning);
                    }
                } else {
                    if let Some(tick) = Tick::bds(&line)? {
                        self.accept(tick)?;
                        return Ok(None);
                    }
                    if let Some((_, s)) = line.split_once("CB_COWS ") {
                        self.cows = Some(s.trim().parse()?);
                        return Ok(None);
                    }
                }
                if line.contains("The tick log ends here")
                    || line.contains("Cannot write the tick log")
                    || line.contains("[Scripting][error]")
                    || line.contains("ERROR] [Scripting]")
                {
                    bail!("{line}");
                }
                self.last_line.clone_from(&line);
                Ok(Some(line))
            }
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => bail!(
                "server output closed ({:?}), last output: {}",
                self.process.child.try_wait()?,
                self.last_line
            ),
        }
    }

    fn line_wait(&mut self) -> Result<String> {
        loop {
            if let Some(line) = self.poll()? {
                return Ok(line);
            }
        }
    }

    /// Wait for observed ticks, independent of the target TPS.
    pub fn advance(&mut self, n: usize) -> Result<()> {
        let end = self.ticks.len() + n;
        while self.ticks.len() < end {
            self.poll()?;
        }
        Ok(())
    }

    /// The scoreboard acknowledgement follows all command output, even without a player.
    pub fn batch(&mut self, commands: &str) -> Result<Vec<String>> {
        self.process.send(&format!(
            "{commands}\nscoreboard objectives add cb_sync dummy\nscoreboard objectives remove cb_sync"
        ))?;
        let mut replies = vec![];
        loop {
            let line = self.line_wait()?;
            if line.contains("commands.scoreboard.objectives.remove.success")
                || line.contains("Removed objective 'cb_sync'")
            {
                break;
            }
            if line.contains("console: ") || !self.native {
                replies.push(line);
            }
        }
        Ok(replies)
    }

    /// Reject a failed command even when the synchronization marker succeeded.
    pub fn commands(&mut self, commands: &str) -> Result<Vec<String>> {
        let replies = self.batch(commands)?;
        if let Some(error) = replies.iter().find(|s| failed(s)) {
            bail!(
                "command failed ({}) {error}",
                commands.lines().next().unwrap_or_default()
            );
        }
        Ok(replies)
    }

    /// The isolated Unastar arena should have no actors other than the summoned cows.
    pub fn census(&mut self) -> Result<u64> {
        if self.native {
            self.advance(1)?;
            return Ok(self.ticks.last().unwrap().entities_total);
        }
        self.cows = None;
        self.commands("scriptevent cbench:census count")?;
        while self.cows.is_none() {
            self.poll()?;
        }
        Ok(self.cows.unwrap())
    }

    /// Exclude all warmup, including the tick that executes the last setup command.
    pub fn begin(&mut self) -> Result<Start> {
        self.advance(2)?;
        self.peak = 0;
        let cpu = self.sample()?;
        Ok(Start {
            time: Instant::now(),
            cpu,
            index: self.ticks.len(),
        })
    }

    /// Retain only ticks recorded while the full workload was present.
    pub fn finish(&mut self, start: Start, players: u16, mobs: Option<u64>) -> Result<Window> {
        let cpu = self
            .sample()?
            .checked_sub(start.cpu)
            .context("CPU counter went backwards")?;
        let ticks = &self.ticks[start.index..];
        ensure!(
            ticks.iter().all(|t| t.players_online == players),
            "player count changed during measurement"
        );
        if let Some(count) = mobs
            && self.native
        {
            ensure!(
                ticks.iter().all(|t| t.entities_total == count),
                "actor count changed during measurement"
            );
        }
        let mut window = Window::new(ticks, start.time.elapsed(), cpu, self.peak, self.native)?;
        window.terrain_warnings.clone_from(&self.terrain_warnings);
        Ok(window)
    }

    /// Ask BDS to commit pending terrain writes before closing a generated world.
    pub fn flush(&mut self) -> Result<()> {
        if self.native {
            return Ok(());
        }
        self.commands("save hold")?;
        loop {
            let lines = self.batch("save query")?;
            if lines
                .iter()
                .any(|s| s.contains("Files are now ready") || s.contains("benchmark/level.dat:"))
            {
                break;
            }
            ensure!(
                lines.iter().any(|s| s.contains("not been completed")
                    || s.contains("not yet")
                    || s.contains("not done")),
                "unexpected save status: {lines:?}"
            );
        }
        self.commands("save resume")?;
        Ok(())
    }

    /// Wait for pending writes before inspecting or reopening this world.
    pub fn stop(mut self) -> Result<()> {
        self.process.send("stop")?;
        loop {
            if let Some(status) = self.process.child.try_wait()? {
                ensure!(status.success(), "server stopped with {status}");
                return Ok(());
            }
            ensure!(Instant::now() < self.deadline, "server shutdown timed out");
            thread::sleep(Duration::from_millis(10));
        }
    }
}

pub fn failed(s: &str) -> bool {
    s.contains("ERROR console:") || s.contains(" ERROR]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jsonl_accepts_split_writes_but_fails_a_malformed_record() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let mut log = Log {
            input: BufReader::new(file.reopen().unwrap()),
            partial: vec![],
        };
        write!(file, "{{\"tick\":10,").unwrap();
        assert!(log.read().unwrap().is_none());
        let tail = r#""mspt_ms":7.75,"stages_ms":{"entities":1.25},"players_online":1,"entities_total":0,"wire_bytes_out":32,"chunks_sent":2,"packets_dropped":0,"skipped_ticks":0}"#;
        writeln!(file, "{tail}").unwrap();
        let tick = log.read().unwrap().unwrap();
        assert_eq!(tick.tick, 10);
        assert_eq!(tick.mspt_ms, 7.75);
        assert_eq!(tick.stages_ms["entities"], 1.25);
        writeln!(file, "{{}}").unwrap();
        assert!(log.read().is_err());
    }

    #[test]
    fn bds_rejects_partial_tick_census_and_ignores_console_chatter() {
        assert!(Tick::bds("INFO] 256 blocks compared").unwrap().is_none());
        assert!(Tick::bds("WARN] [Scripting] CB_TICK [25,52]").is_err());
        let tick = Tick::bds("WARN] [Scripting] CB_TICK [25,52,100]")
            .unwrap()
            .unwrap();
        assert_eq!(
            (tick.tick, tick.mspt_ms, tick.players_online),
            (25, 52., 100)
        );
    }

    #[test]
    fn tick_summary_keeps_intervals_distinct_from_processing_time() {
        let mut ticks: Vec<_> = (0..100)
            .map(|tick| Tick {
                tick,
                mspt_ms: 2.,
                chunks_sent: 2,
                wire_bytes_out: 25,
                ..Tick::default()
            })
            .collect();
        ticks[7].mspt_ms = 51.;
        ticks[7].skipped_ticks = 1;
        let window = Window::new(&ticks, Duration::from_secs(5), 400, 12345, true).unwrap();
        assert_eq!(window.tps, 20.);
        assert_eq!(window.max_tick_ms, 51.);
        assert_eq!(window.p99_tick_ms, 2.);
        assert_eq!(window.over_50_ms, 1);
        assert_eq!(window.skipped_ticks, Some(1));
        assert_eq!(window.wire_bytes_out, Some(2500));
        assert_eq!(window.chunks_sent, Some(200));
        let bds = Window::new(&ticks, Duration::from_secs(5), 400, 12345, false).unwrap();
        assert_ne!(bds.tick_source, window.tick_source);
        assert!(bds.wire_bytes_out.is_none());
        assert!(Window::new(&[], Duration::from_secs(5), 400, 12345, true).is_err());
    }

    #[test]
    fn leftover_charge_writes_evidence_but_fails_the_run() {
        use crate::{Run, report, workload::Blast};
        use bench_schema::{SERVER_SUITE, ServerBenchmarkResult, ServerCase, TntResult};
        let dir = tempfile::tempdir().unwrap();
        let mut result: ServerBenchmarkResult = serde_json::from_str(include_str!(
            "../../../examples/server-gen-101.synthetic.json"
        ))
        .unwrap();
        result.case = ServerCase::Tnt10164;
        result.chunks = None;
        result.parity = None;
        result.worst_tick_ms = Some(51);
        result.tnt = Some(TntResult {
            dimensions: SERVER_SUITE.tnt_dimensions,
            blocks_destroyed: 11000,
            leftover_tnt: 1,
            total_clear_ms: result.wall_ms,
        });
        let tick = Tick {
            mspt_ms: 50.9,
            ..Tick::default()
        };
        let run = Run {
            revision: result.revision.clone(),
            window: Window::new(
                &[tick],
                Duration::from_millis(result.wall_ms),
                result.cpu_ms,
                result.peak_rss_bytes,
                true,
            )
            .unwrap(),
            blast: Some(Blast {
                blocks_destroyed: 11000,
                leftover_tnt: 1,
                chunks_modified: 4,
            }),
            delivery: None,
            hashes: None,
        };
        assert!(report(dir.path(), &result, &run, None).is_err());
        let raw: ServerBenchmarkResult =
            serde_json::from_reader(File::open(dir.path().join("result.json")).unwrap()).unwrap();
        assert!(raw.reduce().is_ok());
        let summary: serde_json::Value =
            serde_json::from_reader(File::open(dir.path().join("report.json")).unwrap()).unwrap();
        assert_eq!(summary["complete"], false);
        assert_eq!(summary["chunks_modified"], 4);
        assert!(
            std::fs::read_to_string(dir.path().join("report.html"))
                .unwrap()
                .contains("Incomplete")
        );
    }
}
