//! Light that every corner takes from the 27 blocks around it, by where it lies between them.

use crate::build::{Block, brighter, parts_of};
use crate::catalog::{Catalog, Face, PASSES, RARE, SHADE};
use crate::{Lighting, STEP, Section};

/// One number for each corner of a face.
type Four = [f32; 4];

#[inline(always)]
fn four(each: impl FnMut(usize) -> f32) -> Four {
    std::array::from_fn(each)
}

/// How many pairs of a corner of the block and an axis along which light comes to it there are.
const WAYS: usize = 24;

/// The four of the 27 blocks that meet on each way: the one that touches the block, the two beside
/// it and the one behind them.
const MEET: [[u8; 4]; WAYS] = {
    const PARTS: [u8; 3] = [9, 3, 1];
    // The order of the game: depth before height on x, width first on y, height first on z.
    const BESIDE: [[usize; 2]; 3] = [[2, 1], [0, 2], [1, 0]];
    let mut meet = [[0; 4]; WAYS];
    let mut way = 0;
    while way < WAYS {
        let (corner, axis) = (way / 3, way % 3);
        let mut far = [0; 3];
        let mut i = 0;
        while i < 3 {
            // From the middle to one end or the other.
            far[i] = if corner >> (2 - i) & 1 == 1 {
                PARTS[i]
            } else {
                0u8.wrapping_sub(PARTS[i])
            };
            i += 1;
        }
        let [first, second] = BESIDE[axis];
        let touch = 13u8.wrapping_add(far[axis]);
        meet[way] = [
            touch,
            touch.wrapping_add(far[first]),
            touch.wrapping_add(far[second]),
            touch.wrapping_add(far[first]).wrapping_add(far[second]),
        ];
        way += 1;
    }
    meet
};

/// The light around one block.
pub(crate) struct Room {
    /// The brightness of the 27 blocks, by width, height and depth.
    shade: [f32; 27],
    /// What comes on each way: block light, then sky.
    light: [[f32; WAYS]; 2],
}

/// The light of a place as the block that lies there says it: block light below, sky above it.
#[inline(always)]
fn lamp(catalog: &Catalog, section: &Section<'_>, at: usize, tell: u32) -> u32 {
    if tell & RARE == 0 {
        return tell >> 4 & 15 | tell >> 12 & 0xF00;
    }
    let state = |at: usize| &catalog.states[section.cells[at] as usize];
    let light = |at: usize, glow: u8| {
        let light = section.light[at];
        u32::from((light & 15).max(glow)) | u32::from(light >> 4) << 8
    };
    let later = catalog.rules.lighting == Lighting::Space { later: true };
    if later && state(at).fluid.is_some() {
        // A fluid is as bright as what lies above it, and does not say that it glows.
        let (own, above) = (light(at, 0), light(at.wrapping_add_signed(STEP[1]), 0));
        return (own & 0xFF).max(above & 0xFF) | (own >> 8).max(above >> 8) << 8;
    }
    let own = light(at, state(at).emission);
    if own == 0 && state(at).slab {
        let below = at.wrapping_add_signed(STEP[0]);
        return light(below, state(below).emission);
    }
    own
}

/// What the blocks of every way give together, for one kind of light.
#[inline(always)]
fn meet(mut light: [[u8; WAYS]; 4], dark: &[[bool; WAYS]; 4]) -> [f32; WAYS] {
    let less = |a: u8, b: u8| a.max(b).saturating_sub(1);
    for way in 0..WAYS {
        let [touch, first, second, last] = light.each_ref().map(|l| l[way]);
        let fill = |own: u8, i: usize, other: u8| {
            if (own == 0) & dark[i][way] {
                other
            } else {
                own
            }
        };
        let touch = fill(touch, 0, less(first, second));
        let first = fill(first, 1, touch.saturating_sub(1));
        let second = fill(second, 2, touch.saturating_sub(1));
        let last = fill(last, 3, less(first, second));
        light[0][way] = touch + first + second + last;
    }
    light[0].map(|sum| f32::from(sum) * 32.0 / 262_140.0)
}

