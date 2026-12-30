use crate::install::Install;
use anyhow::{Context, Result, bail, ensure};
use bench_schema::{
    Cpu, GeneratorMode, Platform, ServerHardware, ServerImplementation, TickSource,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{BufRead, BufReader, Read, Seek, Write},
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
    input: Option<mpsc::Sender<String>>,
    written: Receiver<std::io::Result<()>>,
    deadline: Instant,
    pub lines: Receiver<(Instant, String)>,
}

impl Process {
    /// Drain stdout concurrently so command bursts cannot fill both pipes.
    pub fn start(cmd: &mut Command, deadline: Instant) -> Result<Self> {
        ensure!(deadline > Instant::now(), "process deadline expired");
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .with_context(|| format!("starting {:?}", cmd.get_program()))?;
        let stdout = child.stdout.take().unwrap();
        let (tx, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send((Instant::now(), line)).is_err() {
                    break;
                }
            }
        });
        let mut stdin = child.stdin.take().unwrap();
        let (input, commands) = mpsc::channel::<String>();
        let (ack, written) = mpsc::channel();
        thread::spawn(move || {
            for command in commands {
                if ack.send(writeln!(stdin, "{command}")).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            lines,
            input: Some(input),
            written,
            deadline,
        })
    }

    pub fn send(&mut self, s: &str) -> Result<()> {
        let time = self
            .deadline
            .checked_duration_since(Instant::now())
            .context("command timed out")?;
        self.input
            .as_ref()
            .context("closed command stream")?
            .send(s.to_owned())?;
        self.written
            .recv_timeout(time)
            .context("command write timed out")??;
        Ok(())
    }

    /// Wait for exit without blocking on a child that stops reading its input.
    fn wait(&mut self) -> Result<std::process::ExitStatus> {
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status);
            }
            ensure!(Instant::now() < self.deadline, "child process timed out");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Capture a one-shot command, keeping diagnostics off its JSON stream.
    pub fn output(cmd: &mut Command, input: Option<String>, deadline: Instant) -> Result<String> {
        let mut errors = tempfile::tempfile()?;
        let mut child = Self::start(cmd.stderr(errors.try_clone()?), deadline)?;
        let sent = input.map(|payload| child.send(&payload)).transpose();
        child.input.take();
        let status = child.wait()?;
        if !status.success() {
            errors.rewind()?;
            let mut message = String::new();
            errors.take(8192).read_to_string(&mut message)?;
            bail!("child exited with {status}: {message}");
        }
        sent?;
        let mut output = String::new();
        loop {
            match child
                .lines
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok((_, line)) => {
                    output.push_str(&line);
                    output.push('\n');
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(output),
                Err(RecvTimeoutError::Timeout) => bail!("child output timed out"),
            }
        }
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
    /// Time BDS tick messages on the monotonic clock, independent of wall-clock changes.
    fn bds(line: &str, received: Instant, last: &mut Option<Instant>) -> Result<Option<Self>> {
        let Some((_, data)) = line.split_once("CB_TICK ") else {
            return Ok(None);
        };
        let (tick, players_online) = serde_json::from_str(data.trim())?;
        let mspt_ms = last.replace(received).map_or(0., |prev| {
            received.duration_since(prev).as_secs_f64() * 1000.
        });
        Ok(Some(Self {
            tick,
            mspt_ms,
            players_online,
            ..Self::default()
        }))
    }
}

