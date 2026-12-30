//! Scenes that fill the view with actors, items or particles.
use crate::{Step, World, geometry::Cuboid, pack};
use bench_schema::Scene;

/// The top of natural terrain in this seed stays below this.
pub(crate) const SKY: i32 = 255;

/// The sea reaches up to this layer.
const SEA: i32 = 62;

/// A cleared rectangle with ground whose top layer is `floor`. A wall keeps the sea out.
pub(crate) fn stage(world: &mut World, x: [i32; 2], z: [i32; 2], floor: i32) {
    let (low, high) = (floor - 20, floor.max(SEA + 1));
    // The four sides of a rectangle that is `by` blocks larger.
    let sides = |by: i32, y: [i32; 2]| {
        let ([x, x1], [z, z1]) = ([x[0] - by, x[1] + by], [z[0] - by, z[1] + by]);
        [
            Cuboid::new([x, x1], y, [z, z]),
            Cuboid::new([x, x1], y, [z1, z1]),
            Cuboid::new([x, x], y, [z, z1]),
            Cuboid::new([x1, x1], y, [z, z1]),
        ]
    };
    let mut commands: Vec<_> = sides(1, [low, high])
        .iter()
        .flat_map(|side| side.fill("stone"))
        .collect();
    commands.extend(Cuboid::new(x, [floor + 1, SKY], z).fill("air"));
    for (from, to, block) in [(20, 4, "stone"), (3, 1, "dirt"), (0, 0, "grass_block")] {
        commands.extend(Cuboid::new(x, [floor - from, floor - to], z).fill(block));
    }
    let area = crate::Area::blocks([x[0] - 1, z[0] - 1], [x[1] + 1, z[1] + 1]);
    world.step(area, commands);
    // Water that leaks in crosses the edge first.
    world.checks.push(Step {
        area,
        commands: sides(0, [floor + 1; 2])
            .iter()
            .map(Cuboid::is_air)
            .collect(),
    });
}

/// Where each actor stands, from the front row to the back. Each row is higher than the last, so
/// that every head and chest stays visible.
pub fn standing(scene: Scene) -> Vec<[f64; 3]> {
    let [x, _, z] = scene.rail().start.map(f64::from);
    let (columns, rows, across, back) = match scene {
        Scene::Mobs500 => (25, 20, 1.2, 1.5),
        Scene::Armor200 => (20, 10, 1.6, 3.),
        _ => return vec![],
    };
    let mut places = vec![];
    for row in 0..rows {
        // Stagger alternate rows by half a column.
        let shift = if row % 2 == 0 { -0.25 } else { 0.25 };
        for column in 0..columns {
            let aside = f64::from(column) - f64::from(columns - 1) / 2. + shift;
            places.push([
                x + 0.5 + aside * across,
                f64::from(terrace(scene, row)),
                z + 14.5 + f64::from(row) * back,
            ]);
        }
    }
    places
}

/// The height of a row's feet.
fn terrace(scene: Scene, row: i32) -> i32 {
    match scene {
        Scene::Mobs500 => 60 + row,
        Scene::Armor200 => 62 + row * 3 / 2,
        _ => 62 + row / 2,
    }
}

/// Where each dropped item lies.
pub fn lying() -> Vec<[f64; 3]> {
    let [x, _, z] = Scene::Items1024.rail().start.map(f64::from);
    let place = |i: i32| {
        let (row, column) = (i / 32, i % 32);
        [
            x + f64::from(column) - 15.5 + f64::from(row % 2) * 0.5,
            f64::from(terrace(Scene::Items1024, row)),
            z + 14.5 + f64::from(row),
        ]
    };
    (0..1024).map(place).collect()
}

/// Stone under every row, one row at a time.
fn terraces(world: &mut World, scene: Scene, places: &[[f64; 3]], columns: usize) {
    let [x, _, z] = scene.rail().start;
    let across = [x - 20, x + 20];
    stage(world, [x - 40, x + 40], [z - 16, z + 64], 57);
    let mut commands = vec![];
    for row in places.chunks(columns) {
        let [_, feet, middle] = row[0];
        let blocks = [middle - 0.4, middle + 0.4].map(|v| v.floor() as i32);
        commands.extend(Cuboid::new(across, [50, feet as i32 - 1], blocks).fill("smooth_stone"));
    }
    world.step(
        crate::Area::blocks([x - 40, z - 16], [x + 40, z + 64]),
        commands,
    );
}

const ARMOR: [&str; 5] = ["iron", "golden", "diamond", "netherite", "chainmail"];