impl Room {
    pub(crate) fn new(
        catalog: &Catalog,
        section: &Section<'_>,
        tells: &[u32],
        at: usize,
        later: bool,
    ) -> Self {
        const PASS: u32 = 0x1_0000;
        let mut shade = [0.0; 27];
        let mut cells = [0u32; 27];
        for x in 0..3 {
            for y in 0..3 {
                for z in 0..3 {
                    let near = at + x + y * 400 + z * 20 - 421;
                    let tell = tells[near];
                    let to = x * 9 + y * 3 + z;
                    shade[to] = catalog.levels[(tell & SHADE) as usize];
                    let passes = if tell & PASSES != 0 { PASS } else { 0 };
                    cells[to] = lamp(catalog, section, near, tell) | passes;
                }
            }
        }
        // Its own light goes out through the sides that it does not close.
        let own = cells[13];
        let closed = catalog.states[section.cells[at] as usize].closed;
        for (side, place) in [10, 16, 12, 14, 4, 22].into_iter().enumerate() {
            if closed >> side & 1 == 0 {
                let near = cells[place];
                let block = (near & 0xFF).max((own & 0xFF).saturating_sub(1));
                let sky = (near >> 8 & 0xFF).max((own >> 8 & 0xFF).saturating_sub(1));
                cells[place] = near & PASS | sky << 8 | block;
            }
        }
        let mut each = [[0u32; WAYS]; 4];
        for (way, [touch, first, second, last]) in MEET.into_iter().enumerate() {
            let [touch, first, second, last] =
                [touch, first, second, last].map(|i| cells[i as usize % 27]);
            // The first version looks twice at the same neighbour on the last axis.
            let open = if way % 3 == 2 && !later {
                first
            } else {
                first | second
            };
            each[0][way] = touch;
            each[1][way] = first;
            each[2][way] = second;
            each[3][way] = if open & PASS != 0 { last } else { touch };
        }
        let dark = each.map(|each| each.map(|cell| !later | (cell & PASS == 0)));
        Self {
            shade,
            light: [0, 8].map(|kind| meet(each.map(|e| e.map(|c| (c >> kind) as u8)), &dark)),
        }
    }

    #[inline(always)]
    fn light(&self, spot: &Spot) -> [Four; 2] {
        self.light.map(|light| {
            let mut sum = [0.0; 4];
            for (light, weight) in light.iter().zip(&spot.weights) {
                sum = four(|i| sum[i] + weight[i] * light);
            }
            four(|i| (sum[i] / spot.whole[i]).clamp(0.0, 0.007_324_330_5))
        })
    }

    #[inline(always)]
    fn shade(&self, spot: &Spot) -> Four {
        let mut sum = [0.0; 4];
        for end in 0..8usize {
            let (x, y, z) = (end >> 2, end >> 1 & 1, end & 1);
            let by = x * 9 + y * 3 + z;
            let shade = spot.from.map(|from| self.shade[(from as usize + by) % 27]);
            let [x, y, z] = [&spot.parts[x][0], &spot.parts[y][1], &spot.parts[z][2]];
            sum = four(|i| sum[i] + shade[i] * x[i] * y[i] * z[i]);
        }
        sum.map(|sum| sum.clamp(0.0, 1.0))
    }
}

/// What the light of a face needs to know of where its corners lie.
#[derive(Clone)]
pub(crate) struct Spot {
    /// How much each corner takes on every way, and all of that together.
    weights: [Four; WAYS],
    whole: Four,
    /// The first of the eight blocks that shade each corner, and how near it is to both ends.
    from: [u8; 4],
    parts: [[Four; 3]; 2],
    /// The shade of its direction.
    turned: Four,
    /// The side that each corner looks at, and whether it lies on it.
    looks: [Option<u8>; 4],
    outside: [bool; 4],
}

/// Stands for the direction of corners that don't say theirs.
pub const NO_DIRECTION: u32 = 1 << 24;

