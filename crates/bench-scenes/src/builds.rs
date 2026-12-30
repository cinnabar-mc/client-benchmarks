//! Scenes made of blocks.
use crate::{Area, Step, World, crowd::stage, geometry::Cuboid, pack};
use bench_schema::Scene;

/// Repeatable numbers for scenery. Never use a random source of the server.
struct Dice(u32);
impl Dice {
    fn below(&mut self, limit: i32) -> i32 {
        self.0 = self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        ((self.0 >> 16) as i32).rem_euclid(limit)
    }
}

/// `/setblock` for one block.
fn set([x, y, z]: [i32; 3], block: &str) -> String {
    format!("setblock {x} {y} {z} {block}")
}

fn around(x: [i32; 2], z: [i32; 2]) -> Area {
    Area::blocks([x[0], z[0]], [x[1], z[1]])
}

/// The 16 by 8 by 8 array.
fn tnt_array() -> Cuboid {
    let [x, _, z] = Scene::Tnt1024.rail().start;
    Cuboid::new([x - 8, x + 7], [62, 69], [z + 28, z + 35])
}

pub fn tnt(world: &mut World) {
    let scene = Scene::Tnt1024;
    let [x, _, z] = scene.rail().start;
    stage(world, [x - 48, x + 48], [z - 16, z + 72], 61);
    world.sight(scene);
    let array = tnt_array();
    world.step(array.area(), array.fill("tnt"));
    let [low, high] = [array.min, array.max];
    world.checks.push(Step {
        area: array.area(),
        commands: [low, high]
            .map(|[x, y, z]| format!("testforblock {x} {y} {z} tnt"))
            .into(),
    });
}

/// Replace every block by primed TNT in one tick. The fuse takes 80 ticks.
pub(crate) fn fuse() -> String {
    let array = tnt_array();
    let mut text = array.fill("air").join("\n");
    for x in array.min[0]..=array.max[0] {
        for y in array.min[1]..=array.max[1] {
            for z in array.min[2]..=array.max[2] {
                let [x, z] = [x, z].map(|v| f64::from(v) + 0.5);
                text += &format!("\nsummon tnt {x:.1} {y} {z:.1}");
            }
        }
    }
    text + "\n"
}

/// The 16 by 16 wall of lamps.
pub(crate) fn lamp_bank() -> Cuboid {
    let [x, _, z] = Scene::LightRedstone.rail().start;
    Cuboid::new([x - 8, x + 7], [62, 77], [z + 24, z + 24])
}

pub fn lamps(world: &mut World) {
    let scene = Scene::LightRedstone;
    let [x, _, z] = scene.rail().start;
    stage(world, [x - 40, x + 40], [z - 16, z + 64], 61);
    world.sight(scene);
    let bank = lamp_bank();
    let wall = Cuboid::new([bank.min[0], bank.max[0]], [62, 77], [z + 25, z + 25]);
    let mut commands = wall.fill("black_concrete");
    commands.extend(bank.fill("redstone_lamp"));
    world.step(bank.area(), commands);
}

const COLORS: [&str; 16] = [
    "white",
    "orange",
    "magenta",
    "light_blue",
    "yellow",
    "lime",
    "pink",
    "gray",
    "light_gray",
    "cyan",
    "purple",
    "blue",
    "brown",
    "green",
    "red",
    "black",
];

/// The stained-glass layers from front to back. They fill the view below the detail tower.
pub fn glass() -> Vec<Cuboid> {
    let [x, y, z] = Scene::Overdraw.rail().start;
    let layer = |i: i32| {
        let distance = 4 + 2 * i;
        let half = distance * 27 / 20 + 2;
        let top = y + distance * 24 / 128 - 1;
        let bottom = (y - distance * 6 / 5 - 2).max(45);
        Cuboid::new([x - half, x + half], [bottom, top], [z + distance; 2])
    };
    (0..16).map(layer).collect()
}

