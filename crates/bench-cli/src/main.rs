mod adapters;
mod bundle;
mod capture;
mod demo;
mod interrupt;
mod report;
mod showcase;
mod stage;
mod unastar;
mod worlds;

use anyhow::{Context, Result};
use bench_schema::*;
use bundle::Bundle;
use clap::{Parser, Subcommand};
use std::{env, fs::File, io::Write, net::TcpStream, path::PathBuf, time::Duration};
use unastar::Runtime;

#[derive(Parser)]
#[command(
    name = "client-benchmarks",
    version,
    about = "Compare local Bedrock clients from external frame captures"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the server pin, collector and local prerequisites.
    Doctor {
        /// Probe the local TCP listener. This does not verify the server build.
        #[arg(long)]
        probe: bool,
    },
    /// Print the visit order and optionally create a private recording directory.
    Plan {
        /// Two or three of cinnabar, perlin and retail, in visit order.
        #[arg(long,default_value="cinnabar,perlin",value_delimiter=',',value_parser=parse::<Client>)]
        clients: Vec<Client>,
        /// Add Retail Bedrock to the clients. It must be installed on this machine.
        #[arg(long)]
        with_retail: bool,
        #[arg(long,value_delimiter=',',value_parser=parse::<Scene>)]
        scenes: Vec<Scene>,
        #[arg(long,default_value="competitive-1080p-v1",value_parser=parse::<Profile>)]
        profile: Profile,
        /// presentmon, mangohud or metal_hud. Defaults to this OS.
        #[arg(long,value_parser=parse::<Collector>)]
        collector: Option<Collector>,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Build and check the worlds that scenes need. Existing ones stay as they are.
    Prepare {
        /// All scenes by default.
        #[arg(long,value_delimiter=',',value_parser=parse::<Scene>)]
        scenes: Vec<Scene>,
        /// The folder that holds the prepared worlds.
        #[arg(long, value_name = "DIR")]
        worlds: PathBuf,
        #[command(flatten)]
        runtime: Runtime,
    },
    /// Restore the world of one planned visit, run its server and stage its scene.
    Serve {
        input: PathBuf,
        #[arg(long)]
        visit: u16,
        #[arg(long, value_name = "DIR")]
        worlds: PathBuf,
        #[command(flatten)]
        runtime: Runtime,
    },
    /// Film each scene with Cinnabar, outside any benchmark.
    Record {
        /// All scenes by default.
        #[arg(long,value_delimiter=',',value_parser=parse::<Scene>)]
        scenes: Vec<Scene>,
        #[arg(long, value_name = "DIR")]
        worlds: PathBuf,
        /// A new folder for the videos.
        #[arg(long)]
        out: PathBuf,
        #[command(flatten)]
        options: showcase::Options,
        #[command(flatten)]
        runtime: Runtime,
    },
    /// Record one focused visit using PresentMon or Metal HUD on this machine. With MangoHud, which
    /// records by itself, start the served scene together with its log.
    Capture {
        input: PathBuf,
        #[arg(long)]
        visit: u16,
        /// The game's process ID. MangoHud needs none.
        #[arg(long, required_unless_present = "mangohud_logs")]
        pid: Option<u32>,
        /// Read Metal HUD lines appended to the game's redirected stdout and stderr file instead of
        /// /usr/bin/log. Needed on macOS 27, which redacts them there.
        #[arg(long, value_name = "PATH")]
        metal_log: Option<PathBuf>,
        /// The `output_folder` of MangoHud. The scene starts when a new log appears there.
        #[arg(long, value_name = "DIR")]
        mangohud_logs: Option<PathBuf>,
    },
    /// Import completed external captures from a plan directory.
    Run {
        input: PathBuf,
        #[arg(long)]
        out: PathBuf,
        /// Read Cinnabar performance.txt after capture and retain only allowed fields.
        #[arg(long)]
        diagnostics: bool,
    },
    /// Show the server catalog or validate and reduce a measured server result.
    Server { result: Option<PathBuf> },
    /// Measure a local server in a fresh world and write JSON and HTML.
    ServerRun(bench_server::Options),
    /// Generate a deterministic, fictional Windows session.
    Demo {
        #[arg(long)]
        out: PathBuf,
    },
    /// Recompute all metrics and decisions as JSON.
    Reduce { bundle: PathBuf },
    /// Preview metadata, visit outcomes and sanitized diagnostics.
    Inspect { bundle: PathBuf },
    /// Write a self-contained offline HTML report.
    Report {
        bundle: PathBuf,
        #[arg(long)]
        out: PathBuf,
    },
}

fn parse<T: serde::de::DeserializeOwned>(s: &str) -> Result<T, String> {
    serde_json::from_value(serde_json::Value::String(s.into())).map_err(|e| e.to_string())
}

/// The whole suite unless scenes were chosen.
fn or_all(scenes: Vec<Scene>) -> Vec<Scene> {
    if scenes.is_empty() {
        SUITE.scenes.clone()
    } else {
        scenes
    }
}

fn native() -> Result<Collector> {
    match env::consts::OS {
        "windows" => Ok(Collector::Presentmon),
        "linux" => Ok(Collector::Mangohud),
        "macos" => Ok(Collector::MetalHud),
        _ => anyhow::bail!("choose a supported collector with --collector"),
    }
}

