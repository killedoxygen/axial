//! Noise, in the same steps and the same order as the game: the last bit decides where a block is.

/// The directions of the game. The last four repeat.
const LEANS: [[f64; 3]; 16] = [
    [1., 1., 0.],
    [-1., 1., 0.],
    [1., -1., 0.],
    [-1., -1., 0.],
    [1., 0., 1.],
    [-1., 0., 1.],
    [1., 0., -1.],
    [-1., 0., -1.],
    [0., 1., 1.],
    [0., -1., 1.],
    [0., 1., -1.],
    [0., -1., -1.],
    [1., 1., 0.],
    [0., -1., 1.],
    [-1., 1., 0.],
    [0., -1., -1.],
];

pub(crate) fn lerp(part: f64, from: f64, to: f64) -> f64 {
    from + part * (to - from)
}

fn smooth(x: f64) -> f64 {
    x * x * x * (x * (x * 6.0 - 15.0) + 10.0)
}

/// Keeps far places precise.
pub(crate) fn wrap(x: f64) -> f64 {
    x - (x / 33_554_432.0 + 0.5).floor() * 33_554_432.0
}

/// One layer of noise.
#[derive(Clone, PartialEq)]
pub struct Layer {
    pub(crate) spots: Box<[u8; 256]>,
    pub(crate) at: [f64; 3],
}

/// How the oldest noise of the game blurs height.
#[derive(Clone, Copy)]
pub(crate) struct Smear(f64);

/// A layer above one place of the ground.
struct Above {
    near: usize,
    far: usize,
    z: usize,
    parts: [f64; 2],
    smooth: [f64; 2],
}

/// The eight corners around a height: what doesn't change with it.
struct Corners {
    x: [[f64; 4]; 2],
    y: [[f64; 4]; 2],
    z: [[f64; 4]; 2],
}

impl Layer {
    pub fn new(spots: [u8; 256], at: [f64; 3]) -> Self {
        Self {
            spots: Box::new(spots),
            at,
        }
    }

    fn spot(&self, at: usize) -> usize {
        usize::from(self.spots[at & 255])
    }

    fn above(&self, x: f64, z: f64) -> Above {
        let (x, z) = (x + self.at[0], z + self.at[2]);
        let (left, back) = (x.floor(), z.floor());
        let (a, b) = (x - left, z - back);
        let place = left as i64 as usize;
        Above {
            near: self.spot(place),
            far: self.spot(place.wrapping_add(1)),
            z: back as i64 as usize,
            parts: [a, b],
            smooth: [smooth(a), smooth(b)],
        }
    }

    fn corners(&self, above: &Above, y: usize) -> Corners {
        let mut all = Corners {
            x: [[0.0; 4]; 2],
            y: [[0.0; 4]; 2],
            z: [[0.0; 4]; 2],
        };
        let [a, b] = above.parts;
        for (side, start) in [above.near, above.far].into_iter().enumerate() {
            let low = self.spot(start.wrapping_add(y));
            let high = self.spot(start.wrapping_add(y).wrapping_add(1));
            let x = a - side as f64;
            for corner in 0..4 {
                let from = if corner & 1 == 0 { low } else { high };
                let behind = corner >> 1;
                let lean = &LEANS[self.spot(from.wrapping_add(above.z).wrapping_add(behind)) & 15];
                all.x[side][corner] = lean[0] * x;
                all.y[side][corner] = lean[1];
                all.z[side][corner] = lean[2] * (b - behind as f64);
            }
        }
        all
    }

    /// Adds this layer, times `strength` and `share`, for heights above one place. Places are
    /// wrapped already.
    fn add(
        &self,
        [x, z]: [f64; 2],
        heights: &[f64],
        smear: Option<Smear>,
        strength: f64,
        share: f64,
        into: &mut [f64],
    ) {
        let above = self.above(x, z);
        let mut last = i64::MIN;
        let mut corners = self.corners(&above, 0);
        for (into, &height) in into.iter_mut().zip(heights) {
            let y = wrap(height) + self.at[1];
            let down = y.floor();
            let part = y - down;
            if down as i64 != last {
                last = down as i64;
                corners = self.corners(&above, last as usize);
            }
            let used = match smear {
                Some(Smear(step)) => {
                    let most = if height >= 0.0 && height < part {
                        height
                    } else {
                        part
                    };
                    part - (most / step + f64::from(1.0e-7_f32)).floor() * step
                }
                None => part,
            };
            *into += strength * corners.at(used, smooth(part), above.smooth) * share;
        }
    }
}

impl Corners {
    #[inline(always)]
    fn at(&self, y: f64, smooth_y: f64, [smooth_x, smooth_z]: [f64; 2]) -> f64 {
        let heights = [y, y - 1.0, y, y - 1.0];
        let side = |side: usize| -> [f64; 4] {
            std::array::from_fn(|i| {
                self.x[side][i] + self.y[side][i] * heights[i] + self.z[side][i]
            })
        };
        let (near, far) = (side(0), side(1));
        let row: [f64; 4] = std::array::from_fn(|i| near[i] + smooth_x * (far[i] - near[i]));
        let front = lerp(smooth_y, row[0], row[1]);
        let back = lerp(smooth_y, row[2], row[3]);
        lerp(smooth_z, front, back)
    }
}

