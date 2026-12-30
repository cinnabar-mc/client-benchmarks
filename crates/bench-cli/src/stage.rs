//! Runs the server side of one visit and starts the scene together with the collector.
use crate::{
    adapters::{find_slot, read_json},
    interrupt,
    unastar::{Event, Inputs, NO_AUTOSAVE, Server, config, write_files},
    worlds::Snapshot,
};
use anyhow::{Context, Result, bail, ensure};
use bench_scenes::Visit;
use bench_schema::{SUITE, Scene, Slot};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        mpsc::{self, RecvTimeoutError, Sender},
    },
    thread::JoinHandle,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Restoring the world and starting the server.
    Starting,
    /// No player yet, or still loading.
    Joining,
    Warmup,
    /// The scene waits for `capture`.
    Ready,
    /// A join scene waits for the client to connect.
    Connect,
    /// A join scene started, but its player is not in the world yet.
    Loading,
    Running,
    /// These two outlive the stage, so that `capture` learns how it ended.
    Finished,
    Failed,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    /// Differs between two runs of `serve`.
    attempt: u64,
    visit: u16,
    phase: Phase,
    /// Proves that the stage is alive.
    beat_ms: u64,
    /// When the scene started. It never changes afterwards.
    started_ms: Option<u64>,
}

const POLL: Duration = Duration::from_millis(20);
const BEAT: Duration = Duration::from_millis(500);
/// A state older than this belongs to a stage that stopped.
const STALE_MS: u64 = 5_000;
/// The scene and the collector may start this far apart. Tests share a busy machine.
const LATE_MS: u64 = if cfg!(test) { 5_000 } else { 500 };
/// Spaces fill every state up to this length, so that it covers the one before.
const STATE_LEN: usize = 160;

fn state_path(root: &Path) -> PathBuf {
    root.join("server/stage.json")
}
fn request_path(root: &Path) -> PathBuf {
    root.join("server/start-request")
}

pub fn unix_ms(time: SystemTime) -> u64 {
    let since = time.duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_millis() as u64)
}
pub fn now_ms() -> u64 {
    unix_ms(SystemTime::now())
}

/// The side that runs the scene. A thread keeps its state file fresh while a server starts or the
/// disk is busy. It counts as failed unless [`Stage::finish`] ends it.
struct Stage {
    root: PathBuf,
    state: Arc<Mutex<State>>,
    wake: Option<Sender<()>>,
    writer: Option<JoinHandle<()>>,
}

impl Stage {
    fn new(root: &Path, visit: u16) -> Result<Self> {
        remove(&request_path(root))?;
        remove(&state_path(root))?;
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos() as u64;
        let state = State {
            attempt: nanos ^ (u64::from(std::process::id()) << 32),
            visit,
            phase: Phase::Starting,
            beat_ms: now_ms(),
            started_ms: None,
        };
        let mut file = File::create_new(state_path(root))?;
        write(&mut file, state)?;
        let state = Arc::new(Mutex::new(state));
        let (wake, woken) = mpsc::channel();
        let shared = state.clone();
        let writer = std::thread::spawn(move || {
            loop {
                let last = woken.recv_timeout(BEAT) == Err(RecvTimeoutError::Disconnected);
                let mut state = *lock(&shared);
                state.beat_ms = now_ms();
                // `capture` notices when the file gets old.
                let _ = write(&mut file, state);
                if last {
                    break;
                }
            }
        });
        Ok(Self {
            root: root.into(),
            state,
            wake: Some(wake),
            writer: Some(writer),
        })
    }

    fn enter(&self, phase: Phase) {
        lock(&self.state).phase = phase;
        if let Some(wake) = &self.wake {
            let _ = wake.send(());
        }
    }

    /// The scene runs since `started_ms`, which was taken before its first command.
    fn run(&self, started_ms: u64, phase: Phase) {
        lock(&self.state).started_ms = Some(started_ms);
        self.enter(phase);
    }

    fn requested(&self) -> bool {
        request_path(&self.root).exists()
    }