fn doctor(probe: bool) -> Result<()> {
    let c = native()?;
    println!(
        "{} · {} · {}\nUnastar {} · {} · {} · {}",
        env::consts::OS,
        env::consts::ARCH,
        c.name(),
        SUITE.bedrock_version,
        SUITE.server_revision,
        SUITE.transport,
        SUITE.endpoint
    );
    let binary = match c {
        Collector::Mangohud => "mangohud",
        Collector::Presentmon => "PresentMon.exe",
        Collector::MetalHud => "log",
    };
    let found = env::var_os("PATH")
        .is_some_and(|paths| env::split_paths(&paths).any(|dir| dir.join(binary).is_file()));
    println!(
        "{binary} on PATH: {found}. Check shipping builds, frozen world, camera and optical targets manually."
    );
    if probe {
        TcpStream::connect_timeout(&SUITE.endpoint.parse()?, Duration::from_secs(2))
            .context("Unastar TCP listener unavailable")?;
        println!("TCP listener reachable. Build and NetherNet handshake unverified.");
    }
    Ok(())
}

fn main() -> Result<()> {
    let command = Cli::parse().command;
    // These leave large worlds and running games behind unless they clean up.
    if matches!(
        command,
        Command::Prepare { .. }
            | Command::Serve { .. }
            | Command::Record { .. }
            | Command::Capture { .. }
    ) {
        interrupt::watch()?;
    }
    match command {
        Command::Doctor { probe } => doctor(probe)?,
        Command::Plan {
            mut clients,
            with_retail,
            scenes,
            profile,
            collector,
            out,
        } => {
            if with_retail && !clients.contains(&Client::Retail) {
                clients.push(Client::Retail);
            }
            let collector = collector.map_or_else(native, Ok)?;
            let scenes = or_all(scenes);
            adapters::plan(
                &Plan {
                    suite: SUITE.clone(),
                    profile,
                    collector,
                    clients,
                    scenes,
                },
                out.as_deref(),
            )?;
        }
        Command::Prepare {
            scenes,
            worlds,
            runtime,
        } => worlds::prepare(&or_all(scenes), &worlds, &runtime.resolve()?)?,
        Command::Serve {
            input,
            visit,
            worlds,
            runtime,
        } => stage::serve(&input, visit, &worlds, &runtime.resolve()?)?,
        Command::Record {
            scenes,
            worlds,
            out,
            options,
            runtime,
        } => {
            let inputs = runtime.resolve()?;
            showcase::record(&or_all(scenes), &worlds, &out, &inputs, &options)?;
        }
        Command::Capture {
            input,
            visit,
            pid,
            metal_log,
            mangohud_logs,
        } => {
            let (metal, mango) = (metal_log.as_deref(), mangohud_logs.as_deref());
            let pid = pid.unwrap_or_default();
            adapters::record(&input, visit, pid, native()?, metal, mango)?;
        }
        Command::Run {
            input,
            out,
            diagnostics,
        } => {
            let b = adapters::import(&input, diagnostics)?;
            let reduced = b.manifest.reduce().map_err(anyhow::Error::msg)?;
            b.save(&out)?;
            for v in reduced.visits {
                println!("{} · {:?} {:?}", v.slot.id(), v.gate.outcome, v.gate.issues);
            }
            println!(
                "{} paired comparisons · {} attachments · Custom",
                reduced.pairs.len(),
                b.diagnostics.len()
            );
        }
        Command::ServerRun(options) => bench_server::run(options)?,
        Command::Server { result } => {
            if let Some(path) = result {
                let result: ServerBenchmarkResult = serde_json::from_reader(File::open(path)?)?;
                let rates = result.reduce().map_err(anyhow::Error::msg)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &serde_json::json!({"result":result,"metrics":rates})
                    )?
                );
            } else {
                println!("{}", serde_json::to_string_pretty(&*SERVER_SUITE)?);
            }
        }
        Command::Demo { out } => demo::build()?.save(&out)?,
        Command::Inspect { bundle } => {
            let b = Bundle::open(&bundle)?;
            let r = b.manifest.reduce().map_err(anyhow::Error::msg)?;
            let m = &b.manifest;
            let mut view = serde_json::to_value(m)?;
            for (visit, result) in view["visits"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .zip(r.visits)
            {
                visit["frames"] =
                    serde_json::json!({"count":result.metrics.map(|m|m.frames),"units":"ms"});
                visit["gate"] = serde_json::to_value(result.gate)?;
                visit["dropped_pct"] = serde_json::to_value(result.dropped_pct)?;
            }
            view["diagnostics"] = serde_json::to_value(&b.diagnostics)?;
            println!("{}", serde_json::to_string_pretty(&view)?);
        }
        Command::Reduce { bundle } => {
            let b = Bundle::open(&bundle)?;
            let r = b.manifest.reduce().map_err(anyhow::Error::msg)?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &serde_json::json!({"plan":b.manifest.plan,"hardware":b.manifest.hardware,"synthetic":b.manifest.synthetic,"provenance":b.manifest.provenance,"results":r})
                )?
            );
        }
        Command::Report { bundle, out } => {
            let b = Bundle::open(&bundle)?;
            let html = report::html(&b)?;
            File::create_new(out)?.write_all(html.as_bytes())?;
        }
    }
    Ok(())
}
