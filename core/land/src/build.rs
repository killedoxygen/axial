//! One pass over a section: find the faces that can be seen, light them, write them.

use crate::catalog::{
    AMBIENT, AT_WALL, Catalog, EASY, FLAT, Face, HIDES, LEVEL, LIT, LOOSE, Look, NO_LAYER, NO_TINT,
    Node, ODD, OPAQUE, Offset, PARTIAL, PARTLY, SOLID, TASK, WET, WHITE,
};
use crate::light::{Corners, LIGHT, corners, weighted};
use crate::packed::{self, Loose, Turn};
use crate::space::{self, Room};
use crate::{CELLS, Colour, Glow, Layout, Lighting, Packing, Pick, SIDE, cell, sight, step};
use std::collections::HashMap;

/// What only the land itself can answer about a block of a section, by its width, height and depth.
pub trait Land {
    /// Whether this side of the block is seen.
    fn seen(&mut self, place: [usize; 3], side: usize) -> bool;
    /// The colour that its faces ask for by this number; nothing stands for its fluid.
    /// The colour of a part, or of the fluid, whose top byte is what it lacks to be solid.
    fn color(&mut self, place: [usize; 3], index: Option<u32>) -> u32;
    /// Adds the parts of a block whose model is another one at every place.
    fn own(&mut self, place: [usize; 3], parts: &mut Vec<u32>);
    /// Whether the colour goes over into that of the blocks beside it.
    fn flows(&mut self, _place: [usize; 3], _index: Option<u32>) -> bool {
        false
    }
    /// The colour that the block would have this far away.
    fn color_near(&mut self, place: [usize; 3], index: Option<u32>, _by: [i32; 3]) -> u32 {
        self.color(place, index)
    }
}

/// The land around one section.
pub struct Section<'a> {
    pub origin: [i32; 3],
    pub cells: &'a [u16; CELLS],
    /// Sky in the upper and block light in the lower half, as the game answers for a place: in old
    /// games the light of some blocks is that of their neighbours.
    pub light: &'a [u8; CELLS],
    /// What every packed corner says about its section.
    pub named: u8,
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
    /// The same on every way that only leads in three directions, where the game wants that.
    pub ways: Vec<u64>,
    /// Packed faces that shine through, before they are sorted.
    pub loose: Vec<Loose>,
    pub(crate) moves: Vec<u64>,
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
pub struct Builder {
    /// What every cell tells: its light, its shade and what has to be done for it.
    tells: Box<[u32; CELLS]>,
    /// Sides that were asked for before: two blocks, which sides are known and which are seen.
    pairs: Box<[u64; PAIRS]>,
    chosen: Vec<u32>,
}

const PAIRS: usize = 1 << 14;

/// One section on its way.
pub(crate) struct Work<'a> {
    pub catalog: &'a Catalog,
    pub section: &'a Section<'a>,
    pub tells: &'a [u32; CELLS],
    pairs: &'a mut [u64; PAIRS],
    pub land: &'a mut dyn Land,
    /// The last colour that the land gave, and for what.
    color: ([usize; 3], Option<u32>, u32),
    chosen: Vec<u32>,
    pub sides: packed::Sides,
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
const fn task_bit(task: u8) -> u32 {
    (task as u32) << TASK
}

