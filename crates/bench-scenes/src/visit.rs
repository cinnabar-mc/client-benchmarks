//! What the server does during one visit.
use crate::{flight, pack, world_id};
use bench_schema::{SUITE, Scene};

/// A player's place. `y` is the eye height, as in the server's spawn rules.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub at: [f64; 3],
    pub pitch: i16,
    pub yaw: i16,
}

/// The scripted part of one visit.
#[derive(Clone, Debug, PartialEq)]
pub struct Visit {
    /// The saved world to restore.
    pub world: &'static str,
    /// Where the player spawns and, except in a flight, stays.
    pub anchor: Pose,
    pub gamemode: &'static str,
    /// Repeated until the warmup, because a client may ignore it while loading.
    pub pose: Vec<String>,
    /// Once, when the warmup starts.
    pub warmup: Vec<String>,
    /// Once, when the timed window starts.
    pub start: Vec<String>,
    /// `.mcfunction` files by name.
    pub functions: Vec<(String, String)>,
    /// What the warmup adds, as a selector that matches only when it is done, and the exact number.
    pub added: Option<(&'static str, u16)>,
    /// The scene decays this many seconds after the warmup started.
    pub expires: Option<u16>,
    /// Whether clients have to accept the world's packs.
    pub needs_pack: bool,
}

const EYE_HEIGHT: f64 = 1.62;

pub fn camera_set(who: &str, [x, y, z]: [i32; 3], pitch: i16, yaw: i16) -> String {
    format!("camera {who} set minecraft:free pos {x} {y} {z} rot {pitch} {yaw}")
}

pub fn camera_ease(who: &str, seconds: u16, [x, y, z]: [i32; 3], pitch: i16, yaw: i16) -> String {
    format!(
        "camera {who} set minecraft:free ease {seconds} linear pos {x} {y} {z} rot {pitch} {yaw}"
    )
}

/// A function that queues itself again every `ticks` ticks.
fn repeating(name: &str, ticks: u32, body: &str) -> (String, String) {
    let text = format!("{body}\nschedule delay add {name} {ticks} replace\n");
    (name.to_owned(), text)
}

impl Visit {
    /// `seconds` is the length of the camera move, and `speed` belongs to flights only.
    pub fn of(scene: Scene, speed: Option<u16>, seconds: u16) -> Self {
        let rail = scene.rail();
        let middle: [f64; 3] = std::array::from_fn(|i| f64::from(rail.start[i] + rail.end[i]) / 2.);
        let mut visit = Self {
            world: world_id(scene),
            anchor: Pose {
                at: [middle[0] + 0.5, middle[1], middle[2] + 0.5],
                pitch: rail.pitch,
                yaw: rail.yaw,
            },
            gamemode: "spectator",
            pose: vec![],
            warmup: vec![],
            start: vec![],
            functions: vec![],
            added: None,
            expires: None,
            needs_pack: false,
        };
        if rail.join {
            // Hold the ordinary view at the spawn point.
            return visit;
        }
        visit.pose = vec![camera_set("@a", rail.start, rail.pitch, rail.yaw)];
        if rail.start != rail.end {
            visit.start = vec![camera_ease("@a", seconds, rail.end, rail.pitch, rail.yaw)];
        }
        match scene {
            Scene::Fly32 | Scene::Fly64 | Scene::Fly96 => {
                visit.fly(scene, speed.unwrap_or(SUITE.flight_speeds[0]), seconds);
            }
            Scene::Mobs500 | Scene::Armor200 => visit.needs_pack = true,
            Scene::Items1024 => {
                // Saved items would keep aging while the operator takes the census.
                visit.functions = crate::crowd::drop_items();
                visit.warmup = vec![format!("function {}", visit.functions[0].0)];
                visit.added = Some((crate::crowd::SETTLED_ITEMS, rail.items));
                visit.expires = Some(crate::crowd::ITEM_LIFE);
            }
            Scene::Particles4000 | Scene::Particles8000 => {
                visit.needs_pack = true;
                let spawn = |[x, y, z]: [f64; 3]| {
                    format!("particle {} {x:.2} {y:.2} {z:.2}\n", pack::PARTICLE)
                };
                let emitters = crate::crowd::emitters(rail.particles);
                visit.run_at_warmup("bench/hold", emitters.into_iter().map(spawn).collect());
            }
            Scene::Tnt1024 => {
                let name = "bench/fuse";
                visit.functions.push((name.into(), crate::builds::fuse()));
                visit.start = vec![format!("function {name}")];
            }
            Scene::LightRedstone => {
                // Five switches a second. The other function runs four ticks later.
                let [on, off] = ["bench/lamps_on", "bench/lamps_off"];
                for (name, next, block) in
                    [(on, off, "lit_redstone_lamp"), (off, on, "redstone_lamp")]
                {
                    let fill = crate::builds::lamp_bank().fill(block).join("\n");
                    let text = format!("{fill}\nschedule delay add {next} 4 replace\n");
                    visit.functions.push((name.into(), text));
                }
                visit.warmup = vec![format!("function {on}")];
            }
            Scene::HudUi => visit.interface(),
            Scene::BlockEntities => visit.warmup = crate::builds::gallery_blocks(),
            Scene::DenseBase => visit.warmup = crate::builds::base_chests(),
            _ => {}
        }
        visit
    }

