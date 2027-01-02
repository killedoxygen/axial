//! The ground that structures want around them.

use crate::cells::Ground;
use crate::noise::lerp;
use std::sync::OnceLock;

/// How the land follows a structure.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Blend {
    Bury,
    Thin,
    Box,
    /// Closed on all sides.
    Inside,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Piece {
    pub from: [i32; 3],
    pub to: [i32; 3],
    pub blend: Blend,
    /// How far its floor lies above its lowest block.
    pub floor: i32,
}

/// What stands in and around a chunk.
#[derive(Default, Debug)]
pub struct Structures {
    pub pieces: Vec<Piece>,
    /// Where two pieces meet on the ground.
    pub joints: Vec<[i32; 3]>,
}

const REACH: i32 = 12;
const WIDE: usize = 24;

fn kernel() -> &'static [f32] {
    static KERNEL: OnceLock<Vec<f32>> = OnceLock::new();
    KERNEL.get_or_init(|| {
        let each = (0..WIDE * WIDE * WIDE).map(|i| {
            let [z, x, y] = [i / WIDE / WIDE, i / WIDE % WIDE, i % WIDE];
            let [x, y, z] = [x, y, z].map(|i| f64::from(i as i32 - REACH));
            let y = y + 0.5;
            std::f64::consts::E.powf(-(x * x + y * y + z * z) / 16.0) as f32
        });
        each.collect()
    })
}

/// The quick and rough root of the game.
fn one_over_root(x: f64) -> f64 {
    let half = 0.5 * x;
    let guess = f64::from_bits((6_910_469_410_427_058_090 - (x.to_bits() as i64 >> 1)) as u64);
    guess * (1.5 - half * guess * guess)
}

fn beard(x: i32, y: i32, z: i32, above: i32) -> f64 {
    let [i, j, k] = [x, y, z].map(|i| i + REACH);
    if [i, j, k].iter().any(|i| !(0..WIDE as i32).contains(i)) {
        return 0.0;
    }
    let height = f64::from(above) + 0.5;
    let (a, b) = (f64::from(x), f64::from(z));
    let away = a * a + height * height + b * b;
    let pull = -height * one_over_root(away / 2.0) / 2.0;
    pull * f64::from(kernel()[(k as usize * WIDE + i as usize) * WIDE + j as usize])
}

fn bury(x: f64, y: f64, z: f64) -> f64 {
    let part = ((x * x + y * y + z * z).sqrt() - 0.0) / (6.0 - 0.0);
    if part < 0.0 {
        1.0
    } else if part > 1.0 {
        0.0
    } else {
        lerp(part, 1.0, 0.0)
    }
}

impl Ground for Structures {
    fn touches(&self, from: [i32; 3], to: [i32; 3]) -> bool {
        // Nothing reaches further than the kernel, and burying ends after twelve blocks too.
        let reach = REACH + 1;
        let near = |low: [i32; 3], high: [i32; 3]| {
            (0..3).all(|i| from[i] <= high[i] + reach && to[i] >= low[i] - reach)
        };
        let pieces = self.pieces.iter().any(|piece| {
            let floor = piece.from[1] + piece.floor;
            let mut low = piece.from;
            let mut high = piece.to;
            low[1] = low[1].min(floor);
            high[1] = high[1].max(floor);
            near(low, high)
        });
        pieces || self.joints.iter().any(|joint| near(*joint, *joint))
    }

    fn at(&self, [x, y, z]: [i32; 3]) -> f64 {
        let mut sum = 0.0;
        for piece in &self.pieces {
            let beside = |i: usize, at: i32| 0.max(piece.from[i] - at).max(at - piece.to[i]);
            let (a, b) = (beside(0, x), beside(2, z));
            let floor = piece.from[1] + piece.floor;
            let above = y - floor;
            let out = |low: i32| 0.max(low - y).max(y - piece.to[1]);
            sum += match piece.blend {
                Blend::Bury => bury(f64::from(a), f64::from(above) / 2.0, f64::from(b)),
                Blend::Thin => beard(a, above, b, above) * 0.8,
                Blend::Box => beard(a, out(floor), b, above) * 0.8,
                Blend::Inside => {
                    let [a, out, b] = [a, out(piece.from[1]), b].map(|i| f64::from(i) / 2.0);
                    bury(a, out, b) * 0.8
                }
            };
        }
        for joint in &self.joints {
            let above = y - joint[1];
            sum += beard(x - joint[0], above, z - joint[2], above) * 0.4;
        }
        sum
    }
}
