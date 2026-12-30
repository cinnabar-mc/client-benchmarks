use crate::geometry::{Area, Cuboid};
use bench_schema::{SUITE, Scene};
use serde::Deserialize;
use std::sync::LazyLock;

/// The silhouette that proves render distance and detail. It is one block thick and faces -z.
/// Its overhang, gap and stairs are each `unit` blocks wide.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tower {
    /// The distance from the camera.
    pub chunks: u16,
    pub x: i32,
    pub z: i32,
    pub unit: i32,
    /// The bottom of the pole.
    pub base: i32,
    /// The first layer above the platform. The overhang ends 9 units higher.
    pub deck: i32,
}

/// Feature widths in the suite's `detail_chunks` order.
static UNITS: LazyLock<[i32; 4]> = LazyLock::new(|| {
    #[derive(Deserialize)]
    struct Census {
        detail_unit_blocks: [i32; 4],
    }
    let census: Census =
        toml::from_str(bench_schema::OPTICAL_CENSUS_TOML).expect("bundled optical census");
    census.detail_unit_blocks
});

impl Tower {
    /// Place a tower `forward` blocks along +z, and sideways as far as its distance requires.
    fn at(index: usize, eye: [i32; 3], forward: i32, side: f64, base: i32, deck: i32) -> Self {
        let chunks = SUITE.detail_chunks[index];
        let radius = f64::from(chunks) * 16.;
        let sideways = (radius * radius - f64::from(forward).powi(2)).sqrt() * side;
        Self {
            chunks,
            x: (f64::from(eye[0]) + sideways).floor() as i32,
            z: eye[2] + forward,
            unit: UNITS[index],
            base,
            deck,
        }
    }

    /// The four towers of the published `vista_12` world. Their bearings differ, so that a near
    /// one never hides a far one.
    pub fn vista() -> [Self; 4] {
        let eye = Scene::Vista12.rail().start;
        let place = [(128, 0.), (484, -1.), (983, 1.), (1301, 1.)];
        std::array::from_fn(|i| Self::at(i, eye, place[i].0, place[i].1, 35, 151))
    }

    /// Towers beside a flight, clear of the canyon the camera flies through.
    pub(crate) fn flight(scene: Scene) -> Vec<Self> {
        let rail = scene.rail();
        let place = [(118, 1.), (484, -1.), (983, 1.), (1301, -1.)];
        (0..4)
            .filter(|&i| SUITE.detail_chunks[i] <= rail.render_distance)
            .map(|i| Self::at(i, rail.start, place[i].0, place[i].1, 50, rail.start[1] + 8))
            .collect()
    }

    /// The 8-chunk tower straight ahead of a scene with a stage of its own.
    pub fn for_stage(scene: Scene) -> Self {
        let eye = crate::census_eye(scene);
        // The gallery looks between +x and +z.
        let forward = if scene.rail().yaw == -45 { 91 } else { 128 };
        let deck = match scene {
            Scene::CaveSurface => 112,
            Scene::DenseBase => 92,
            _ => 100,
        };
        Self::at(0, eye, forward, 1., 50, deck)
    }

    fn part(&self, x: [i32; 2], y: [i32; 2]) -> Cuboid {
        let shift = |v: i32| self.x + v;
        Cuboid::new(x.map(shift), y, [self.z; 2])
    }

    /// The solid parts, in building order.
    fn solid(&self) -> Vec<(Cuboid, &'static str)> {
        const WHITE: &str = "white_concrete";
        const BLACK: &str = "black_concrete";
        const ORANGE: &str = "orange_concrete";
        let (u, deck) = (self.unit, self.deck);
        let gap = deck + 4 * u;
        let mut parts = vec![
            (self.part([-2 * u, u - 1], [self.base, deck - 1 - u]), WHITE),
            (self.part([-2 * u, 6 * u - 1], [deck - u, deck - 1]), BLACK),
            (self.part([-2 * u, u - 1], [deck, gap - 1]), WHITE),
            (self.part([-2 * u, -u - 1], [gap, gap + 4 * u - 1]), BLACK),
            (self.part([0, u - 1], [gap, gap + 4 * u - 1]), BLACK),
            (
                self.part([-3 * u, 2 * u - 1], [gap + 4 * u, gap + 5 * u - 1]),
                ORANGE,
            ),
        ];
        for step in 0..4 {
            let x = [(2 + step) * u, (3 + step) * u - 1];
            parts.push((self.part(x, [deck, deck - 1 + (4 - step) * u]), BLACK));
        }
        parts
    }

    /// The gap, the space under the overhang and the space above the stairs.
    fn open(&self) -> Vec<Cuboid> {
        let (u, deck) = (self.unit, self.deck);
        let gap = deck + 4 * u;
        let mut parts = vec![
            self.part([-u, -1], [gap, gap + 4 * u - 1]),
            self.part([-3 * u, -2 * u - 1], [gap, gap + 4 * u - 1]),
            self.part([u, 2 * u - 1], [gap, gap + 4 * u - 1]),
        ];
        for step in 0..4 {
            let x = [(2 + step) * u, (3 + step) * u - 1];
            parts.push(self.part(x, [deck + (4 - step) * u, gap + u]));
        }
        parts
    }

    pub fn area(&self) -> Area {
        self.part([-3 * self.unit, 6 * self.unit - 1], [0, 0])
            .area()
    }

    pub fn build(&self) -> Vec<String> {
        self.solid()
            .into_iter()
            .flat_map(|(part, block)| part.fill(block))
            .collect()
    }

    pub fn checks(&self) -> Vec<String> {
        let corners = self.solid().into_iter().flat_map(|(part, block)| {
            [part.min, part.max].map(|[x, y, z]| format!("testforblock {x} {y} {z} {block}"))
        });
        corners
            .chain(self.open().iter().map(Cuboid::is_air))
            .collect()
    }

    /// Boxes, each `length` blocks deep, that enclose every line from the camera to the parts above
    /// the pole.
    pub fn sight(&self, eye: [i32; 3], length: i32) -> Vec<Cuboid> {
        let u = self.unit;
        let from = eye.map(|v| f64::from(v) + 0.5);
        let across = [self.x - 3 * u, self.x + 6 * u].map(f64::from);
        let up = [self.deck - u, self.deck + 9 * u].map(f64::from);
        let range = |low: f64, high: f64, start: f64, near: f64, far: f64| {
            let at = |to: f64, t: f64| start + (to - start) * t;
            let ends = [at(low, near), at(low, far), at(high, near), at(high, far)];
            let low = ends.into_iter().fold(f64::MAX, f64::min).floor() as i32;
            let high = ends.into_iter().fold(f64::MIN, f64::max).ceil() as i32 - 1;
            [low, high.max(low)]
        };
        let depth = f64::from(self.z) - from[2];
        (eye[2]..self.z)
            .step_by(length as usize)
            .map(|z| {
                let end = (z + length - 1).min(self.z - 1);
                let near = ((f64::from(z) - from[2]) / depth).max(0.);
                let far = (f64::from(end + 1) - from[2]) / depth;
                Cuboid::new(
                    range(across[0], across[1], from[0], near, far),
                    // The camera height is exact. Only x and z are centred on the block.
                    range(up[0], up[1], f64::from(eye[1]), near, far),
                    [z, end],
                )
            })
            .collect()
    }
}
