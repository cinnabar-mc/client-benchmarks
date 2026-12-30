/// A box of blocks. Both corners belong to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cuboid {
    pub min: [i32; 3],
    pub max: [i32; 3],
}

/// The most blocks that one `/fill` takes is 32 cubed.
const FILL_SIDE: usize = 32;

/// The highest layer of the world. Checks compare against the empty blocks below it.
const TOP: i32 = 319;

impl Cuboid {
    pub fn new(x: [i32; 2], y: [i32; 2], z: [i32; 2]) -> Self {
        assert!(x[0] <= x[1] && y[0] <= y[1] && z[0] <= z[1], "empty box");
        Self {
            min: [x[0], y[0], z[0]],
            max: [x[1], y[1], z[1]],
        }
    }

    pub fn area(&self) -> Area {
        Area::blocks([self.min[0], self.min[2]], [self.max[0], self.max[2]])
    }

    /// `/fill` commands that together cover the box.
    pub fn fill(&self, block: &str) -> Vec<String> {
        let split = |axis: usize| {
            let (low, high) = (self.min[axis], self.max[axis]);
            (low..=high)
                .step_by(FILL_SIDE)
                .map(move |a| (a, high.min(a + FILL_SIDE as i32 - 1)))
        };
        let mut commands = vec![];
        for (x, x1) in split(0) {
            for (y, y1) in split(1) {
                for (z, z1) in split(2) {
                    commands.push(format!("fill {x} {y} {z} {x1} {y1} {z1} {block}"));
                }
            }
        }
        commands
    }

    /// A check that succeeds only if the whole box is air.
    pub fn is_air(&self) -> String {
        let ([x, y, z], [x1, y1, z1]) = (self.min, self.max);
        let empty = TOP - (y1 - y);
        assert!(empty > 255, "nothing tells whether the reference is empty");
        format!("testforblocks {x} {y} {z} {x1} {y1} {z1} {x} {empty} {z} all")
    }

    pub fn overlaps(&self, other: &Self) -> bool {
        (0..3).all(|i| self.min[i] <= other.max[i] && other.min[i] <= self.max[i])
    }
}

/// A rectangle of chunks. Both corners belong to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub min: [i32; 2],
    pub max: [i32; 2],
}

impl Area {
    /// The chunks that hold these block columns, given as `[x, z]`.
    pub fn blocks(min: [i32; 2], max: [i32; 2]) -> Self {
        Self {
            min: min.map(|v| v.div_euclid(16)),
            max: max.map(|v| v.div_euclid(16)),
        }
    }

    /// Every chunk within `reach` of a path between two positions.
    pub fn around(from: [i32; 3], to: [i32; 3], reach: i32) -> Self {
        let chunk = |v: i32| v.div_euclid(16);
        let (x, z) = ([from[0], to[0]].map(chunk), [from[2], to[2]].map(chunk));
        Self {
            min: [x[0].min(x[1]) - reach, z[0].min(z[1]) - reach],
            max: [x[0].max(x[1]) + reach, z[0].max(z[1]) + reach],
        }
    }

    /// The smallest area that holds both.
    pub fn union(&self, other: &Self) -> Self {
        Self {
            min: [0, 1].map(|i| self.min[i].min(other.min[i])),
            max: [0, 1].map(|i| self.max[i].max(other.max[i])),
        }
    }

    pub fn chunks(&self) -> u32 {
        (0..2)
            .map(|i| self.max[i].abs_diff(self.min[i]) + 1)
            .product()
    }

    /// Split into squares of at most `side` by `side` chunks.
    pub fn tiles(&self, side: usize) -> Vec<Self> {
        let split = |axis: usize| {
            let (low, high) = (self.min[axis], self.max[axis]);
            (low..=high)
                .step_by(side)
                .map(move |a| (a, high.min(a + side as i32 - 1)))
        };
        split(1)
            .flat_map(|(z, z1)| split(0).map(move |(x, x1)| (x, z, x1, z1)))
            .map(|(x, z, x1, z1)| Self {
                min: [x, z],
                max: [x1, z1],
            })
            .collect()
    }
}
