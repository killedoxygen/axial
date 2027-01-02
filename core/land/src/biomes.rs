//! Which biome a block lies in, and the colours that biomes blend at their borders.

/// A section and one more on every side, in quarters of a section.
pub const WIDE: usize = 12;
pub const QUARTERS: usize = WIDE * WIDE * WIDE;

/// The blocks around a section whose biomes count: eight more on every side and one above and
/// below it.
pub const ROW: usize = 32;
pub const LAYERS: usize = 18;

/// More than one biome, or none that is known.
const MIXED: u16 = u16::MAX;

/// How a game blends.
#[derive(Clone, Copy, Debug)]
pub struct Blend {
    /// How many blocks count in every direction.
    pub radius: i32,
    /// Borders are crooked in a way that this number decides.
    pub seed: i64,
    /// One layer of biomes for all heights.
    pub flat: bool,
    /// Blended colours have no see-through part.
    pub opaque: bool,
}

/// What colour a biome gives.
pub trait Palette {
    /// The colour of a biome that has the same one everywhere.
    fn even(&mut self, biome: u16) -> Option<u32>;
    /// The colour of a biome at a place.
    fn at(&mut self, biome: u16, place: [i32; 3]) -> u32;
}

/// The biomes around one section.
pub struct Biomes {
    /// By width, depth and height, from one section before this one.
    pub cells: Box<[u16; QUARTERS]>,
    /// The biome that a quarter shares with its seven neighbours behind it.
    near: Box<[u16; QUARTERS]>,
    /// How far every quarter is moved, once it was needed.
    moved: Box<[[f64; 3]; QUARTERS]>,
    /// The biome of every block that was asked for.
    blocks: Box<[u16; ROW * ROW * LAYERS]>,
    begun: bool,
    /// Every block has its own biome, so that no border has to be found.
    exact: bool,
    /// The only biome there is.
    only: Option<u16>,
}

fn boxed<T: Clone, const N: usize>(value: T) -> Box<[T; N]> {
    let all = vec![value; N].into_boxed_slice();
    all.try_into().ok().expect("as many as asked for")
}

impl Default for Biomes {
    fn default() -> Self {
        Self {
            cells: boxed(0),
            near: boxed(MIXED),
            moved: boxed([f64::NAN; 3]),
            blocks: boxed(MIXED),
            begun: false,
            exact: false,
            only: None,
        }
    }
}

const fn quarter(x: usize, y: usize, z: usize) -> usize {
    (y * WIDE + z) * WIDE + x
}

impl Biomes {
    /// Has to follow when the cells are new.
    pub fn settle(&mut self) {
        self.begun = false;
        self.exact = false;
        let first = self.cells[0];
        let same = self.cells.iter().fold(0, |all, cell| all | (cell ^ first));
        self.only = (same == 0).then_some(first);
        if self.only.is_some() {
            return;
        }
        for y in 0..WIDE - 1 {
            for z in 0..WIDE - 1 {
                for x in 0..WIDE - 1 {
                    let at = quarter(x, y, z);
                    let first = self.cells[at];
                    let same = [1, WIDE, WIDE + 1]
                        .iter()
                        .flat_map(|by| [at + by, at + by + WIDE * WIDE])
                        .chain([at + WIDE * WIDE])
                        .all(|at| self.cells[at] == first);
                    self.near[at] = if same { first } else { MIXED };
                }
            }
        }
    }

    /// For a land that says the biome of every block: a place for each of them, by width, depth and
    /// height.
    pub fn blocks(&mut self) -> &mut [u16; ROW * ROW * LAYERS] {
        &mut self.blocks
    }

    /// Has to follow when those are new.
    pub fn settle_blocks(&mut self) {
        self.exact = true;
        let first = self.blocks[0];
        let same = self
            .blocks
            .iter()
            .fold(0, |all, block| all | (block ^ first));
        self.only = (same == 0).then_some(first);
    }

