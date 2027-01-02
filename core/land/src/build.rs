//! One pass over a section: find the faces that can be seen, light them, write them.

use crate::catalog::{
    AMBIENT, ASKS, AT_WALL, Catalog, EASY, Face, HIDES, LEVEL, LOOSE, Look, NO_LAYER, NO_TINT,
    Node, ODD, OPAQUE, Offset, PARTIAL, TASK, WET, WHITE,
};
use crate::light::{Corners, LIGHT, corners, weighted};
use crate::space::{self, Room};
use crate::{CELLS, Colour, Glow, Layout, Lighting, Pick, SIDE, cell, sight, step};
use std::collections::HashMap;

/// The colours of a state in a section.
#[derive(Clone, Copy)]
pub enum Colors<'a> {
    One(u32),
    /// One for every block, by height, depth and width.
    Each(&'a [u32; 4096]),
}

pub struct Tint<'a> {
    pub state: u16,
    /// What its faces ask for; nothing stands for its fluid.
    pub index: Option<u32>,
    pub colors: Colors<'a>,
}

/// The land around one section.
pub struct Section<'a> {
    pub origin: [i32; 3],
    pub cells: &'a [u16; CELLS],
    /// Sky in the upper and block light in the lower half, as the game answers for a place: in old
    /// games the light of some blocks is that of their neighbours.
    pub light: &'a [u8; CELLS],
    /// Sorted by state.
    pub tints: &'a [Tint<'a>],
    /// For each block that asks, its place by depth, height and width, and a bit for every side that is seen.
    pub sides: &'a [(u16, u8)],
}

/// What becomes visible of a section.
#[derive(Default)]
pub struct Mesh {
    /// The finished corners of every layer.
    pub layers: Vec<Vec<u32>>,
    /// How many faces each layer shows; behind them lie the shapes that they share.
    pub faces: Vec<u32>,
    /// Which sides see each other through the section, six bits for each side.
    pub sight: u64,
    pub(crate) keys: Vec<u64>,
    pub(crate) spare: Vec<u32>,
    shared: Vec<Shared>,
}

/// The shapes that the faces of one layer name by number.
#[derive(Default)]
struct Shared {
    known: HashMap<u32, u32>,
    fluid: HashMap<[u32; 32], u32>,
    words: Vec<u32>,
}

/// Builds section after section in the same memory.
pub struct Builder<'a> {
    catalog: &'a Catalog,
    /// What every cell tells: its light, its shade and what has to be done for it.
    pub(crate) tells: Box<[u32; CELLS]>,
    /// Where the tints of a state begin.
    tints: Vec<u16>,
    chosen: Vec<u32>,
}

/// The random of Java.
struct Random(u64);

impl Random {
    fn new(seed: i64) -> Self {
        Self((seed as u64 ^ 0x5_DEEC_E66D) & 0xFFFF_FFFF_FFFF)
    }
    fn next(&mut self, bits: u32) -> i32 {
        self.0 = self.0.wrapping_mul(0x5_DEEC_E66D).wrapping_add(0xB) & 0xFFFF_FFFF_FFFF;
        (self.0 >> (48 - bits)) as i32
    }
    fn long(&mut self) -> i64 {
        (i64::from(self.next(32)) << 32).wrapping_add(i64::from(self.next(32)))
    }
    fn below(&mut self, bound: i32) -> i32 {
        if bound & (bound - 1) == 0 {
            return ((i64::from(bound) * i64::from(self.next(31))) >> 31) as i32;
        }
        loop {
            let bits = self.next(31);
            let value = bits % bound;
            if bits.wrapping_sub(value).wrapping_add(bound - 1) >= 0 {
                return value;
            }
        }
    }
}

/// Where a task stands in what a cell tells.
const fn task(task: u8) -> u32 {
    (task as u32) << TASK
}

/// Which of the first cells have one of these tasks.
#[inline(always)]
fn which<const N: usize>(tells: &[u32], tasks: u8) -> u32 {
    let tells: &[u32; N] = tells.first_chunk().expect("a row");
    let mut found = 0;
    for (x, tell) in tells.iter().enumerate() {
        found |= u32::from(tell & task(tasks) != 0) << x;
    }
    found
}

fn join(own: u32, light: u8) -> u32 {
    let light = u32::from(light);
    light >> 4 << 20 | (light & 0xF).max(own >> 4 & 0xF) << 4 | own & !0xF0
}

