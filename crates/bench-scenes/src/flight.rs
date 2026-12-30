//! Stored terrain for flights, so that generation never limits the server.
use crate::{Area, MARGIN, Tower, World, flight_blocks, geometry::Cuboid};
use bench_schema::{SUITE, Scene};

/// Mountains reach across the rail, so the camera flies through a canyon this wide.
const HALF_WIDTH: i32 = 24;
/// The canyon floor is this far below the camera.
const DEPTH: i32 = 11;

/// The end of the fastest flight.
pub fn farthest(scene: Scene) -> [i32; 3] {
    let [x, y, z] = scene.rail().end;
    let fastest = SUITE.flight_speeds.into_iter().max().unwrap_or(0);
    [x, y, z + flight_blocks(fastest)]
}

pub fn build(scene: Scene, world: &mut World) {
    let rail = scene.rail();
    let [x, y, _] = rail.start;
    let end = farthest(scene);
    let reach = i32::from(rail.render_distance) + MARGIN;
    world.terrain = Area::around(rail.start, end, reach);
    for z in (rail.start[2] - 32..=end[2] + 32).step_by(160) {
        let part = Cuboid::new(
            [x - HALF_WIDTH, x + HALF_WIDTH],
            [y - DEPTH, crate::crowd::SKY],
            [z, z + 159],
        );
        world.step(part.area(), part.fill("air"));
        world.checks.push(crate::Step {
            area: part.area(),
            commands: vec![Cuboid::new([x - 1, x + 1], [y - 1, y + 1], [z, z + 159]).is_air()],
        });
    }
    for tower in Tower::flight(scene) {
        world.clear(tower.sight(rail.start, 16), true);
        world.raise(&tower);
    }
}

/// When the camera enters each chunk after the first: the tick, then the middle of the chunk.
pub(crate) fn crossings(start: i32, speed: u16) -> Vec<(u32, i32)> {
    let last = start + flight_blocks(speed);
    let chunks = start.div_euclid(16) + 1..=last.div_euclid(16);
    chunks
        .map(|chunk| {
            // Rail coordinates name a block, so the camera flies half a block further on.
            let distance = f64::from(chunk * 16 - start) - 0.5;
            let tick = (distance * 20. / f64::from(speed)).ceil() as u32;
            (tick.max(1), chunk * 16 + 8)
        })
        .collect()
}