    /// The colour at a place inside the section or right beside it. `None` is too far away.
    pub fn tint(
        &mut self,
        blend: &Blend,
        origin: [i32; 3],
        [x, y, z]: [i32; 3],
        palette: &mut dyn Palette,
    ) -> Option<u32> {
        let radius = blend.radius;
        let whole = |color: u32| match (radius, blend.opaque) {
            (0, _) => color,
            (_, true) => color | 0xFF00_0000,
            (_, false) => color & 0xFF_FFFF,
        };
        let inside = |i: i32| i - radius >= -8 && i + radius < 24;
        if !inside(x) || !inside(z) || !(-1..17).contains(&y) {
            return None;
        }
        if let Some(even) = self.only.and_then(|only| palette.even(only)) {
            return Some(whole(even));
        }
        // Where nothing but one biome is near, nothing has to be blended.
        let quarter_of = |i: i32| (((i - 2) >> 2) + 4) as usize;
        let height = quarter_of(y);
        if self.only.is_none() && !self.exact {
            let first = self.near[quarter(quarter_of(x - radius), height, quarter_of(z - radius))];
            let even = (quarter_of(z - radius)..=quarter_of(z + radius)).all(|z| {
                let row = quarter(quarter_of(x - radius), height, z);
                let end = quarter(quarter_of(x + radius), height, z);
                self.near[row..=end].iter().all(|&near| near == first)
            });
            if even
                && first != MIXED
                && let Some(color) = palette.even(first)
            {
                return Some(whole(color));
            }
        }
        let mut sum = [0; 3];
        for z in z - radius..=z + radius {
            for x in x - radius..=x + radius {
                let biome = self.block(blend, origin, [x, y, z]);
                let color = palette.even(biome);
                let place = [origin[0] + x, origin[1] + y, origin[2] + z];
                let color = color.unwrap_or_else(|| palette.at(biome, place));
                if radius == 0 {
                    return Some(color);
                }
                for (sum, by) in sum.iter_mut().zip([16, 8, 0]) {
                    *sum += color >> by & 0xFF;
                }
            }
        }
        let count = ((radius * 2 + 1) * (radius * 2 + 1)) as u32;
        let [r, g, b] = sum.map(|sum| sum / count);
        Some(whole(r << 16 | g << 8 | b))
    }

    fn block(&mut self, blend: &Blend, origin: [i32; 3], [x, y, z]: [i32; 3]) -> u16 {
        if let Some(only) = self.only {
            return only;
        }
        if !self.begun && !self.exact {
            self.begun = true;
            self.blocks.fill(MIXED);
            self.moved.fill([f64::NAN; 3]);
        }
        let at = (((y + 1) as usize * ROW) + (z + 8) as usize) * ROW + (x + 8) as usize;
        if self.exact || self.blocks[at] != MIXED {
            return self.blocks[at];
        }
        // The quarters meet in the middle of blocks, so a block lies between eight of them.
        let [near_x, near_z] = [x - 2, z - 2];
        // A flat land has the borders of its lowest blocks at all heights.
        let near_y = if blend.flat { -2 } else { y - 2 };
        let first = [near_x >> 2, near_y >> 2, near_z >> 2];
        let part = [near_x, near_y, near_z].map(|i| f64::from(i & 3) / 4.0);
        let world = [
            (origin[0] >> 2) + first[0],
            if blend.flat { 0 } else { origin[1] >> 2 } + first[1],
            (origin[2] >> 2) + first[2],
        ];
        let base = first.map(|i| (i + 4) as usize);
        let base = [base[0], if blend.flat { 0 } else { base[1] }, base[2]];
        let same = self.near[quarter(base[0], base[1], base[2])];
        if same != MIXED {
            self.blocks[at] = same;
            return same;
        }
        let (mut best, mut least) = (0, f64::INFINITY);
        for corner in 0..8 {
            let by = [corner >> 2 & 1, corner >> 1 & 1, corner & 1];
            let cell = quarter(base[0] + by[0], base[1] + by[1], base[2] + by[2]);
            if self.moved[cell][0].is_nan() {
                self.moved[cell] =
                    moved(blend.seed, std::array::from_fn(|i| world[i] + by[i] as i32));
            }
            let [x, y, z] = self.moved[cell];
            let far = |i: usize, by_: f64| {
                let far = part[i] - by[i] as f64 + by_;
                far * far
            };
            let far = far(2, z) + far(1, y) + far(0, x);
            if least > far {
                least = far;
                best = cell;
            }
        }
        self.blocks[at] = self.cells[best];
        self.cells[best]
    }
}

/// How far a quarter of the world is moved.
fn moved(seed: i64, place: [i32; 3]) -> [f64; 3] {
    let next = |from: i64, by: i64| {
        let grown = from
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        from.wrapping_mul(grown).wrapping_add(by)
    };
    let mut at = seed;
    for _ in 0..2 {
        for i in place {
            at = next(at, i.into());
        }
    }
    std::array::from_fn(|i| {
        if i > 0 {
            at = next(at, seed);
        }
        ((at >> 24).rem_euclid(1024) as f64 / 1024.0 - 0.5) * 0.9
    })
}
