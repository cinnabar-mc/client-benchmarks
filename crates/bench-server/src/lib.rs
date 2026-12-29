//! Disposable, versioned server benchmarks independent of client rankings.
mod install;
mod probe;
mod server;
mod workload;

use anyhow::{Context, Result, bail, ensure};
use bench_schema::{
    ParityDigest, Pipeline, SERVER_SUITE, SUITE, ServerBenchmarkResult,
    ServerCase::{self, *},
    ServerImplementation::{self, *},
    TntResult,
};
use clap::Args;
use install::Install;
use probe::Probe;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use server::{Server, Window};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use workload::{Blast, Delivery};

#[derive(Args)]
pub struct Options {
    /// Name from the server catalog. gen_bds runs BDS only.
    #[arg(long,value_parser=parse::<ServerCase>)]
    case: ServerCase,
    /// unastar (default) or bds.
    #[arg(long,value_parser=parse::<ServerImplementation>)]
    implementation: Option<ServerImplementation>,
    /// Path to the installed Unastar executable.
    #[arg(long)]
    unastar: Option<PathBuf>,
    /// Full Git SHA for an Unastar build outside the Cinnabar cache.
    #[arg(long)]
    revision: Option<String>,
    /// Path to bedrock_server in an extracted BDS installation.
    #[arg(long)]
    bds: Option<PathBuf>,
    /// Use a previous BDS generation sample instead of running a fresh reference.
    #[arg(long)]
    reference: Option<PathBuf>,
    /// Produce just the independent BDS baseline, without scoring it against itself.
    #[arg(long, conflicts_with = "reference")]
    reference_only: bool,
    /// Run only this mob count. By default run all counts in separate worlds.
    #[arg(long)]
    mobs: Option<u16>,
    /// Measured ticks per mob count (default 200).
    #[arg(long,value_parser=clap::value_parser!(u32).range(1..))]
    ticks: Option<u32>,
    /// Deadline per world in seconds, including startup and shutdown.
    #[arg(long,default_value_t=3600,value_parser=clap::value_parser!(u32).range(1..))]
    timeout: u32,
    /// New directory for result.json, report.json and report.html.
    #[arg(long)]
    out: PathBuf,
}

fn parse<T: DeserializeOwned>(s: &str) -> Result<T, String> {
    serde_json::from_value(s.into()).map_err(|e| e.to_string())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    seed: u64,
    revision: String,
    hashes: Vec<String>,
}

/// A BDS build number is optional. Protocol versions may not drift between runs.
fn bds_version(revision: &str) -> bool {
    let version = &SUITE.bedrock_version;
    revision == version
        || revision
            .strip_prefix(version)
            .and_then(|s| s.strip_prefix('.'))
            .is_some_and(|s| !s.is_empty() && s.len() <= 6 && s.bytes().all(|c| c.is_ascii_digit()))
}

impl Sample {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.seed == SERVER_SUITE.seed && bds_version(&self.revision),
            "invalid BDS reference revision or seed"
        );
        ensure!(
            self.hashes.len() == SERVER_SUITE.parity_chunks as usize
                && self
                    .hashes
                    .iter()
                    .all(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())),
            "invalid chunk sample"
        );
        Ok(())
    }

    /// Pair matching coordinates in the same canonical row order.
    fn compare(&self, hashes: &[String]) -> Result<ParityDigest> {
        self.validate()?;
        ensure!(
            hashes.len() == self.hashes.len(),
            "incomplete generation sample"
        );
        Ok(ParityDigest {
            chunks: SERVER_SUITE.parity_chunks,
            exact_matches: self
                .hashes
                .iter()
                .zip(hashes)
                .filter(|(a, b)| a.eq_ignore_ascii_case(b))
                .count() as u32,
        })
    }
}

struct Run {
    revision: String,
    window: Window,
    blast: Option<Blast>,
    delivery: Option<Delivery>,
    hashes: Option<Vec<String>>,
}

fn generation(case: ServerCase) -> bool {
    matches!(case, Gen101 | Gen301 | GenBds)
}

/// Each case owns one disposable installation, even when it restarts for a stored read.
fn measure(
    options: &Options,
    install: &Install,
    case: ServerCase,
    mobs: Option<u16>,
    probe: Option<&Probe>,
) -> Result<Run> {
    eprintln!(
        "Running {:?} {case:?}{}",
        install.kind,
        mobs.map(|n| format!(" ({n})")).unwrap_or_default()
    );
    let world = tempfile::tempdir()?;
    let dir = world.path();
    let port = install::port()?;
    let deadline = Instant::now() + Duration::from_secs(options.timeout.into());
    install.prepare(dir, port)?;
    let mut server = Server::launch(install, dir, deadline)?;
    let revision = server.revision.clone();
    let helper = || probe.context("missing probe");
    let mut delivery = None;
    let db = dir.join("worlds/benchmark/db");
    let window = match case {
        Gen101 | Gen301 | GenBds => workload::generate(&mut server, workload::width(case))?,
        Mobs => workload::mobs(
            &mut server,
            mobs.context("missing count")?,
            options.ticks.unwrap_or(200) as usize,
        )?,
        Tnt10164 => workload::detonate(&mut server)?,
        StreamStored | StreamFresh | Spread100 => {
            if case == StreamStored {
                workload::store(server, helper()?, &db)?;
                server = Server::launch(install, dir, deadline)?;
            }
            let (window, data) = workload::stream(&mut server, helper()?, port, case == Spread100)?;
            delivery = Some(data);
            window
        }
    };
    if generation(case) {
        server.flush()?;
    }
    server.stop()?;
    let blast = if case == Tnt10164 {
        Some(workload::inspect_blast(helper()?, &db)?)
    } else {
        None
    };
    let hashes = if generation(case) {
        Some(
            helper()?.inspect(json!({"database":db,"width":workload::width(case),
            "sampleWidth":workload::width(Gen101),"samples":SERVER_SUITE.parity_chunks}))?,
        )
    } else {
        None
    };
    Ok(Run {
        revision,
        window,
        blast,
        delivery,
        hashes,
    })
}