/// The direction of a face, by where its corners lie.
fn across(words: &[[u32; 8]; 4]) -> [f32; 3] {
    let between = |from: usize, to: usize| -> [f32; 3] {
        std::array::from_fn(|axis| {
            f32::from_bits(words[to][axis]) - f32::from_bits(words[from][axis])
        })
    };
    let (a, b) = (between(0, 2), between(1, 3));
    let turned = [
        a[1] * b[2] - a[2] * b[1],
        b[0] * a[2] - b[2] * a[0],
        a[0] * b[1] - a[1] * b[0],
    ];
    let [x, y, z] = turned;
    let long = (1.0 / f64::from(x * x + y * y + z * z).sqrt()) as f32;
    turned.map(|part| part * long)
}

/// Keeps a place inside what the 27 blocks can light.
fn inside(place: [f32; 3], later: bool) -> [f32; 3] {
    const SIDE: f32 = 1.9999;
    const INSIDE: f32 = 1.0001;
    let [mut x, mut y, mut z] = place.map(|part| part * 2.0);
    let length = x * x + y * y + z * z;
    if length > 5.98 {
        let scale = f64::from(5.98 / length).sqrt() as f32;
        (x, y, z) = (x * scale, y * scale, z * scale);
    }
    // The first version forgets the sign.
    let end = |part: f32| if part < 0.0 && later { -SIDE } else { SIDE };
    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
    if ax > SIDE && ay <= INSIDE && az <= INSIDE {
        x = end(x);
    } else if ay > SIDE && az <= INSIDE && ax <= INSIDE {
        y = end(y);
    } else if az > SIDE && ax <= INSIDE && ay <= INSIDE {
        z = end(z);
    }
    let (ax, ay, az) = (x.abs(), y.abs(), z.abs());
    if ax <= INSIDE && ay + az > 2.9999 {
        let scale = 2.9999 / (ay + az);
        (y, z) = (y * scale, z * scale);
    } else if ay <= INSIDE && az + ax > 2.9999 {
        let scale = 2.9999 / (az + ax);
        (z, x) = (z * scale, x * scale);
    } else if az <= INSIDE && ax + ay > 2.9999 {
        let scale = 2.9999 / (ax + ay);
        (x, y) = (x * scale, y * scale);
    } else if ax + ay + az > 3.9999 {
        let scale = 3.9999 / (ax + ay + az);
        (x, y, z) = (x * scale, y * scale, z * scale);
    }
    [x, y, z]
}

impl Spot {
    pub(crate) fn new(words: &[[u32; 8]; 4], shift: [f32; 3], later: bool) -> Self {
        let normal: [[f32; 3]; 4] = if words[0][7] == NO_DIRECTION {
            [across(words); 4]
        } else {
            words.map(|corner| {
                std::array::from_fn(|axis| {
                    let part = f32::from((corner[7] >> (axis * 8)) as u8 as i8);
                    if later {
                        part / 127.0
                    } else {
                        part / 255.0 * 2.0
                    }
                })
            })
        };
        let place: [[f32; 3]; 4] = std::array::from_fn(|i| {
            std::array::from_fn(|axis| {
                f32::from_bits(words[i][axis]) + shift[axis] - 0.5 + normal[i][axis] * 0.5
            })
        });
        let lit = place.map(|place| inside(place, later));
        let mut weights = [[0.0; 4]; WAYS];
        let mut whole = [0.0; 4];
        for (corner, weights) in weights.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let turn = |axis: usize, end: usize| four(|i| lit[i][axis] * (1.0 - end as f32 * 2.0));
            let (x, y, z) = (
                turn(0, corner >> 2),
                turn(1, corner >> 1 & 1),
                turn(2, corner & 1),
            );
            let all = four(|i| x[i] + y[i] + z[i] + 4.0);
            let sx = four(|i| y[i] + z[i] + 3.0);
            let sy = four(|i| z[i] + x[i] + 3.0);
            let sz = four(|i| x[i] + y[i] + 3.0);
            let weigh = |a: &Four, b: &Four, c: &Four, sb: &Four, sc: &Four| {
                four(|i| (2.0 * a[i] + b[i] + c[i] + 6.0) / (all[i] * sb[i] * sc[i] * (a[i] + 2.0)))
            };
            *weights = [
                weigh(&x, &y, &z, &sy, &sz),
                weigh(&y, &z, &x, &sz, &sx),
                weigh(&z, &x, &y, &sx, &sy),
            ];
            for weight in weights {
                whole = four(|i| whole[i] + weight[i]);
            }
        }
        let near: [Four; 3] = std::array::from_fn(|axis| {
            four(|i| place[i][axis] + if place[i][axis] < 0.0 { 1.0 } else { 0.0 })
        });
        let looks = normal.map(|normal| {
            [1, 2, 0]
                .into_iter()
                .zip([0u8, 2, 4])
                .find(|&(axis, _)| normal[axis].abs() > 0.95)
                .map(|(axis, side)| side + u8::from(normal[axis] > 0.0))
        });
        Self {
            weights,
            whole,
            from: place.map(|place| {
                let end = place.map(|part| u8::from(part >= 0.0));
                end[0] * 9 + end[1] * 3 + end[2]
            }),
            parts: [near.map(|near| near.map(|part| 1.0 - part)), near],
            turned: normal
                .map(|[x, y, z]| (x * x * 0.6 + y * y * ((3.0 + y) / 4.0) + z * z * 0.8).min(1.0)),
            looks,
            outside: std::array::from_fn(|i| {
                looks[i].is_some_and(|side| {
                    let part = place[i][[1, 2, 0][side as usize / 2]];
                    if side % 2 == 0 {
                        part < -0.99
                    } else {
                        part > 0.99
                    }
                })
            }),
        }
    }
}

