//! Offline data contract shared by the collector and verifier.
mod diagnostics;
mod stats;
mod verify;

pub use diagnostics::*;
use serde::{Deserialize, Serialize};
pub use stats::*;
use std::sync::LazyLock;
pub use verify::*;

pub type Validation<T> = Result<T, &'static str>;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Edition {
    Bedrock,
    Java,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Client {
    Cinnabar,
    Perlin,
    Retail,
}

impl Client {
    pub fn name(self) -> &'static str {
        match self {
            Self::Cinnabar => "Cinnabar",
            Self::Perlin => "Perlin",
            Self::Retail => "Retail Bedrock",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Windows,
    Linux,
    Macos,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Collector {
    Presentmon,
    Mangohud,
    MetalHud,
}

impl Collector {
    pub fn platform(self) -> Platform {
        match self {
            Self::Presentmon => Platform::Windows,
            Self::Mangohud => Platform::Linux,
            Self::MetalHud => Platform::Macos,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Presentmon => "PresentMon",
            Self::Mangohud => "MangoHud",
            Self::MetalHud => "Metal HUD",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cpu {
    Ryzen5_3600,
    AppleM1,
    AppleM2,
    AppleM3,
    AppleM4,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gpu {
    RadeonRx570,
    AppleM1,
    AppleM2,
    AppleM3,
    AppleM4,
    Other,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HardwareProfile {
    pub os: Platform,
    pub cpu: Cpu,
    pub gpu: Gpu,
    pub ram_gib: u16,
    pub refresh_hz: u16,
}

impl HardwareProfile {
    pub fn validate(&self, collector: Collector) -> Validation<()> {
        if self.os != collector.platform()
            || !(1..=4096).contains(&self.ram_gib)
            || !(1..=2000).contains(&self.refresh_hz)
        {
            return Err("incompatible collector or invalid memory/refresh rate");
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    #[serde(rename = "competitive-1080p-v1")]
    Competitive1080,
    #[serde(rename = "competitive-1440p-v1")]
    Competitive1440,
}

impl Profile {
    pub fn settings(self) -> DeclaredSettings {
        let source = match self {
            Self::Competitive1080 => include_str!("../../../profiles/competitive-1080p-v1.toml"),
            Self::Competitive1440 => include_str!("../../../profiles/competitive-1440p-v1.toml"),
        };
        toml::from_str(source).expect("bundled profile")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DeclaredSettings {
    pub width: u16,
    pub height: u16,
    pub vertical_fov: u16,
    pub render_scale_percent: u16,
    pub granted_chunks: u16,
    pub entity_cap: u16,
    pub msaa_samples: u8,
    pub vsync: bool,
    pub fps_cap: u16,
    pub dynamic_resolution: bool,
    pub frame_generation: bool,
    pub shaders: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpticalCensusReport {
    pub vertical_fov: u16,
    pub render_scale_percent: u16,
    pub visible_actors: u16,
    pub msaa_samples: u8,
    pub towers_visible: [bool; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scene {
    Vista,
    ForestWater,
    CaveSurface,
    DenseBase,
    BlockEntities,
    #[serde(rename = "crowd_200")]
    Crowd200,
    StreamingFlight,
    ColdJoin,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rail {
    pub id: Scene,
    pub description: String,
    pub start: [i32; 3],
    pub end: [i32; 3],
    pub pitch: i16,
    pub yaw: i16,
    pub moving_anchor: bool,
    pub cold_start: bool,
}

impl Scene {
    pub fn rail(self) -> Rail {
        macro_rules! spec {
            ($id:literal) => {
                include_str!(concat!("../../../suites/v1/scenes/", $id, ".toml"))
            };
        }
        let src = match self {
            Self::Vista => spec!("vista"),
            Self::ForestWater => spec!("forest_water"),
            Self::CaveSurface => spec!("cave_surface"),
            Self::DenseBase => spec!("dense_base"),
            Self::BlockEntities => spec!("block_entities"),
            Self::Crowd200 => spec!("crowd_200"),
            Self::StreamingFlight => spec!("streaming_flight"),
            Self::ColdJoin => spec!("cold_join"),
        };
        let rail: Rail = toml::from_str(src).expect("bundled rail");
        assert_eq!(rail.id, self);
        rail
    }
    pub fn name(self) -> String {
        serde_json::to_value(self).unwrap().as_str().unwrap().into()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    pub version: u8,
    pub edition: Edition,
    pub server: String,
    pub bedrock_version: String,
    pub server_revision: String,
    pub transport: String,
    pub endpoint: String,
    pub warmup_seconds: u16,
    pub window_seconds: u16,
    pub scenes: Vec<Scene>,
}
pub static SUITE: LazyLock<Suite> = LazyLock::new(|| {
    toml::from_str(include_str!("../../../suites/v1/suite.toml")).expect("bundled suite")
});

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub suite: Suite,
    pub profile: Profile,
    pub collector: Collector,
    pub clients: Vec<Client>,
    pub scenes: Vec<Scene>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    pub number: u16,
    pub client: Client,
    pub scene: Scene,
}

impl Slot {
    pub fn id(self) -> String {
        format!(
            "{:02}-{}-{}",
            self.number,
            serde_json::to_value(self.client).unwrap().as_str().unwrap(),
            self.scene.name()
        )
    }
}

impl Plan {
    /// Rebuild the entire expected visit order from the pinned suite.
    pub fn schedule(&self) -> Validation<Vec<Slot>> {
        if self.suite != *SUITE {
            return Err("suite does not match the v1 pin");
        }
        if self.scenes.is_empty()
            || self
                .scenes
                .iter()
                .enumerate()
                .any(|(i, s)| !SUITE.scenes.contains(s) || self.scenes[..i].contains(s))
        {
            return Err("expected unique v1 scenes");
        }
        let order: &[usize] = match self.clients.len() {
            2 => &[0, 1, 1, 0],
            3 => &[0, 1, 2, 1, 2, 0, 2, 0, 1],
            _ => return Err("choose two or three clients"),
        };
        if self
            .clients
            .iter()
            .enumerate()
            .any(|(i, c)| self.clients[..i].contains(c))
        {
            return Err("duplicate client");
        }
        let mut slots = vec![];
        for &scene in &self.scenes {
            for &index in order {
                slots.push(Slot {
                    number: slots.len() as u16 + 1,
                    client: self.clients[index],
                    scene,
                });
            }
        }
        Ok(slots)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Valid,
    Unmatched,
    Invalid,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProvenanceTier {
    VerifiedLab,
    CommunityVerified,
    Custom,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Observation {
    pub wall_ms: Option<u32>,
    pub settings: Option<DeclaredSettings>,
    pub census: Option<OpticalCensusReport>,
    pub join_ms: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visit {
    pub slot: Slot,
    pub observation: Observation,
    pub frames: Option<FrameIntervals>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub plan: Plan,
    pub hardware: HardwareProfile,
    pub provenance: ProvenanceTier,
    pub synthetic: bool,
    pub visits: Vec<Visit>,
}
