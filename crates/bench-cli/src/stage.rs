//! Runs the server side of one visit and starts the scene together with the collector.
use crate::{
    adapters::{find_slot, read_json},
    unastar::{Event, Inputs, NO_AUTOSAVE, Server, config, write_files},
    worlds::Snapshot,
};
use anyhow::{Result, bail, ensure};
use bench_scenes::Visit;
use bench_schema::{SUITE, Scene, Slot};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{Seek, Write},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// No player yet, or still loading.
    Joining,
    Warmup,
    /// The scene waits for `capture`.
    Ready,
    /// A join scene waits for the client to connect.
    Connect,
    Running,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct State {
    visit: u16,
    phase: Phase,
    /// Proves that the stage is alive.
    beat_ms: u64,
}

const POLL: Duration = Duration::from_millis(20);
const BEAT: Duration = Duration::from_millis(500);
/// A state older than this belongs to a stage that stopped.
const STALE_MS: u64 = 5_000;
/// The collector may start this much later than the scene.
const LATE_MS: u64 = 500;
/// Spaces fill every state up to this length, so that it covers the one before.
const STATE_LEN: usize = 96;

fn state_path(root: &Path) -> PathBuf {
    root.join("server/stage.json")
}
fn request_path(root: &Path) -> PathBuf {
    root.join("server/start-request")
}

fn now_ms() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |time| time.as_millis() as u64)
}

/// The side that runs the scene.
struct Stage<'a> {
    root: &'a Path,
    file: File,
    visit: u16,
    phase: Phase,
    written: Option<Instant>,
}

impl<'a> Stage<'a> {
    fn new(root: &'a Path, visit: u16) -> Result<Self> {
        remove(&request_path(root))?;
        remove(&state_path(root))?;
        let mut stage = Self {
            root,
            file: File::create_new(state_path(root))?,
            visit,
            phase: Phase::Joining,
            written: None,
        };
        stage.enter(Phase::Joining)?;
        Ok(stage)
    }

    fn enter(&mut self, phase: Phase) -> Result<()> {
        self.phase = phase;
        self.written = None;
        self.beat()
    }

    /// Refresh the state file when it is due. Write in place, because a file system may flush a
    /// file that replaces another, and a busy disk then holds up the scene for seconds.
    fn beat(&mut self) -> Result<()> {
        if self.written.is_some_and(|at| at.elapsed() < BEAT) {
            return Ok(());
        }
        let state = State {
            visit: self.visit,
            phase: self.phase,
            beat_ms: now_ms(),
        };
        let mut text = serde_json::to_vec(&state)?;
        ensure!(text.len() <= STATE_LEN, "the state is too long");
        text.resize(STATE_LEN, b' ');
        self.file.rewind()?;
        self.file.write_all(&text)?;
        self.written = Some(Instant::now());
        Ok(())
    }

    fn requested(&self) -> bool {
        request_path(self.root).exists()
    }
}

impl Drop for Stage<'_> {
    fn drop(&mut self) {
        let _ = fs::remove_file(state_path(self.root));
        let _ = fs::remove_file(request_path(self.root));
    }
}

