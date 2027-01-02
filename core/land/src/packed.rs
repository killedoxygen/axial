//! The same faces for a renderer that packs a corner into twenty bytes, lights every corner by its
//! own place and blends colours between blocks.

use crate::build::{Block, Work, brighter};
use crate::catalog::{AT_WALL, Catalog, FLAT, Face, GLOWS, LEVEL, NO_TINT, PARTIAL, Packed, Quad};
use crate::light::{Corners, LIGHT, corners};
use crate::{DOWN, EAST, Layout, Mesh, NORTH, Packing, SOUTH, Slopes, UP, WEST, step};

/// Faces lie in lists by what shines through them and by where they look: east, up, south, west,
/// down, north and elsewhere.
pub const PASSES: usize = 3;
pub const FACINGS: usize = 7;
const THROUGH: u8 = 2;
const ELSEWHERE: u8 = 6;
const FACING: [u8; 6] = [4, 1, 5, 2, 3, 0];
/// Where the direction of a side lies in a packed one.
const SHIFT: [u32; 6] = [8, 8, 16, 16, 0, 0];

/// The numbers of one face.
pub const FACE: usize = 20;

/// A face that shines through, which is sorted before it is packed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Loose {
    pub place: [[f32; 3]; 4],
    pub color: [u32; 4],
    pub shade: [f32; 4],
    pub picture: [[f32; 2]; 4],
    pub light: [u32; 4],
    pub normal: u32,
    pub facing: u8,
    /// What its corners say about the way in which it is drawn.
    pub bits: u8,
    /// One more than the number of its picture if that moves. The section shows it only once
    /// somebody took this face.
    pub moves: u32,
}

/// How a corner that looks nowhere straight takes its light from up to three sides.
pub(crate) type Bent = [[Option<Toward>; 3]; 4];

#[derive(Clone, Copy, Debug)]
pub(crate) struct Toward {
    side: usize,
    part: f32,
    depth: f32,
    weights: [f32; 4],
    shade: f32,
}

const NEAR: f32 = 1.0E-5;

fn same(a: f32, b: f32) -> bool {
    (b - a).abs() < NEAR
}

/// How much of each of the four lights around a side a corner has.
fn weights(side: usize, [x, y, z]: [f32; 3]) -> [f32; 4] {
    let (u, v) = match side {
        DOWN => (z, 1.0 - x),
        UP => (z, x),
        NORTH => (1.0 - x, y),
        SOUTH => (1.0 - x, y),
        WEST => (z, y),
        _ => (z, 1.0 - y),
    };
    let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let (nu, nv) = (1.0 - u, 1.0 - v);
    if side == SOUTH {
        [v * u, nv * u, nv * nu, v * nu]
    } else {
        [v * u, v * nu, nv * nu, nv * u]
    }
}

/// How far a corner lies behind a side.
fn depth(side: usize, place: [f32; 3]) -> f32 {
    let along = place[[1, 1, 2, 2, 0, 0][side]].clamp(0.0, 1.0);
    if side.is_multiple_of(2) {
        along
    } else {
        1.0 - along
    }
}

fn pack_normal(normal: [f32; 3]) -> u32 {
    let part = |axis: usize| (normal[axis].clamp(-1.0, 1.0) * 127.0) as i32 as u32 & 0xFF;
    part(0) | part(1) << 8 | part(2) << 16
}

fn unpack_normal(normal: u32) -> [f32; 3] {
    [0, 8, 16].map(|by| f32::from((normal >> by) as u8 as i8) * 0.007_874_016)
}

/// Where a face looks that has its corners at these places.
pub(crate) fn normal(place: &[[f32; 3]; 4]) -> u32 {
    let across = |from: usize, to: usize| -> [f32; 3] {
        std::array::from_fn(|axis| place[to][axis] - place[from][axis])
    };
    let (a, b) = (across(0, 2), across(1, 3));
    let normal = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let square = normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2];
    let length = f64::from(square).sqrt() as f32;
    pack_normal(if length != 0.0 && length != 1.0 {
        normal.map(|part| part / length)
    } else {
        normal
    })
}

fn facing(normal: u32) -> u8 {
    let normal = unpack_normal(normal);
    const SIDES: [[f32; 3]; 6] = [
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, -1.0],
        [0.0, 0.0, 1.0],
        [-1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
    ];
    SIDES
        .iter()
        .position(|side| (0..3).all(|axis| same(normal[axis], side[axis])))
        .map_or(ELSEWHERE, |side| FACING[side])
}

