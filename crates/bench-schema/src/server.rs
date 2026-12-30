use crate::{Cpu, LazyLock, Platform, SUITE, Validation};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerCase {
    #[serde(rename = "gen_101")]
    Gen101,
    #[serde(rename = "gen_301")]
    Gen301,
    GenBds,
    StreamStored,
    StreamFresh,
    #[serde(rename = "spread_100")]
    Spread100,
    Mobs,
    #[serde(rename = "tnt_10164")]
    Tnt10164,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSuite {
    pub seed: u64,
    pub parity_chunks: u32,
    pub gen_101: u32,
    pub gen_301: u32,
    pub tnt_dimensions: [u32; 3],
    pub mob_counts: [u16; 3],
    pub cases: Vec<ServerCase>,
}

pub static SERVER_SUITE: LazyLock<ServerSuite> = LazyLock::new(|| {
    toml::from_str(include_str!("../../../suites/v1/server.toml")).expect("server suite")
});

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pipeline {
    pub lighting: bool,
    pub saved_to_tmpfs: bool,
    pub entity_spawning: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParityDigest {
    pub chunks: u32,
    pub exact_matches: u32,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TntResult {
    pub dimensions: [u32; 3],
    pub blocks_destroyed: u64,
    pub leftover_tnt: u32,
    pub total_clear_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerHardware {
    pub os: Platform,
    pub cpu: Cpu,
    pub logical_cpus: u16,
    pub ram_gib: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ServerImplementation {
    Unastar,
    Bds,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GeneratorMode {
    Bds,
    UnastarBedrock,
    UnastarStandaloneBds,
    UnastarPlainsFallback,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TickSource {
    UnastarProcessingMspt,
    BdsPacedInterval,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerBenchmarkResult {
    pub implementation: ServerImplementation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_source: Option<TickSource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator_mode: Option<GeneratorMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub comparable: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cpu_below_resolution: bool,
    pub revision: String,
    pub hardware: ServerHardware,
    pub case: ServerCase,
    pub seed: u64,
    pub wall_ms: u64,
    pub cpu_ms: u64,
    pub peak_rss_bytes: u64,
    pub chunks: Option<u32>,
    pub pipeline: Pipeline,
    pub parity: Option<ParityDigest>,
    pub players: Option<u16>,
    pub mobs: Option<u16>,
    pub worst_tick_ms: Option<u64>,
    pub tnt: Option<TntResult>,
}

#[derive(Debug, Serialize)]
pub struct ServerMetrics {
    pub worst_tick_ms: Option<u64>,
    pub chunks_per_s: Option<f64>,
    pub chunks_per_cpu_s: Option<f64>,
    pub exact_match_pct: Option<f64>,
}

impl ServerBenchmarkResult {
    /// Validate workload-specific finish lines before computing rates from raw counters.
    pub fn reduce(&self) -> Validation<ServerMetrics> {
        use ServerCase::*;
        let spec = &*SERVER_SUITE;
        let revision_ok = match self.implementation {
            ServerImplementation::Unastar => {
                self.revision.len() == 40 && self.revision.bytes().all(|c| c.is_ascii_hexdigit())
            }
            ServerImplementation::Bds => {
                self.revision == SUITE.bedrock_version
                    || self
                        .revision
                        .strip_prefix(&SUITE.bedrock_version)
                        .and_then(|s| s.strip_prefix('.'))
                        .is_some_and(|build| {
                            !build.is_empty()
                                && build.len() <= 6
                                && build.bytes().all(|c| c.is_ascii_digit())
                        })
            }
        };
        let bds = self.implementation == ServerImplementation::Bds;
        if self
            .tick_source
            .is_some_and(|t| (t == TickSource::BdsPacedInterval) != bds)
            || self
                .generator_mode
                .is_some_and(|g| (g == GeneratorMode::Bds) != bds)
            || self.comparable == Some(true)
                && matches!(
                    self.generator_mode,
                    Some(
                        GeneratorMode::UnastarPlainsFallback | GeneratorMode::UnastarStandaloneBds
                    )
                )
        {
            return Err("inconsistent measurement source");
        }
        if !revision_ok
            || (self.case == GenBds && self.implementation != ServerImplementation::Bds)
            || self.hardware.logical_cpus == 0
            || !(1..=4096).contains(&self.hardware.ram_gib)
        {
            return Err("invalid server implementation, revision or hardware");
        }
        if self.seed != spec.seed
            || !spec.cases.contains(&self.case)
            || self.wall_ms == 0
            || (self.cpu_ms == 0) != self.cpu_below_resolution
            || self.cpu_below_resolution && matches!(self.case, Gen101 | Gen301 | GenBds)
            || self.peak_rss_bytes == 0
        {
            return Err("invalid server workload, seed or counters");
        }
        let generation = matches!(self.case, Gen101 | Gen301 | GenBds);
        let streaming = matches!(self.case, StreamStored | StreamFresh);
        if (generation || streaming) != self.chunks.is_some()
            || self.chunks == Some(0)
            || self.case == Gen101 && self.chunks != Some(spec.gen_101)
            || self.case == Gen301 && self.chunks != Some(spec.gen_301)
        {
            return Err("incorrect chunk count");
        }
        if generation != self.parity.is_some()
            || self.parity.is_some_and(|p| {
                p.chunks != spec.parity_chunks
                    || p.exact_matches > p.chunks
                    || p.chunks > self.chunks.unwrap_or(0)
            })
        {
            return Err("invalid generation parity digest");
        }
        if (self.case == Spread100) != self.players.is_some()
            || self.players.is_some_and(|n| n != 100)
            || (self.case == Mobs) != self.mobs.is_some()
            || self.mobs.is_some_and(|n| !spec.mob_counts.contains(&n))
        {
            return Err("incorrect player or mob workload");
        }
        if (self.case == Tnt10164) != self.tnt.is_some()
            || self.tnt.is_some_and(|t| {
                t.dimensions != spec.tnt_dimensions
                    || t.leftover_tnt > spec.tnt_dimensions.iter().product()
                    || t.total_clear_ms == 0
                    || t.total_clear_ms > self.wall_ms
                    || self
                        .worst_tick_ms
                        .is_none_or(|n| n == 0 || n > t.total_clear_ms)
            })
        {
            return Err("invalid TNT workload or timings");
        }
        if (matches!(self.case, Mobs | Spread100) && self.worst_tick_ms.is_none())
            || self
                .worst_tick_ms
                .is_some_and(|n| n == 0 || n > self.wall_ms)
        {
            return Err("missing or invalid tick time");
        }
        Ok(ServerMetrics {
            worst_tick_ms: self.worst_tick_ms,
            chunks_per_s: self
                .chunks
                .map(|n| f64::from(n) * 1000. / self.wall_ms as f64),
            chunks_per_cpu_s: self
                .chunks
                .filter(|_| !self.cpu_below_resolution)
                .map(|n| f64::from(n) * 1000. / self.cpu_ms as f64),
            exact_match_pct: self
                .parity
                .map(|p| 100. * f64::from(p.exact_matches) / f64::from(p.chunks)),
        })
    }
}