fn save(path: &Path, value: &impl Serialize) -> Result<()> {
    serde_json::to_writer_pretty(File::create_new(path)?, value)?;
    Ok(())
}

/// Keep the raw result round-trippable through the existing server validator.
fn report(
    dir: &Path,
    result: &ServerBenchmarkResult,
    run: &Run,
    reference: Option<&Sample>,
) -> Result<()> {
    let metrics = result.reduce().map_err(anyhow::Error::msg)?;
    let complete = run.blast.as_ref().is_none_or(|b| b.leftover_tnt == 0);
    let details = json!({
        "result":result,"metrics":metrics,"window":run.window,"complete":complete,
        "reference_revision":reference.map(|r|&r.revision),
        "chunks_modified":run.blast.as_ref().map(|b|b.chunks_modified),
        "received_columns":run.delivery.as_ref().map(|d|d.chunks),
        "received_payload_bytes":run.delivery.as_ref().map(|d|d.bytes),
        "payload_bytes_per_s":run.delivery.as_ref().map(|d|d.bytes as f64*1000./result.wall_ms as f64)
    });
    let text = serde_json::to_string_pretty(&details)?;
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let status = if complete {
        "Complete"
    } else {
        "Incomplete — TNT remains"
    };
    let w = &run.window;
    let summary = if let Some(blast) = &run.blast {
        format!(
            "{} blocks destroyed · {} chunks changed · {} TNT remaining",
            blast.blocks_destroyed, blast.chunks_modified, blast.leftover_tnt
        )
    } else if let Some(mobs) = result.mobs {
        format!(
            "{mobs} cows · {} of {} ticks over 50 ms",
            w.over_50_ms, w.ticks
        )
    } else if let Some(d) = &run.delivery {
        format!(
            "{} clients · {} columns · {:.2} columns/s · {:.2} MiB/s payload",
            result.players.unwrap_or(1),
            d.chunks,
            f64::from(d.chunks) * 1000. / w.wall_ms as f64,
            d.bytes as f64 * 1000. / w.wall_ms as f64 / 1048576.
        )
    } else {
        format!(
            "{} columns · {:.2} columns/s · {:.2} columns/CPU s · {:.2}% exact storage matches",
            result.chunks.unwrap(),
            metrics.chunks_per_s.unwrap(),
            metrics.chunks_per_cpu_s.unwrap(),
            metrics.exact_match_pct.unwrap()
        )
    };
    let html = format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Server benchmark · {case:?}</title>
<style>body{{max-width:54rem;margin:3rem auto;padding:0 1rem;font:17px system-ui;color:#123}}
section,pre{{background:#eef4f6;padding:1rem;overflow:auto}} h2{{font-size:1.15rem}}
code{{overflow-wrap:anywhere}} summary{{cursor:pointer;margin:1.5rem 0}}</style>
<h1>{kind:?} · {case:?}</h1><code>{revision}</code>
<h2>{status}</h2><p>{summary}</p><p>{warnings}</p>
<section><b>{wall} ms</b> wall · {cpu} ms CPU · {rss:.1} MiB peak sampled RSS
<h2>{source}</h2>{tps:.2} TPS · {mean:.3} ms mean · {p99:.3} ms p99 · {max:.3} ms maximum</section>
<details><summary>Measurements and reduced rates</summary><pre>{escaped}</pre></details></html>"#,
        revision = result.revision,
        case = result.case,
        kind = result.implementation,
        wall = w.wall_ms,
        cpu = w.cpu_ms,
        rss = w.peak_rss_bytes as f64 / 1048576.,
        warnings = w.terrain_warnings.join(" "),
        source = w.tick_source,
        tps = w.tps,
        mean = w.mean_tick_ms,
        p99 = w.p99_tick_ms,
        max = w.max_tick_ms
    );
    save(&dir.join("result.json"), result)?;
    save(&dir.join("report.json"), &details)?;
    File::create_new(dir.join("report.html"))?.write_all(html.as_bytes())?;
    println!("{text}");
    ensure!(complete, "incomplete detonation, see report.json");
    Ok(())
}

/// Run one case with a fresh process and world for each independent measurement.
pub fn run(options: Options) -> Result<()> {
    let case = options.case;
    let kind = options
        .implementation
        .unwrap_or(if case == GenBds { Bds } else { Unastar });
    ensure!(case != GenBds || kind == Bds, "gen_bds requires BDS");
    ensure!(
        options.ticks.is_none() || case == Mobs,
        "--ticks applies to mobs only"
    );
    ensure!(
        options.revision.is_none() || kind == Unastar,
        "--revision applies to Unastar only"
    );
    ensure!(
        options.reference.is_none() || generation(case),
        "--reference applies to generation only"
    );
    if let Some(n) = options.mobs
        && (case != Mobs || !SERVER_SUITE.mob_counts.contains(&n))
    {
        bail!("choose a catalog mob count with --case mobs");
    }
    ensure!(
        !options.reference_only || case == GenBds,
        "--reference-only requires gen_bds"
    );
    let install = Install::find(&options, kind)?;
    ensure!(!options.out.exists(), "choose a new output directory");
    if let Some(parent) = options.out.parent() {
        fs::create_dir_all(parent)?;
    }
    let scratch = tempfile::tempdir()?;
    let probe = (case != Mobs)
        .then(|| Probe::build(scratch.path()))
        .transpose()?;
    let reference = if generation(case) {
        let sample: Sample = if let Some(path) = &options.reference {
            serde_json::from_reader(File::open(path)?)?
        } else {
            let bds =
                Install::find(&options, Bds).context("generation needs --reference or BDS")?;
            let r = measure(&options, &bds, GenBds, None, probe.as_ref())?;
            Sample {
                seed: SERVER_SUITE.seed,
                revision: r.revision,
                hashes: r.hashes.context("missing BDS sample")?,
            }
        };
        sample.validate()?;
        if options.reference_only {
            fs::create_dir(&options.out)?;
            return save(&options.out.join("reference.json"), &sample);
        }
        Some(sample)
    } else {
        None
    };
    let mut counts = vec![options.mobs];
    if case == Mobs && options.mobs.is_none() {
        counts = SERVER_SUITE.mob_counts.into_iter().map(Some).collect();
    }
    fs::create_dir(&options.out)?;
    for &mobs in &counts {
        let dir = if counts.len() > 1 {
            let dir = options.out.join(format!("mobs-{}", mobs.unwrap()));
            fs::create_dir(&dir)?;
            dir
        } else {
            options.out.clone()
        };
        let run = measure(&options, &install, case, mobs, probe.as_ref())?;
        let w = &run.window;
        let parity = if let Some(reference) = &reference {
            let hashes = run
                .hashes
                .as_deref()
                .context("missing generation evidence")?;
            let digest = reference.compare(hashes)?;
            if kind == Bds {
                let sample = Sample {
                    seed: SERVER_SUITE.seed,
                    revision: run.revision.clone(),
                    hashes: hashes.to_vec(),
                };
                sample.validate()?;
                save(&dir.join("reference.json"), &sample)?;
            }
            Some(digest)
        } else {
            None
        };
        let result = ServerBenchmarkResult {
            implementation: kind,
            revision: run.revision.clone(),
            hardware: server::hardware()?,
            case,
            seed: SERVER_SUITE.seed,
            wall_ms: w.wall_ms,
            cpu_ms: w.cpu_ms,
            peak_rss_bytes: w.peak_rss_bytes,
            chunks: match case {
                Gen101 | Gen301 | GenBds => Some(workload::width(case).pow(2) as u32),
                StreamFresh | StreamStored => run.delivery.as_ref().map(|d| d.chunks),
                _ => None,
            },
            pipeline: Pipeline {
                lighting: true,
                saved_to_tmpfs: false,
                entity_spawning: false,
            },
            parity,
            players: (case == Spread100).then_some(100),
            mobs,
            worst_tick_ms: Some(w.max_tick_ms.ceil() as u64),
            tnt: run.blast.as_ref().map(|b| TntResult {
                dimensions: SERVER_SUITE.tnt_dimensions,
                blocks_destroyed: b.blocks_destroyed,
                leftover_tnt: b.leftover_tnt,
                total_clear_ms: w.wall_ms,
            }),
        };
        report(&dir, &result, &run, reference.as_ref())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_checks_the_complete_independent_bds_sample() {
        let n = SERVER_SUITE.parity_chunks as usize;
        let mut sample = Sample {
            seed: SERVER_SUITE.seed,
            revision: format!("{}.3", SUITE.bedrock_version),
            hashes: vec!["1".repeat(64); n],
        };
        let mut measured = sample.hashes.clone();
        measured[n - 1] = "2".repeat(64);
        let digest = sample.compare(&measured).unwrap();
        assert_eq!(digest.exact_matches, digest.chunks - 1);
        assert!(sample.compare(&measured[1..]).is_err());
        sample.seed += 1;
        assert!(sample.compare(&measured).is_err());
        sample.seed -= 1;
        sample.revision = SUITE.server_revision.clone();
        assert!(sample.compare(&measured).is_err());
    }
}