/// The number that the game makes out of a place.
pub(crate) fn place(x: i32, y: i32, z: i32) -> i64 {
    let l = i64::from(x.wrapping_mul(3_129_871))
        ^ i64::from(z).wrapping_mul(116_129_781)
        ^ i64::from(y);
    l.wrapping_mul(l)
        .wrapping_mul(42_317_861)
        .wrapping_add(l.wrapping_mul(11))
}

#[inline(always)]
pub(crate) fn colour(rule: Colour, paint: u32, light: f32, tint: [f32; 3]) -> u32 {
    let part = |i: usize| {
        let paint = (paint >> (i * 8) & 0xFF) as f32;
        (match rule {
            Colour::Painted => paint * (light * tint[i]),
            Colour::Steps => {
                let tint = (tint[i] * 255.0).round() as u32;
                (paint as u32 * tint / 255) as f32 * light
            }
            Colour::Unit => paint / 255.0 * light * tint[i] * 255.0,
            Colour::Whole | Colour::Apart => paint * light * tint[i],
        }) as i32 as u32
    };
    let (red, green, blue) = (part(0), part(1), part(2));
    let alpha = if rule == Colour::Painted {
        paint & 0xFF00_0000
    } else {
        0xFF00_0000
    };
    // Faces outside their block can be brighter than white. Some games let that run into the next colour.
    let (red, green, blue) = match rule {
        Colour::Whole => (red | green >> 8, green | blue >> 8, blue),
        Colour::Painted => (red, green | red >> 8, blue | green >> 8),
        Colour::Unit | Colour::Steps | Colour::Apart => (red, green, blue),
    };
    alpha | (blue & 0xFF) << 16 | (green & 0xFF) << 8 | red & 0xFF
}

pub(crate) fn parts_of(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| (color >> shift & 0xFF) as f32 / 255.0)
}

impl<'a> Builder<'a> {
    pub fn new(catalog: &'a Catalog) -> Self {
        Self {
            catalog,
            tells: Box::new([0; CELLS]),
            tints: vec![u16::MAX; catalog.states.len()],
            chosen: Vec::new(),
        }
    }

    pub fn build(&mut self, section: &Section<'_>, mesh: &mut Mesh) {
        let layers = self.catalog.layers;
        mesh.layers.resize_with(layers, Vec::new);
        mesh.layers.iter_mut().for_each(Vec::clear);
        for (i, tint) in section.tints.iter().enumerate().rev() {
            self.tints[tint.state as usize] = i as u16;
        }
        let shared = self.catalog.rules.layout == Layout::Shared;
        if shared {
            mesh.shared.resize_with(layers, Shared::default);
        }

        self.look_around(section);
        // Which blocks hide what is behind them, with one row more on every side.
        let mut hides = [[0u32; 18]; 18];
        for (y, plane) in hides.iter_mut().enumerate() {
            for (z, row) in plane.iter_mut().enumerate() {
                let from = ((y + 1) * SIDE + z + 1) * SIDE + 1;
                *row = which::<18>(&self.tells[from..], HIDES);
            }
        }
        let mut told = section.sides.iter();
        let mut closed = [0u16; 256];
        // The order of the game, which decides what lies above what in the picture.
        for z in 0..16 {
            for y in 0..16 {
                let from = cell(0, y, z);
                let cells = &self.tells[from..from + 16];
                let easy = which::<16>(cells, EASY);
                let asking = which::<16>(cells, ASKS);
                let special = which::<16>(cells, ODD | LOOSE | WET | ASKS);
                closed[y << 4 | z] = which::<16>(cells, OPAQUE) as u16;
                let row = hides[y + 1][z + 1];
                let shown = [
                    !(hides[y][z + 1] >> 1),
                    !(hides[y + 2][z + 1] >> 1),
                    !(hides[y + 1][z] >> 1),
                    !(hides[y + 1][z + 2] >> 1),
                    !row,
                    !(row >> 2),
                ];
                let any = easy & (shown[0] | shown[1] | shown[2] | shown[3] | shown[4] | shown[5]);
                let mut todo = (any | special) & 0xFFFF;
                while todo != 0 {
                    let x = todo.trailing_zeros() as usize;
                    todo &= todo - 1;
                    let sides = if asking >> x & 1 != 0 {
                        let at = (z << 8 | y << 4 | x) as u16;
                        told.find(|t| t.0 == at).map_or(63, |t| t.1)
                    } else {
                        (0..6)
                            .map(|side| (shown[side] >> x & 1) << side)
                            .sum::<u32>() as u8
                    };
                    self.block(section, mesh, [x, y, z], sides);
                }
            }
        }
        mesh.sight = sight::sight(&closed);
        for tint in section.tints {
            self.tints[tint.state as usize] = u16::MAX;
        }
        let size = match self.catalog.rules.layout {
            Layout::Plain => 28,
            Layout::Directed => 32,
            Layout::Shared => 8,
        };
        mesh.faces.clear();
        mesh.faces
            .extend(mesh.layers.iter().map(|layer| (layer.len() / size) as u32));
        if shared {
            for (layer, shared) in mesh.layers.iter_mut().zip(&mut mesh.shared) {
                layer.append(&mut shared.words);
                shared.known.clear();
                shared.fluid.clear();
            }
        }
    }

