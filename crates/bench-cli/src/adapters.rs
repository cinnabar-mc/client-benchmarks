use crate::{bundle::Bundle, capture};
use anyhow::{Context, Result, ensure};
use bench_schema::*;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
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
        fs::write(
            dir.join("optical-census.toml"),
            include_str!("../../../suites/v1/optical-census.toml"),
        )?;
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
        let (frames, observation) = if path.try_exists()? {
            let frames =
                capture::parse(plan.collector, File::open(path)?).with_context(|| slot.id())?;
            let obs = read_json(&dir.join("observation.json")).with_context(|| slot.id())?;
            if attach
                && let Some(report) = adapter(slot.client)
                    .diagnostic(&dir)
                    .with_context(|| slot.id())?
            {
                diagnostics.insert(slot.number, report);
            }
            (Some(frames), obs)
        } else {
            (None, Observation::default())
        };
        visits.push(Visit {
            slot,
            frames,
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

/// Time the external tool independently. Leave the collector's raw output in the private input tree.
pub fn record(root: &Path, visit: u16, pid: u32, host: Collector) -> Result<()> {
    use std::{process::Command, time::Instant};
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
    let pid = pid.to_string();
    let seconds = SUITE.window_seconds.to_string();
    let mut command = match host {
        Collector::Presentmon => {
            let mut cmd = Command::new("PresentMon.exe");
            cmd.args([
                "--v1_metrics",
                "--process_id",
                &pid,
                "--timed",
                &seconds,
                "--terminate_after_timed",
                "--output_file",
            ])
            .arg(&output);
            cmd
        }
        Collector::MetalHud => {
            let mut cmd = Command::new("/usr/bin/log");
            cmd.args([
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
            .stdout(File::create_new(&output)?);
            cmd
        }
        Collector::Mangohud => anyhow::bail!(
            "enable MangoHud at launch with log_interval=0 and import mangohud.csv using run"
        ),
    };
    println!("{} · {} s · {}", slot.id(), seconds, host.name());
    let start = Instant::now();
    let status = command
        .status()
        .context("external collector could not start")?;
    let wall = u32::try_from(start.elapsed().as_millis())?;
    ensure!(
        status.success() && output.metadata()?.len() > 0,
        "collector failed or returned no data"
    );
    obs.wall_ms = Some(wall);
    fs::write(observations, serde_json::to_vec_pretty(&obs)?)?;
    println!("Recorded {wall} ms. Check the observation and copy any Cinnabar report now.");
    Ok(())
}
