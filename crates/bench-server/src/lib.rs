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
    TickSource, TntResult,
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
    /// Existing parent directory for the disposable world.
    #[arg(long)]
    work_dir: Option<PathBuf>,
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
    format: DigestFormat,
    seed: u64,
    revision: String,
    hashes: Vec<String>,
}

/// Raw LevelDB hashes from older runs cannot be compared with decoded terrain.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum DigestFormat {
    BlocksAndBiomesV1,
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

/// Linux often puts its temporary directory on an in-memory filesystem.
#[cfg(target_os = "linux")]
fn tmpfs(dir: &Path) -> Result<bool> {
    const TMPFS_MAGIC: i64 = 0x01021994;
    Ok(rustix::fs::statfs(dir)?.f_type as i64 == TMPFS_MAGIC)
}

#[cfg(not(target_os = "linux"))]
fn tmpfs(_: &Path) -> Result<bool> {
    Ok(false)
}

struct Run {
    saved_to_tmpfs: bool,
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
    let world = match &options.work_dir {
        Some(dir) => tempfile::tempdir_in(dir)?,
        None => tempfile::tempdir()?,
    };
    let saved_to_tmpfs = tmpfs(world.path())?;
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
        Some(workload::inspect_blast(helper()?, &db, deadline)?)
    } else {
        None
    };
    let hashes = if generation(case) {
        Some(helper()?.inspect(
            json!({"database":db,"width":workload::width(case),
            "sampleWidth":workload::width(Gen101),"samples":SERVER_SUITE.parity_chunks}),
            deadline,
        )?)
    } else {
        None
    };
    Ok(Run {
        saved_to_tmpfs,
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
    let cleared = run.blast.as_ref().is_none_or(|b| b.leftover_tnt == 0);
    let complete = cleared && result.comparable != Some(false);
    let parity_context = (result.implementation == Unastar && result.parity.is_some()).then_some(
        "Two fresh BDS 1.26.70.3 worlds previously matched on 39.25% of columns. Measure local BDS self-match before comparing engines.",
    );
    let details = json!({
        "result":result, "metrics":metrics, "window":run.window,
        "complete":complete, "comparable":result.comparable,
        "generator_mode":result.generator_mode, "tick_source":result.tick_source,
        "reference_revision":reference.map(|r|&r.revision),
        "parity_format":reference.map(|r|&r.format),
        "bds_self_match_context":parity_context,
        "bds_self_match":reference.filter(|r|result.implementation==Bds && result.revision==r.revision).map(|_|&result.parity),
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
    let status = if !cleared {
        "Incomplete — TNT remains"
    } else if !complete {
        "Non-comparable — degraded terrain inputs"
    } else {
        "Complete"
    };
    let w = &run.window;
    let summary = if let Some(blast) = &run.blast {
        format!(
            "{} blocks destroyed · {} chunks changed · {} TNT remaining",
            blast.blocks_destroyed, blast.chunks_modified, blast.leftover_tnt
        )
    } else if let Some(mobs) = result.mobs {
        match w.over_50_ms {
            Some(n) => format!(
                "{mobs} cows · {n} of {} processing ticks over 50 ms",
                w.ticks
            ),
            None => format!(
                "{mobs} cows · {} paced BDS intervals · {:.2} TPS",
                w.ticks, w.tps
            ),
        }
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
            "{} columns · {:.2} columns/s · {:.2} columns/CPU s · {:.2}% exact block and biome matches",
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
<h2>{status}</h2><p>{summary}</p><p>{context}</p><p>{warnings}</p>
<section><b>{wall} ms</b> wall · {cpu} CPU · {rss:.1} MiB peak sampled RSS
<h2>{source}</h2>{timing}</section>
<details><summary>Measurements and reduced rates</summary><pre>{escaped}</pre></details></html>"#,
        revision = result.revision,
        case = result.case,
        kind = result.implementation,
        wall = w.wall_ms,
        cpu = if w.cpu_below_resolution {
            "below resolution".into()
        } else {
            format!("{} ms", w.cpu_ms)
        },
        rss = w.peak_rss_bytes as f64 / 1048576.,
        context = parity_context.unwrap_or_default(),
        warnings = w.terrain_warnings.join(" "),
        source = match w.tick_source {
            TickSource::BdsPacedInterval => "BDS paced tick intervals (includes idle time)",
            TickSource::UnastarProcessingMspt => "Unastar processing time (MSPT)",
        },
        timing = if w.ticks == 0 {
            "Delivery completed before a full tick was observed".to_owned()
        } else {
            format!(
                "{:.2} TPS · {:.3} ms mean · {:.3} ms p99 · {:.3} ms maximum",
                w.tps, w.mean_tick_ms, w.p99_tick_ms, w.max_tick_ms
            )
        }
    );
    save(&dir.join("result.json"), result)?;
    save(&dir.join("report.json"), &details)?;
    File::create_new(dir.join("report.html"))?.write_all(html.as_bytes())?;
    println!("{text}");
    Ok(())
}

/// Only publish a fully validated set of results, including incomplete TNT evidence.
fn publish(staged: tempfile::TempDir, out: &Path) -> Result<()> {
    ensure!(!out.exists(), "choose a new output directory");
    fs::rename(staged.path(), out)?;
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
    let parent = options
        .out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent)?;
    let staged = tempfile::tempdir_in(parent)?;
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
                format: DigestFormat::BlocksAndBiomesV1,
                seed: SERVER_SUITE.seed,
                revision: r.revision,
                hashes: r.hashes.context("missing BDS sample")?,
            }
        };
        sample.validate()?;
        if options.reference_only {
            save(&staged.path().join("reference.json"), &sample)?;
            return publish(staged, &options.out);
        }
        Some(sample)
    } else {
        None
    };
    let mut counts = vec![options.mobs];
    if case == Mobs && options.mobs.is_none() {
        counts = SERVER_SUITE.mob_counts.into_iter().map(Some).collect();
    }
    let mut cleared = true;
    for &mobs in &counts {
        let dir = if counts.len() > 1 {
            let dir = staged.path().join(format!("mobs-{}", mobs.unwrap()));
            fs::create_dir(&dir)?;
            dir
        } else {
            staged.path().to_path_buf()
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
                    format: DigestFormat::BlocksAndBiomesV1,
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
            tick_source: Some(w.tick_source),
            generator_mode: Some(w.generator_mode),
            comparable: Some(
                w.terrain_warnings.is_empty()
                    && run.blast.as_ref().is_none_or(|b| b.leftover_tnt == 0),
            ),
            cpu_below_resolution: w.cpu_below_resolution,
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
                saved_to_tmpfs: run.saved_to_tmpfs,
                entity_spawning: false,
            },
            parity,
            players: (case == Spread100).then_some(100),
            mobs,
            worst_tick_ms: w.worst_tick_ms(),
            tnt: run.blast.as_ref().map(|b| TntResult {
                dimensions: SERVER_SUITE.tnt_dimensions,
                blocks_destroyed: b.blocks_destroyed,
                leftover_tnt: b.leftover_tnt,
                total_clear_ms: w.wall_ms,
            }),
        };
        cleared &= run.blast.as_ref().is_none_or(|b| b.leftover_tnt == 0);
        report(&dir, &result, &run, reference.as_ref())?;
    }
    publish(staged, &options.out)?;
    ensure!(cleared, "incomplete detonation, see report.json");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parity_checks_the_complete_independent_bds_sample() {
        let n = SERVER_SUITE.parity_chunks as usize;
        let mut sample = Sample {
            format: DigestFormat::BlocksAndBiomesV1,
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

    #[cfg(target_os = "linux")]
    #[test]
    fn detect_tmpfs_on_the_actual_work_directory() {
        let shm = Path::new("/dev/shm");
        if !shm.is_dir() {
            eprintln!("missing fixture /dev/shm");
            return;
        }
        let tmp = tempfile::tempdir_in(shm).unwrap();
        assert!(tmpfs(tmp.path()).unwrap());
    }

    #[test]
    fn reject_legacy_raw_byte_digests() {
        let legacy = json!({"revision":SUITE.bedrock_version,"seed":SERVER_SUITE.seed,"hashes":[]});
        assert!(serde_json::from_value::<Sample>(legacy).is_err());
    }
}