/// Keep generator limitations visible without copying paths or raw server logs.
fn terrain_warning(mode: &mut GeneratorMode, line: &str) -> Option<&'static str> {
    if line.contains("Using standalone BDS terrain") {
        *mode = GeneratorMode::UnastarStandaloneBds;
        Some("No Java inputs. Using standalone BDS terrain.")
    } else if line.contains("No Overworld climate report supplied") {
        *mode = GeneratorMode::UnastarPlainsFallback;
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
    pub tick_source: TickSource,
    pub generator_mode: GeneratorMode,
    pub terrain_warnings: Vec<&'static str>,
    pub ticks: usize,
    pub tick_span_ms: f64,
    pub trailing_tick_ms: Option<f64>,
    pub tps: f64,
    pub mean_tick_ms: f64,
    pub p99_tick_ms: f64,
    pub max_tick_ms: f64,
    pub worst_tick_stages_ms: Option<std::collections::BTreeMap<String, f64>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub over_50_ms: Option<usize>,
    pub cpu_below_resolution: bool,
    pub skipped_ticks: Option<u64>,
    pub wire_bytes_out: Option<u64>,
    pub chunks_sent: Option<u64>,
    pub packets_dropped: Option<u64>,
}

impl Window {
    /// A stream may finish inside one paced interval. Do not attribute that whole tick to it.
    pub fn worst_tick_ms(&self) -> Option<u64> {
        let ms = self.max_tick_ms.ceil() as u64;
        (ms > 0 && ms <= self.wall_ms).then_some(ms)
    }