pub fn actors(scene: Scene, world: &mut World) {
    let rail = scene.rail();
    let places = standing(scene);
    terraces(world, scene, &places, places.len() / rows(scene));
    world.sight(scene);
    let mut commands = vec![];
    for (kind, material) in ARMOR.iter().enumerate() {
        let of_kind = places.iter().enumerate().skip(kind).step_by(ARMOR.len());
        for (i, [x, y, z]) in of_kind {
            let skin = i % pack::SKINS;
            let name = match rail.nametags {
                0 => String::new(),
                _ => format!(" \"{:03}\"", i + 1),
            };
            commands.push(format!(
                "summon {} {x:.2} {y} {z:.2} 180 0 bench:skin_{skin}{name}",
                pack::HUMANOID
            ));
        }
        commands.push(format!(
            "tag @e[type={},tag=!dressed] add {material}",
            pack::HUMANOID
        ));
        for (slot, part) in [
            ("head", "helmet"),
            ("chest", "chestplate"),
            ("legs", "leggings"),
            ("feet", "boots"),
        ] {
            commands.push(format!(
                "replaceitem entity @e[tag={material}] slot.armor.{slot} 0 {material}_{part}"
            ));
        }
        commands.push(format!(
            "replaceitem entity @e[tag={material}] slot.weapon.mainhand 0 iron_sword"
        ));
        commands.push(format!("tag @e[tag={material}] add dressed"));
    }
    let [x, _, z] = rail.start;
    world.step(
        crate::Area::blocks([x - 40, z - 16], [x + 40, z + 64]),
        commands,
    );
    world.count(pack::HUMANOID_SELECTOR, rail.actors);
    world.pack.extend(pack::humanoid());
}

fn rows(scene: Scene) -> usize {
    if scene == Scene::Mobs500 { 20 } else { 10 }
}

/// Items that never stack, so neither the server nor a client can merge them.
pub(crate) const UNSTACKABLE: [&str; 16] = [
    "iron_sword",
    "golden_pickaxe",
    "diamond_axe",
    "netherite_shovel",
    "stone_hoe",
    "iron_helmet",
    "golden_chestplate",
    "diamond_leggings",
    "netherite_boots",
    "bow",
    "crossbow",
    "fishing_rod",
    "shears",
    "flint_and_steel",
    "trident",
    "elytra",
];

pub fn items(world: &mut World) {
    let scene = Scene::Items1024;
    terraces(world, scene, &lying(), 32);
    world.sight(scene);
    world.pack.extend(pack::loot());
}

/// The items, once all of them lie in their places.
pub(crate) const SETTLED_ITEMS: &str = "@e[type=item,tag=settled]";

/// Items vanish this many seconds after they were dropped.
pub(crate) const ITEM_LIFE: u16 = 300;

/// Functions that drop the items and then put each in its place. The first one starts the others.
/// Each handles a few items, so that no tick takes long.
pub(crate) fn drop_items() -> Vec<(String, String)> {
    const BATCH: usize = 64;
    /// A drop hops in a random direction and lies still after this many ticks.
    const LAND: u32 = 40;
    let places: Vec<_> = lying().into_iter().enumerate().collect();
    let drop = |&(i, [x, y, z]): &(usize, [f64; 3])| {
        let table = i % UNSTACKABLE.len();
        format!(
            "loot spawn {x:.2} {y} {z:.2} loot \"bench/item_{table}\"\n\
             tag @e[type=item,tag=!placed] add item_{i}\ntag @e[tag=item_{i}] add placed\n"
        )
    };
    let place =
        |&(i, [x, y, z]): &(usize, [f64; 3])| format!("tp @e[tag=item_{i}] {x:.2} {y} {z:.2}\n");
    let batches = || places.chunks(BATCH);
    let mut texts: Vec<String> = batches().map(|b| b.iter().map(drop).collect()).collect();
    let dropped = texts.len();
    texts.extend(batches().map(|b| b.iter().map(place).collect::<String>()));
    let last = texts.len() - 1;
    // A slow server takes longer, so mark the end instead of assuming a time.
    texts[last] += "tag @e[type=item] add settled\n";
    let name = |i: usize| format!("bench/items_{i}");
    let queue = |(i, text): (usize, String)| {
        let ticks = if i + 1 == dropped { LAND } else { 1 };
        let next = format!("schedule delay add {} {ticks} replace\n", name(i + 1));
        (name(i), if i < last { text + &next } else { text })
    };
    texts.into_iter().enumerate().map(queue).collect()
}

/// Emitters for `count` particles. Each holds [`pack::PARTICLES_PER_EMITTER`].
pub fn emitters(count: u16) -> Vec<[f64; 3]> {
    let [x, _, z] = Scene::Particles4000.rail().start.map(f64::from);
    let place = |i: u16| {
        let (column, row, layer) = (i % 8, i / 8 % 5, i / 40);
        [
            x + 0.5 + (f64::from(column) - 3.5) * 3.5,
            60. + f64::from(row) * 4.,
            z + 24.5 + f64::from(layer) * 10.,
        ]
    };
    (0..count / pack::PARTICLES_PER_EMITTER)
        .map(place)
        .collect()
}

pub fn particles(world: &mut World) {
    let scene = Scene::Particles4000;
    let [x, _, z] = scene.rail().start;
    stage(world, [x - 40, x + 40], [z - 16, z + 64], 56);
    world.sight(scene);
    world.pack.extend(pack::particle());
}