    /// Joins the light of every cell with what its block tells its neighbours.
    fn look_around(&mut self, section: &Section<'_>) {
        let own = &self.catalog.tells;
        let rows = self.tells.as_chunks_mut::<SIDE>().0.iter_mut();
        let cells = section.cells.as_chunks::<SIDE>().0.iter();
        let light = section.light.as_chunks::<SIDE>().0.iter();
        for ((row, cells), light) in rows.zip(cells).zip(light) {
            for x in 0..SIDE {
                row[x] = join(own[cells[x] as usize], light[x]);
            }
        }
    }

    /// The light at a place for a block that shines itself.
    fn light_for(&self, section: &Section<'_>, at: usize, state: usize) -> u32 {
        let asker = &self.catalog.states[state];
        if asker.emissive {
            return LIGHT;
        }
        match self.catalog.rules.glow {
            Glow::Both => join(u32::from(asker.emission) << 4, section.light[at]),
            Glow::Place => self.soft(section, at, state) & LIGHT,
            Glow::Asker => {
                let light = self.soft(section, at, state) & LIGHT;
                light & 0xF0_0000 | (light & 0xF0).max(u32::from(asker.emission) << 4)
            }
        }
    }

    /// What a place tells a block with soft light. Where a slab is concerned, darkness means the light below.
    #[inline(always)]
    fn soft(&self, section: &Section<'_>, at: usize, state: usize) -> u32 {
        let tell = self.tells[at];
        if !self.catalog.slabs || tell & LIGHT != 0 || at < 400 {
            return tell;
        }
        let states = &self.catalog.states;
        let (slab, glow) = match self.catalog.rules.glow {
            Glow::Both => return tell,
            Glow::Place => (states[section.cells[at] as usize].slab, 0),
            Glow::Asker => (
                states[state].slab && states[state].emission == 0,
                states[section.cells[at - 400] as usize].emission,
            ),
        };
        if !slab {
            return tell;
        }
        let light = self.tells[at - 400] & LIGHT;
        tell | light & 0xF0_0000 | (light & 0xF0).max(u32::from(glow) << 4)
    }