/// The side of every part of a direction that isn't level, with the size of that part.
fn towards(normal: [f32; 3]) -> [(usize, f32); 3] {
    let side = |part: f32, low: usize, high: usize| (if part > 0.0 { high } else { low }, part);
    [
        side(normal[0], WEST, EAST),
        side(normal[1], DOWN, UP),
        side(normal[2], NORTH, SOUTH),
    ]
}

/// The same with the square of every part.
fn squared(normal: u32, shade: impl Fn(usize) -> f32) -> f32 {
    let [x, y, z] = unpack_normal(normal);
    let (down, up) = (shade(DOWN), shade(UP));
    let level = (up + down) / 2.0 + y * ((up - down) / 2.0);
    (x * x * shade(EAST) + y * y * level + z * z * shade(SOUTH)).min(1.0)
}

/// The brightness of a face by where it looks.
fn slanted(normal: u32, shade: impl Fn(usize) -> f32) -> f32 {
    let (mut sum, mut whole) = (0.0, 0.0);
    for (side, part) in towards(unpack_normal(normal)) {
        if part != 0.0 {
            sum += part.abs() * shade(side);
            whole += part.abs();
        }
    }
    sum / whole
}

/// Bends the corners of a picture a little towards its middle, so that nothing of its neighbours
/// shows.
fn picture(at: [[f32; 2]; 4]) -> [u32; 4] {
    let middle = |axis: usize| (at[0][axis] + at[1][axis] + at[2][axis] + at[3][axis]) * 0.25;
    let middle = [middle(0), middle(1)];
    at.map(|corner| {
        let part = |axis: usize| {
            let x = corner[axis];
            let (by, sign) = if x < middle[axis] {
                (1, 0)
            } else {
                (-1, 0x8000)
            };
            let whole = (f64::from(x * 32768.0) + 0.5).floor() as i32 + by;
            whole as u32 & 0x7FFF | sign
        };
        part(0) | part(1) << 16
    })
}

/// The places in a picture as they are.
fn plain_picture(at: [[f32; 2]; 4]) -> [u32; 4] {
    at.map(|corner| {
        let [u, v] = corner.map(|x| (f64::from(x * 32768.0) + 0.5).floor() as i32 as u32 & 0xFFFF);
        u | v << 16
    })
}

/// Finds out once what this way of drawing has to know about a face.
pub(crate) fn prepare(
    quad: &Quad,
    face: &mut Face,
    (shades, slopes, layout): (&[f32; 7], Slopes, Layout),
    places: &mut Vec<[[f32; 4]; 4]>,
    bent: &mut Vec<Bent>,
) {
    let side = (face.side & 15) as usize;
    if layout == Layout::Packed(Packing::Apart) {
        for corner in &mut face.words {
            (corner[3], corner[6]) = (u32::MAX, 0);
        }
    }
    let place = face
        .words
        .map(|corner| [corner[0], corner[1], corner[2]].map(f32::from_bits));
    let own = normal(&place);
    // A model may name another side, whose brightness the whole face has.
    let own_shade = quad.shade == quad.side && !quad.even;
    let shade = |side: usize| shades[if own_shade { side } else { quad.shade.into() }];
    let parts = face
        .words
        .map(|corner| [corner[4], corner[5]].map(f32::from_bits));
    face.packed = Packed {
        picture: if layout == Layout::Packed(Packing::Short) {
            plain_picture(parts)
        } else {
            picture(parts)
        },
        normal: own,
        inner: match slopes {
            Slopes::Side => face.shade,
            Slopes::Squares if own_shade => squared(own, shade),
            _ => slanted(own, shade),
        },
        depth: depth(side, place[0]),
        moves: quad.moves.map_or(0, |number| number + 1),
        facing: facing(own),
        falls: quad.falls,
    };
    if face.flags & LEVEL != 0 {
        face.weights = places.len() as u32;
        places.push(place.map(|place| weights(side, place)));
        return;
    }
    face.weights = bent.len() as u32;
    bent.push(std::array::from_fn(|i| {
        if slopes == Slopes::Side {
            let only = Toward {
                side,
                part: 1.0,
                depth: depth(side, place[i]),
                weights: weights(side, place[i]),
                shade: face.shade,
            };
            return [Some(only), None, None];
        }
        let normal = match face.words[i][7] {
            0 => own,
            corner => corner,
        };
        towards(unpack_normal(normal)).map(|(side, part)| {
            (!same(0.0, part)).then(|| Toward {
                side,
                part: part * part,
                depth: depth(side, place[i]),
                weights: weights(side, place[i]),
                shade: shade(side),
            })
        })
    }));
}