/// Which of the first cells have one of these tasks.
#[inline(always)]
fn which<const N: usize>(tells: &[u32], tasks: u8) -> u32 {
    let tells: &[u32; N] = tells.first_chunk().expect("a row");
    let mut found = 0;
    for (x, tell) in tells.iter().enumerate() {
        found |= u32::from(tell & task_bit(tasks) != 0) << x;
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

impl Default for Builder {
    fn default() -> Self {
        Self {
            tells: Box::new([0; CELLS]),
            pairs: vec![0; PAIRS].try_into().expect("as many pairs"),
            chosen: Vec::new(),
        }
    }
}

impl Builder {
    /// Another catalog gives the same numbers to other blocks.
    pub fn forget(&mut self) {
        self.pairs.fill(0);
    }

    pub fn build(
        &mut self,
        catalog: &Catalog,
        section: &Section<'_>,
        land: &mut dyn Land,
        mesh: &mut Mesh,
    ) {
        let packed = matches!(catalog.rules.layout, Layout::Packed(_));
        let layers = if packed {
            packed::PASSES * packed::FACINGS
        } else {
            catalog.layers
        };
        mesh.layers.resize_with(layers, Vec::new);
        mesh.layers.iter_mut().for_each(Vec::clear);
        mesh.loose.clear();
        mesh.moves.clear();
        let shared = catalog.rules.shared();
        if shared {
            mesh.shared.resize_with(layers, Shared::default);
        }

        self.look_around(catalog, section);
        if packed {
            self.darken(catalog, section);
        }
        // Which blocks hide what is behind them, with one row more on every side.
        let hides = self.rows(HIDES);
        let partly = catalog.partly.then(|| self.rows(PARTLY));
        let mut closed = [0u16; 256];
        let mut work = Work {
            catalog,
            section,
            tells: &self.tells,
            pairs: &mut self.pairs,
            land,
            color: ([usize::MAX; 3], None, 0),
            chosen: std::mem::take(&mut self.chosen),
            sides: packed::Sides::default(),
        };
        // The order of the game, which decides what lies above what in the picture.
        for outer in 0..16 {
            for inner in 0..16 {
                let (y, z) = if packed {
                    (outer, inner)
                } else {
                    (inner, outer)
                };
                let from = cell(0, y, z);
                let cells = &work.tells[from..from + 16];
                let easy = which::<16>(cells, EASY);
                let special = which::<16>(cells, ODD | LOOSE | WET);
                closed[y << 4 | z] = which::<16>(cells, OPAQUE) as u16;
                let beside = |rows: &[[u32; 18]; 18]| {
                    let row = rows[y + 1][z + 1];
                    [
                        rows[y][z + 1] >> 1,
                        rows[y + 2][z + 1] >> 1,
                        rows[y + 1][z] >> 1,
                        rows[y + 1][z + 2] >> 1,
                        row,
                        row >> 2,
                    ]
                };
                let shown = beside(&hides).map(|row| !row);
                let partly = partly.as_ref().map_or(0, |partly| {
                    beside(partly).iter().fold(0, |all, row| all | row)
                });
                let any = shown.iter().fold(0, |all, row| all | row);
                let mut todo = (easy & any | special) & 0xFFFF;
                while todo != 0 {
                    let x = todo.trailing_zeros() as usize;
                    todo &= todo - 1;
                    let sides = (0..6)
                        .map(|side| (shown[side] >> x & 1) << side)
                        .sum::<u32>() as u8;
                    work.block(mesh, [x, y, z], sides, partly >> x & 1 != 0);
                }
            }
        }
        self.chosen = work.chosen;
        mesh.sight = sight::sight(&closed);
        mesh.ways.clear();
        if catalog.rules.layout == (Layout::Packed(Packing::Middle)) {
            sight::ways(&closed, &mut mesh.ways);
        }
        let size = match catalog.rules.layout {
            Layout::Plain => 28,
            Layout::Directed => 32,
            Layout::Shared { .. } => 8,
            Layout::Packed(_) => packed::FACE,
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

    /// Which cells have one of these tasks, a row of them in each number.
    fn rows(&self, tasks: u8) -> [[u32; 18]; 18] {
        let mut rows = [[0; 18]; 18];
        for (y, plane) in rows.iter_mut().enumerate() {
            for (z, row) in plane.iter_mut().enumerate() {
                let from = ((y + 1) * SIDE + z + 1) * SIDE + 1;
                *row = which::<18>(&self.tells[from..], tasks);
            }
        }
        rows
    }

    /// What nothing shines through has no light, unless it shines itself.
    fn darken(&mut self, catalog: &Catalog, section: &Section<'_>) {
        for (tell, &number) in self.tells.iter_mut().zip(section.cells) {
            let own = catalog.tells[number as usize];
            if own & SOLID != 0 && own & 0xF0 == 0 {
                *tell &= !LIGHT;
            }
        }
    }

    /// Joins the light of every cell with what its block tells its neighbours.
    fn look_around(&mut self, catalog: &Catalog, section: &Section<'_>) {
        let own = &catalog.tells;
        let rows = self.tells.as_chunks_mut::<SIDE>().0.iter_mut();
        let cells = section.cells.as_chunks::<SIDE>().0.iter();
        let light = section.light.as_chunks::<SIDE>().0.iter();
        for ((row, cells), light) in rows.zip(cells).zip(light) {
            for x in 0..SIDE {
                row[x] = join(own[cells[x] as usize], light[x]);
            }
        }
    }
}

impl<'a> Work<'a> {
    /// Whether a side is seen, which two blocks decide unless one of them asks the land.
    pub(crate) fn seen(&mut self, place: [usize; 3], side: usize) -> bool {
        let at = cell(place[0], place[1], place[2]);
        let own = self.section.cells[at];
        let other = self.section.cells[step(at, side)];
        let states = &self.catalog.states;
        if states[own as usize].asks || states[other as usize].asks {
            return self.land.seen(place, side);
        }
        let pair = u32::from(own) << 16 | u32::from(other);
        let key = (u64::from(pair) + 1) << 16;
        let slot = pair.wrapping_mul(0x9E37_79B9) as usize >> (32 - PAIRS.ilog2());
        let mut known = self.pairs[slot];
        if known & !0xFFFF != key {
            known = key;
        }
        if known >> (8 + side) & 1 == 0 {
            known |= 1 << (8 + side) | u64::from(self.land.seen(place, side)) << side;
            self.pairs[slot] = known;
        }
        known >> side & 1 != 0
    }

    pub(crate) fn color(&mut self, place: [usize; 3], index: Option<u32>) -> u32 {
        if self.color.0 != place || self.color.1 != index {
            self.color = (place, index, self.land.color(place, index));
        }
        self.color.2
    }

    /// The light at a place for a block that shines itself.
    fn light_for(&self, at: usize, state: usize) -> u32 {
        let asker = &self.catalog.states[state];
        if asker.emissive {
            return LIGHT;
        }
        match self.catalog.rules.glow {
            Glow::Both => join(u32::from(asker.emission) << 4, self.section.light[at]),
            Glow::Place => self.soft(at, state) & LIGHT,
            Glow::Asker => {
                let light = self.soft(at, state) & LIGHT;
                light & 0xF0_0000 | (light & 0xF0).max(u32::from(asker.emission) << 4)
            }
        }
    }

    /// What a place tells a block with soft light. Where a slab is concerned, darkness means the light below.
    #[inline(always)]
    fn soft(&self, at: usize, state: usize) -> u32 {
        let tell = self.tells[at];
        if !self.catalog.slabs || tell & LIGHT != 0 || at < 400 {
            return tell;
        }
        let states = &self.catalog.states;
        let (slab, glow) = match self.catalog.rules.glow {
            Glow::Both => return tell,
            Glow::Place => (states[self.section.cells[at] as usize].slab, 0),
            Glow::Asker => (
                states[state].slab && states[state].emission == 0,
                states[self.section.cells[at - 400] as usize].emission,
            ),
        };
        if !slab {
            return tell;
        }
        let light = self.tells[at - 400] & LIGHT;
        tell | light & 0xF0_0000 | (light & 0xF0).max(u32::from(glow) << 4)
    }

    fn choose(&mut self, look: Look, random: &mut Random, place: i64) {
        let catalog = self.catalog;
        match look {
            Look::Nothing | Look::Own => {}
            Look::Shape(shape) => self.chosen.push(shape),
            Look::Node(node) => match &catalog.nodes[node as usize] {
                Node::One(total, looks) => {
                    let mut number = match catalog.rules.pick {
                        Pick::Place => (place as i32 >> 16).abs() % total,
                        Pick::Long | Pick::Later => (random.long() as i32).wrapping_abs() % total,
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
                        if catalog.rules.pick == Pick::Later {
                            random.long();
                        }
                        self.choose(look, random, place + i as i64);
                    }
                }
            },
        }
    }

    fn block(&mut self, mesh: &mut Mesh, [x, y, z]: [usize; 3], shown: u8, partly: bool) {
        let section = self.section;
        let at = cell(x, y, z);
        let number = section.cells[at] as usize;
        let catalog = self.catalog;
        let task = catalog.tasks[number];
        if let Layout::Packed(_) = catalog.rules.layout {
            self.other_block();
            self.faces(mesh, [x, y, z], shown, partly);
            if task & WET != 0 {
                self.waves(mesh, [x, y, z]);
            }
            return;
        }
        if task & WET != 0 {
            self.fluid(mesh, [x, y, z]);
        }
        self.faces(mesh, [x, y, z], shown, partly);
    }

    fn faces(&mut self, mesh: &mut Mesh, [x, y, z]: [usize; 3], shown: u8, partly: bool) {
        let section = self.section;
        let at = cell(x, y, z);
        let number = section.cells[at] as usize;
        let catalog = self.catalog;
        let task = catalog.tasks[number];
        let state = &catalog.states[number];
        let mut sides = catalog.has[number];
        let odd = task & ODD != 0;
        if !odd {
            sides &= shown | 64;
        }
        if odd || partly {
            for side in 0..6 {
                if sides >> side & 1 != 0
                    && (odd || self.tells[step(at, side)] & task_bit(PARTLY) != 0)
                    && !self.seen([x, y, z], side)
                {
                    sides &= !(1 << side);
                }
            }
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
            Look::Own => self.land.own([x, y, z], &mut self.chosen),
            look => self.choose(look, &mut Random::new(own >> 16), own),
        }
        let chosen = std::mem::take(&mut self.chosen);
        let parts_first = catalog.rules.parts_first;
        let parts_decide = catalog.rules.parts_decide;
        let ambient = state.emission == 0
            && if catalog.rules.first_part_decides || catalog.looks[number] == Look::Own {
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
        let mut block = Block {
            at,
            number,
            place: [x, y, z],
            to,
            shift: [dx as f32, dy as f32, dz as f32],
            ambient: if ambient { AMBIENT } else { 0 },
            layer: state.layer.unwrap_or(NO_LAYER),
        };
        if let Layout::Packed(packing) = catalog.rules.layout
            && packing.turns()
        {
            let shapes = chosen.iter().map(|&shape| &catalog.shapes[shape as usize]);
            let kinds = shapes.fold(0, |all, shape| all | shape.kinds);
            let turn = if packing == Packing::Short && kinds.count_ones() > 1 {
                Turn::Alike(&chosen, sides)
            } else {
                Turn::Always
            };
            for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                for &shape in &chosen {
                    self.packed_side(mesh, &block, shape, side, ambient, turn);
                }
            }
        } else if let Layout::Packed(_) = catalog.rules.layout {
            for &shape in &chosen {
                let soft = if parts_decide {
                    state.emission == 0 && catalog.shapes[shape as usize].ambient
                } else {
                    ambient
                };
                for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                    self.packed_side(mesh, &block, shape, side, soft, Turn::Never);
                }
            }
        } else if let Lighting::Space { later } = catalog.rules.lighting {
            let room = ambient.then(|| Room::new(catalog, section, self.tells, at, later));
            for side in [6, 0, 1, 2, 3, 4, 5] {
                if sides >> side & 1 != 0 {
                    for &shape in &chosen {
                        self.side_in_space(mesh, &block, shape, side, room.as_ref());
                    }
                }
            }
        } else if let ([shape], false) = (&chosen[..], parts_decide) {
            for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                self.side(mesh, &block, *shape, side);
            }
        } else if parts_first {
            for &shape in &chosen {
                if parts_decide {
                    let soft = state.emission == 0 && catalog.shapes[shape as usize].ambient;
                    block.ambient = if soft { AMBIENT } else { 0 };
                }
                for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                    self.side(mesh, &block, shape, side);
                }
            }
        } else {
            for side in (0..7).filter(|side| sides >> side & 1 != 0) {
                for &shape in &chosen {
                    self.side(mesh, &block, shape, side);
                }
            }
        }
        self.chosen = chosen;
    }

    fn side_in_space(
        &mut self,
        mesh: &mut Mesh,
        block: &Block,
        shape: u32,
        side: usize,
        room: Option<&Room>,
    ) {
        let catalog = self.catalog;
        let ends = &catalog.shapes[shape as usize].sides;
        for face in &catalog.faces[ends[side] as usize..ends[side + 1] as usize] {
            let tint = self.tint_of(block, face);
            let corners = space::corners(catalog, room, block, face, tint, |side| {
                let from = side.map_or(block.at, |side| step(block.at, side));
                self.light_for(from, block.number)
            });
            mesh.layers[block.layer_of(face)].extend_from_slice(corners.as_flattened());
        }
    }

    fn tint_of(&mut self, block: &Block, face: &Face) -> Option<u32> {
        (face.tint != NO_TINT).then(|| self.color(block.place, Some(face.tint)))
    }

    fn side(&mut self, mesh: &mut Mesh, block: &Block, shape: u32, side: usize) {
        let catalog = self.catalog;
        let ends = &catalog.shapes[shape as usize].sides;
        let mut known: Option<(u8, bool, Corners)> = None;
        for face in &catalog.faces[ends[side] as usize..ends[side + 1] as usize] {
            let looks = (face.side & 15) as usize;
            let wall = face.flags & LEVEL != 0
                && (face.flags & AT_WALL != 0 || catalog.states[block.number].full);
            let layer = block.layer_of(face);
            let tint = self.tint_of(block, face);
            if block.ambient != 0 && face.flags & FLAT == 0 {
                let corners = match known {
                    Some((s, w, c)) if s == face.side && w == wall => c,
                    _ => {
                        let below =
                            catalog.rules.glow == Glow::Asker && catalog.states[block.number].slab;
                        let c = corners(
                            |at| match self.tells[at] {
                                own if below && own & LIGHT == 0 => {
                                    own | self.light_for(at, block.number)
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
                if face.flags & (WHITE | PARTIAL) == WHITE && !catalog.rules.shared() {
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
                let from = if side < 6 && face.flags & FLAT == 0 || wall {
                    step(
                        block.at,
                        if side < 6 && face.flags & FLAT == 0 {
                            side
                        } else {
                            looks
                        },
                    )
                } else {
                    block.at
                };
                let light = self.light_for(from, block.number);
                if face.flags & WHITE != 0 && !catalog.rules.shared() {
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
        if let Layout::Shared { colours } = rules.layout {
            let early = block.ambient != 0 && face.flags & (PARTIAL | FLAT) == PARTIAL;
            let shade = shade.map(|s| {
                let whole = if rules.colour == Colour::Steps {
                    // Here the shade of the side is already part of every corner.
                    let side = if early { 1.0 } else { face.shade };
                    (s * side * 255.0).floor()
                } else if block.ambient != 0 {
                    // Brightness is rounded before the shade of the side.
                    (s.clamp(0.0, 1.0) * 255.0).floor() as i32 as f32 * face.shade
                } else {
                    (face.shade * 255.0).floor()
                };
                whole as u32 & 0xFF
            });
            let light = light.map(|l| match u32::from(face.emission) {
                0 => l,
                e if colours => brighter(l, e << 20 | e << 4),
                e => (l >> 20 & 15).max(e) << 20 | (l >> 4 & 15).max(e) << 4,
            });
            return shared(
                mesh,
                layer,
                block,
                face,
                (shade, light),
                tint.unwrap_or(u32::MAX),
                colours,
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
    pub at: usize,
    pub number: usize,
    pub place: [usize; 3],
    pub to: [f32; 3],
    /// How far it stands beside its place.
    pub shift: [f32; 3],
    ambient: u8,
    layer: u8,
}

impl Block {
    pub fn layer_of(&self, face: &Face) -> usize {
        let whole = self.layer != NO_LAYER;
        usize::from(if whole { self.layer } else { face.layer })
    }
}

/// The brighter of two lights, for the sky and for blocks.
pub(crate) fn brighter(a: u32, b: u32) -> u32 {
    (a & 0xFFFF).max(b & 0xFFFF) | (a >> 16).max(b >> 16) << 16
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
    let light = if face.flags & LIT != 0 {
        std::array::from_fn(|i| brighter(light[i], face.words[i][6]))
    } else {
        light
    };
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
    (shade, light): ([u32; 4], [u32; 4]),
    color: u32,
    colours: bool,
) {
    let shapes = &mut mesh.shared[layer];
    let next = (shapes.words.len() / 32) as u32;
    let index = *shapes.known.entry(face.words[0][7]).or_insert(next);
    if index == next {
        let own = if colours { u32::MAX } else { 0 };
        for corner in &face.words {
            shapes.words.extend_from_slice(&[
                corner[0], corner[1], corner[2], corner[4], corner[5], own, 0, 0,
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
        colours,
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
    colours: bool,
) {
    let pack = |f: f32| ((f * 15.0 + 0.5).floor() as i32 + 7) as u32 & 0xFF;
    let light = light.map(|l| l & 0xFF | l >> 8 & 0xFF00);
    let turned = color & 0xFF00 | color >> 16 & 0xFF | (color & 0xFF) << 16;
    to.extend_from_slice(&[
        pack(place[2]) << 16 | pack(place[1]) << 8 | pack(place[0]),
        turned << 8 | if colours { color >> 24 } else { 0 },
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