    pub(crate) fn catalog(&self) -> &'a Catalog {
        self.catalog
    }

    pub(crate) fn color(
        &self,
        section: &Section<'_>,
        state: usize,
        index: Option<u32>,
        [x, y, z]: [usize; 3],
    ) -> Option<u32> {
        let first = self.tints[state] as usize;
        let tint = section
            .tints
            .get(first..)?
            .iter()
            .take_while(|t| t.state as usize == state)
            .find(|t| t.index == index)?;
        Some(match tint.colors {
            Colors::One(color) => color,
            Colors::Each(field) => field[y << 8 | z << 4 | x],
        })
    }

    fn choose(&mut self, look: Look, random: &mut Random, place: i64) {
        let catalog = self.catalog;
        match look {
            Look::Nothing => {}
            Look::Shape(shape) => self.chosen.push(shape),
            Look::Node(node) => match &catalog.nodes[node as usize] {
                Node::One(total, looks) => {
                    let mut number = match catalog.rules.pick {
                        Pick::Place => (place as i32 >> 16).abs() % total,
                        Pick::Long => (random.long() as i32).wrapping_abs() % total,
                        Pick::Below => random.below(*total),
                    };
                    for &(weight, look) in looks {
                        number -= weight;
                        if number < 0 {
                            return self.choose(look, random, place);
                        }
                    }
                }
                Node::All(looks) => {
                    let seed = if catalog.rules.pick == Pick::Place {
                        0
                    } else {
                        random.long()
                    };
                    for (i, &look) in looks.iter().enumerate() {
                        *random = Random::new(seed);
                        self.choose(look, random, place + i as i64);
                    }
                }
            },
        }
    }

    fn block(&mut self, section: &Section<'_>, mesh: &mut Mesh, [x, y, z]: [usize; 3], easy: u8) {
        let at = cell(x, y, z);
        let number = section.cells[at] as usize;
        let catalog = self.catalog;
        let task = catalog.tasks[number];
        let state = &catalog.states[number];
        if task & WET != 0 {
            self.fluid(section, mesh, [x, y, z]);
        }
        let mut sides = catalog.has[number];
        if task & ODD != 0 {
            let asked = (0..6).filter(|side| sides >> side & 1 != 0);
            sides = sides & 64
                | asked
                    .filter(|&side| {
                        catalog.seen(number, section.cells[step(at, side)] as usize) >> side & 1
                            != 0
                    })
                    .map(|side| 1 << side)
                    .sum::<u8>();
        } else {
            sides &= easy | 64;
        }
        if sides == 0 {
            return;
        }
        let [wx, wy, wz] = [
            section.origin[0] + x as i32,
            section.origin[1] + y as i32,
            section.origin[2] + z as i32,
        ];
        let own = place(
            wx + i32::from(state.seed[0]),
            wy + i32::from(state.seed[1]),
            wz + i32::from(state.seed[2]),
        );
        self.chosen.clear();
        match catalog.looks[number] {
            Look::Shape(shape) => self.chosen.push(shape),
            look => self.choose(look, &mut Random::new(own >> 16), own),
        }
        let chosen = std::mem::take(&mut self.chosen);
        let parts_first = catalog.rules.parts_first;
        let ambient = state.emission == 0
            && if catalog.rules.first_part_decides {
                chosen
                    .first()
                    .is_some_and(|&s| catalog.shapes[s as usize].ambient)
            } else {
                state.ambient
            };

        let (dx, dy, dz) = match state.offset {
            Offset::None => (0.0, 0.0, 0.0),
            offset => {
                let l = place(
                    wx,
                    if ambient && catalog.rules.height_offset {
                        wy
                    } else {
                        0
                    },
                    wz,
                ) >> 16;
                let aside = |bits: i64, most: f64| {
                    ((f64::from((bits & 15) as f32 / 15.0) - 0.5) * 0.5).clamp(-most, most)
                };
                match offset {
                    Offset::Aside { side } => (aside(l, side), 0.0, aside(l >> 8, side)),
                    Offset::AsideAndDown { side, down } => (
                        aside(l, side),
                        if catalog.rules.lighting == (Lighting::Space { later: false }) {
                            f64::from(((l >> 4 & 15) as f32 / 15.0 - 1.0) * down as f32)
                        } else {
                            (f64::from((l >> 4 & 15) as f32 / 15.0) - 1.0) * down
                        },
                        aside(l >> 8, side),
                    ),
                    Offset::None => unreachable!(),
                }
            }
        };
        let to = if catalog.rules.layout == Layout::Plain {
            // Here the game adds in long numbers and far from the middle of the world.
            let sum =
                |place: i32, d: f64, origin: i32| (f64::from(place) + d - f64::from(origin)) as f32;
            [
                sum(wx, dx, section.origin[0]),
                sum(wy, dy, section.origin[1]),
                sum(wz, dz, section.origin[2]),
            ]
        } else {
            [
                x as f32 + dx as f32,
                y as f32 + dy as f32,
                z as f32 + dz as f32,
            ]
        };
        let block = Block {
            at,
            number,
            place: [x, y, z],
            to,
            shift: [dx as f32, dy as f32, dz as f32],
            ambient: if ambient { AMBIENT } else { 0 },
            layer: state.layer.unwrap_or(NO_LAYER),
        };
        if let Lighting::Space { later } = catalog.rules.lighting {
            let room = ambient.then(|| Room::new(catalog, section, &self.tells[..], at, later));
            for side in [6, 0, 1, 2, 3, 4, 5] {
                if sides >> side & 1 != 0 {
                    for &shape in &chosen {
                        self.side_in_space(section, mesh, &block, shape, side, room.as_ref());
                    }
                }
            }
        } else if let [shape] = chosen[..] {
            for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                self.side(section, mesh, &block, shape, side);
            }
        } else if parts_first {
            for &shape in &chosen {
                for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                    self.side(section, mesh, &block, shape, side);
                }
            }
        } else {
            for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                for &shape in &chosen {
                    self.side(section, mesh, &block, shape, side);
                }
            }
        }
        self.chosen = chosen;
    }

    fn side_in_space(
        &self,
        section: &Section<'_>,
        mesh: &mut Mesh,
        block: &Block,
        shape: u32,
        side: usize,
        room: Option<&Room>,
    ) {
        let catalog = self.catalog;
        let ends = &catalog.shapes[shape as usize].sides;
        for face in &catalog.faces[ends[side] as usize..ends[side + 1] as usize] {
            let tint = self.tint_of(section, block, face);
            let corners = space::corners(catalog, room, block, face, tint, |side| {
                let from = side.map_or(block.at, |side| step(block.at, side));
                self.light_for(section, from, block.number)
            });
            mesh.layers[block.layer as usize].extend_from_slice(corners.as_flattened());
        }
    }

    fn tint_of(&self, section: &Section<'_>, block: &Block, face: &Face) -> Option<u32> {
        (face.tint != NO_TINT).then(|| {
            self.color(section, block.number, Some(face.tint), block.place)
                .unwrap_or(u32::MAX)
        })
    }

    fn side(&self, section: &Section<'_>, mesh: &mut Mesh, block: &Block, shape: u32, side: usize) {
        let catalog = self.catalog;
        let ends = &catalog.shapes[shape as usize].sides;
        let mut known: Option<(u8, bool, Corners)> = None;
        for face in &catalog.faces[ends[side] as usize..ends[side + 1] as usize] {
            let looks = (face.side & 15) as usize;
            let wall = face.flags & LEVEL != 0
                && (face.flags & AT_WALL != 0 || catalog.states[block.number].full);
            let layer = if block.layer == NO_LAYER {
                face.layer
            } else {
                block.layer
            } as usize;
            let tint = self.tint_of(section, block, face);
            if block.ambient != 0 {
                let corners = match known {
                    Some((s, w, c)) if s == face.side && w == wall => c,
                    _ => {
                        let below =
                            catalog.rules.glow == Glow::Asker && catalog.states[block.number].slab;
                        let c = corners(
                            |at| match self.tells[at] {
                                own if below && own & LIGHT == 0 => {
                                    own | self.light_for(section, at, block.number)
                                }
                                own => own,
                            },
                            block.at,
                            looks,
                            wall,
                            &catalog.rules,
                        );
                        known = Some((face.side, wall, c));
                        c
                    }
                };
                let (shade, light) = if face.flags & PARTIAL == 0 {
                    (
                        corners.shade.map(|i| catalog.corner[i as usize]),
                        corners.light,
                    )
                } else {
                    let w = &catalog.weights[face.weights as usize];
                    let side = if catalog.rules.colour == Colour::Steps {
                        face.shade
                    } else {
                        1.0
                    };
                    let s = corners
                        .around_shade
                        .map(|i| catalog.corner[i as usize] * side);
                    (
                        std::array::from_fn(|i| {
                            s[0] * w[i][0] + s[1] * w[i][1] + s[2] * w[i][2] + s[3] * w[i][3]
                        }),
                        weighted(&corners.around_light, w),
                    )
                };
                if face.flags & (WHITE | PARTIAL) == WHITE && catalog.rules.layout != Layout::Shared
                {
                    let grey = &catalog.grey[(face.side >> 4) as usize * 256..][..256];
                    write(
                        mesh,
                        layer,
                        catalog.rules.layout,
                        block,
                        face,
                        corners.shade.map(|i| grey[i as usize]),
                        light,
                    );
                } else {
                    self.paint(mesh, layer, block, face, (shade, light), tint);
                }
            } else {
                let from = if side < 6 || wall {
                    step(block.at, if side < 6 { side } else { looks })
                } else {
                    block.at
                };
                let light = self.light_for(section, from, block.number);
                if face.flags & WHITE != 0 && catalog.rules.layout != Layout::Shared {
                    let color = catalog.flat[(face.side >> 4) as usize];
                    write(
                        mesh,
                        layer,
                        catalog.rules.layout,
                        block,
                        face,
                        [color; 4],
                        [light; 4],
                    );
                    continue;
                }
                self.paint(mesh, layer, block, face, ([1.0; 4], [light; 4]), tint);
            }
        }
    }

    #[inline]
    fn paint(
        &self,
        mesh: &mut Mesh,
        layer: usize,
        block: &Block,
        face: &Face,
        (shade, light): ([f32; 4], [u32; 4]),
        tint: Option<u32>,
    ) {
        let rules = &self.catalog.rules;
        if rules.layout == Layout::Shared {
            // Brightness is rounded before the shade of the side.
            let shade = shade.map(|s| {
                let whole = if block.ambient != 0 {
                    (s.clamp(0.0, 1.0) * 255.0).floor() as i32 as f32 * face.shade
                } else {
                    (face.shade * 255.0).floor()
                };
                whole as u32 & 0xFF
            });
            let light = light.map(|l| match u32::from(face.emission) {
                0 => l,
                e => (l >> 20 & 15).max(e) << 20 | (l >> 4 & 15).max(e) << 4,
            });
            return shared(
                mesh,
                layer,
                block,
                face,
                shade,
                light,
                tint.unwrap_or(u32::MAX),
            );
        }
        let tint = tint.map_or([1.0; 3], parts_of);
        // Here the shade of the side is already part of every corner.
        let early =
            rules.colour == Colour::Steps && block.ambient != 0 && face.flags & PARTIAL != 0;
        let side = if early { 1.0 } else { face.shade };
        let color =
            std::array::from_fn(|i| colour(rules.colour, face.words[i][3], shade[i] * side, tint));
        write(mesh, layer, rules.layout, block, face, color, light);
    }
}