pub fn overdraw(world: &mut World) {
    let scene = Scene::Overdraw;
    let [x, _, z] = scene.rail().start;
    stage(world, [x - 60, x + 60], [z - 16, z + 72], 44);
    world.sight(scene);
    let layers = glass();
    let mut commands = vec![];
    for (layer, color) in layers.iter().zip(COLORS) {
        commands.extend(layer.fill(&format!("{color}_stained_glass")));
    }
    // Water stands between the last two layers. Glass closes its sides and the ground its bottom.
    let mut water = layers[14];
    water.min[2] += 1;
    water.max[2] += 1;
    commands.extend(water.fill("glass"));
    water.min[0] += 1;
    water.max[0] -= 1;
    commands.extend(water.fill("water"));
    let mut leaves = layers[15];
    leaves.min[2] += 2;
    leaves.max[2] += 2;
    commands.extend(leaves.fill(LEAVES));
    let x = [leaves.min[0], leaves.max[0]];
    world.step(around(x, [layers[0].min[2], leaves.max[2]]), commands);
    // Nothing may leak in front of or behind the water.
    for beside in [-2, 2] {
        let mut dry = water;
        dry.min[2] += beside;
        dry.max[2] += beside;
        world.checks.push(Step {
            area: dry.area(),
            commands: vec![dry.is_air()],
        });
    }
}

pub(crate) const HUD_FLOOR: i32 = 71;

pub fn hud(world: &mut World) {
    let scene = Scene::HudUi;
    let [x, _, z] = scene.rail().start;
    stage(world, [x - 40, x + 40], [z - 32, z + 64], HUD_FLOOR);
    world.sight(scene);
    let bosses = [("full", -4), ("half", 0), ("low", 4)];
    let summon = |(health, aside): (&str, i32)| {
        let (x, z) = (x + aside, z - 20);
        format!(
            "summon {} {x} 76 {z} 0 0 bench:{health} \"Boss {health}\"",
            pack::BOSS
        )
    };
    world.step(
        around([x - 4, x + 4], [z - 20; 2]),
        bosses.map(summon).into(),
    );
    world.count(pack::BOSS_SELECTOR, 3);
    world.pack.extend(pack::boss());
}

/// The place of a gallery row and the height of its feet. Each second row is one block higher.
fn shelf(row: i32) -> (i32, i32) {
    (
        Scene::BlockEntities.rail().start[0] + 6 + 2 * row,
        66 + row / 2,
    )
}
const SHELVES: i32 = 12;

/// Shelves beside the rail for the blocks of [`gallery_blocks`].
pub fn gallery(world: &mut World) {
    let scene = Scene::BlockEntities;
    let [x, ..] = scene.rail().start;
    let (x, z) = ([x - 16, x + 48], [-48, 96]);
    stage(world, x, z, 65);
    world.sight(scene);
    let shelves = (0..SHELVES).map(shelf).filter(|&(_, feet)| feet > 66);
    let stone = shelves.flat_map(|(at, feet)| {
        Cuboid::new([at, at + 1], [66, feet - 1], [-36, 81]).fill("smooth_stone")
    });
    let stone = stone.collect();
    world.step(around(x, z), stone);
}

/// Rows of chests, signs and banners that face the rail. Place them while the client is connected:
/// the pinned server saves no data for a block from `/setblock`, and without it clients cannot draw
/// a chest or banner that they load with its chunk.
pub(crate) fn gallery_blocks() -> Vec<String> {
    let row = |row: i32| {
        let (x, feet) = shelf(row);
        let block = match row % 3 {
            0 => "chest [\"minecraft:cardinal_direction\"=\"west\"]",
            1 => "standing_sign [\"ground_sign_direction\"=4]",
            _ => "standing_banner [\"ground_sign_direction\"=4]",
        };
        // Leave a gap, so that chests never pair up.
        let places = (-36..=80).step_by(2);
        places.map(move |z| set([x, feet, z + row % 2], block))
    };
    (0..SHELVES).flat_map(row).collect()
}