/// Layers on top of each other, each twice as fine as the one before.
#[derive(Clone, PartialEq)]
pub struct Stack {
    /// Each with its strength.
    pub(crate) layers: Vec<Option<(Layer, f64)>>,
    /// Of the first layer: its scale and its share.
    pub(crate) first: (f64, f64),
}

impl Stack {
    pub fn new(layers: Vec<Option<(Layer, f64)>>, scale: f64, share: f64) -> Self {
        Self {
            layers,
            first: (scale, share),
        }
    }

    fn add(&self, [x, z]: [f64; 2], stretch: f64, heights: &[f64], room: &mut Room) {
        let (mut scale, mut share) = self.first;
        for layer in &self.layers {
            if let Some((layer, strength)) = layer {
                room.scaled.clear();
                let heights = heights.iter().map(|y| y * stretch * scale);
                room.scaled.extend(heights);
                let (x, z) = (wrap(x * scale), wrap(z * scale));
                layer.add([x, z], &room.scaled, None, *strength, share, &mut room.sum);
            }
            scale *= 2.0;
            share /= 2.0;
        }
    }
}

/// Room that sums need in between.
#[derive(Default)]
pub(crate) struct Room {
    scaled: Vec<f64>,
    sum: Vec<f64>,
}

/// Two stacks that hide each other's pattern.
#[derive(Clone, PartialEq)]
pub struct Noise {
    pub first: Stack,
    pub second: Stack,
    pub strength: f64,
}

/// How far the second stack is stretched.
const STRETCH: f64 = 1.018_126_888_217_522_7;

impl Noise {
    /// Its values at some heights above one place.
    pub(crate) fn column(
        &self,
        at: [f64; 2],
        heights: &[f64],
        room: &mut Room,
        into: &mut Vec<f64>,
    ) {
        room.sum.clear();
        room.sum.resize(heights.len(), 0.0);
        self.first.add(at, 1.0, heights, room);
        into.clear();
        into.extend_from_slice(&room.sum);
        room.sum.fill(0.0);
        self.second
            .add(at.map(|x| x * STRETCH), STRETCH, heights, room);
        for (into, second) in into.iter_mut().zip(&room.sum) {
            *into = (*into + second) * self.strength;
        }
    }

    pub(crate) fn at(&self, [x, y, z]: [f64; 3]) -> f64 {
        let one = |stack: &Stack, x: f64, y: f64, z: f64| {
            let (mut scale, mut share) = stack.first;
            let mut sum = [0.0];
            for layer in &stack.layers {
                if let Some((layer, strength)) = layer {
                    let (x, z) = (wrap(x * scale), wrap(z * scale));
                    layer.add([x, z], &[y * scale], None, *strength, share, &mut sum);
                }
                scale *= 2.0;
                share /= 2.0;
            }
            sum[0]
        };
        let near = one(&self.first, x, y, z);
        (near + one(&self.second, x * STRETCH, y * STRETCH, z * STRETCH)) * self.strength
    }
}

/// The oldest noise of the game: two landscapes, and a third that chooses between them.
#[derive(Clone, PartialEq)]
pub struct Old {
    /// The finest layer first.
    pub low: Vec<Option<Layer>>,
    pub high: Vec<Option<Layer>>,
    pub choice: Vec<Option<Layer>>,
    pub scale: [f64; 2],
    pub factor: [f64; 2],
    pub smear: f64,
}

/// Room for a column of the oldest noise.
#[derive(Default)]
pub(crate) struct OldRoom {
    heights: Vec<i32>,
    pub(crate) found: Vec<f64>,
    scaled: Vec<f64>,
    /// The heights that need a landscape, and what its layers add up to there.
    some: [Vec<usize>; 2],
    sums: [Vec<f64>; 2],
}