pub(crate) struct Block {
    at: usize,
    pub number: usize,
    pub place: [usize; 3],
    to: [f32; 3],
    /// How far it stands beside its place.
    pub shift: [f32; 3],
    ambient: u8,
    layer: u8,
}

#[inline]
fn write(
    mesh: &mut Mesh,
    layer: usize,
    layout: Layout,
    block: &Block,
    face: &Face,
    color: [u32; 4],
    light: [u32; 4],
) {
    let to = &mut mesh.layers[layer];
    let place = |corner: usize, axis: usize| {
        (f32::from_bits(face.words[corner][axis]) + block.to[axis]).to_bits()
    };
    if layout == Layout::Plain {
        let words: [[u32; 7]; 4] = std::array::from_fn(|i| {
            let from = &face.words[i];
            [
                place(i, 0),
                place(i, 1),
                place(i, 2),
                color[i],
                from[4],
                from[5],
                light[i],
            ]
        });
        to.extend_from_slice(words.as_flattened());
    } else {
        let words: [[u32; 8]; 4] = std::array::from_fn(|i| {
            let from = &face.words[i];
            [
                place(i, 0),
                place(i, 1),
                place(i, 2),
                color[i],
                from[4],
                from[5],
                light[i],
                from[7],
            ]
        });
        to.extend_from_slice(words.as_flattened());
    }
}

