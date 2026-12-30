//! Films each scene with Cinnabar. Nothing here produces or touches a benchmark result.
use crate::{
    adapters::{read_json, write_json},
    interrupt, stage,
    unastar::{Event, Inputs, Server, existing},
};
use anyhow::{Context, Result, bail, ensure};
use bench_scenes::Visit;
use bench_schema::{Client, SUITE, Scene, Track};
use clap::Args;
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Args, Debug)]
pub struct Options {
    /// A Cinnabar checkout with built assets.
    #[arg(long, value_name = "DIR")]
    pub checkout: PathBuf,
    /// A client built with `--features developer-control`. Defaults to the checkout's release build.
    #[arg(long, value_name = "PATH")]
    pub cinnabar: Option<PathBuf>,
    /// Cinnabar's `cinnabar-mcp`. Defaults to the checkout's release build.
    #[arg(long, value_name = "PATH")]
    pub cinnabar_mcp: Option<PathBuf>,
    /// The length of each video in seconds.
    #[arg(long, default_value_t = 15, value_parser = clap::value_parser!(u16).range(5..=60))]
    pub seconds: u16,
    /// The flight speed to show, one of the suite's.
    #[arg(long, default_value_t = 64)]
    pub speed: u16,
    /// The video size, such as 1920x1080.
    #[arg(long, default_value = "1920x1080", value_parser = size)]
    pub size: [u16; 2],
    #[arg(long, default_value_t = 60, value_parser = clap::value_parser!(u16).range(1..=120))]
    pub fps: u16,
}

fn size(text: &str) -> Result<[u16; 2], String> {
    let parse = |v: &str| {
        v.parse()
            .ok()
            .filter(|v| (16..=7680).contains(v) && v % 2 == 0)
    };
    text.split_once('x')
        .and_then(|(w, h)| Some([parse(w)?, parse(h)?]))
        .ok_or_else(|| "expected an even width and height, such as 1920x1080".into())
}

/// One entry of `showcase.json`, for a page that shows the videos.
#[derive(Debug, Serialize)]
struct Clip {
    scene: Scene,
    description: &'static str,
    video: String,
    client: Client,
    render_distance: u16,
    speed_bps: Option<u16>,
    seconds: u16,
    size: [u16; 2],
    fps: u16,
    /// Always false. A video is no measurement.
    benchmark: bool,
}

/// A client for the MCP server's newline-delimited JSON-RPC.
struct Mcp {
    child: Child,
    input: Option<ChildStdin>,
    output: BufReader<ChildStdout>,
    id: u64,
}

impl Mcp {
    fn start(mut command: Command) -> Result<Self> {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .context("cinnabar-mcp could not start")?;
        let mut mcp = Self {
            input: child.stdin.take(),
            output: BufReader::new(child.stdout.take().context("no MCP output")?),
            child,
            id: 0,
        };
        let hello = json!({
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "client-benchmarks", "version": env!("CARGO_PKG_VERSION")},
        });
        mcp.request("initialize", hello)?;
        Ok(mcp)
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value> {
        interrupt::check()?;
        self.id += 1;
        let request = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params});
        let input = self.input.as_mut().context("no MCP input")?;
        writeln!(input, "{request}")?;
        input.flush()?;
        loop {
            let mut line = String::new();
            ensure!(
                self.output.read_line(&mut line)? > 0,
                "cinnabar-mcp stopped"
            );
            let mut reply: Value = serde_json::from_str(&line).context("invalid MCP reply")?;
            if reply["id"] != self.id {
                continue;
            }
            if let Some(error) = reply.get("error") {
                bail!("cinnabar-mcp: {}", error["message"]);
            }
            return Ok(reply["result"].take());
        }
    }

    /// Call a tool and return its text.
    fn call(&mut self, tool: &str, arguments: Value) -> Result<String> {
        let params = json!({"name": tool, "arguments": arguments});
        let result = self.request("tools/call", params)?;
        let text = result["content"][0]["text"].as_str().unwrap_or_default();
        ensure!(result["isError"] != true, "{tool}: {text}");
        Ok(text.to_owned())
    }
}

