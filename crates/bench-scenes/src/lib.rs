//! Turns each scene specification into server commands. Pure: the CLI owns files and processes.
mod builds;
mod crowd;
mod flight;
mod geometry;
mod pack;
mod tower;
mod visit;

pub use geometry::{Area, Cuboid};
pub use pack::{BEHAVIOR_PACK, PackFile, RESOURCE_PACK};
pub use tower::Tower;
pub use visit::{Pose, Visit, camera_ease, camera_set};

/// Where the crowd scenes put things, for checks of their layout.
pub mod layout {
    pub use crate::builds::glass;
    pub use crate::crowd::{emitters, lying, standing};
    pub use crate::flight::farthest;
}

use bench_schema::{SUITE, Scene};

/// Every scene uses this terrain. `vista_12` was first published with it.
pub const SEED: u64 = 12345;

/// Commands that need `area` loaded. Every one of them has to succeed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub area: Area,
    pub commands: Vec<String>,
}

/// The exact number of actors that `selector` must match in `area`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Count {
    pub area: Area,
    pub selector: &'static str,
    pub expected: u16,
}

/// A deterministic recipe for one saved world.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct World {
    pub id: &'static str,
    /// Terrain generated and saved before any visit.
    pub terrain: Area,
    pub build: Vec<Step>,
    /// Block checks to repeat after reopening the saved world.
    pub checks: Vec<Step>,
    /// Actors to count after reopening the saved world.
    pub counts: Vec<Count>,
    pub pack: Vec<PackFile>,
}

/// Commands that freeze time, weather, natural spawning and random ticks.
pub const FREEZE: [&str; 6] = [
    "gamerule dodaylightcycle false",
    "time set noon",
    "weather clear",
    "gamerule doweathercycle false",
    "gamerule domobspawning false",
    // Grass that spreads or dies would make two builds differ and rebuild chunks during a visit.
    "gamerule randomtickspeed 0",
];

/// Chunks generated beyond the render distance, so that no visit generates terrain.
const MARGIN: i32 = 2;

/// The scene whose world `scene` uses. Several scenes differ only in what happens in it.
fn builder(scene: Scene) -> Scene {
    match scene {
        Scene::ColdJoin | Scene::WarmJoin => Scene::Vista12,
        Scene::Vista96Lod => Scene::Vista96Full,
        Scene::Particles8000 => Scene::Particles4000,
        other => other,
    }
}

/// The folder name of a scene's world.
pub fn world_id(scene: Scene) -> &'static str {
    match builder(scene) {
        Scene::Vista96Full => "vista_96",
        Scene::Particles4000 => "particles",
        other => other.name(),
    }
}

impl World {
    pub fn of(scene: Scene) -> Self {
        let scene = builder(scene);
        let rail = scene.rail();
        let reach = i32::from(rail.render_distance) + MARGIN;
        let mut world = Self {
            id: world_id(scene),
            terrain: Area::around(rail.start, rail.end, reach),
            build: vec![],
            checks: vec![],
            counts: vec![],
            pack: vec![],
        };
        match scene {
            Scene::Vista12 | Scene::Vista32 | Scene::Vista96Full => {
                // The published world generated exactly the square around the camera.
                let square = i32::from(rail.render_distance);
                world.terrain = Area::around(rail.start, rail.end, square);
                for tower in Tower::vista() {
                    world.raise(&tower);
                    if tower.chunks <= rail.render_distance {
                        world.clear(tower.sight(rail.start, 16), false);
                    }
                }
            }
            Scene::Fly32 | Scene::Fly64 | Scene::Fly96 => flight::build(scene, &mut world),
            Scene::Mobs500 | Scene::Armor200 => crowd::actors(scene, &mut world),
            Scene::Items1024 => crowd::items(&mut world),
            Scene::Particles4000 => crowd::particles(&mut world),
            Scene::Tnt1024 => builds::tnt(&mut world),
            Scene::LightRedstone => builds::lamps(&mut world),
            Scene::Overdraw => builds::overdraw(&mut world),
            Scene::HudUi => builds::hud(&mut world),
            Scene::BlockEntities => builds::gallery(&mut world),
            Scene::CaveSurface => builds::cave(&mut world),
            Scene::ForestWater => builds::forest(&mut world),
            Scene::DenseBase => builds::base(&mut world),
            Scene::ColdJoin | Scene::WarmJoin | Scene::Vista96Lod | Scene::Particles8000 => {
                unreachable!("another scene builds this world")
            }
        }
        world
    }

    /// Expect `expected` actors where the last step put them.
    fn count(&mut self, selector: &'static str, expected: u16) {
        let area = self.build.last().expect("a step placed them").area;
        self.counts.push(Count {
            area,
            selector,
            expected,
        });
    }

    fn step(&mut self, area: Area, commands: Vec<String>) {
        self.build.push(Step { area, commands });
    }

    /// Build a detail tower and check its blocks and gaps.
    fn raise(&mut self, tower: &Tower) {
        self.step(tower.area(), tower.build());
        self.checks.push(Step {
            area: tower.area(),
            commands: tower.checks(),
        });
    }

    /// Raise the suite's nearest detail tower on the view axis of a scene that builds its own
    /// stage. Cut everything between it and the camera.
    fn sight(&mut self, scene: Scene) {
        let tower = Tower::for_stage(scene);
        self.clear(tower.sight(census_eye(scene), 2), true);
        self.raise(&tower);
    }

    /// Check that these boxes along a line are air. With `cut`, make them so first.
    fn clear(&mut self, parts: Vec<Cuboid>, cut: bool) {
        // Few enough blocks to keep each step's area small.
        let groups = parts.chunk_by(|a, b| a.min[2].div_euclid(128) == b.min[2].div_euclid(128));
        for group in groups {
            let area = group[1..]
                .iter()
                .fold(group[0].area(), |all, part| all.union(&part.area()));
            if cut {
                self.step(
                    area,
                    group.iter().flat_map(|part| part.fill("air")).collect(),
                );
            }
            self.checks.push(Step {
                area,
                commands: group.iter().map(Cuboid::is_air).collect(),
            });
        }
    }
}

/// Where to take the optical census. `cave_surface` starts underground, so use its exit.
pub fn census_eye(scene: Scene) -> [i32; 3] {
    let rail = scene.rail();
    if scene == Scene::CaveSurface {
        rail.end
    } else {
        rail.start
    }
}

/// How far a flight goes at `speed` during one window.
fn flight_blocks(speed: u16) -> i32 {
    i32::from(speed) * i32::from(SUITE.window_seconds)
}