/// The four finished corners of a face. `flat` gives the light of a neighbour by side, or of the
/// block itself.
#[inline]
pub(crate) fn corners(
    catalog: &Catalog,
    room: Option<&Room>,
    block: &Block,
    face: &Face,
    tint: Option<u32>,
    flat: impl Fn(Option<usize>) -> u32,
) -> [[u32; 7]; 4] {
    let later = catalog.rules.lighting == Lighting::Space { later: true };
    let moved;
    let spot = if block.shift == [0.0; 3] {
        &catalog.spots[face.weights as usize]
    } else {
        moved = Spot::new(&face.words, block.shift, later);
        &moved
    };
    let (light, shade) = match room {
        Some(room) => (room.light(spot), room.shade(spot)),
        None => {
            let full = catalog.states[block.number].full;
            let light: [u32; 4] = std::array::from_fn(|i| {
                flat(
                    spot.looks[i]
                        .filter(|_| full || spot.outside[i])
                        .map(usize::from),
                )
            });
            let part = |shift: u32| light.map(|l| (l >> shift & 15) as f32 * 32.0 / 65535.0);
            ([part(4), part(20)], [1.0; 4])
        }
    };
    let light = light.map(|light| {
        light.map(|part| {
            if later {
                (part * 32767.0 + 0.5) as i32 as u32
            } else {
                (part * 65535.0 / 2.0) as i32 as u32
            }
        })
    });
    let mut color = face.words.map(|corner| corner[3] & 0xFF00_0000);
    let tint = tint.map_or([1.0; 3], parts_of);
    let half = if later { 0.5 } else { 0.0 };
    let turned = if later && face.side >> 4 != 6 {
        spot.turned
    } else {
        [1.0; 4]
    };
    for (i, tint) in tint.into_iter().enumerate() {
        let paint = four(|c| (face.words[c][3] >> (i * 8) & 0xFF) as f32 / 255.0);
        let part = four(|c| paint[c] * tint * shade[c] * turned[c] * 255.0 + half);
        for (color, part) in color.iter_mut().zip(part) {
            *color |= (part as i32 as u32 & 0xFF) << (i * 8);
        }
    }
    std::array::from_fn(|i| {
        let corner = &face.words[i];
        let at = |axis: usize| {
            (block.place[axis] as f32 + (f32::from_bits(corner[axis]) + block.shift[axis]))
                .to_bits()
        };
        [
            at(0),
            at(1),
            at(2),
            color[i],
            corner[4],
            corner[5],
            brighter(light[1][i] << 16 | light[0][i], corner[6]),
        ]
    })
}
