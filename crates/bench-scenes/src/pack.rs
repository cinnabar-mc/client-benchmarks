//! Original pack files. They contain no vanilla assets.
use flate2::{Compression, Crc, write::ZlibEncoder};
use serde_json::{Value, json};
use std::io::Write;

/// A path below the world folder and its contents.
pub type PackFile = (String, Vec<u8>);

pub const BEHAVIOR_PACK: &str = "behavior_packs/client_benchmarks";
pub const RESOURCE_PACK: &str = "resource_packs/client_benchmarks";

pub(crate) const HUMANOID: &str = "bench:humanoid";
pub(crate) const HUMANOID_SELECTOR: &str = "@e[type=bench:humanoid]";
pub(crate) const BOSS: &str = "bench:boss";
pub(crate) const BOSS_SELECTOR: &str = "@e[type=bench:boss]";
pub(crate) const PARTICLE: &str = "bench:hold";
pub const PARTICLES_PER_EMITTER: u16 = 100;
pub const SKINS: usize = 200;

/// One identity per pack kind. Raise `VERSION` when a pack's contents change, because clients cache
/// packs by identity and version.
const VERSION: [u8; 3] = [1, 0, 0];

fn file(pack: &str, path: &str, data: &Value) -> PackFile {
    (format!("{pack}/{path}"), data.to_string().into_bytes())
}

/// The manifest and the world's list for one pack. `id` keeps the packs of different worlds apart.
fn manifest(pack: &str, id: u8) -> [PackFile; 2] {
    let (kind, list, group) = if pack == BEHAVIOR_PACK {
        ("data", "world_behavior_packs.json", 0xb)
    } else {
        ("resources", "world_resource_packs.json", 0xa)
    };
    let uuid = |part: u8| format!("c11e4b3c-5e4e-4b00-8{group:x}{id:02x}-0000000000{part:02x}");
    let header = json!({
        "format_version": 2,
        "header": {
            "name": "Client Benchmarks", "description": "Original benchmark fixtures",
            "uuid": uuid(1), "version": VERSION, "min_engine_version": [1, 21, 0],
        },
        "modules": [{"type": kind, "uuid": uuid(2), "version": VERSION}],
    });
    let entry = json!([{"pack_id": uuid(1), "version": VERSION}]);
    [
        file(pack, "manifest.json", &header),
        (list.into(), entry.to_string().into_bytes()),
    ]
}

/// A mob without behavior that nothing can hurt or move.
fn entity(id: &str, groups: Value, events: Value, extra: Value) -> Value {
    let mut components = json!({
        "minecraft:type_family": {"family": ["bench"]},
        "minecraft:health": {"value": 100, "max": 100},
        "minecraft:damage_sensor": {"triggers": {"cause": "all", "deals_damage": "no"}},
        "minecraft:pushable": {"is_pushable": false, "is_pushable_by_piston": false},
        "minecraft:movement": {"value": 0},
        "minecraft:persistent": {},
    });
    for (name, value) in extra.as_object().into_iter().flatten() {
        components[name] = value.clone();
    }
    json!({
        "format_version": "1.21.0",
        "minecraft:entity": {
            "description": {"identifier": id, "is_spawnable": false, "is_summonable": true},
            "component_groups": groups, "components": components, "events": events,
        },
    })
}

/// Component groups by name, each with an event that adds it.
fn choices(all: impl Iterator<Item = (String, Value)>) -> [Value; 2] {
    let (mut groups, mut events) = (json!({}), json!({}));
    for (name, components) in all {
        events[format!("bench:{name}")] = json!({"add": {"component_groups": [name]}});
        groups[name] = components;
    }
    [groups, events]
}

fn client_entity(id: &str, description: Value) -> Value {
    let mut described = json!({"identifier": id});
    for (name, value) in description.as_object().into_iter().flatten() {
        described[name] = value.clone();
    }
    json!({"format_version": "1.10.0", "minecraft:client_entity": {"description": described}})
}

