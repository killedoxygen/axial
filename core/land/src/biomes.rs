//! Which biome a block lies in, and the colours that biomes blend at their borders.

/// A section and one more on every side, in quarters of a section.
pub const WIDE: usize = 12;
pub const QUARTERS: usize = WIDE * WIDE * WIDE;

/// The blocks around a section whose biomes count: this many more on every side and one above and
/// below it.
pub const AROUND: usize = 10;
pub const ROW: usize = 16 + 2 * AROUND;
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
    /// Rows are blended first and then what came out of them, each time to whole numbers, and
    /// borders are found in short numbers.
    pub twice: bool,
}

/// What colour a biome gives.
pub trait Palette {
    /// Which of them it is.
    fn number(&self) -> u8;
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
    /// Layers that were blended as a whole, by palette and height.
    layers: Vec<(u8, i32, Layer)>,
}

/// The colours of a layer of the section and two blocks more on every side.
type Layer = [u32; BLENDED * BLENDED];
const BLENDED: usize = 20;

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
            layers: Vec::new(),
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
        self.layers.clear();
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
        self.layers.clear();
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
        let reach = AROUND as i32;
        let inside = |i: i32| i - radius >= -reach && i + radius < 16 + reach;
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
        if blend.twice {
            return self.blended_twice(blend, origin, [x, y, z], palette);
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

    fn blended_twice(
        &mut self,
        blend: &Blend,
        origin: [i32; 3],
        [x, y, z]: [i32; 3],
        palette: &mut dyn Palette,
    ) -> Option<u32> {
        let [to_x, to_z] = [x, z].map(|i| usize::try_from(i + 2).ok().filter(|&i| i < BLENDED));
        let to = to_z? * BLENDED + to_x?;
        let kind = palette.number();
        let known = self.layers.iter().find(|l| (l.0, l.1) == (kind, y));
        if let Some((_, _, layer)) = known {
            return Some(layer[to]);
        }
        let more = blend.radius + 2;
        let wide = BLENDED + 2 * blend.radius as usize;
        let mut colors = Vec::with_capacity(wide * wide);
        for z in -more..16 + more {
            for x in -more..16 + more {
                let biome = self.block(blend, origin, [x, y, z]);
                let place = [origin[0] + x, origin[1] + y, origin[2] + z];
                let even = palette.even(biome);
                colors.push(even.unwrap_or_else(|| palette.at(biome, place)));
            }
        }
        let layer = if blend.radius == 0 {
            colors
        } else {
            let rows = averages(&colors, wide, blend.radius as usize);
            averages(&rows, wide, blend.radius as usize)
        };
        let layer: Layer = layer.try_into().ok()?;
        self.layers.push((kind, y, layer));
        Some(layer[to])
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
        let at = (((y + 1) as usize * ROW) + z as usize + AROUND) * ROW + x as usize + AROUND;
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
            let to = self.moved[cell];
            let far = if blend.twice {
                let far = [0, 1, 2].map(|i| part[i] as f32 - by[i] as f32 + short(to[i]));
                f64::from(far[0] * far[0] + far[1] * far[1] + far[2] * far[2])
            } else {
                let far = |i: usize| {
                    let far = part[i] - by[i] as f64 + to[i];
                    far * far
                };
                far(2) + far(1) + far(0)
            };
            if least > far {
                least = far;
                best = cell;
            }
        }
        self.blocks[at] = self.cells[best];
        self.cells[best]
    }
}

/// How far a quarter is moved, as it comes out in short numbers.
fn short(to: f64) -> f32 {
    (to / 0.9 * 1024.0).round() as f32 * (1.0 / 1024.0) * 0.9
}

/// The mean of every place and those beside it in its row. What comes out lies in columns.
fn averages(colors: &[u32], wide: usize, radius: usize) -> Vec<u32> {
    let high = colors.len() / wide;
    let size = radius * 2 + 1;
    let part = (16_777_216.0 / size as f64).ceil() as u32;
    let mut means = Vec::with_capacity((wide - 2 * radius) * high);
    for x in 0..wide - 2 * radius {
        for row in colors.chunks_exact(wide) {
            let near = &row[x..x + size];
            means.push([0, 8, 16].into_iter().fold(0xFF00_0000, |all, by| {
                let sum: u32 = near.iter().map(|color| color >> by & 0xFF).sum();
                all | (sum.wrapping_mul(part) >> 24) << by
            }));
        }
    }
    means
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