/// A sloping tunnel along the rail, from a lit chamber to a valley.
pub fn cave(world: &mut World) {
    let scene = Scene::CaveSurface;
    let rail = scene.rail();
    let ([x, y, z], end) = (rail.start, rail.end);
    let center = |at: i32| y + (end[1] - y) * (at - z) / (end[2] - z);
    // It reaches past the tower, because loose blocks fall into a narrow cut.
    let valley = [end[2] - 18, end[2] + 136];
    stage(world, [x - 48, x + 48], valley, 72);
    let chamber = Cuboid::new([x - 12, x + 12], [y - 6, y + 8], [z - 12, z + 12]);
    let grown = |by: i32, inner: &Cuboid| Cuboid {
        min: inner.min.map(|v| v - by),
        max: inner.max.map(|v| v + by),
    };
    let slices: Vec<_> = (z..=end[2] - 4)
        .map(|at| Cuboid::new([x - 4, x + 4], [center(at) - 4, center(at) + 4], [at; 2]))
        .collect();
    // Line the walls first, because natural caves and water can reach the tunnel.
    let mut commands = grown(3, &chamber).fill("stone");
    for slice in slices.iter().filter(|slice| slice.max[1] < 72) {
        let mut lining = grown(3, slice);
        (lining.min[2], lining.max[2]) = (slice.min[2], slice.max[2]);
        commands.extend(lining.fill("stone"));
    }
    commands.extend(chamber.fill("air"));
    for slice in &slices {
        commands.extend(slice.fill("air"));
    }
    for (i, slice) in slices.iter().enumerate().skip(14).step_by(6) {
        let side = if i % 12 < 6 {
            slice.min[0] - 1
        } else {
            slice.max[0] + 1
        };
        if slice.max[1] < 72 {
            commands.push(set([side, slice.min[1] + 4, slice.min[2]], "glowstone"));
        }
    }
    for dx in [-10, -5, 5, 10] {
        for dz in [-10, -4, 4, 10] {
            commands.push(set([x + dx, chamber.min[1], z + dz], "lantern"));
            commands.push(set([x + dx, chamber.max[1] + 1, z + dz], "glowstone"));
        }
    }
    world.step(around([x - 16, x + 16], [z - 16, end[2]]), commands);
    world.sight(scene);
    // The camera itself must never touch a wall.
    let path = |slice: &Cuboid| {
        let middle = (slice.min[1] + slice.max[1]) / 2;
        Cuboid::new([x - 1, x + 1], [middle - 1, middle + 1], [slice.min[2]; 2]).is_air()
    };
    world.checks.push(Step {
        area: around([x - 1, x + 1], [z, end[2]]),
        commands: slices.iter().map(path).collect(),
    });
}

const LEAVES: &str = "oak_leaves [\"persistent_bit\"=true]";

/// A basin with trees up to just below the rail, then a clear lake.
pub fn forest(world: &mut World) {
    let scene = Scene::ForestWater;
    let rail = scene.rail();
    let x = [rail.start[0] - 64, rail.start[0] + 64];
    let z = [-72, 104];
    let floor = 70;
    stage(world, x, z, floor);
    world.sight(scene);
    // Round down, because the rail descends.
    let camera = |at: i32| {
        let ([_, y, near], [_, y1, far]) = (rail.start, rail.end);
        y + ((y1 - y) * (at - near)).div_euclid(far - near)
    };
    let mut dice = Dice(1);
    let mut trees = vec![];
    for row in (z[0] + 6..=-4).step_by(6) {
        for column in (x[0] + 4..=x[1] - 4).step_by(6) {
            let (cx, cz) = (column + dice.below(3) - 1, row + dice.below(3) - 1);
            // Two blocks below the camera, or up to two lower still.
            let top = (camera(cz.max(rail.start[2])) - 2 - dice.below(3)).min(81);
            let block = |x: i32, y: [i32; 2], z: i32, r: i32| {
                Cuboid::new([x - r, x + r], y, [z - r, z + r])
            };
            trees.extend(block(cx, [top - 3, top - 2], cz, 2).fill(LEAVES));
            trees.extend(block(cx, [top - 1, top], cz, 1).fill(LEAVES));
            trees.extend(block(cx, [floor + 1, top - 1], cz, 0).fill("oak_log"));
        }
    }
    let mut lake =
        Cuboid::new([x[0] + 6, x[1] - 6], [floor - 9, floor - 9], [2, z[1] - 6]).fill("sand");
    lake.extend(Cuboid::new([x[0] + 6, x[1] - 6], [floor - 8, floor], [2, z[1] - 6]).fill("water"));
    for _ in 0..600 {
        let at = [x[0] + 6 + dice.below(116), floor - 8, 2 + dice.below(94)];
        lake.push(set(at, "seagrass"));
    }
    world.step(around(x, z), trees);
    world.step(around(x, z), lake);
}