    fn finish(self) {
        lock(&self.state).phase = Phase::Finished;
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        if state.phase != Phase::Finished {
            state.phase = Phase::Failed;
        }
        drop(state);
        // The writer saves the last state when it can no longer be woken.
        self.wake = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        let _ = fs::remove_file(request_path(&self.root));
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Write in place. A file system may flush a file that replaces another, which takes seconds on a
/// busy disk.
fn write(file: &mut File, state: State) -> io::Result<()> {
    let mut text = serde_json::to_vec(&state)?;
    debug_assert!(text.len() <= STATE_LEN);
    text.resize(STATE_LEN, b' ');
    file.rewind()?;
    file.write_all(&text)
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// What `capture` finds in the state file.
enum Seen {
    Nothing,
    /// Half written, or from a stage that stopped without cleaning up.
    Unclear,
    State(State),
}

fn look(root: &Path) -> Seen {
    let path = state_path(root);
    match read_json::<State>(&path) {
        Ok(state)
            if matches!(state.phase, Phase::Finished | Phase::Failed)
                || now_ms().abs_diff(state.beat_ms) < STALE_MS =>
        {
            Seen::State(state)
        }
        _ if path.exists() => Seen::Unclear,
        _ => Seen::Nothing,
    }
}

const AGAIN: &str = "Serve the visit again";

/// The run of `serve` whose scene a capture started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StagedRun {
    attempt: u64,
    started_ms: u64,
}

impl StagedRun {
    /// Require that the scene and whatever began at `time_ms` started together.
    pub fn meets(&self, time_ms: u64) -> Result<()> {
        let apart = time_ms.abs_diff(self.started_ms);
        ensure!(
            apart < LATE_MS,
            "the scene and its recording started {apart} ms apart. {AGAIN}"
        );
        Ok(())
    }

    /// Call this after the window. Require that this run, not a later one, got through it.
    pub fn confirm(&self, root: &Path) -> Result<()> {
        let mut seen = look(root);
        for _ in 0..5 {
            // Perhaps half written.
            if matches!(seen, Seen::Unclear) {
                std::thread::sleep(POLL);
                seen = look(root);
            }
        }
        let same = |state: &State| state.attempt == self.attempt;
        let phase = match seen {
            Seen::State(state) if same(&state) => state.phase,
            Seen::Unclear => bail!("the server stopped during the capture. {AGAIN}"),
            _ => bail!("`serve` was started again during the capture. {AGAIN}"),
        };
        ensure!(
            phase != Phase::Loading,
            "the client did not join during the capture. {AGAIN}"
        );
        ensure!(
            matches!(phase, Phase::Running | Phase::Finished),
            "the client or the server left during the capture. {AGAIN}"
        );
        Ok(())
    }
}

/// Called by `capture`. If a stage runs this visit, wait for its warmup and for `armed`, then start
/// the scene. Without one, return nothing. Prepare the collector first, because the scene does not
/// wait. Call `armed` only while the stage is ready.
pub fn begin(
    root: &Path,
    slot: Slot,
    mut armed: impl FnMut() -> Result<bool>,
) -> Result<Option<StagedRun>> {
    let (mut staged, mut requested) = (None, false);
    let mut clear = Instant::now();
    loop {
        interrupt::check()?;
        match look(root) {
            Seen::Nothing if staged.is_none() => return Ok(None),
            Seen::Unclear if staged.is_none() && clear.elapsed() > POLL * 5 => return Ok(None),
            Seen::Unclear if clear.elapsed() < Duration::from_millis(STALE_MS) => {}
            Seen::Nothing | Seen::Unclear => bail!("the server stopped before the scene started"),
            // An earlier visit ended. This one runs without a stage.
            Seen::State(state)
                if staged.is_none()
                    && (state.phase == Phase::Finished
                        || state.phase == Phase::Failed && state.visit != slot.number) =>
            {
                return Ok(None);
            }
            Seen::State(state) => {
                ensure!(
                    state.visit == slot.number,
                    "the server is staging visit {}",
                    state.visit
                );
                ensure!(
                    *staged.get_or_insert(state.attempt) == state.attempt,
                    "`serve` was started again. Capture the visit again"
                );
                clear = Instant::now();
                match state.phase {
                    Phase::Failed => bail!("`serve` failed. {AGAIN}"),
                    Phase::Loading | Phase::Running if requested => {
                        let run = StagedRun {
                            attempt: state.attempt,
                            started_ms: state.started_ms.context("no start time")?,
                        };
                        run.meets(now_ms())?;
                        return Ok(Some(run));
                    }
                    Phase::Loading | Phase::Running | Phase::Finished => {
                        bail!("this scene already ran. {AGAIN}")
                    }
                    Phase::Ready if !requested && armed()? => {
                        fs::write(request_path(root), [])?;
                        requested = true;
                    }
                    _ => {}
                }
            }
        }
        std::thread::sleep(POLL);
    }
}

/// How long each part of a visit takes.
pub struct Timing {
    /// For the client to load the world before the warmup. Wider views load longer.
    settle: Duration,
    /// Between two repetitions of the pose.
    pause: Duration,
    warmup: Duration,
    window: Duration,
    /// Keep the server for this long after the window, while the collector stops.
    tail: Duration,
    /// Until the scene decays, from the start of the warmup.
    expiry: Option<Duration>,
}

impl Timing {
    pub fn of(scene: Scene, visit: &Visit) -> Self {
        let seconds = |n: u16| Duration::from_secs(n.into());
        Self {
            settle: seconds(15 + scene.rail().render_distance / 2),
            pause: seconds(2),
            warmup: seconds(SUITE.warmup_seconds),
            window: seconds(SUITE.window_seconds),
            tail: seconds(10),
            expiry: visit.expires.map(seconds),
        }
    }
}

/// A server with a freshly restored world and the functions of one visit.
pub fn open(
    server: &Path,
    worlds: &Path,
    scene: Scene,
    visit: &Visit,
    inputs: &Inputs,
    log: &Path,
) -> Result<Server> {
    let snapshot = Snapshot::open(worlds, visit.world, scene)?;
    // Builds of one revision for two systems differ, so this is no error.
    for name in snapshot.changed(inputs)? {
        eprintln!(
            "Warning: world {} was prepared with another {name}.",
            visit.world
        );
    }
    snapshot.restore(worlds, server)?;
    let functions: Vec<_> = visit
        .functions
        .iter()
        .map(|(name, text)| {
            let path = format!("behavior_packs/visit/functions/{name}.mcfunction");
            (path, text.clone().into_bytes())
        })
        .collect();
    write_files(&server.join("worlds/default"), &functions)?;
    let text = config(
        scene.rail().render_distance,
        NO_AUTOSAVE,
        Some((visit.anchor, visit.gamemode)),
        visit.needs_pack,
    );
    fs::write(server.join("unastar.toml"), text)?;
    println!("World {} · {}", visit.world, snapshot.digest()?);
    Server::start(inputs, server, log)
}

/// Wait for one event.
fn wait_for(server: &mut Server, wanted: Event) -> Result<()> {
    while server.event(POLL)? != Some(wanted) {}
    Ok(())
}

/// Let time pass. Fail if the player leaves.
pub fn hold(server: &mut Server, time: Duration) -> Result<()> {
    let start = Instant::now();
    loop {
        let left = time.saturating_sub(start.elapsed());
        ensure!(
            server.event(left.min(POLL))? != Some(Event::Left),
            "the client left the server"
        );
        if left.is_zero() {
            return Ok(());
        }
    }
}

/// Repeat the pose until the client has loaded, because it can ignore one while loading.
pub fn settle(server: &mut Server, visit: &Visit, timing: &Timing) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < timing.settle {
        server.run(&visit.pose)?;
        hold(server, timing.pause)?;
    }
    server.run(&visit.pose)
}

pub fn serve(root: &Path, number: u16, worlds: &Path, inputs: &Inputs) -> Result<()> {
    let slot = find_slot(root, number)?;
    // First, so that a `capture` that starts now waits for this stage.
    let stage = Stage::new(root, number)?;
    let visit = Visit::of(slot.scene, slot.speed_bps, SUITE.window_seconds);
    let timing = Timing::of(slot.scene, &visit);
    let folder = root.join("server");
    let log = folder.join("server.log");
    let mut server = open(&folder, worlds, slot.scene, &visit, inputs, &log)?;
    stage.enter(Phase::Joining);
    play(&mut server, &stage, slot, &visit, &timing)?;
    stage.finish();
    println!("Stopping the server.");
    server.stop()
}

/// Run one visit from the first connection to the end of its window.
fn play(
    server: &mut Server,
    stage: &Stage,
    slot: Slot,
    visit: &Visit,
    timing: &Timing,
) -> Result<()> {
    let rail = slot.scene.rail();
    let (id, client) = (slot.id(), slot.client.name());
    println!("{id} · join {} with {client}", SUITE.endpoint);
    if let Some(task) = &rail.operator {
        println!("Operator · {task}");
    }
    let start = if rail.join {
        connect(server, stage, slot.scene, timing)?
    } else {
        wait_for(server, Event::Joined)?;
        println!("Joined. Loading for {} s.", timing.settle.as_secs());
        settle(server, visit, timing)?;
        let warmup = Instant::now();
        server.run(&visit.warmup)?;
        stage.enter(Phase::Warmup);
        let seconds = timing.warmup.as_secs();
        println!("Warming up for {seconds} s. Keep the client focused.");
        hold(server, timing.warmup)?;
        if let Some((selector, expected)) = visit.added {
            server.tally(selector, expected)?;
        }
        stage.enter(Phase::Ready);
        println!("Ready. Start `capture` for visit {}.", slot.number);
        let lasts = |expiry| warmup.elapsed() + timing.window + timing.tail < expiry;
        while !stage.requested() {
            ensure!(
                timing.expiry.is_none_or(lasts),
                "the scene would decay before its window ends. {AGAIN} and capture it sooner"
            );
            hold(server, POLL)?;
        }
        let (start, started_ms) = (Instant::now(), now_ms());
        server.run(&visit.start)?;
        stage.run(started_ms, Phase::Running);
        println!("Running.");
        start
    };
    while start.elapsed() < timing.window + timing.tail {
        if server.event(POLL)? == Some(Event::Left) {
            ensure!(
                start.elapsed() >= timing.window,
                "the client left during the window. {AGAIN}"
            );
            break;
        }
    }
    Ok(())
}

/// Let `capture` start first, then the client connect. Return when it did.
fn connect(server: &mut Server, stage: &Stage, scene: Scene, timing: &Timing) -> Result<Instant> {
    if scene == Scene::WarmJoin {
        println!("Join once to fill the session caches, then leave.");
        wait_for(server, Event::Joined)?;
        wait_for(server, Event::Left)?;
    }
    println!("Ready. Start `capture`, then connect.");
    stage.enter(Phase::Ready);
    let mut told = false;
    while server.event(POLL)? != Some(Event::Connected) {
        if !told && stage.requested() {
            told = true;
            println!("Connect now.");
            stage.enter(Phase::Connect);
        }
    }
    let (start, started_ms) = (Instant::now(), now_ms());
    ensure!(
        stage.requested(),
        "the client connected before `capture` started. {AGAIN}"
    );
    stage.run(started_ms, Phase::Loading);
    loop {
        match server.event(POLL)? {
            Some(Event::Joined) => break,
            Some(Event::Dropped | Event::Left) => bail!("the client failed to join. {AGAIN}"),
            _ => ensure!(
                start.elapsed() < timing.window,
                "the client did not join during the window. {AGAIN}"
            ),
        }
    }
    stage.enter(Phase::Running);
    // Packets say nothing about the first visible frame, so this is no `join_ms`.
    println!(
        "The server spawned the player after {} ms. Measure join_ms on screen.",
        start.elapsed().as_millis()
    );
    Ok(start)
}

#[cfg(test)]
#[path = "stage_tests.rs"]
pub mod tests;