impl Old {
    /// The noise at some heights above one place.
    pub(crate) fn column(
        &self,
        at: [i32; 2],
        heights: impl Iterator<Item = i32>,
        room: &mut OldRoom,
    ) {
        let [across, up] = self.scale;
        let [x, z] = at.map(|at| f64::from(at) * across);
        room.heights.clear();
        room.heights.extend(heights);
        room.found.clear();
        room.found.resize(room.heights.len(), 0.0);
        let smear = up * self.smear;
        // First the noise that chooses between both landscapes: mostly only one is needed.
        for (i, layer) in self.choice.iter().enumerate() {
            let Some(layer) = layer else { continue };
            let size = 1.0 / f64::from(1u32 << i);
            let heights = room.heights.iter();
            let heights = heights.map(|&y| f64::from(y) * up / self.factor[1] * size);
            room.scaled.clear();
            room.scaled.extend(heights);
            let [x, z] = [x, z].map(|x| wrap(x / self.factor[0] * size));
            let smear = Some(Smear(smear / self.factor[1] * size));
            layer.add(
                [x, z],
                &room.scaled,
                smear,
                1.0,
                1.0 / size,
                &mut room.found,
            );
        }
        for side in 0..2 {
            let (some, sums) = (&mut room.some[side], &mut room.sums[side]);
            some.clear();
            some.extend((0..room.heights.len()).filter(|&i| {
                let choice = (room.found[i] / 10.0 + 1.0) / 2.0;
                if side == 0 {
                    choice < 1.0
                } else {
                    choice > 0.0
                }
            }));
            sums.clear();
            sums.resize(some.len(), 0.0);
            if some.is_empty() {
                continue;
            }
            let layers = [&self.low, &self.high][side];
            for (i, layer) in layers.iter().enumerate() {
                let Some(layer) = layer else { continue };
                let size = 1.0 / f64::from(1u32 << i);
                let heights = some.iter().map(|&i| f64::from(room.heights[i]) * up * size);
                room.scaled.clear();
                room.scaled.extend(heights);
                let [x, z] = [x, z].map(|x| wrap(x * size));
                let smear = Some(Smear(smear * size));
                layer.add([x, z], &room.scaled, smear, 1.0, 1.0 / size, sums);
            }
        }
        let [mut low, mut high] = room.sums.each_ref().map(|sums| sums.iter());
        let mut next = |side: usize| {
            let sums = if side == 0 { &mut low } else { &mut high };
            sums.next().map_or(0.0, |sum| sum / 512.0)
        };
        for found in &mut room.found {
            let choice = (*found / 10.0 + 1.0) / 2.0;
            let low = if choice < 1.0 { next(0) } else { 0.0 };
            let high = if choice > 0.0 { next(1) } else { 0.0 };
            let value = if choice < 0.0 {
                low
            } else if choice > 1.0 {
                high
            } else {
                lerp(choice, low, high)
            };
            *found = value / 128.0;
        }
    }
}

/// The noise behind the islands of the End.
#[derive(Clone, PartialEq)]
pub struct Islands(pub Box<[u8; 256]>);

impl Islands {
    fn spot(&self, at: i32) -> i32 {
        i32::from(self.0[(at & 255) as usize])
    }

    fn corner(lean: i32, x: f64, y: f64) -> f64 {
        let left = 0.5 - x * x - y * y - 0.0 * 0.0;
        if left < 0.0 {
            return 0.0;
        }
        let left = left * left;
        let lean = &LEANS[lean as usize];
        left * left * (lean[0] * x + lean[1] * y + lean[2] * 0.0)
    }

    fn flat(&self, x: f64, y: f64) -> f64 {
        let root = 3.0_f64.sqrt();
        let (skew, back) = (0.5 * (root - 1.0), (3.0 - root) / 6.0);
        let lean = (x + y) * skew;
        let (left, down) = ((x + lean).floor() as i32, (y + lean).floor() as i32);
        let shift = f64::from(left.wrapping_add(down)) * back;
        let (x, y) = (x - (f64::from(left) - shift), y - (f64::from(down) - shift));
        let (i, j) = if x > y { (1, 0) } else { (0, 1) };
        let (x1, y1) = (x - f64::from(i) + back, y - f64::from(j) + back);
        let (x2, y2) = (x - 1.0 + 2.0 * back, y - 1.0 + 2.0 * back);
        let (left, down) = (left & 255, down & 255);
        let a = self.spot(left + self.spot(down)) % 12;
        let b = self.spot(left + i + self.spot(down + j)) % 12;
        let c = self.spot(left + 1 + self.spot(down + 1)) % 12;
        70.0 * (Self::corner(a, x, y) + Self::corner(b, x1, y1) + Self::corner(c, x2, y2))
    }

    pub(crate) fn at(&self, x: i32, z: i32) -> f64 {
        let (x, z) = (x / 8, z / 8);
        let (half_x, half_z, odd_x, odd_z) = (x / 2, z / 2, x % 2, z % 2);
        let away = (x.wrapping_mul(x).wrapping_add(z.wrapping_mul(z))) as f32;
        let mut most = (100.0 - away.sqrt() * 8.0).clamp(-100.0, 80.0);
        for i in -12..=12 {
            for j in -12..=12 {
                let (far_x, far_z) = (i64::from(half_x + i), i64::from(half_z + j));
                if far_x * far_x + far_z * far_z <= 4096
                    || self.flat(far_x as f64, far_z as f64) >= f64::from(-0.9_f32)
                {
                    continue;
                }
                let size = ((far_x as f32).abs() * 3439.0 + (far_z as f32).abs() * 147.0) % 13.0;
                let (a, b) = ((odd_x - i * 2) as f32, (odd_z - j * 2) as f32);
                let high = 100.0 - (a * a + b * b).sqrt() * (size + 9.0);
                most = most.max(high.clamp(-100.0, 80.0));
            }
        }
        (f64::from(most) - 8.0) / 128.0
    }
}