/// 200 skins on one humanoid that swings its right arm without a pause.
pub fn humanoid() -> Vec<PackFile> {
    let (b, r) = (BEHAVIOR_PACK, RESOURCE_PACK);
    let skin = |i: usize| {
        (
            format!("skin_{i}"),
            json!({"minecraft:variant": {"value": i}}),
        )
    };
    let [groups, events] = choices((0..SKINS).map(skin));
    let body = json!({
        "minecraft:collision_box": {"width": 0.6, "height": 1.9},
        "minecraft:physics": {},
        "minecraft:nameable": {"always_show": true, "allow_name_tag_renaming": false},
        "minecraft:variant": {"value": 0},
    });
    let mut files = Vec::from(manifest(b, 1));
    files.extend(manifest(r, 1));
    files.push(file(
        b,
        "entities/humanoid.json",
        &entity(HUMANOID, groups, events, body),
    ));
    let textures: serde_json::Map<_, _> = (0..SKINS)
        .map(|i| {
            (
                format!("s{i}"),
                json!(format!("textures/entity/bench/skin_{i}")),
            )
        })
        .collect();
    let names: Vec<_> = (0..SKINS).map(|i| format!("Texture.s{i}")).collect();
    let description = json!({
        "materials": {"default": "entity_alphatest"},
        "textures": textures,
        "geometry": {"default": "geometry.bench.humanoid"},
        "animations": {"swing": "animation.bench.swing"},
        "scripts": {"animate": ["swing"]},
        "render_controllers": ["controller.render.bench.humanoid"],
        "enable_attachables": true,
    });
    files.push(file(
        r,
        "entity/humanoid.entity.json",
        &client_entity(HUMANOID, description),
    ));
    files.push(file(
        r,
        "render_controllers/humanoid.render_controllers.json",
        &json!({"format_version": "1.8.0", "render_controllers": {
            "controller.render.bench.humanoid": {
                "arrays": {"textures": {"Array.skins": names}},
                "geometry": "Geometry.default",
                "materials": [{"*": "Material.default"}],
                "textures": ["Array.skins[query.variant]"],
            },
        }}),
    ));
    // One swing takes six ticks, as a player's does.
    let swing =
        json!({"0.0": [0, 0, 0], "0.1": [-80, -20, 0], "0.2": [-50, 15, 0], "0.3": [0, 0, 0]});
    files.push(file(
        r,
        "animations/humanoid.animation.json",
        &json!({"format_version": "1.8.0", "animations": {
            "animation.bench.swing": {
                "loop": true, "animation_length": 0.3,
                "bones": {"rightArm": {"rotation": swing}},
            },
        }}),
    ));
    files.push(file(r, "models/entity/humanoid.geo.json", &geometry()));
    files.extend((0..SKINS).map(|i| {
        (
            format!("{r}/textures/entity/bench/skin_{i}.png"),
            png(64, &skin_pixels(i)),
        )
    }));
    files
}

/// Vanilla armor and held items attach to bones with these names.
fn geometry() -> Value {
    let bone = |name: &str, parent: Option<&str>, pivot: [i32; 3], cubes: Value| {
        let mut bone = json!({"name": name, "pivot": pivot, "cubes": cubes});
        if let Some(parent) = parent {
            bone["parent"] = json!(parent);
        }
        bone
    };
    let cube = |origin: [i32; 3], size: [i32; 3], uv: [i32; 2]| json!([{"origin": origin, "size": size, "uv": uv}]);
    json!({"format_version": "1.12.0", "minecraft:geometry": [{
        "description": {
            "identifier": "geometry.bench.humanoid", "texture_width": 64, "texture_height": 64,
            "visible_bounds_width": 2, "visible_bounds_height": 3, "visible_bounds_offset": [0, 1, 0],
        },
        "bones": [
            bone("root", None, [0, 0, 0], json!([])),
            bone("waist", Some("root"), [0, 12, 0], json!([])),
            bone("body", Some("waist"), [0, 24, 0], cube([-4, 12, -2], [8, 12, 4], [16, 16])),
            bone("head", Some("body"), [0, 24, 0], cube([-4, 24, -4], [8, 8, 8], [0, 0])),
            bone("rightArm", Some("body"), [-5, 22, 0], cube([-8, 12, -2], [4, 12, 4], [40, 16])),
            bone("rightItem", Some("rightArm"), [-6, 15, 1], json!([])),
            bone("leftArm", Some("body"), [5, 22, 0], cube([4, 12, -2], [4, 12, 4], [32, 48])),
            bone("leftItem", Some("leftArm"), [6, 15, 1], json!([])),
            bone("rightLeg", Some("root"), [-2, 12, 0], cube([-4, 0, -2], [4, 12, 4], [0, 16])),
            bone("leftLeg", Some("root"), [2, 12, 0], cube([0, 0, -2], [4, 12, 4], [16, 48])),
        ],
    }]})
}

/// Three bosses that only show their bars.
pub fn boss() -> Vec<PackFile> {
    let (b, r) = (BEHAVIOR_PACK, RESOURCE_PACK);
    let health = [("full", 100), ("half", 50), ("low", 15)];
    let [groups, events] = choices(health.into_iter().map(|(name, value)| {
        (
            name.to_owned(),
            json!({"minecraft:health": {"value": value, "max": 100}}),
        )
    }));
    let body = json!({
        "minecraft:collision_box": {"width": 0.1, "height": 0.1},
        "minecraft:physics": {"has_gravity": false, "has_collision": false},
        "minecraft:boss": {"should_darken_sky": false, "hud_range": 64},
    });
    let mut files = Vec::from(manifest(b, 2));
    files.extend(manifest(r, 2));
    files.push(file(
        b,
        "entities/boss.json",
        &entity(BOSS, groups, events, body),
    ));
    let hidden = json!({"materials": {}, "textures": {}, "geometry": {}, "render_controllers": []});
    files.push(file(
        r,
        "entity/boss.entity.json",
        &client_entity(BOSS, hidden),
    ));
    files
}