/// The shelves of the storage hall.
fn base_rows() -> impl Iterator<Item = i32> {
    (16..=48).step_by(4)
}

/// Chests on top of the shelves. Place them during the visit, like [`gallery_blocks`].
pub(crate) fn base_chests() -> Vec<String> {
    let row = |z: i32| {
        let chest = "chest [\"minecraft:cardinal_direction\"=\"north\"]";
        (692..=752).step_by(2).map(move |x| set([x, 72, z], chest))
    };
    base_rows().flat_map(row).collect()
}

/// A storage hall and farms below the camera.
pub fn base(world: &mut World) {
    let scene = Scene::DenseBase;
    let x = [664, 848];
    let z = [-16, 136];
    let floor = 69;
    stage(world, x, z, floor);
    world.sight(scene);
    let mut hall = Cuboid::new([690, 754], [floor, floor], [12, 52]).fill("spruce_planks");
    for row in base_rows() {
        let line = |y: i32, block: &str| Cuboid::new([692, 752], [y, y], [row, row]).fill(block);
        hall.extend(line(floor + 1, "barrel [\"facing_direction\"=3]"));
        hall.extend(line(floor + 2, "bookshelf"));
        for x in (693..=752).step_by(8) {
            hall.push(set([x, floor + 3, row], "lantern"));
            hall.push(set([x, floor + 1, row + 2], "furnace"));
            hall.push(set([x + 2, floor + 1, row + 2], "crafting_table"));
            hall.push(set([x + 4, floor + 1, row + 2], "hopper"));
        }
    }
    world.step(around([690, 754], [12, 52]), hall);
    let mut farms = vec![];
    let crops = ["wheat", "carrots", "potatoes", "beetroot"];
    for (field, crop) in crops.into_iter().cycle().take(12).enumerate() {
        let (column, row) = (field as i32 % 4, field as i32 / 4);
        let (left, near) = (760 + column * 16, 12 + row * 16);
        let bed = |x: [i32; 2], y: i32, block: &str| {
            let x = x.map(|v| left + v);
            Cuboid::new(x, [y, y], [near, near + 12]).fill(block)
        };
        farms.extend(bed([0, 12], floor, "farmland [\"moisturized_amount\"=7]"));
        farms.extend(bed([6, 6], floor, "water"));
        for half in [[0, 5], [7, 12]] {
            farms.extend(bed(half, floor + 1, &format!("{crop} [\"growth\"=7]")));
        }
        farms.extend(bed([14, 14], floor + 1, "oak_fence"));
        farms.push(set([left + 14, floor + 2, near + 6], "lantern"));
    }
    for (i, block) in ["pumpkin", "melon_block", "hay_block"]
        .into_iter()
        .enumerate()
    {
        let near = 64 + 6 * i as i32;
        farms.extend(Cuboid::new([692, 820], [floor + 1, floor + 2], [near, near + 2]).fill(block));
    }
    world.step(around([690, 824], [12, 80]), farms);
}