impl Drop for Mcp {
    /// Close the input and wait. The MCP server then closes the game, which a kill would orphan.
    fn drop(&mut self) {
        self.input = None;
        let deadline = Instant::now() + Duration::from_secs(20);
        while matches!(self.child.try_wait(), Ok(None)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The benchmark profile's look, in the client's own settings.
fn settings(scene: Scene) -> Value {
    let rail = scene.rail();
    // Zero lets Cinnabar decide from the render distance.
    let far_terrain = match rail.track {
        Track::Lod => 1,
        Track::FullDetail => 2,
    };
    json!({"schema": 4, "values": {
        "render_distance": rail.render_distance,
        "field_of_view": 70,
        "vsync": 0,
        "msaa": 1,
        "far_terrain_mode": far_terrain,
        "hide_hud": u8::from(!scene.timed_hud_visible()),
        "hide_hand": 1,
        "view_bobbing": 0,
    }})
}

pub fn record(
    scenes: &[Scene],
    worlds: &Path,
    out: &Path,
    inputs: &Inputs,
    options: &Options,
) -> Result<()> {
    ensure!(
        SUITE.flight_speeds.contains(&options.speed),
        "choose one of the suite's flight speeds"
    );
    let checkout = existing(&options.checkout).context("--checkout")?;
    let binary = |given: &Option<PathBuf>, name: &str| {
        let path = given.clone().unwrap_or_else(|| {
            let file = checkout.join("target/release").join(name);
            file.with_extension(env::consts::EXE_EXTENSION)
        });
        existing(&path).with_context(|| format!("{name} not found"))
    };
    let client = binary(&options.cinnabar, "cinnabar")?;
    let mcp = binary(&options.cinnabar_mcp, "cinnabar-mcp")?;
    fs::create_dir(out).context("choose a fresh folder for the videos")?;
    let out = existing(out)?;
    // One temporary profile keeps the accounts, packs and settings of this machine out of the
    // videos, and the client's compiled shaders between them.
    let home = tempfile::tempdir()?;
    let mut clips = vec![];
    let mut failed = vec![];
    for &scene in scenes {
        println!("{} · recording {} s", scene.name(), options.seconds);
        // A cold join starts without any cache.
        let empty = tempfile::tempdir()?;
        let home = if scene == Scene::ColdJoin {
            &empty
        } else {
            &home
        };
        let tools = [&client, &mcp, &checkout, home.path()];
        // One failure must not cost the other videos.
        match film(scene, worlds, &out, inputs, options, tools) {
            Ok(clip) => clips.push(clip),
            Err(error) => {
                eprintln!("{} failed: {error:#}", scene.name());
                failed.push(scene.name());
            }
        }
        if interrupt::check().is_err() {
            break;
        }
    }
    write_json(&out.join("showcase.json"), &clips)?;
    println!("{} videos. They are no benchmark results.", clips.len());
    interrupt::check()?;
    ensure!(
        failed.is_empty(),
        "not recorded: {}. Read their server.log files",
        failed.join(", ")
    );
    Ok(())
}

fn film(
    scene: Scene,
    worlds: &Path,
    out: &Path,
    inputs: &Inputs,
    options: &Options,
    [client, mcp, checkout, home]: [&Path; 4],
) -> Result<Clip> {
    let rail = scene.rail();
    let speed = rail.flight.then_some(options.speed);
    let visit = Visit::of(scene, speed, options.seconds);
    let folder = tempfile::tempdir()?;
    let choices = serde_json::to_vec(&settings(scene))?;
    fs::create_dir_all(home.join("config"))?;
    fs::write(home.join("config/settings.json"), choices)?;
    // Outside the temporary folder, so that it outlives a failed recording.
    let log = out.join(format!("{}.server.log", scene.name()));
    let mut server = stage::open(folder.path(), worlds, scene, &visit, inputs, &log)?;
    let mut command = Command::new(mcp);
    command.arg("--repo").arg(checkout).current_dir(checkout);
    let mut mcp = Mcp::start(command)?;
    let video = format!("{}.mp4", scene.name());
    mcp.call(
        "launch_client",
        json!({
            "binary": client, "headless": true, "size": options.size, "args": ["--hide-toasts"],
            "env": {"CINNABAR_USER_ROOT": home},
        }),
    )?;
    let start = json!({
        "path": out.join(&video), "fps": options.fps, "size": options.size,
        // The server keeps real time, so the recording has to as well.
        "fixed_clock": false, "audio": false, "encoder": "auto",
    });
    let length = Duration::from_secs(options.seconds.into());
    if rail.join {
        if scene == Scene::WarmJoin {
            join(&mut mcp, &mut server, scene)?;
        }
        mcp.call("record_start", start)?;
        let began = Instant::now();
        join(&mut mcp, &mut server, scene)?;
        stage::hold(&mut server, length.saturating_sub(began.elapsed()))?;
    } else {
        join(&mut mcp, &mut server, scene)?;
        stage::settle(&mut server, &visit, &stage::Timing::of(scene, &visit))?;
        server.run(&visit.warmup)?;
        // Dropped items need almost four seconds.
        stage::hold(&mut server, Duration::from_secs(5))?;
        if let Some((selector, expected)) = visit.added {
            server.tally(selector, expected)?;
        }
        mcp.call("record_start", start)?;
        server.run(&visit.start)?;
        let began = Instant::now();
        while began.elapsed() < length {
            let pause = length.saturating_sub(began.elapsed());
            if scene == Scene::HudUi {
                // The specification toggles the inventory every five seconds.
                stage::hold(&mut server, pause.min(Duration::from_secs(5)))?;
                mcp.call("input", json!({"press": ["key.inventory"]}))?;
            } else {
                stage::hold(&mut server, pause)?;
            }
        }
    }
    let frames = u64::from(options.seconds) * u64::from(options.fps);
    fill(&mut mcp, frames, Duration::from_secs(120))?;
    // The client may have left while it caught up.
    stage::hold(&mut server, Duration::from_millis(100))?;
    mcp.call("record_stop", json!({}))?;
    mcp.call("quit", json!({}))?;
    server.stop()?;
    ensure!(out.join(&video).is_file(), "the client wrote no video");
    let capture = read_json(&out.join(format!("{}.capture.json", scene.name())))?;
    check(&capture, scene, frames)?;
    fs::remove_file(log)?;
    Ok(Clip {
        scene,
        description: &rail.description,
        video,
        client: Client::Cinnabar,
        render_distance: rail.render_distance,
        speed_bps: speed,
        seconds: options.seconds,
        size: options.size,
        fps: options.fps,
        benchmark: false,
    })
}

/// Wait until the recording holds `frames`. A client that stalls adds the missing ones only when it
/// draws again, so stopping before that would cut them off.
fn fill(mcp: &mut Mcp, frames: u64, patience: Duration) -> Result<()> {
    let deadline = Instant::now() + patience;
    loop {
        let state: Value = serde_json::from_str(&mcp.call("state", json!({}))?)?;
        let recorded = state["recording"]["frames"].as_u64();
        let recorded = recorded.context("the client stopped recording")?;
        if recorded >= frames {
            return Ok(());
        }
        ensure!(
            Instant::now() < deadline,
            "the client recorded {recorded} of {frames} frames"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The client describes what it filmed. A setting that it ignored must not pass unnoticed.
fn check(capture: &Value, scene: Scene, frames: u64) -> Result<()> {
    let (shown, wanted) = (&capture["render_distance"], scene.rail().render_distance);
    ensure!(
        *shown == wanted,
        "the client drew {shown} chunks instead of {wanted}"
    );
    // Set when Cinnabar draws simplified terrain beyond the loaded chunks. It is empty as well when
    // such terrain only lies within them, so it proves nothing for the LOD track.
    let horizon = &capture["horizon_lod_chunks"];
    ensure!(
        scene.rail().track == Track::Lod || horizon.is_null(),
        "the client drew simplified terrain up to {horizon} chunks in a full-detail scene"
    );
    ensure!(
        capture["complete"] == true && capture["frames"].as_u64() >= Some(frames),
        "the video is incomplete"
    );
    Ok(())
}

/// Connect and wait until the client shows the loaded world.
fn join(mcp: &mut Mcp, server: &mut Server, scene: Scene) -> Result<()> {
    // The server drops a client that loads for over a minute, as one can while it compiles its
    // shaders for the first time. They are ready for the second try.
    const TRIES: u32 = 2;
    for _ in 0..TRIES {
        mcp.call("connect", json!({"address": SUITE.endpoint}))?;
        if load(mcp, server, scene)? {
            return Ok(());
        }
    }
    bail!("the client left while it was loading")
}

/// Return whether the world loaded. The alternative is that the client left.
fn load(mcp: &mut Mcp, server: &mut Server, scene: Scene) -> Result<bool> {
    let deadline = Instant::now() + Duration::from_secs(300);
    // A connection that replaces another also ends that one, so ignore departures until here.
    while server.event(Duration::from_millis(100))? != Some(Event::Joined) {
        ensure!(Instant::now() < deadline, "the client did not join");
    }
    // A view has no corners, so ask for a square inside it. The client answers for up to 64 chunks.
    let radius = (scene.rail().render_distance * 2 / 3).min(64);
    // The loading screen stays for a while after the server has spawned the player.
    for condition in [
        json!({"chunks_loaded": {"radius": radius}}),
        json!({"screen": {"name": "Hud"}}),
    ] {
        let wait = json!({"condition": condition, "timeout_ms": 2_000});
        while let Err(error) = mcp.call("wait_for", wait.clone()) {
            if server.event(Duration::ZERO)? == Some(Event::Left) {
                return Ok(false);
            }
            ensure!(
                Instant::now() < deadline,
                "the client did not load: {error}"
            );
        }
    }
    Ok(true)
}

#[cfg(test)]
#[path = "showcase_tests.rs"]
mod tests;
