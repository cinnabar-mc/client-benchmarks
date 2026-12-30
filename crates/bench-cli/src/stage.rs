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
    fs,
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
    visit: u16,
    phase: Phase,
    written: Option<Instant>,
}

impl<'a> Stage<'a> {
    fn new(root: &'a Path, visit: u16) -> Result<Self> {
        remove(&request_path(root))?;
        let mut stage = Self {
            root,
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

    /// Refresh the state file when it is due. A reader never sees half a file.
    fn beat(&mut self) -> Result<()> {
        if self.written.is_some_and(|at| at.elapsed() < BEAT) {
            return Ok(());
        }
        let state = State {
            visit: self.visit,
            phase: self.phase,
            beat_ms: now_ms(),
        };
        let path = state_path(self.root);
        let next = path.with_extension("next");
        fs::write(&next, serde_json::to_vec(&state)?)?;
        // Windows refuses to replace a file while `capture` reads it, so try again next time.
        if fs::rename(&next, &path).is_ok() {
            self.written = Some(Instant::now());
        }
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
    // The file can be missing for a moment while it is replaced.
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
            Phase::Running if requested => return Ok(true),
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

/// Seconds for a client to load the world before the warmup. Wider views load longer.
fn settle_seconds(scene: Scene) -> u16 {
    15 + scene.rail().render_distance / 2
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
/// `rest` lets two seconds pass.
pub fn settle(
    server: &mut Server,
    visit: &Visit,
    scene: Scene,
    mut rest: impl FnMut(&mut Server) -> Result<()>,
) -> Result<()> {
    let time = Duration::from_secs(settle_seconds(scene).into());
    let start = Instant::now();
    while start.elapsed() < time {
        server.run(&visit.pose)?;
        rest(server)?;
    }
    server.run(&visit.pose)
}

pub fn serve(root: &Path, number: u16, worlds: &Path, inputs: &Inputs) -> Result<()> {
    let slot = find_slot(root, number)?;
    let (scene, rail) = (slot.scene, slot.scene.rail());
    let visit = Visit::of(scene, slot.speed_bps, SUITE.window_seconds);
    let folder = root.join("server");
    let log = folder.join("server.log");
    let mut server = open(&folder, worlds, scene, &visit, inputs, &log)?;
    let stage = &mut Stage::new(root, number)?;
    println!(
        "{} · join {} with {}",
        slot.id(),
        SUITE.endpoint,
        slot.client.name()
    );
    if let Some(task) = &rail.operator {
        println!("Operator · {task}");
    }
    if rail.join {
        if scene == Scene::WarmJoin {
            println!("Join once to fill the session caches, then leave.");
            wait_for(&mut server, stage, Event::Joined)?;
            wait_for(&mut server, stage, Event::Left)?;
        }
        println!("Ready. Start `capture`, then connect.");
        stage.enter(Phase::Ready)?;
        let start = loop {
            match server.event(POLL)? {
                Some(Event::Connected) => {
                    ensure!(
                        stage.requested(),
                        "the client connected before `capture` started. Serve the visit again"
                    );
                    break Instant::now();
                }
                _ if stage.requested() && stage.phase == Phase::Ready => {
                    println!("Connect now.");
                    stage.enter(Phase::Connect)?;
                }
                _ => stage.beat()?,
            }
        };
        stage.enter(Phase::Running)?;
        wait_for(&mut server, stage, Event::Joined)?;
        // Packets say nothing about the first visible frame, so this is no `join_ms`.
        println!(
            "The server spawned the player after {} ms. Measure join_ms on screen.",
            start.elapsed().as_millis()
        );
    } else {
        wait_for(&mut server, stage, Event::Joined)?;
        println!("Joined. Loading for {} s.", settle_seconds(scene));
        settle(&mut server, &visit, scene, |server| {
            hold(server, stage, Duration::from_secs(2))
        })?;
        server.run(&visit.warmup)?;
        stage.enter(Phase::Warmup)?;
        println!(
            "Warming up for {} s. Keep the client focused.",
            SUITE.warmup_seconds
        );
        hold(
            &mut server,
            stage,
            Duration::from_secs(SUITE.warmup_seconds.into()),
        )?;
        stage.enter(Phase::Ready)?;
        println!("Ready. Start `capture` for visit {number}.");
        while !stage.requested() {
            hold(&mut server, stage, POLL)?;
        }
        server.run(&visit.start)?;
        stage.enter(Phase::Running)?;
        println!("Running.");
    }
    // The collector needs a moment to start and stop.
    let window = Duration::from_secs(u64::from(SUITE.window_seconds) + 10);
    let start = Instant::now();
    let mut left = false;
    while start.elapsed() < window && !left {
        left = server.event(POLL)? == Some(Event::Left);
        stage.beat()?;
    }
    println!("Stopping the server.");
    server.stop()
}

#[cfg(test)]
#[path = "stage_tests.rs"]
mod tests;
