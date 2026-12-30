//! Offline data contract shared by the collector and verifier.
mod diagnostics;
mod flight;
mod server;
mod stats;
mod verify;

pub use diagnostics::*;
pub use flight::*;
pub use server::*;
pub use stats::*;
pub use verify::*;

use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::LazyLock};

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
    pub fn settings(self, scene: Scene) -> DeclaredSettings {
        let source = match self {
            Self::Competitive1080 => include_str!("../../../profiles/competitive-1080p-v1.toml"),
            Self::Competitive1440 => include_str!("../../../profiles/competitive-1440p-v1.toml"),
        };
        let rail = scene.rail();
        let mut settings: DeclaredSettings = toml::from_str(&format!(
            "{source}\ngranted_chunks = {}",
            rail.render_distance
        ))
        .expect("bundled profile");
        settings.entity_cap = settings.entity_cap.max(rail.actors).max(rail.items);
        settings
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
    pub far_terrain: bool,
    pub streaming_memory_guard: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpticalCensusReport {
    pub vertical_fov: u16,
    pub render_scale_percent: u16,
    pub visible_actors: u16,
    pub msaa_samples: u8,
    pub visible_nametags: u16,
    pub visible_items: u16,
    pub visible_particles: u16,
    pub distance_probes: [bool; 4],
    pub detail_probes: [bool; 4],
    pub image_diff_bp: Option<u16>,
}

macro_rules! scenes {
    ($($variant:ident => $id:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Scene { $(#[serde(rename=$id)] $variant),+ }
        impl Scene {
            pub const ALL:&[Self]=&[$(Self::$variant),+];
            pub fn name(self) -> &'static str {match self {$(Self::$variant=>$id),+}}
            pub fn rail(self) -> &'static Rail {
                match self {$(Self::$variant=>{
                    static SPEC:LazyLock<Rail>=LazyLock::new(||toml::from_str(include_str!(concat!("../../../suites/v1/scenes/",$id,".toml"))).expect("bundled scene"));
                    &SPEC
                }),+}
            }
        }
    }
}
scenes! {
    Vista12 => "vista_12",
    Vista32 => "vista_32",
    Vista96Full => "vista_96_full",
    Vista96Lod => "vista_96_lod",
    Fly32 => "fly_32",
    Fly64 => "fly_64",
    Fly96 => "fly_96",
    Mobs500 => "mobs_500",
    Armor200 => "armor_200",
    Items1024 => "items_1024",
    Particles4000 => "particles_4000",
    Particles8000 => "particles_8000",
    Tnt1024 => "tnt_1024",
    LightRedstone => "light_redstone",
    Overdraw => "overdraw",
    HudUi => "hud_ui",
    ColdJoin => "cold_join",
    WarmJoin => "warm_join",
    BlockEntities => "block_entities",
    CaveSurface => "cave_surface",
    ForestWater => "forest_water",
    DenseBase => "dense_base",
}

pub const OPTICAL_CENSUS_TOML: &str = include_str!("../../../suites/v1/optical-census.toml");

impl Scene {
    /// The timed in-game HUD state is independent of the untimed census.
    pub fn timed_hud_visible(self) -> bool {
        #[derive(Deserialize)]
        struct HudSpec {
            timed_hud_visible_scenes: Vec<Scene>,
        }
        static HUD: LazyLock<HudSpec> =
            LazyLock::new(|| toml::from_str(OPTICAL_CENSUS_TOML).expect("bundled optical census"));
        HUD.timed_hud_visible_scenes.contains(&self)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Track {
    FullDetail,
    Lod,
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
    pub render_distance: u16,
    pub track: Track,
    #[serde(default)]
    pub flight: bool,
    #[serde(default)]
    pub join: bool,
    #[serde(default)]
    pub actors: u16,
    #[serde(default)]
    pub nametags: u16,
    #[serde(default)]
    pub items: u16,
    #[serde(default)]
    pub particles: u16,
    /// What a person still does during a visit, because the server cannot.
    #[serde(default)]
    pub operator: Option<String>,
    /// Confirmed reasons why a client cannot meet this specification.
    #[serde(default)]
    pub limits: Vec<ClientLimit>,
}

/// A visit with a limit still runs, and the parity gate decides its outcome.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientLimit {
    pub client: Client,
    pub reason: String,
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
    pub flight_speeds: [u16; 4],
    pub detail_chunks: [u16; 4],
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
    pub speed_bps: Option<u16>,
    pub client: Client,
    pub scene: Scene,
}

impl Slot {
    pub fn id(self) -> String {
        format!(
            "{:02}-{}-{}{}",
            self.number,
            serde_json::to_value(self.client).unwrap().as_str().unwrap(),
            self.scene.name(),
            self.speed_bps.map_or(String::new(), |s| format!("-{s}bps"))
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
            let speeds = if scene.rail().flight {
                &self.suite.flight_speeds[..]
            } else {
                &[0][..]
            };
            for &speed in speeds {
                for &index in order {
                    slots.push(Slot {
                        number: slots.len() as u16 + 1,
                        client: self.clients[index],
                        speed_bps: (speed > 0).then_some(speed),
                        scene,
                    });
                }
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
    pub flight: Option<FlightObservation>,
    pub generated_frames: Option<u32>,
    pub unfocused_frames: Option<u32>,
}

/// Only these external PresentMon labels may enter a public bundle.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub enum FlipMode {
    #[serde(rename = "Hardware: Legacy Flip")]
    LegacyFlip,
    #[serde(rename = "Hardware: Legacy Copy to front buffer")]
    LegacyCopy,
    #[serde(rename = "Hardware: Independent Flip")]
    IndependentFlip,
    #[serde(rename = "Composed: Flip")]
    ComposedFlip,
    #[serde(rename = "Composed: Copy with GPU GDI")]
    GpuCopy,
    #[serde(rename = "Composed: Copy with CPU GDI")]
    CpuCopy,
    #[serde(rename = "Hardware Composed: Independent Flip")]
    HardwareComposed,
    Other,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PresentMonMetadata {
    pub dropped: Option<u32>,
    pub modes: BTreeSet<FlipMode>,
    pub sync_intervals: BTreeSet<i8>,
    pub frame_type_tracked: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Visit {
    pub slot: Slot,
    pub observation: Observation,
    pub frames: Option<FrameIntervals>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub presentmon: Option<PresentMonMetadata>,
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