/// Shade, sky and block light at a corner.
#[inline(always)]
fn weighed(catalog: &Catalog, near: &Corners, w: &[f32; 4]) -> [f32; 3] {
    let sum = |part: [f32; 4]| part[0] * w[0] + part[1] * w[1] + part[2] * w[2] + part[3] * w[3];
    [
        sum(near.around_shade.map(|i| catalog.corner[i as usize])),
        sum(near.around_light.map(|l| (l >> 16 & 0xFF) as f32)),
        sum(near.around_light.map(|l| (l & 0xFF) as f32)),
    ]
}

fn joined(sky: f32, block: f32) -> u32 {
    (sky as i32 as u32 & 0xFF) << 16 | block as i32 as u32 & 0xFF
}

/// Both colours as parts of one.
fn times(a: u32, b: u32) -> u32 {
    let part = |by: u32| (((a >> by & 0xFF) * (b >> by & 0xFF) + 255) >> 8 & 0xFF) << by;
    part(0) | part(8) | part(16) | part(24)
}

/// The same as another version takes them: both as parts of one, unless one of them is white.
fn taken(a: u32, b: u32) -> u32 {
    if a == u32::MAX {
        return b;
    }
    if b == u32::MAX {
        return a;
    }
    let part = |by: u32| {
        let [a, b] = [a, b].map(|color| (color >> by & 0xFF) as f32 / 255.0);
        ((a * b * 255.0) as i32 as u32 & 0xFF) << by
    };
    part(0) | part(8) | part(16) | part(24)
}

/// A colour between two, where `part` says how much there is of the first one.
fn mixed(a: u32, b: u32, part: f32) -> u32 {
    if a == b {
        return a;
    }
    let part = (256.0 * part) as i32 as u32;
    let mix = |by: u32| {
        let sum = (a >> by & 0xFF) * part + (b >> by & 0xFF) * (256 - part);
        (sum >> 8 & 0xFF) << by
    };
    mix(0) | mix(8) | mix(16) | mix(24)
}

fn whole(part: f32) -> u32 {
    (part * 255.0) as i32 as u32 & 0xFF
}

fn swapped(color: u32) -> u32 {
    color & 0xFF00_FF00 | color >> 16 & 0xFF | (color & 0xFF) << 16
}

/// The colour between four that lie around a place.
fn between(colors: [u32; 4], x: f32, z: f32) -> u32 {
    let (x, z) = (whole(x), whole(z));
    let mix = |a: u32, b: u32, part: u32| (a * (255 - part) + b * part + 255) >> 8 & 0xFF;
    [0, 8, 16, 24].into_iter().fold(0, |all, by| {
        let [a, b, c, d] = colors.map(|color| color >> by & 0xFF);
        all | mix(mix(a, c, x), mix(b, d, x), z) << by
    })
}

impl Loose {
    /// The finished corners. `named` is what the game wants every corner to name.
    pub fn pack(&self, named: u8, packing: Packing) -> [u32; FACE] {
        finish(
            &self.place,
            &self.color,
            &self.shade,
            &if packing == Packing::Short {
                plain_picture(self.picture)
            } else {
                picture(self.picture)
            },
            &self.light,
            u32::from(self.bits) << 16 | u32::from(named) << 24,
            packing,
        )
    }

    /// The colour of a corner with its shade in it.
    pub fn shaded(&self, corner: usize) -> u32 {
        shaded(self.color[corner], self.shade[corner])
    }
}

fn shaded(color: u32, shade: f32) -> u32 {
    let by = whole(shade);
    let part = |at: u32| (((color >> at & 0xFF) * by) >> 8) << at;
    part(0) | part(8) | part(16) | color & 0xFF00_0000
}

