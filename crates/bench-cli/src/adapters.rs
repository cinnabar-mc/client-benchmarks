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
        let hardware = HardwareProfile {
            os: plan.collector.platform(),
            cpu: Cpu::Other,
            gpu: Gpu::Other,
            ram_gib: 0,
            refresh_hz: 0,
        };
        write_json(&dir.join("hardware.json"), &hardware)?;
        write_json(&dir.join("target.json"), &plan.profile.settings())?;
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
    println!(
        "Target settings\n{}",
        serde_json::to_string_pretty(&plan.profile.settings())?
    );
    for &client in &plan.clients {
        let a = adapter(client);
        ensure!(a.edition() == SUITE.edition, "different edition");
        println!("{} · {}", client.name(), a.instructions());
    }
    let mut last = None;
    for slot in slots {
        if last != Some(slot.scene) {
            let rail = slot.scene.rail();
            println!("\n{} · {}", slot.scene.name(), rail.description);
            if rail.cold_start {
                println!("Record from connect, measure join_ms separately.");
            } else {
                let [x, y, z] = rail.start;
                let [ex, ey, ez] = rail.end;
                println!(
                    "Start pose · /camera @s set minecraft:free pos {x} {y} {z} rot {} {}",
                    rail.pitch, rail.yaw
                );
                println!(
                    "Warm up {} s. Start capture and rail together.",
                    SUITE.warmup_seconds
                );
                if rail.end != rail.start {
                    println!(
                        "Rail · /camera @s set minecraft:free ease {} linear pos {ex} {ey} {ez} rot {} {}",
                        SUITE.window_seconds, rail.pitch, rail.yaw
                    );
                }
                if rail.moving_anchor {
                    println!("Move the player anchor along the rail.");
                }
            }
            last = Some(slot.scene);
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