fn shared(
    mesh: &mut Mesh,
    layer: usize,
    block: &Block,
    face: &Face,
    shade: [u32; 4],
    light: [u32; 4],
    color: u32,
) {
    let shapes = &mut mesh.shared[layer];
    let next = (shapes.words.len() / 32) as u32;
    let index = *shapes.known.entry(face.words[0][7]).or_insert(next);
    if index == next {
        for corner in &face.words {
            shapes.words.extend_from_slice(&[
                corner[0], corner[1], corner[2], corner[4], corner[5], 0, 0, 0,
            ]);
        }
    }
    row(
        &mut mesh.layers[layer],
        block.to,
        color,
        shade,
        light,
        index,
    );
}

/// The row of one face among shared shapes.
pub(crate) fn row(
    to: &mut Vec<u32>,
    place: [f32; 3],
    color: u32,
    shade: [u32; 4],
    light: [u32; 4],
    index: u32,
) {
    let pack = |f: f32| ((f * 15.0 + 0.5).floor() as i32 + 7) as u32 & 0xFF;
    let light = light.map(|l| l & 0xFF | l >> 8 & 0xFF00);
    let turned = color & 0xFF00 | color >> 16 & 0xFF | (color & 0xFF) << 16;
    to.extend_from_slice(&[
        pack(place[2]) << 16 | pack(place[1]) << 8 | pack(place[0]),
        turned << 8,
        shade[3] << 24 | shade[2] << 16 | shade[1] << 8 | shade[0],
        light[1] << 16 | light[0],
        light[3] << 16 | light[2],
        index,
        0,
        0,
    ]);
}

impl Mesh {
    /// A fluid makes its own shapes, which equal ones share too.
    pub(crate) fn fluid_shape(&mut self, layer: usize, words: [u32; 32]) -> u32 {
        let shapes = &mut self.shared[layer];
        let next = (shapes.words.len() / 32) as u32;
        let index = *shapes.fluid.entry(words).or_insert(next);
        if index == next {
            shapes.words.extend_from_slice(&words);
        }
        index
    }
}