    fn new(
        ticks: &[Tick],
        wall: Duration,
        cpu_ms: u64,
        peak_rss_bytes: u64,
        native: bool,
    ) -> Result<Self> {
        ensure!(!wall.is_zero(), "empty wall window");
        let mut times: Vec<_> = ticks.iter().map(|t| t.mspt_ms).collect();
        times.sort_by(f64::total_cmp);
        let n = times.len();
        Ok(Self {
            wall_ms: (wall.as_secs_f64() * 1000.).ceil() as u64,
            cpu_ms,
            cpu_below_resolution: cpu_ms == 0,
            peak_rss_bytes,
            terrain_warnings: vec![],
            generator_mode: if native {
                GeneratorMode::UnastarBedrock
            } else {
                GeneratorMode::Bds
            },
            tick_source: if native {
                TickSource::UnastarProcessingMspt
            } else {
                TickSource::BdsPacedInterval
            },
            ticks: n,
            tick_span_ms: if n == 0 {
                0.
            } else {
                wall.as_secs_f64() * 1000.
            },
            trailing_tick_ms: None,
            tps: n as f64 / wall.as_secs_f64(),
            mean_tick_ms: times.iter().sum::<f64>() / n.max(1) as f64,
            p99_tick_ms: times
                .get((99 * n).div_ceil(100).saturating_sub(1))
                .copied()
                .unwrap_or_default(),
            max_tick_ms: times.last().copied().unwrap_or_default(),
            worst_tick_stages_ms: (native && n > 0).then(|| {
                ticks
                    .iter()
                    .max_by(|a, b| a.mspt_ms.total_cmp(&b.mspt_ms))
                    .unwrap()
                    .stages_ms
                    .clone()
            }),
            over_50_ms: native.then(|| times.iter().filter(|&&t| t > 50.).count()),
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
    ticks: Vec<(Instant, Tick)>,
    generator_mode: GeneratorMode,
    terrain_warnings: Vec<&'static str>,
    log: Option<Log>,
    pub deadline: Instant,
    system: System,
    peak: u64,
    sampled: Instant,
    last_line: String,
    actors: Option<u64>,
    stored: bool,
    last_tick: Option<Instant>,
    previous: Option<u64>,
}

#[derive(Default)]
pub struct Samples {
    wall: Duration,
    tick_span: Duration,
    cpu: u64,
    peak: u64,
    ticks: Vec<Tick>,
    trailing_tick_ms: Option<f64>,
}

impl Samples {
    /// Add one active interval. Its end counters precede any persistence or telemetry wait.
    fn record(&mut self, start: &Start, end: Instant, cpu: u64, peak: u64) -> Result<()> {
        self.wall += end
            .checked_duration_since(start.time)
            .context("end before start")?;
        self.cpu += cpu
            .checked_sub(start.cpu)
            .context("CPU counter went backwards")?;
        self.peak = self.peak.max(peak);
        Ok(())
    }
}

pub struct Start {
    time: Instant,
    cpu: u64,
    index: usize,
}

impl Server {
    fn new(process: Process, revision: String, native: bool) -> Self {
        Self {
            deadline: process.deadline,
            process,
            revision,
            native,
            ticks: vec![],
            terrain_warnings: vec![],
            generator_mode: if native {
                GeneratorMode::UnastarBedrock
            } else {
                GeneratorMode::Bds
            },
            log: None,
            system: System::new(),
            peak: 0,
            sampled: Instant::now(),
            last_line: String::new(),
            actors: None,
            stored: false,
            last_tick: None,
            previous: None,
        }
    }

    /// Require live tick telemetry before issuing any workload commands.
    pub fn launch(install: &Install, dir: &Path, deadline: Instant) -> Result<Self> {
        let mut server = Self::new(
            Process::start(&mut install.command(dir), deadline)?,
            install.revision.clone().unwrap_or_default(),
            install.kind == ServerImplementation::Unastar,
        );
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
        if let Some(prev) = self.previous {
            ensure!(t.tick == prev + 1, "gap in server tick log at {}", t.tick);
        }
        self.previous = Some(t.tick);
        self.ticks
            .push((self.last_tick.context("missing tick observation")?, t));
        Ok(())
    }

    pub fn latest(&self) -> &Tick {
        &self.ticks.last().unwrap().1
    }

    pub fn poll(&mut self) -> Result<Option<String>> {
        self.poll_for(Duration::from_millis(4))
    }

    /// A bounded receive also samples a server stalled inside one long tick.
    pub fn poll_for(&mut self, wait: Duration) -> Result<Option<String>> {
        ensure!(
            Instant::now() < self.deadline,
            "server timed out at tick {:?}, last output: {}",
            self.previous,
            self.last_line
        );
        if self.sampled.elapsed() >= Duration::from_millis(25) {
            self.sample()?;
        }
        if let Some(tick) = self.log.as_mut().map(Log::read).transpose()?.flatten() {
            self.last_tick = Some(Instant::now());
            self.accept(tick)?;
            return Ok(None);
        }
        match self.process.lines.recv_timeout(wait) {
            Ok((received, line)) => {
                if std::env::var_os("CB_SERVER_LOG").is_some() {
                    eprintln!("{line}");
                }
                if self.native {
                    if let Some(warning) = terrain_warning(&mut self.generator_mode, &line)
                        && !self.terrain_warnings.contains(&warning)
                    {
                        self.terrain_warnings.push(warning);
                    }
                } else {
                    if let Some(tick) = Tick::bds(&line, received, &mut self.last_tick)? {
                        self.accept(tick)?;
                        return Ok(None);
                    }
                    if line.contains("CB_STORED") {
                        self.stored = true;
                        return Ok(None);
                    }
                    if let Some((_, s)) = line.split_once("CB_ENTITIES ") {
                        self.actors = Some(s.trim().parse()?);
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

    /// End a timed query on its own response without waiting for a second command.
    pub fn query(
        &mut self,
        command: &str,
        success: fn(&str) -> bool,
        absent: fn(&str) -> bool,
    ) -> Result<bool> {
        self.process.send(command)?;
        loop {
            let line = self.line_wait()?;
            if absent(&line) {
                return Ok(false);
            }
            if success(&line) {
                return Ok(true);
            }
            ensure!(!failed(&line), "query {command} failed: {line}");
        }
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

    /// The script acknowledges only after restoring all touched cells.
    pub fn store_tile(&mut self, command: &str) -> Result<()> {
        self.stored = false;
        self.commands(command)?;
        while !self.stored {
            self.poll()?;
        }
        Ok(())
    }

    /// The isolated Unastar arena should have no actors other than the summoned cows.
    pub fn census(&mut self) -> Result<u64> {
        if self.native {
            self.advance(1)?;
            return Ok(self.latest().entities_total);
        }
        self.actors = None;
        self.commands("scriptevent cbench:census count")?;
        while self.actors.is_none() {
            self.poll()?;
        }
        Ok(self.actors.unwrap())
    }

    /// A partial line belongs to the backlog even if its newline arrives after the drain.
    fn drain_native(&mut self) -> Result<bool> {
        let before = self.previous;
        while let Some(log) = self.log.as_mut()
            && (!log.partial.is_empty() || !log.input.fill_buf()?.is_empty())
        {
            self.advance(1)?;
        }
        Ok(before != self.previous)
    }

    /// Require two fresh warmup ticks. A burst from the async writer resets the boundary.
    pub fn begin(&mut self) -> Result<Start> {
        self.drain_native()?;
        loop {
            self.advance(1)?;
            if self.drain_native()? {
                continue;
            }
            self.advance(1)?;
            self.peak = 0;
            let cpu = self.sample()?;
            if !self.drain_native()? {
                return Ok(Start {
                    time: self.last_tick.context("missing tick boundary")?,
                    cpu,
                    index: self.ticks.len(),
                });
            }
        }
    }

    /// A client receipt can precede the last tick observed while waiting on the server.
    pub fn capture(&mut self, start: Start, samples: &mut Samples, end: Instant) -> Result<()> {
        samples.record(&start, end, self.sample()?, self.peak)?;
        let mut last = start.time;
        for (observed, tick) in self.ticks.drain(start.index..) {
            if observed <= end {
                last = observed;
                samples.ticks.push(tick);
            } else if samples.ticks.is_empty() && samples.trailing_tick_ms.is_none() {
                samples.trailing_tick_ms = Some(tick.mspt_ms);
            }
        }
        samples.tick_span += last
            .checked_duration_since(start.time)
            .context("stale tick")?;
        Ok(())
    }

    pub fn finish(
        &mut self,
        start: Start,
        players: u16,
        mobs: Option<u64>,
        end: Instant,
    ) -> Result<Window> {
        let mut samples = Samples::default();
        self.capture(start, &mut samples, end)?;
        if samples.ticks.is_empty() && players == 1 && samples.trailing_tick_ms.is_none() {
            self.advance(1)?;
            let tick = self.latest();
            ensure!(tick.players_online == players, "player disconnected");
            samples.trailing_tick_ms = Some(tick.mspt_ms);
        }
        if mobs.is_some() && self.native {
            let processing_ms: f64 = samples.ticks.iter().map(|t| t.mspt_ms).sum();
            ensure!(
                processing_ms <= samples.tick_span.as_secs_f64() * 1000.,
                "delayed tick telemetry exceeds the measured tick span"
            );
        }
        self.summarize(samples, players, mobs)
    }

    /// Keep gaps between tile measurements out of every aggregate.
    pub fn summarize(&self, samples: Samples, players: u16, mobs: Option<u64>) -> Result<Window> {
        let ticks = &samples.ticks;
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
        ensure!(
            !ticks.is_empty() || samples.trailing_tick_ms.is_some(),
            "no ticks in measurement window"
        );
        let mut window = Window::new(ticks, samples.wall, samples.cpu, samples.peak, self.native)?;
        window.trailing_tick_ms = samples.trailing_tick_ms;
        // A partial tick at the end of every tile can otherwise depress generation TPS.
        if !samples.tick_span.is_zero() {
            window.tick_span_ms = samples.tick_span.as_secs_f64() * 1000.;
            window.tps = window.ticks as f64 / samples.tick_span.as_secs_f64();
        }
        window.generator_mode = self.generator_mode;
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
        let status = self.process.wait()?;
        ensure!(status.success(), "server stopped with {status}");
        Ok(())
    }
}

pub fn failed(s: &str) -> bool {
    s.contains("ERROR console:") || s.contains(" ERROR]")
}

#[cfg(all(test, unix))]
mod window_tests;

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
        let now = Instant::now();
        let mut last = Some(now);
        assert!(
            Tick::bds("INFO] 256 blocks compared", now, &mut last)
                .unwrap()
                .is_none()
        );
        assert!(Tick::bds("WARN] [Scripting] CB_TICK [25]", now, &mut last).is_err());
        let tick = Tick::bds(
            "WARN] [Scripting] CB_TICK [25,100]",
            now + Duration::from_millis(52),
            &mut last,
        )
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
        assert_eq!(window.over_50_ms, Some(1));
        assert_eq!(window.skipped_ticks, Some(1));
        assert_eq!(window.wire_bytes_out, Some(2500));
        assert_eq!(window.chunks_sent, Some(200));
        let bds = Window::new(&ticks, Duration::from_secs(5), 400, 12345, false).unwrap();
        assert_ne!(bds.tick_source, window.tick_source);
        assert!(bds.wire_bytes_out.is_none());
        assert!(
            serde_json::to_value(&bds)
                .unwrap()
                .get("over_50_ms")
                .is_none()
        );
        assert!(Window::new(&[], Duration::ZERO, 400, 12345, true).is_err());
    }

    #[test]
    fn leftover_charge_writes_incomplete_evidence() {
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
            saved_to_tmpfs: false,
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
        report(dir.path(), &result, &run, None).unwrap();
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

    #[test]
    fn active_intervals_exclude_saves_and_trailing_tick_waits() {
        let base = Instant::now();
        let mut samples = Samples::default();
        for (at, cpu) in [(0, 20), (4000, 1500)] {
            let start = Start {
                time: base + Duration::from_millis(at),
                cpu,
                index: 0,
            };
            samples
                .record(
                    &start,
                    start.time + Duration::from_millis(37),
                    cpu + 6,
                    at + 20,
                )
                .unwrap();
        }
        assert_eq!(samples.wall, Duration::from_millis(74));
        assert_eq!(samples.cpu, 12);
        assert_eq!(samples.peak, 4020);
    }

    #[test]
    fn incomplete_stream_tick_has_no_in_window_peak_or_cpu_rate() {
        let w = Window::new(&[], Duration::from_millis(7), 0, 100, false).unwrap();
        assert_eq!(w.ticks, 0);
        assert_eq!(w.worst_tick_ms(), None);
        assert!(w.cpu_below_resolution);
        assert_eq!(w.wall_ms, 7);
    }

    #[test]
    fn unastar_fallback_diagnostics_change_the_effective_generator() {
        for (line, want) in [
            (
                "Using standalone BDS terrain.",
                GeneratorMode::UnastarStandaloneBds,
            ),
            (
                "No Overworld climate report supplied",
                GeneratorMode::UnastarPlainsFallback,
            ),
        ] {
            let mut mode = GeneratorMode::UnastarBedrock;
            assert!(terrain_warning(&mut mode, line).is_some());
            assert_eq!(mode, want);
        }
    }

    #[cfg(unix)]
    #[test]
    fn blocked_stdin_and_non_exiting_inspection_obey_deadlines() {
        for input in [Some("x".repeat(2 * 1024 * 1024)), None] {
            let command = &mut Command::new("sh");
            command.args(["-c", "while :; do :; done"]);
            let err = Process::output(command, input, Instant::now() + Duration::from_millis(100))
                .unwrap_err();
            assert!(err.to_string().contains("timed out"), "{err}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn inspection_preserves_child_diagnostics() {
        let err = Process::output(
            Command::new("sh").args(["-c", "echo bad-column >&2; exit 1"]),
            None,
            Instant::now() + Duration::from_secs(5),
        )
        .unwrap_err();
        assert!(err.to_string().contains("bad-column"));
    }
}