/// Particles that appear at once and stay for an hour, so the population never changes.
pub fn particle() -> Vec<PackFile> {
    let r = RESOURCE_PACK;
    const HOUR: u32 = 3600;
    let effect = json!({"format_version": "1.10.0", "particle_effect": {
        "description": {"identifier": PARTICLE, "basic_render_parameters": {
            "material": "particles_alpha", "texture": "textures/particle/bench_hold",
        }},
        "components": {
            "minecraft:emitter_rate_instant": {"num_particles": PARTICLES_PER_EMITTER},
            "minecraft:emitter_lifetime_once": {"active_time": HOUR},
            "minecraft:emitter_shape_box": {"half_dimensions": [1.5, 1.5, 1.5], "direction": [0, 1, 0]},
            "minecraft:particle_lifetime_expression": {"max_lifetime": HOUR},
            "minecraft:particle_initial_spin": {"rotation_rate": 90},
            "minecraft:particle_initial_speed": 0,
            "minecraft:particle_motion_dynamic": {},
            "minecraft:particle_appearance_billboard": {
                "size": [0.12, 0.12], "facing_camera_mode": "rotate_xyz",
                "uv": {"texture_width": 16, "texture_height": 16, "uv": [0, 0], "uv_size": [16, 16]},
            },
        },
    }});
    let mut files = Vec::from(manifest(r, 3));
    files.push(file(r, "particles/hold.json", &effect));
    let mut pixels = vec![[0; 4]; 16 * 16];
    for (i, pixel) in pixels.iter_mut().enumerate() {
        let (x, y) = (i as i32 % 16 - 8, i as i32 / 16 - 8);
        // A diamond with a bright middle.
        if x.abs() + y.abs() < 8 {
            *pixel = [255, 255 - 24 * (x.abs() + y.abs()) as u8, 64, 255];
        }
    }
    files.push((
        format!("{r}/textures/particle/bench_hold.png"),
        png(16, &pixels),
    ));
    files
}

/// One loot table for each item that never stacks.
pub fn loot() -> Vec<PackFile> {
    let b = BEHAVIOR_PACK;
    let mut files = Vec::from(manifest(b, 4));
    for (i, item) in crate::crowd::UNSTACKABLE.iter().enumerate() {
        let entry = json!({"type": "item", "name": format!("minecraft:{item}"), "weight": 1});
        let table = json!({"pools": [{"rolls": 1, "entries": [entry]}]});
        files.push(file(b, &format!("loot_tables/bench/item_{i}.json"), &table));
    }
    files
}

/// A skin whose shirt and face stripes differ from every other skin's.
fn skin_pixels(i: usize) -> Vec<[u8; 4]> {
    let channel = |shift: usize| (64 + (i * (37 + 40 * shift)) % 160) as u8;
    let shirt = [channel(0), channel(1), channel(2), 255];
    let mut pixels = vec![[60, 60, 80, 255]; 64 * 64];
    let mut paint = |x: usize, y: usize, w: usize, h: usize, color: [u8; 4]| {
        for row in y..y + h {
            pixels[row * 64 + x..][..w].fill(color);
        }
    };
    paint(0, 0, 32, 16, [198, 150, 120, 255]);
    // The hat layer stays clear.
    paint(32, 0, 32, 16, [0; 4]);
    paint(16, 16, 40, 16, shirt);
    paint(32, 48, 16, 16, shirt);
    // The number of the skin in binary, on the forehead.
    for bit in 0..8 {
        let color = if i >> bit & 1 == 1 { 255 } else { 0 };
        paint(8 + bit, 9, 1, 2, [color, color, color, 255]);
    }
    paint(9, 12, 2, 1, [255; 4]);
    paint(13, 12, 2, 1, [255; 4]);
    pixels
}

/// Encode a square RGBA image.
fn png(side: u32, pixels: &[[u8; 4]]) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8; 4], data: &[u8]| {
        let mut crc = Crc::new();
        crc.update(kind);
        crc.update(data);
        out.extend((data.len() as u32).to_be_bytes());
        out.extend(kind);
        out.extend(data);
        out.extend(crc.sum().to_be_bytes());
    };
    let mut header = [side.to_be_bytes(), side.to_be_bytes()].concat();
    header.extend([8, 6, 0, 0, 0]);
    chunk(b"IHDR", &header);
    let mut zlib = ZlibEncoder::new(vec![], Compression::best());
    for row in pixels.chunks(side as usize) {
        // Each row starts with its filter, here none.
        zlib.write_all(&[0]).expect("write to memory");
        zlib.write_all(row.as_flattened()).expect("write to memory");
    }
    chunk(b"IDAT", &zlib.finish().expect("write to memory"));
    chunk(b"IEND", &[]);
    out
}