#[inline(always)]
fn finish(
    place: &[[f32; 3]; 4],
    color: &[u32; 4],
    shade: &[f32; 4],
    picture: &[u32; 4],
    light: &[u32; 4],
    more: u32,
    packing: Packing,
) -> [u32; FACE] {
    let mut words = [0; FACE];
    if packing == Packing::Short {
        for (i, to) in words.as_chunks_mut::<5>().0.iter_mut().enumerate() {
            let [x, y, z] = place[i].map(|at| ((8.0 + at) * 2048.0) as i32 as u32 & 0xFFFF);
            *to = [
                x | y << 16,
                z | more,
                shaded(color[i], shade[i]),
                picture[i],
                light[i],
            ];
        }
        return words;
    }
    let shaded = |color: u32, by: u32| {
        let part = |at: u32| (((color >> at & 0xFF) * by + 255) >> 8 & 0xFF) << at;
        part(0) | part(8) | part(16) | color & 0xFF00_0000
    };
    for (i, to) in words.as_chunks_mut::<5>().0.iter_mut().enumerate() {
        let [x, y, z] =
            place[i].map(|at| ((8.0 + at) / 32.0 * 1_048_576.0) as i32 as u32 & 0xF_FFFF);
        let (color, by) = (color[i], whole(shade[i]));
        let step =
            |light: u32| (light + if packing == Packing::Middle { 8 } else { 0 }).clamp(8, 248);
        *to = [
            x >> 10 | y >> 10 << 10 | z >> 10 << 20,
            x & 0x3FF | (y & 0x3FF) << 10 | (z & 0x3FF) << 20,
            match packing {
                Packing::Apart => color & 0xFF_FFFF | by << 24,
                _ => shaded(color, by),
            },
            picture[i],
            step(light[i] & 0xFF) | step(light[i] >> 16 & 0xFF) << 8 | more,
        ];
    }
    words
}

/// Four corners from the first or from the second on.
fn begun<T: Copy>(corners: [T; 4], turned: bool) -> [T; 4] {
    let [a, b, c, d] = corners;
    if turned { [b, c, d, a] } else { corners }
}

/// The lights around every side of one block, as far as they were needed: first as seen from
/// outside, then as seen from inside.
#[derive(Clone, Copy, Default)]
pub(crate) struct Sides {
    known: u16,
    sides: [Corners; 12],
}

/// Whether a face may begin at another corner, so that it bends along its light.
#[derive(Clone, Copy)]
pub(crate) enum Turn<'a> {
    Never,
    Always,
    /// Only where all faces of a list take light in the same way: these are the parts of the block
    /// and the sides that are seen.
    Alike(&'a [u32], u8),
}

impl Face {
    /// A bit for the way in which it takes light.
    pub(crate) fn kind(&self) -> u8 {
        let even = self.side >> 4 == 6;
        1 << (u8::from(self.flags & FLAT != 0) | u8::from(even) << 1)
    }
}