    fn run_at_warmup(&mut self, name: &str, text: String) {
        self.functions.push((name.into(), text));
        self.warmup.push(format!("function {name}"));
    }

    /// Ease the camera and keep the player in the same chunk. A teleport tells its victim in chat,
    /// so move the player only when the camera enters another chunk.
    fn fly(&mut self, scene: Scene, speed: u16, seconds: u16) {
        let rail = scene.rail();
        let [x, y, z] = rail.start;
        let end = [x, y, z + i32::from(speed) * i32::from(seconds)];
        self.start = vec![camera_ease("@a", seconds, end, rail.pitch, rail.yaw)];
        let crossings: Vec<_> = flight::crossings(z, speed)
            .into_iter()
            .filter(|&(tick, _)| tick <= u32::from(seconds) * 20)
            .collect();
        let name = |i: usize| format!("bench/anchor_{i}");
        let queue =
            |i: usize, ticks: u32| format!("schedule delay add {} {ticks} replace", name(i));
        self.start.push(queue(0, crossings[0].0));
        for (i, &(tick, middle)) in crossings.iter().enumerate() {
            let feet = f64::from(y) - EYE_HEIGHT;
            let mut text = format!("tp @a {x}.5 {feet:.2} {middle}.0\n");
            if let Some((next, _)) = crossings.get(i + 1) {
                text += &queue(i + 1, next - tick);
                text.push('\n');
            }
            self.functions.push((name(i), text));
        }
    }

    /// Fill the sidebar, chat and inventory.
    fn interface(&mut self) {
        let [x, _, z] = Scene::HudUi.rail().start;
        // An ordinary player on the ground, behind the camera.
        self.gamemode = "adventure";
        let floor = f64::from(crate::builds::HUD_FLOOR + 1);
        self.anchor.at = [f64::from(x) + 0.5, floor + EYE_HEIGHT, f64::from(z) - 3.5];
        self.needs_pack = true;
        let mut setup = String::from(
            "scoreboard objectives add sidebar dummy \"Client Benchmarks\"\n\
             scoreboard objectives setdisplay sidebar sidebar descending\n",
        );
        for line in 1..=14 {
            setup += &format!("scoreboard players set \"Line {line}\" sidebar {line}\n");
        }
        for (slot, item) in crate::crowd::UNSTACKABLE
            .iter()
            .cycle()
            .take(36)
            .enumerate()
        {
            let (kind, index) = if slot < 9 {
                ("hotbar", slot)
            } else {
                ("inventory", slot - 9)
            };
            setup += &format!("replaceitem entity @a slot.{kind} {index} {item}\n");
        }
        setup += "function bench/second\n";
        self.functions.push(repeating(
            "bench/second",
            20,
            "scoreboard players add \"Seconds\" sidebar 1\n\
             tellraw @a {\"rawtext\":[{\"text\":\"The quick brown fox jumps over the lazy dog.\"}]}",
        ));
        self.run_at_warmup("bench/interface", setup);
    }
}