fn remove(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Called by `capture`. If a stage runs this visit, wait for its warmup and start the scene.
/// Return whether one did.
pub fn begin(root: &Path, slot: Slot) -> Result<bool> {
    let read = || -> Option<State> {
        let state: State = read_json(&state_path(root)).ok()?;
        (now_ms().abs_diff(state.beat_ms) < STALE_MS).then_some(state)
    };
    // A read can meet a half-written state, which does not parse.
    let Some(mut state) = read().or_else(|| {
        std::thread::sleep(POLL * 5);
        read()
    }) else {
        return Ok(false);
    };
    let mut requested = false;
    let mut lost = Instant::now();
    loop {
        ensure!(
            state.visit == slot.number,
            "the server is staging visit {}",
            state.visit
        );
        match state.phase {
            Phase::Running if requested => {
                let late = now_ms().abs_diff(state.beat_ms);
                ensure!(
                    late < LATE_MS,
                    "the scene started {late} ms before the collector. Serve the visit again"
                );
                return Ok(true);
            }
            Phase::Running => bail!("this scene already ran. Serve the visit again"),
            Phase::Ready if !requested => {
                fs::write(request_path(root), [])?;
                requested = true;
            }
            _ => {}
        }
        std::thread::sleep(POLL);
        match read() {
            Some(next) => {
                state = next;
                lost = Instant::now();
            }
            None => ensure!(
                lost.elapsed() < Duration::from_millis(STALE_MS),
                "the server stopped before the scene started"
            ),
        }
    }
}

/// How long each part of a visit takes.
pub struct Timing {
    /// For the client to load the world before the warmup. Wider views load longer.
    settle: Duration,
    /// Between two repetitions of the pose.
    pause: Duration,
    warmup: Duration,
    /// With a moment for the collector to start and stop.
    window: Duration,
}

impl Timing {
    pub fn of(scene: Scene) -> Self {
        let seconds = |n: u16| Duration::from_secs(n.into());
        Self {
            settle: seconds(15 + scene.rail().render_distance / 2),
            pause: seconds(2),
            warmup: seconds(SUITE.warmup_seconds),
            window: seconds(SUITE.window_seconds + 10),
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

/// Wait for one event while keeping the stage alive.
fn wait_for(server: &mut Server, stage: &mut Stage<'_>, wanted: Event) -> Result<()> {
    while server.event(POLL)? != Some(wanted) {
        stage.beat()?;
    }
    Ok(())
}

/// Let time pass. Fail if the player leaves.
fn hold(server: &mut Server, stage: &mut Stage<'_>, time: Duration) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < time {
        ensure!(
            server.event(POLL)? != Some(Event::Left),
            "the client left the server"
        );
        stage.beat()?;
    }
    Ok(())
}

/// Repeat the pose until the client has loaded, because it can ignore one while loading.
/// `rest` lets the given time pass.
pub fn settle(
    server: &mut Server,
    visit: &Visit,
    timing: &Timing,
    mut rest: impl FnMut(&mut Server, Duration) -> Result<()>,
) -> Result<()> {
    let start = Instant::now();
    while start.elapsed() < timing.settle {
        server.run(&visit.pose)?;
        rest(server, timing.pause)?;
    }
    server.run(&visit.pose)
}

pub fn serve(root: &Path, number: u16, worlds: &Path, inputs: &Inputs) -> Result<()> {
    let slot = find_slot(root, number)?;
    let visit = Visit::of(slot.scene, slot.speed_bps, SUITE.window_seconds);
    let folder = root.join("server");
    let log = folder.join("server.log");
    let mut server = open(&folder, worlds, slot.scene, &visit, inputs, &log)?;
    let mut stage = Stage::new(root, number)?;
    play(
        &mut server,
        &mut stage,
        slot,
        &visit,
        &Timing::of(slot.scene),
    )?;
    println!("Stopping the server.");
    server.stop()
}

/// Run one visit from the first connection to the end of its window.
fn play(
    server: &mut Server,
    stage: &mut Stage<'_>,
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
    if rail.join {
        connect(server, stage, slot.scene)?;
    } else {
        wait_for(server, stage, Event::Joined)?;
        println!("Joined. Loading for {} s.", timing.settle.as_secs());
        settle(server, visit, timing, |server, pause| {
            hold(server, stage, pause)
        })?;
        server.run(&visit.warmup)?;
        stage.enter(Phase::Warmup)?;
        let seconds = timing.warmup.as_secs();
        println!("Warming up for {seconds} s. Keep the client focused.");
        hold(server, stage, timing.warmup)?;
        stage.enter(Phase::Ready)?;
        println!("Ready. Start `capture` for visit {}.", slot.number);
        while !stage.requested() {
            hold(server, stage, POLL)?;
        }
        server.run(&visit.start)?;
        stage.enter(Phase::Running)?;
        println!("Running.");
    }
    let start = Instant::now();
    let mut left = false;
    while start.elapsed() < timing.window && !left {
        left = server.event(POLL)? == Some(Event::Left);
        stage.beat()?;
    }
    Ok(())
}

/// Let `capture` start first, then the client connect.
fn connect(server: &mut Server, stage: &mut Stage<'_>, scene: Scene) -> Result<()> {
    if scene == Scene::WarmJoin {
        println!("Join once to fill the session caches, then leave.");
        wait_for(server, stage, Event::Joined)?;
        wait_for(server, stage, Event::Left)?;
    }
    println!("Ready. Start `capture`, then connect.");
    stage.enter(Phase::Ready)?;
    loop {
        match server.event(POLL)? {
            Some(Event::Connected) => break,
            _ if stage.requested() && stage.phase == Phase::Ready => {
                println!("Connect now.");
                stage.enter(Phase::Connect)?;
            }
            _ => stage.beat()?,
        }
    }
    let start = Instant::now();
    ensure!(
        stage.requested(),
        "the client connected before `capture` started. Serve the visit again"
    );
    stage.enter(Phase::Running)?;
    wait_for(server, stage, Event::Joined)?;
    // Packets say nothing about the first visible frame, so this is no `join_ms`.
    println!(
        "The server spawned the player after {} ms. Measure join_ms on screen.",
        start.elapsed().as_millis()
    );
    Ok(())
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