impl Work<'_> {
    /// Whether all faces of a list in one layer take light in the same way. Those that belong to no
    /// side look at the other lists too.
    fn alike(&self, block: &Block, shapes: &[u32], sides: u8, side: usize, layer: usize) -> bool {
        let catalog = self.catalog;
        (0..7)
            .filter(|&list| list == side || side == 6 && sides >> list & 1 != 0)
            .all(|list| {
                let faces = shapes.iter().flat_map(|&shape| {
                    let ends = &catalog.shapes[shape as usize].sides;
                    &catalog.faces[ends[list] as usize..ends[list + 1] as usize]
                });
                let faces = faces.filter(|face| block.layer_of(face) == layer);
                faces.fold(0, |all, face| all | face.kind()).count_ones() <= 1
            })
    }

    /// Has to come before the faces of another block.
    pub(crate) fn other_block(&mut self) {
        self.sides.known = 0;
    }

    fn side_light(&mut self, at: usize, side: usize, outside: bool) -> &Corners {
        let slot = if outside { side } else { side + 6 };
        if self.sides.known >> slot & 1 == 0 {
            self.sides.known |= 1 << slot;
            let rules = &self.catalog.rules;
            self.sides.sides[slot] = corners(|at| self.tells[at], at, side, outside, rules);
        }
        &self.sides.sides[slot]
    }

    /// Shade and light of a corner this far behind a side.
    fn at_depth(&mut self, at: usize, side: usize, deep: f32, w: &[f32; 4]) -> (f32, u32) {
        let catalog = self.catalog;
        let [shade, sky, block] = if same(deep, 0.0) {
            weighed(catalog, self.side_light(at, side, true), w)
        } else if same(deep, 1.0) {
            weighed(catalog, self.side_light(at, side, false), w)
        } else {
            let inner = weighed(catalog, self.side_light(at, side, false), w);
            let outer = weighed(catalog, self.side_light(at, side, true), w);
            std::array::from_fn(|i| inner[i] * deep + outer[i] * (1.0 - deep))
        };
        (shade, joined(sky, block))
    }

    /// The light of a corner that looks nowhere straight.
    fn bent_light(&mut self, at: usize, corner: &[Option<Toward>; 3]) -> (f32, u32) {
        let (mut sum, mut most) = ([0f32; 3], [0f32; 3]);
        for toward in corner.iter().flatten() {
            let (side, deep) = (toward.side, toward.depth);
            let outer = *self.side_light(at, side, true);
            let inner = *self.side_light(at, side, false);
            let corner = &self.catalog.corner;
            let shade = |near: &Corners, i: usize| corner[near.around_shade[i] as usize];
            let light =
                |near: &Corners, i: usize, by: u32| (near.around_light[i] >> by & 0xFF) as f32;
            let mixed: [[f32; 3]; 4] = std::array::from_fn(|i| {
                if same(deep, 0.0) || same(deep, 1.0) {
                    let near = if same(deep, 0.0) { &outer } else { &inner };
                    return [shade(near, i), light(near, i, 16), light(near, i, 0)];
                }
                let mix = |outer: f32, inner: f32| outer * (1.0 - deep) + inner * deep;
                [
                    mix(shade(&outer, i), shade(&inner, i)),
                    mix(light(&outer, i, 16), light(&inner, i, 16)).trunc(),
                    mix(light(&outer, i, 0), light(&inner, i, 0)).trunc(),
                ]
            });
            let w = &toward.weights;
            for part in 0..3 {
                let mut of = mixed[0][part] * w[0]
                    + mixed[1][part] * w[1]
                    + mixed[2][part] * w[2]
                    + mixed[3][part] * w[3];
                if part == 0 {
                    of *= toward.shade;
                }
                sum[part] += toward.part * of;
                most[part] = most[part].max(of);
            }
        }
        let [shade, sky, block] = std::array::from_fn(|i| (sum[i] + most[i]) * 0.5);
        let step = |light: f32| light as i32 as u32 & 0xF0;
        (shade, step(sky) << 16 | step(block))
    }

    fn even_light(&self, at: usize, from: usize) -> u32 {
        if self.tells[at] & GLOWS != 0 {
            return LIGHT;
        }
        let light = self.tells[from] & LIGHT;
        if from == at {
            return light;
        }
        let own = self.catalog.states[self.section.cells[at] as usize].emission;
        light & 0xF0_0000 | (light & 0xF0).max(u32::from(own) << 4)
    }

    pub(crate) fn packed_side(
        &mut self,
        mesh: &mut Mesh,
        block: &Block,
        shape: u32,
        side: usize,
        soft: bool,
        turn: Turn<'_>,
    ) {
        let catalog = self.catalog;
        let Layout::Packed(packing) = catalog.rules.layout else {
            return;
        };
        let at = block.at;
        let ends = &catalog.shapes[shape as usize].sides;
        for face in &catalog.faces[ends[side] as usize..ends[side + 1] as usize] {
            let looks = (face.side & 15) as usize;
            let wall = face.flags & LEVEL != 0
                && (face.flags & AT_WALL != 0 || catalog.states[block.number].full);
            let (shade, light): ([f32; 4], [u32; 4]) = if !soft || face.flags & FLAT != 0 {
                let (shade, from) = if side < 6 {
                    (face.shade, step(at, side))
                } else if wall {
                    (face.shade, step(at, looks))
                } else {
                    (face.packed.inner, at)
                };
                ([shade; 4], [self.even_light(at, from); 4])
            } else if wall && face.flags & PARTIAL == 0 {
                let near = self.side_light(at, looks, true);
                let (shade, light) = (near.shade, near.light);
                (
                    shade.map(|i| catalog.corner[i as usize] * face.shade),
                    light,
                )
            } else if face.flags & LEVEL != 0 {
                let deep = if wall { 0.0 } else { face.packed.depth };
                let weights = &catalog.weights[face.weights as usize];
                let corners = weights.map(|w| self.at_depth(at, looks, deep, &w));
                (
                    corners.map(|(shade, _)| shade * face.shade),
                    corners.map(|(_, light)| light),
                )
            } else {
                let bent = &catalog.bent[face.weights as usize];
                let only = catalog.rules.slopes == Slopes::Side;
                let corners: [(f32, u32); 4] = std::array::from_fn(|i| match &bent[i] {
                    [Some(to), ..] if only => {
                        let (shade, light) = self.at_depth(at, to.side, to.depth, &to.weights);
                        (shade * to.shade, light)
                    }
                    corner => self.bent_light(at, corner),
                });
                (corners.map(|c| c.0), corners.map(|c| c.1))
            };
            let turns = match turn {
                Turn::Never => false,
                Turn::Always => true,
                Turn::Alike(shapes, sides) => {
                    self.alike(block, shapes, sides, side, block.layer_of(face))
                }
            };
            let turned = turns && {
                let (one, other) = (shade[0] + shade[2], shade[1] + shade[3]);
                one < other || one == other && light[0] + light[2] > light[1] + light[3]
            };
            let light = std::array::from_fn(|i| brighter(light[i], face.words[i][6]));

            let mut color = face.words.map(|corner| corner[3]);
            if face.tint != NO_TINT {
                let place = face
                    .words
                    .map(|corner| [corner[0], corner[1], corner[2]].map(f32::from_bits));
                let tint = self.corner_colors(block.place, Some(face.tint), &place);
                color = std::array::from_fn(|i| match packing {
                    Packing::Short => taken(tint[i], color[i]),
                    _ => times(tint[i], color[i]),
                });
            }

            let goes = catalog.passes[block.layer_of(face)];
            let mut pass = goes.pass;
            let falls = face.packed.falls;
            if pass == THROUGH && falls & 1 != 0 && color.iter().all(|c| c >> 24 == 255) {
                pass = 1;
            }
            if pass == 1 && falls & 2 != 0 {
                pass = 0;
            }
            let bits = if goes.pass == THROUGH && pass == 1 {
                goes.cut
            } else {
                goes.bits
            };
            let place: [[f32; 3]; 4] = std::array::from_fn(|i| {
                std::array::from_fn(|axis| {
                    let at = f32::from_bits(face.words[i][axis]);
                    match packing {
                        packing if packing.turns() => {
                            block.place[axis] as f32 + at + block.shift[axis]
                        }
                        _ => at + block.to[axis],
                    }
                })
            });
            let (place, color) = (begun(place, turned), begun(color, turned));
            let (shade, light) = (begun(shade, turned), begun(light, turned));
            if pass == THROUGH {
                let picture = face
                    .words
                    .map(|corner| [corner[4], corner[5]].map(f32::from_bits));
                mesh.loose.push(Loose {
                    place,
                    color,
                    shade,
                    picture: begun(picture, turned),
                    light,
                    normal: face.packed.normal,
                    facing: face.packed.facing,
                    bits,
                    moves: face.packed.moves,
                });
                continue;
            }
            let more = u32::from(bits) << 16 | u32::from(self.section.named) << 24;
            let words = finish(
                &place,
                &color,
                &shade,
                &begun(face.packed.picture, turned),
                &light,
                more,
                packing,
            );
            mesh.layers[pass as usize * FACINGS + face.packed.facing as usize]
                .extend_from_slice(&words);
            mesh.met(face.packed.moves);
        }
    }

    /// The colours of four corners, red in the lowest byte.
    fn corner_colors(
        &mut self,
        block: [usize; 3],
        index: Option<u32>,
        corners: &[[f32; 3]; 4],
    ) -> [u32; 4] {
        let short = self.catalog.rules.layout.turns();
        if !self.land.flows(block, index) {
            let color = swapped(self.color(block, index));
            return [match index {
                // The top byte of a fluid is what it lacks to be solid.
                None if short => color ^ 0xFF00_0000,
                _ => color | 0xFF00_0000,
            }; 4];
        }
        corners.map(|corner| {
            let from = corner.map(|at| at - 0.5);
            let low = from.map(|at| at.floor());
            let [x, y, z] = low.map(|at| at as i32);
            let mut near = |dx, dz| self.land.color_near(block, index, [x + dx, y, z + dz]);
            let colors = [near(0, 0), near(0, 1), near(1, 0), near(1, 1)];
            let color = if colors == [colors[0]; 4] {
                colors[0]
            } else if short {
                let [x, z] = [0, 2].map(|axis| from[axis] - low[axis]);
                let [one, other] = [[0, 1], [2, 3]].map(|[a, b]| mixed(colors[a], colors[b], z));
                mixed(one, other, x)
            } else {
                between(colors, from[0] - low[0], from[2] - low[2])
            };
            swapped(color) | 0xFF00_0000
        })
    }

    /// Draws a face of a fluid, and its back if that is seen too.
    pub(crate) fn packed_fluid(&mut self, mesh: &mut Mesh, face: &Wave, back: bool) {
        let Layout::Packed(packing) = self.catalog.rules.layout else {
            return;
        };
        let later = packing == Packing::Middle;
        let catalog = self.catalog;
        let (at, side) = (face.at, face.side);
        let even = catalog.shades[if later { UP } else { 6 }];
        let (shade, light): ([f32; 4], [u32; 4]) = if !face.soft && later {
            ([even; 4], [self.fluid_light(at); 4])
        } else if !face.soft {
            let from = if face.wall { step(at, side) } else { at };
            ([even; 4], [self.even_light(at, from); 4])
        } else if face.wall {
            let near = self.side_light(at, side, true);
            let (shade, light) = (near.shade, near.light);
            (shade.map(|i| catalog.corner[i as usize] * even), light)
        } else {
            let corners = face.corners.map(|(place, _)| {
                self.at_depth(at, side, depth(side, place), &weights(side, place))
            });
            (corners.map(|c| c.0 * even), corners.map(|c| c.1))
        };
        let places = face.corners.map(|(place, _)| place);
        let color = self.corner_colors(face.block, None, &places);
        let facing = if face.straight {
            FACING[side]
        } else {
            ELSEWHERE
        };
        // Even where the top is not level, it says that it looks straight up.
        let straight =
            |side: usize| if side.is_multiple_of(2) { 0x81 } else { 0x7F } << SHIFT[side];
        let goes = catalog.passes[face.layer];
        let mut put = |turned: bool| {
            let from = |i: usize| if turned { (4 - i) & 3 } else { i };
            let loose = Loose {
                place: std::array::from_fn(|i| {
                    std::array::from_fn(|axis| face.block[axis] as f32 + places[from(i)][axis])
                }),
                color: std::array::from_fn(|i| color[from(i)]),
                shade: std::array::from_fn(|i| shade[from(i)] * face.shade),
                picture: std::array::from_fn(|i| face.corners[from(i)].1),
                light: std::array::from_fn(|i| light[from(i)]),
                normal: straight(if turned { side ^ 1 } else { side }),
                facing: match (facing, turned) {
                    (ELSEWHERE, true) if packing.turns() => FACING[DOWN],
                    (ELSEWHERE, _) | (_, false) => facing,
                    _ => (facing + 3) % 6,
                },
                bits: goes.bits,
                moves: face.moves,
            };
            if goes.pass == THROUGH {
                mesh.loose.push(loose);
            } else {
                mesh.layers[goes.pass as usize * FACINGS + loose.facing as usize]
                    .extend_from_slice(&loose.pack(self.section.named, packing));
                mesh.met(face.moves);
            }
        };
        put(false);
        if back {
            put(true);
        }
    }
}

/// A face of a fluid before it is lit.
pub(crate) struct Wave {
    pub at: usize,
    pub block: [usize; 3],
    pub side: usize,
    pub corners: [([f32; 3], [f32; 2]); 4],
    /// It counts as filling its side.
    pub wall: bool,
    /// It looks straight to its side.
    pub straight: bool,
    pub soft: bool,
    pub shade: f32,
    pub layer: usize,
    pub moves: u32,
}

impl Mesh {
    /// Notes that a picture that moves can be seen here.
    fn met(&mut self, moves: u32) {
        if moves != 0 {
            let (word, bit) = (moves as usize / 64, moves % 64);
            if self.moves.len() <= word {
                self.moves.resize(word + 1, 0);
            }
            self.moves[word] |= 1 << bit;
        }
    }

    /// The numbers of the moving pictures that can be seen here.
    pub fn moving(&self) -> impl Iterator<Item = u32> + '_ {
        self.moves.iter().enumerate().flat_map(|(word, bits)| {
            (0..64)
                .filter(move |bit| bits >> bit & 1 != 0)
                .map(move |bit| (word * 64 + bit) as u32 - 1)
        })
    }
}
