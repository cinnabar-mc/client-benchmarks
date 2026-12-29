use crate::{
    probe::Probe,
    server::{Server, Window, failed},
};
use anyhow::{Result, bail, ensure};
use bench_schema::{SERVER_SUITE, ServerCase};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, sync::mpsc::TryRecvError};

/// All generation counts must describe odd squares centered on the origin.
pub fn width(case: ServerCase) -> i32 {
    let chunks = if case == ServerCase::Gen301 {
        SERVER_SUITE.gen_301
    } else {
        SERVER_SUITE.gen_101
    };
    let side = chunks.isqrt();
    assert!(side * side == chunks && side % 2 == 1);
    side as i32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Region {
    x: i32,
    z: i32,
    end_x: i32,
    end_z: i32,
}

impl Region {
    /// Both servers limit rectangular ticking areas to 100 columns.
    fn tiles(side: i32) -> impl Iterator<Item = Self> {
        let r = side / 2;
        (-r..=r).step_by(10).flat_map(move |z| {
            (-r..=r).step_by(10).map(move |x| Self {
                x,
                z,
                end_x: (x + 9).min(r),
                end_z: (z + 9).min(r),
            })
        })
    }

    /// BDS can discard untouched terrain. Restore the bottom layer before releasing the tile.
    fn persist(self, server: &mut Server) -> Result<()> {
        let area = format!(
            "{} -64 {} {} -64 {}",
            self.x * 16,
            self.z * 16,
            self.end_x * 16 + 15,
            self.end_z * 16 + 15
        );
        server.commands(&format!("fill {area} barrier replace bedrock\nfill {area} bedrock replace barrier\ntickingarea remove cb_area"))?;
        Ok(())
    }

    /// Comparing a whole layer with itself fails until every column is readable.
    fn load(self, server: &mut Server) -> Result<()> {
        let from = format!("{} 0 {}", self.x * 16, self.z * 16);
        let to = format!("{} 0 {}", self.end_x * 16 + 15, self.end_z * 16 + 15);
        server.commands(&format!("tickingarea add {from} {to} cb_area true"))?;
        let check = format!("testforblocks {from} {to} {from} all");
        loop {
            let replies = server.batch(&check)?;
            if replies.iter().any(|s| {
                s.contains("commands.compare.success")
                    || s.contains("blocks matched")
                    || s.contains("blocks compared")
                    || s.contains("blocks match")
            }) {
                return Ok(());
            }
            ensure!(
                replies.iter().any(|s| s.contains("outOfWorld")
                    || s.contains("outside")
                    || s.contains("not loaded")),
                "unexpected region check: {replies:?}"
            );
        }
    }
}

/// Timed generation ends when all requested columns have been observed in memory.
pub fn generate(server: &mut Server, side: i32) -> Result<Window> {
    let start = server.begin()?;
    let mut n = 0;
    for tile in Region::tiles(side) {
        tile.load(server)?;
        n += (tile.end_x - tile.x + 1) * (tile.end_z - tile.z + 1);
        tile.persist(server)?;
    }
    ensure!(n == side * side, "incomplete generation");
    server.advance(1)?;
    server.finish(start, 0, None)
}

/// Keep the entire fixture loaded without connecting an observer.
fn arena(server: &mut Server) -> Result<()> {
    Region {
        x: -3,
        z: -3,
        end_x: 2,
        end_z: 2,
    }
    .load(server)
}

/// Place one cow per grid cell, inside the arena walls.
pub fn mob_commands(count: u16) -> String {
    (0..i32::from(count))
        .map(|i| format!("summon cow {} 271 {}", i % 50 - 25, i / 50 - 20))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Only the steady population contributes to the timed ticks.
pub fn mobs(server: &mut Server, count: u16, ticks: usize) -> Result<Window> {
    arena(server)?;
    server.commands("fill -27 270 -22 26 274 21 bedrock hollow")?;
    ensure!(server.census()? == 0, "unexpected actors in the mob arena");
    let expected = u64::from(count);
    if server.native {
        server.commands(&mob_commands(count))?;
    } else {
        server.commands(&format!("function cbench/mobs_{count}"))?;
    }
    ensure!(server.census()? == expected, "did not summon {count} cows");
    let start = server.begin()?;
    server.advance(ticks)?;
    let window = server.finish(start, 0, Some(expected))?;
    ensure!(server.census()? == expected, "cow census changed");
    Ok(window)
}

#[derive(Deserialize, Serialize, Debug)]
pub struct Blast {
    pub blocks_destroyed: u64,
    pub leftover_tnt: u32,
    pub chunks_modified: u32,
}

/// Count damage inside a known dirt shell. The outer bedrock keeps primed TNT loaded.
fn shell() -> ([i32; 3], [i32; 3]) {
    let [x, y, z] = SERVER_SUITE.tnt_dimensions.map(|v| v as i32);
    (
        [-x / 2 - 1, 252, -z / 2 - 1],
        [x - x / 2, 253 + y, z - z / 2],
    )
}

fn fill(lo: [i32; 3], hi: [i32; 3], margin: i32, block: &str) -> String {
    let [x, y, z] = lo.map(|v| v - margin);
    let [a, b, c] = hi.map(|v| v + margin);
    format!("fill {x} {y} {z} {a} {b} {c} {block}")
}

/// Limit the selector to one actor to avoid logging thousands of names.
fn active(server: &mut Server) -> Result<bool> {
    let replies = server.batch("testfor @e[type=tnt,c=1]")?;
    for line in &replies {
        if line.contains("commands.generic.noTargetMatch")
            || line.contains("No targets matched selector")
        {
            return Ok(false);
        }
        if !failed(line) && (line.contains("commands.testfor.success") || line.contains("Found ")) {
            return Ok(true);
        }
    }
    bail!("cannot determine primed TNT count: {replies:?}")
}

/// Observe ignition before accepting an empty actor query as clearance.
pub fn detonate(server: &mut Server) -> Result<Window> {
    arena(server)?;
    let (lo, hi) = shell();
    server.commands(
        &[
            fill(lo, hi, 1, "bedrock hollow"),
            fill(lo, hi, 0, "dirt"),
            fill(lo, hi, -1, "tnt"),
        ]
        .join("\n"),
    )?;
    let start = server.begin()?;
    server.commands(&format!("setblock 0 {} 0 redstone_block", hi[1]))?;
    server.advance(4)?;
    ensure!(
        active(server)?,
        "TNT ignition did not produce a primed actor"
    );
    while active(server)? {}
    server.advance(1)?;
    server.finish(start, 0, None)
}

/// Compare the stopped world with the dimensions of the original charge.
pub fn inspect_blast(probe: &Probe, db: &Path) -> Result<Blast> {
    let (lo, hi) = shell();
    let blast: Blast = probe.inspect(json!({"database":db,"min":lo,"max":hi}))?;
    let charge = SERVER_SUITE.tnt_dimensions.iter().product::<u32>();
    ensure!(
        blast.leftover_tnt <= charge
            && blast.blocks_destroyed >= u64::from(charge - blast.leftover_tnt),
        "inconsistent TNT census"
    );
    Ok(blast)
}

#[derive(Serialize, Debug)]
struct Target {
    name: String,
    x: i32,
    z: i32,
    radius: i32,
}

/// Space the destinations far enough apart to keep their views disjoint.
fn targets(spread: bool) -> Vec<Target> {
    (0..if spread { 100 } else { 1 })
        .map(|n| Target {
            name: format!("Probe{n:03}"),
            x: 512 + 16 * (n % 10),
            z: 512 + 16 * (n / 10),
            radius: if spread { 1 } else { 2 },
        })
        .collect()
}

/// BDS runs these from one function to place the players in the same tick.
pub fn teleports(spread: bool) -> String {
    targets(spread)
        .iter()
        .map(|t| format!("tp {} {} 270 {}", t.name, t.x * 16 + 8, t.z * 16 + 8))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Generate the complete distance-five destination before restarting for a cold read.
pub fn store(mut server: Server, probe: &Probe, db: &Path) -> Result<()> {
    let t = targets(false).remove(0);
    for dz in [-5, 1] {
        for dx in [-5, 1] {
            let tile = Region {
                x: t.x + dx,
                z: t.z + dz,
                end_x: t.x + (dx + 5).min(5),
                end_z: t.z + (dz + 5).min(5),
            };
            tile.load(&mut server)?;
            tile.persist(&mut server)?;
        }
    }
    server.flush()?;
    server.stop()?;
    probe.inspect::<()>(json!({"database":db,"width":11,"centerX":t.x,"centerZ":t.z}))
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Delivery {
    pub chunks: u32,
    pub bytes: u64,
}

/// Client startup and the initial spawn disc are outside the window.
pub fn stream(
    server: &mut Server,
    probe: &Probe,
    port: u16,
    spread: bool,
) -> Result<(Window, Delivery)> {
    let targets = targets(spread);
    let mut clients = probe.clients(json!({"port":port,"targets":targets}))?;
    let receive = |server: &mut Server| -> Result<String> {
        loop {
            match clients.lines.try_recv() {
                Ok(line) => return Ok(line),
                Err(TryRecvError::Empty) => {
                    server.poll()?;
                }
                Err(TryRecvError::Disconnected) => bail!("headless client disconnected"),
            }
        }
    };
    ensure!(receive(server)? == "ready", "clients did not spawn");
    let commands = if server.native || !spread {
        teleports(spread)
    } else {
        "function cbench/spread".into()
    };
    let start = server.begin()?;
    server.commands(&commands)?;
    let data: Delivery = serde_json::from_str(&receive(server)?)?;
    let expected: i32 = targets.iter().map(|t| (2 * t.radius + 1).pow(2)).sum();
    ensure!(
        data.chunks == expected as u32 && data.bytes > 0,
        "incomplete stream"
    );
    server.advance(1)?;
    let window = server.finish(start, targets.len().try_into()?, None)?;
    clients.send("stop")?;
    Ok((window, data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn tiles_cover_each_centered_column_once() {
        for (case, count) in [
            (ServerCase::Gen101, SERVER_SUITE.gen_101),
            (ServerCase::Gen301, SERVER_SUITE.gen_301),
            (ServerCase::GenBds, SERVER_SUITE.gen_101),
        ] {
            let mut seen = HashSet::new();
            let side = width(case);
            for tile in Region::tiles(side) {
                assert!((tile.end_x - tile.x + 1) * (tile.end_z - tile.z + 1) <= 100);
                for z in tile.z..=tile.end_z {
                    for x in tile.x..=tile.end_x {
                        assert!(x.abs() <= side / 2 && z.abs() <= side / 2);
                        assert!(seen.insert((x, z)));
                    }
                }
            }
            assert_eq!(seen.len(), count as usize);
        }
    }

    #[test]
    fn every_mob_has_a_distinct_spawn_and_every_client_a_distinct_destination() {
        for n in SERVER_SUITE.mob_counts {
            let commands = mob_commands(n);
            assert_eq!(
                commands.lines().collect::<HashSet<_>>().len(),
                usize::from(n)
            );
        }
        let grid = targets(true);
        assert_eq!(
            grid.iter().map(|t| &t.name).collect::<HashSet<_>>().len(),
            100
        );
        assert_eq!(
            grid.iter()
                .map(|t| (t.x, t.z))
                .collect::<HashSet<_>>()
                .len(),
            100
        );
        assert_eq!(teleports(true).lines().count(), grid.len());
    }

    #[test]
    fn tnt_volume_excludes_the_trigger_and_the_dirt_lining() {
        let (lo, hi) = shell();
        let dims = std::array::from_fn(|i| (hi[i] - lo[i] - 1) as u32);
        assert_eq!(dims, SERVER_SUITE.tnt_dimensions);
        assert_eq!(dims.iter().product::<u32>(), 10164);
        assert_eq!(fill(lo, hi, -1, "tnt"), "fill -11 253 -11 10 273 10 tnt");
    }
}
