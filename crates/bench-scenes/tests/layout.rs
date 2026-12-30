//! Checks every scene against its specification without a server.
use bench_scenes::*;
use bench_schema::{SUITE, Scene};
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// The camera of a scene at the profile's 70 degree vertical FOV and 16:9 output.
struct View {
    eye: [f64; 3],
    right: [f64; 3],
    up: [f64; 3],
    forward: [f64; 3],
}

impl View {
    fn new([x, y, z]: [i32; 3], pitch: i16, yaw: i16) -> Self {
        let (sp, cp) = f64::from(pitch).to_radians().sin_cos();
        let (sy, cy) = f64::from(yaw).to_radians().sin_cos();
        Self {
            eye: [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
            right: [-cy, 0., -sy],
            up: [-sy * sp, cp, cy * sp],
            forward: [-sy * cp, -sp, cy * cp],
        }
    }
    fn of(scene: Scene) -> Self {
        let rail = scene.rail();
        Self::new(census_eye(scene), rail.pitch, rail.yaw)
    }
    fn distance(&self, p: [f64; 3]) -> f64 {
        (0..3)
            .map(|i| (p[i] - self.eye[i]).powi(2))
            .sum::<f64>()
            .sqrt()
    }
    fn sees(&self, p: [f64; 3]) -> bool {
        let along = |axis: &[f64; 3]| (0..3).map(|i| (p[i] - self.eye[i]) * axis[i]).sum::<f64>();
        let depth = along(&self.forward);
        let half = 35f64.to_radians().tan();
        depth > 0.
            && (along(&self.up) / depth).abs() < half
            && (along(&self.right) / depth).abs() < half * 16. / 9.
    }
}

/// The blocks during a scene's visit. Natural terrain counts as unknown.
struct Blocks(Vec<(Cuboid, String)>);

impl Blocks {
    fn of(scene: Scene) -> Self {
        let (world, visit) = (World::of(scene), Visit::of(scene, None, 60));
        let commands = world.build.iter().flat_map(|step| &step.commands);
        Self(
            commands
                .chain(&visit.warmup)
                .filter_map(|command| parse(command))
                .collect(),
        )
    }
    fn at(&self, p: [i32; 3]) -> Option<&str> {
        let point = Cuboid { min: p, max: p };
        let last = self.0.iter().rev().find(|(part, _)| part.overlaps(&point));
        last.map(|(_, block)| block.as_str())
    }
    /// Only the last command that touches a box matters, so look at those that reach it.
    fn is_air(&self, part: &Cuboid) -> bool {
        let near = Self(
            self.0
                .iter()
                .filter(|(b, _)| b.overlaps(part))
                .cloned()
                .collect(),
        );
        points(part).all(|p| near.at(p) == Some("air"))
    }
}

fn points(part: &Cuboid) -> impl Iterator<Item = [i32; 3]> {
    let (a, b) = (part.min, part.max);
    (a[0]..=b[0])
        .flat_map(move |x| (a[1]..=b[1]).flat_map(move |y| (a[2]..=b[2]).map(move |z| [x, y, z])))
}

fn parse(command: &str) -> Option<(Cuboid, String)> {
    let words: Vec<_> = command.split(' ').collect();
    let number = |i: usize| words[i].parse::<i32>().unwrap();
    let corner = |i: usize| [number(i), number(i + 1), number(i + 2)];
    let (part, block) = match words[0] {
        "fill" => ((corner(1), corner(4)), 7),
        "setblock" => ((corner(1), corner(1)), 4),
        _ => return None,
    };
    let part = Cuboid {
        min: part.0,
        max: part.1,
    };
    Some((part, words[block].to_owned()))
}

/// The scenes that build a stage of their own.
fn staged() -> impl Iterator<Item = Scene> {
    let natural = |scene: &Scene| {
        let name = scene.name();
        name.starts_with("vista") || name.starts_with("fly") || name.ends_with("join")
    };
    Scene::ALL
        .iter()
        .copied()
        .filter(move |scene| !natural(scene))
}

#[test]
fn commands_fit_the_servers_limits() {
    for &scene in Scene::ALL {
        let world = World::of(scene);
        for step in world.build.iter().chain(&world.checks) {
            assert!(
                step.area.tiles(10).len() <= 10,
                "{}: {:?}",
                scene.name(),
                step.area
            );
            for command in &step.commands {
                if let Some(numbers) = command.strip_prefix("testforblocks ") {
                    let n: Vec<i32> = numbers.split(' ').flat_map(str::parse).collect();
                    // The empty reference lies between the terrain and the top of the world.
                    assert!(
                        n[7] > n[4] && n[7] > 255 && n[7] + n[4] - n[1] < 320,
                        "{command}"
                    );
                }
                let Some((part, _)) = parse(command) else {
                    continue;
                };
                let size: i32 = (0..3).map(|i| part.max[i] - part.min[i] + 1).product();
                assert!(size <= 32_768, "{command}");
                assert!(part.min[1] >= -64 && part.max[1] < 320, "{command}");
                let area = part.area();
                assert_eq!(
                    area.union(&step.area),
                    step.area,
                    "{command} leaves its area"
                );
            }
        }
    }
}

#[test]
fn scenes_that_share_a_world_share_its_recipe() {
    let mut worlds = BTreeMap::new();
    for &scene in Scene::ALL {
        let world = World::of(scene);
        assert_eq!(world.id, world_id(scene));
        assert_eq!(
            world,
            World::of(scene),
            "{} is not repeatable",
            scene.name()
        );
        let first = worlds.entry(world.id).or_insert_with(|| world.clone());
        assert_eq!(*first, world, "{}", scene.name());
    }
    assert_eq!(worlds.len(), 18);
}

#[test]
fn vista_towers_match_the_published_world() {
    let places = Tower::vista().map(|t| (t.chunks, t.x, t.z, t.unit));
    let published = [
        (8, 8, 136, 1),
        (32, -159, 492, 2),
        (64, 294, 991, 4),
        (95, 794, 1309, 6),
    ];
    assert_eq!(places, published);
    assert_eq!(
        (SEED, World::of(Scene::Vista12).terrain.chunks()),
        (12345, 625)
    );
    assert_eq!(World::of(Scene::Vista32).terrain.chunks(), 65 * 65);
    assert_eq!(World::of(Scene::Vista96Full).terrain.chunks(), 193 * 193);
    // The published build commands of the nearest tower.
    let near = Tower::vista()[0].build();
    for command in [
        "fill 6 35 136 8 66 136 white_concrete",
        "fill 6 150 136 13 150 136 black_concrete",
        "fill 5 159 136 9 159 136 orange_concrete",
        "fill 13 151 136 13 151 136 black_concrete",
    ] {
        assert!(
            near.iter().any(|c| c == command),
            "{command} is not in {near:?}"
        );
    }
}

/// Without it every visit is `Unmatched`, whatever the client draws.
#[test]
fn every_stage_shows_the_nearest_tower() {
    for scene in staged() {
        let (view, tower) = (View::of(scene), Tower::for_stage(scene));
        let [x, _, z] = [tower.x, 0, tower.z].map(f64::from);
        let ground = ((x - view.eye[0]).powi(2) + (z - view.eye[2]).powi(2)).sqrt();
        assert!((ground - 128.).abs() < 2., "{}: {ground}", scene.name());
        for corner in [[-3., -1.], [6., -1.], [-3., 9.], [6., 9.]] {
            let point = [x + corner[0], f64::from(tower.deck) + corner[1], z];
            assert!(view.sees(point), "{}: {point:?}", scene.name());
        }
        let blocks = Blocks::of(scene);
        for part in tower.sight(census_eye(scene), 2) {
            assert!(blocks.is_air(&part), "{}: {part:?}", scene.name());
        }
    }
}

#[test]
fn sight_boxes_enclose_the_lines_to_the_tower() {
    for tower in Tower::vista() {
        let eye = Scene::Vista12.rail().start;
        let parts = tower.sight(eye, 16);
        let from = [
            f64::from(eye[0]) + 0.5,
            f64::from(eye[1]),
            f64::from(eye[2]) + 0.5,
        ];
        for step in 0..=1000 {
            let t = f64::from(step) / 1001.;
            for aside in [-3 * tower.unit, 6 * tower.unit] {
                for up in [-tower.unit, 9 * tower.unit] {
                    let to = [tower.x + aside, tower.deck + up, tower.z].map(f64::from);
                    let p: [f64; 3] = std::array::from_fn(|i| from[i] + (to[i] - from[i]) * t);
                    let inside = parts.iter().any(|part| {
                        (0..3).all(|i| {
                            f64::from(part.min[i]) <= p[i] && p[i] <= f64::from(part.max[i] + 1)
                        })
                    });
                    assert!(inside, "{p:?} toward {}", tower.chunks);
                }
            }
        }
    }
}

#[test]
fn every_actor_stands_in_view_and_shows_its_head_and_chest() {
    const TALL: f64 = 1.9;
    for (scene, columns) in [(Scene::Mobs500, 25), (Scene::Armor200, 20)] {
        let (view, places) = (View::of(scene), layout::standing(scene));
        assert_eq!(places.len(), usize::from(scene.rail().actors));
        let blocks = Blocks::of(scene);
        // The steepest line over all rows in front, as if each were a solid wall.
        let mut hidden_below = f64::MIN;
        for row in places.chunks(columns) {
            for &[x, y, z] in row {
                for p in [[x, y, z], [x, y + TALL, z]] {
                    assert!(view.sees(p), "{}: {p:?}", scene.name());
                    assert!(view.distance(p) <= 48., "{}: {p:?}", scene.name());
                }
                let feet = [x, y, z].map(|v| v.floor() as i32);
                assert_eq!(
                    blocks.at([feet[0], feet[1] - 1, feet[2]]),
                    Some("smooth_stone")
                );
                assert!(blocks.is_air(&Cuboid {
                    min: feet,
                    max: [feet[0], feet[1] + 1, feet[2]],
                }));
            }
            let [_, y, z] = row[0];
            let slope = |height: f64| (height - view.eye[1]) / (z - view.eye[2]);
            assert!(
                slope(y + TALL - 0.7) > hidden_below,
                "{}: {y}",
                scene.name()
            );
            hidden_below = hidden_below.max(slope(y + TALL));
        }
        for (i, a) in places.iter().enumerate() {
            for b in &places[..i] {
                let apart = (a[0] - b[0]).abs() > 0.7 || (a[2] - b[2]).abs() > 0.7;
                assert!(apart, "{a:?} touches {b:?}");
            }
        }
    }
}

#[test]
fn crowds_match_their_specification() {
    let summons = |scene| {
        let world = World::of(scene);
        let commands = world.build.into_iter().flat_map(|step| step.commands);
        commands
            .filter(|c| c.starts_with("summon bench:humanoid"))
            .collect::<Vec<_>>()
    };
    let armor = summons(Scene::Armor200);
    let words = |i: usize| {
        armor
            .iter()
            .filter_map(|c| c.split(' ').nth(i))
            .collect::<HashSet<_>>()
    };
    assert_eq!(
        (armor.len(), words(7).len(), words(8).len()),
        (200, 200, 200)
    );
    assert_eq!(summons(Scene::Mobs500).len(), 500);
    for (scene, count) in [(Scene::Mobs500, 500), (Scene::Armor200, 200)] {
        assert_eq!(World::of(scene).counts[0].expected, count);
    }
}

#[test]
fn items_lie_apart_in_view() {
    let (view, places) = (View::of(Scene::Items1024), layout::lying());
    assert_eq!(places.len(), 1024);
    for &p in &places {
        assert!(view.sees(p) && view.distance(p) <= 48., "{p:?}");
    }
    for row in places.windows(2).filter(|w| w[0][2] == w[1][2]) {
        assert_eq!(row[1][0] - row[0][0], 1.);
    }
}

/// A saved item keeps aging, so the visit has to drop them all.
#[test]
fn items_are_dropped_and_placed_early_in_the_warmup() {
    let world = World::of(Scene::Items1024);
    let saved = world.build.iter().flat_map(|step| &step.commands);
    assert_eq!(saved.filter(|c| c.starts_with("loot")).count(), 0);
    assert!(world.counts.is_empty());

    let visit = Visit::of(Scene::Items1024, None, 60);
    assert_eq!(visit.warmup, ["function bench/items_0"]);
    let (mut tick, mut dropped, mut placed, mut settled) = (0, vec![], vec![], None);
    let mut next = Some("bench/items_0".to_owned());
    while let Some(name) = next.take() {
        let (_, text) = visit.functions.iter().find(|(n, _)| *n == name).unwrap();
        for line in text.lines() {
            let words: Vec<_> = line.split(' ').collect();
            let place = |i: usize| words[i..i + 3].join(" ");
            match words[0] {
                "loot" => dropped.push((tick, place(2))),
                "tp" => placed.push((tick, place(2))),
                _ if line == "tag @e[type=item] add settled" => {
                    assert!(settled.is_none(), "marked twice");
                    settled = Some(placed.len());
                }
                "schedule" => {
                    tick += words[4].parse::<u32>().unwrap();
                    next = Some(words[3].to_owned());
                }
                _ => assert_eq!(words[0], "tag"),
            }
        }
    }
    let wanted: Vec<_> = layout::lying()
        .iter()
        .map(|[x, y, z]| format!("{x:.2} {y} {z:.2}"))
        .collect();
    let places = |all: &[(u32, String)]| all.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>();
    assert_eq!(places(&dropped), wanted);
    assert_eq!(places(&placed), wanted);
    assert!(
        dropped.iter().zip(&placed).all(|(a, b)| b.0 >= a.0 + 40),
        "an item was still moving"
    );
    assert!(tick < 5 * 20, "{tick} ticks");
    // Until the mark at the very end, the count finds nothing.
    assert_eq!(settled, Some(1024));
    assert_eq!(visit.added, Some(("@e[type=item,tag=settled]", 1024)));
    assert_eq!(visit.expires, Some(300));
}

#[test]
fn particles_fill_the_view_with_the_exact_number() {
    for scene in [Scene::Particles4000, Scene::Particles8000] {
        let (view, count) = (View::of(scene), scene.rail().particles);
        let emitters = layout::emitters(count);
        assert_eq!(emitters.len() * 100, usize::from(count));
        for [x, y, z] in emitters {
            for corner in 0..8 {
                let side = |bit: u8| if corner >> bit & 1 == 1 { 1.5 } else { -1.5 };
                let p = [x + side(0), y + side(1), z + side(2)];
                assert!(view.sees(p), "{}: {p:?}", scene.name());
            }
        }
        let visit = Visit::of(scene, None, 60);
        let spawned = visit.functions[0].1.lines().count();
        assert_eq!(spawned * 100, usize::from(count));
    }
}

#[test]
fn glass_covers_the_view_below_the_tower_in_16_layers() {
    let (view, layers) = (View::of(Scene::Overdraw), layout::glass());
    assert_eq!(layers.len(), 16);
    let depths: BTreeSet<_> = layers.iter().map(|layer| layer.min[2]).collect();
    assert_eq!(depths.len(), 16);
    for layer in &layers {
        // The view's left and right edges at the height of the camera.
        let depth = f64::from(layer.min[2]) - view.eye[2];
        for side in [-1., 1.] {
            let edge = view.eye[0] + side * depth * 1.27;
            let inside = f64::from(layer.min[0]) <= edge && edge <= f64::from(layer.max[0] + 1);
            assert!(inside, "{layer:?}");
        }
    }
}

/// TNT in water breaks no blocks, and water changes what every other scene draws.
#[test]
fn stages_keep_the_sea_out() {
    for scene in staged() {
        let world = World::of(scene);
        // The first check of a stage is its dry edge.
        let edge: Vec<Vec<i32>> = world.checks[0]
            .commands
            .iter()
            .map(|c| c.split(' ').skip(1).flat_map(str::parse).collect())
            .collect();
        let (floor, blocks) = (edge[0][1] - 1, Blocks::of(scene));
        let least = |i: usize| edge.iter().map(|side| side[i]).min().unwrap();
        let most = |i: usize| edge.iter().map(|side| side[i]).max().unwrap();
        let ([x, z], [x1, z1]) = ([least(0), least(2)], [most(3), most(5)]);
        for y in floor..=floor.max(63) {
            for at in x - 1..=x1 + 1 {
                for z in [z - 1, z1 + 1] {
                    assert_ne!(
                        blocks.at([at, y, z]),
                        None,
                        "{} leaks at {at} {y} {z}",
                        scene.name()
                    );
                }
            }
            for at in z - 1..=z1 + 1 {
                for x in [x - 1, x1 + 1] {
                    assert_ne!(
                        blocks.at([x, y, at]),
                        None,
                        "{} leaks at {x} {y} {at}",
                        scene.name()
                    );
                }
            }
        }
        for side in &edge {
            let part = Cuboid {
                min: [side[0], side[1], side[2]],
                max: [side[3], side[4], side[5]],
            };
            assert!(blocks.is_air(&part), "{}: {side:?}", scene.name());
        }
    }
}

/// A camera in or right at a block shows little else.
#[test]
fn cameras_keep_clear_of_blocks() {
    const CLEAR: f64 = 0.6;
    for scene in staged() {
        let (rail, blocks) = (scene.rail(), Blocks::of(scene));
        for step in 0..=600 {
            let t = f64::from(step) / 600.;
            let at = |i: usize, half: f64| {
                let (a, b) = (f64::from(rail.start[i]), f64::from(rail.end[i]));
                a + (b - a) * t + half
            };
            let eye = [at(0, 0.5), at(1, 0.), at(2, 0.5)];
            let space = Cuboid {
                min: eye.map(|v| (v - CLEAR).floor() as i32),
                max: eye.map(|v| (v + CLEAR).floor() as i32),
            };
            assert!(blocks.is_air(&space), "{} at {eye:?}", scene.name());
        }
    }
}

#[test]
fn flights_keep_the_player_in_the_cameras_chunk() {
    for scene in [Scene::Fly32, Scene::Fly64, Scene::Fly96] {
        for speed in SUITE.flight_speeds {
            let visit = Visit::of(scene, Some(speed), SUITE.window_seconds);
            assert_eq!(visit.functions.len(), usize::from(speed) * 60 / 16);
            let end = i32::from(speed) * 60;
            assert_eq!(
                visit.start[0],
                format!("camera @a set minecraft:free ease 60 linear pos 4096 115 {end} rot 20 0")
            );
            // Follow the chain of functions from the start of the window.
            let functions: BTreeMap<_, _> = visit.functions.iter().cloned().collect();
            let queued = |line: &str| {
                let mut words = line.strip_prefix("schedule delay add ")?.split(' ');
                Some((words.next()?.to_owned(), words.next()?.parse::<u32>().ok()?))
            };
            let (mut tick, mut next, mut ran) = (0, queued(&visit.start[1]), 0);
            while let Some((name, wait)) = next {
                assert!(wait > 0, "{name} never runs in the same tick");
                tick += wait;
                ran += 1;
                let text = &functions[&name];
                let z: f64 = text
                    .split(' ')
                    .nth(4)
                    .unwrap()
                    .trim()
                    .lines()
                    .next()
                    .unwrap()
                    .parse()
                    .unwrap();
                let camera = 0.5 + f64::from(speed) * f64::from(tick) / 20.;
                let behind = camera.div_euclid(16.) - z.div_euclid(16.);
                assert_eq!(behind, 0., "{speed} blocks/s at tick {tick}");
                next = text.lines().find_map(queued);
            }
            assert_eq!(ran, functions.len());
            assert!(tick <= 1200);
        }
        let world = World::of(scene);
        let farthest = layout::farthest(scene)[2] / 16 + i32::from(scene.rail().render_distance);
        assert!(world.terrain.max[1] > farthest);
    }
}

#[test]
fn short_flights_end_inside_the_stored_strip() {
    let visit = Visit::of(Scene::Fly96, Some(256), 15);
    assert_eq!(visit.functions.len(), 240);
    assert!(visit.start[0].contains("ease 15 linear pos 4096 115 3840"));
}

/// The published rail commands stay in one place.
#[test]
fn visits_use_the_specified_poses_and_scripts() {
    for &scene in Scene::ALL {
        let rail = scene.rail();
        let visit = Visit::of(scene, rail.flight.then_some(32), 60);
        assert_eq!(visit.pose.is_empty(), rail.join, "{}", scene.name());
        if !rail.join {
            assert_eq!(
                visit.pose[0],
                camera_set("@a", rail.start, rail.pitch, rail.yaw)
            );
        }
        assert_eq!(
            visit.needs_pack,
            !World::of(scene)
                .pack
                .iter()
                .all(|(path, _)| !path.starts_with(RESOURCE_PACK))
        );
        // Every function that something runs or queues has to exist.
        let known: HashSet<_> = visit
            .functions
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        let scripts = visit.functions.iter().flat_map(|(_, text)| text.lines());
        let lines = scripts.chain(visit.warmup.iter().chain(&visit.start).map(String::as_str));
        for line in lines {
            let name = line
                .strip_prefix("function ")
                .or_else(|| line.strip_prefix("schedule delay add ")?.split(' ').next());
            assert!(
                name.is_none_or(|name| known.contains(name)),
                "{}: {line}",
                scene.name()
            );
        }
    }
}

/// The pinned server saves no block entity data, so a saved chest or banner would be invisible.
#[test]
fn chests_signs_and_banners_are_placed_during_the_visit() {
    for &scene in Scene::ALL {
        let commands = World::of(scene)
            .build
            .into_iter()
            .flat_map(|step| step.commands);
        let saved =
            commands.filter(|c| [" chest", "_sign", "_banner"].iter().any(|b| c.contains(b)));
        assert_eq!(saved.count(), 0, "{}", scene.name());
    }
    let placed = |scene, block: &str| {
        let visit = Visit::of(scene, None, 60);
        visit
            .warmup
            .iter()
            .filter(|c| c.contains(block))
            .cloned()
            .collect::<HashSet<_>>()
            .len()
    };
    for block in [" chest ", " standing_sign ", " standing_banner "] {
        assert_eq!(placed(Scene::BlockEntities, block), 4 * 59, "{block}");
    }
    assert_eq!(placed(Scene::DenseBase, " chest "), 9 * 31);
    // Everything stands on something.
    for scene in [Scene::BlockEntities, Scene::DenseBase] {
        let blocks = Blocks::of(scene);
        for (part, _) in Visit::of(scene, None, 60)
            .warmup
            .iter()
            .filter_map(|c| parse(c))
        {
            let [x, y, z] = part.min;
            assert!(
                !matches!(blocks.at([x, y - 1, z]), None | Some("air")),
                "{part:?}"
            );
        }
    }
}

#[test]
fn tnt_primes_the_whole_array_at_the_start_of_the_window() {
    let visit = Visit::of(Scene::Tnt1024, None, 60);
    assert_eq!(visit.start, ["function bench/fuse"]);
    assert!(visit.warmup.is_empty());
    let text = &visit.functions[0].1;
    let summons = text.lines().filter_map(|c| c.strip_prefix("summon tnt "));
    let mut primed: Vec<_> = summons
        .map(|at| at.split(' ').map(|v| v.parse::<f64>().unwrap()).collect())
        .collect::<Vec<Vec<_>>>();
    // The middle of each block that the function removes, on both sides of z = 0.
    let cleared = text.lines().filter_map(parse);
    let mut blocks: Vec<_> = cleared
        .flat_map(|(part, _)| points(&part).collect::<Vec<_>>())
        .map(|[x, y, z]| vec![f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5])
        .collect();
    let order = |a: &Vec<f64>, b: &Vec<f64>| a.partial_cmp(b).unwrap();
    primed.sort_by(order);
    blocks.sort_by(order);
    assert_eq!(primed.len(), 16 * 8 * 8);
    assert!(primed[0][2] < 0.);
    assert_eq!(primed, blocks);
    let view = View::of(Scene::Tnt1024);
    for p in primed {
        assert!(view.distance([p[0], p[1], p[2]]) <= 48.);
    }
}

#[test]
fn lamps_switch_five_times_a_second() {
    let visit = Visit::of(Scene::LightRedstone, None, 60);
    assert_eq!(visit.functions.len(), 2);
    for (name, text) in &visit.functions {
        let (part, _) = parse(text.lines().next().unwrap()).unwrap();
        assert_eq!(points(&part).count(), 256);
        assert!(text.contains(" 4 replace") && !text.contains(&format!("add {name} ")));
    }
}

/// Clients cache a pack by its identity, so two different packs must never share one.
#[test]
fn packs_are_valid_and_one_identity_means_one_content() {
    let mut packs: BTreeMap<String, Vec<PackFile>> = BTreeMap::new();
    for &scene in Scene::ALL {
        let files = World::of(scene).pack;
        for (path, data) in &files {
            if path.ends_with(".json") {
                serde_json::from_slice::<serde_json::Value>(data).unwrap();
            } else {
                assert!(data.starts_with(b"\x89PNG\r\n\x1a\n"), "{path}");
            }
        }
        for folder in [BEHAVIOR_PACK, RESOURCE_PACK] {
            let own = files.iter().filter(|(path, _)| path.starts_with(folder));
            let own: Vec<_> = own.cloned().collect();
            let Some((_, manifest)) = own.iter().find(|(path, _)| path.ends_with("manifest.json"))
            else {
                assert!(own.is_empty());
                continue;
            };
            let manifest: serde_json::Value = serde_json::from_slice(manifest).unwrap();
            for id in [&manifest["header"]["uuid"], &manifest["modules"][0]["uuid"]] {
                let id = id.as_str().unwrap().to_owned();
                assert_eq!(id.len(), 36, "{id}");
                let first = packs.entry(id).or_insert_with(|| own.clone());
                assert!(*first == own, "{} reuses an identity", scene.name());
            }
        }
        let skins: Vec<_> = files
            .iter()
            .filter(|(path, _)| path.contains("/skin_"))
            .collect();
        let distinct: HashSet<_> = skins.iter().map(|(_, data)| data).collect();
        assert_eq!(skins.len(), distinct.len());
        assert_eq!(
            skins.len(),
            if scene.rail().actors % 100 == 0 && scene.rail().actors > 0 {
                200
            } else {
                0
            }
        );
    }
    // Two IDs each for the humanoid's two packs, the bosses' two, the particles and the items.
    assert_eq!(packs.len(), 12);
}
