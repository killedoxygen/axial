//! What the blocks of one installation look like, ready for use.

use crate::packed::{self, Bent};
use crate::space::Spot;
use crate::{
    Blend, DOWN, Directions, EAST, Glow, Layout, Lighting, NORTH, Packing, Rules, SOUTH, UP, WEST,
};
use std::collections::HashMap;

/// One face as the game keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Quad {
    pub side: u8,
    /// Which colour of its block it takes.
    pub tint: Option<u32>,
    /// The side whose shade it has; six has none.
    pub shade: u8,
    /// The whole face has that brightness, wherever it looks.
    pub even: bool,
    /// Its own layer, where the game gives it one.
    pub layer: Option<u8>,
    /// Soft light leaves it alone.
    pub flat: bool,
    pub emission: u8,
    /// Two bits that say where its picture lets it do with less: nothing in it shines through, and
    /// nothing in it is missing.
    pub falls: u8,
    /// The number of its picture if that moves.
    pub moves: Option<u32>,
    /// The words of its four corners. Those that only old Forge knows end with their light and
    /// [`NO_DIRECTION`].
    pub words: Vec<u32>,
}

/// Faces on the six sides and, last, those that nothing hides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Part {
    pub ambient: bool,
    pub sides: [Vec<Quad>; 7],
}

/// What a block hides of those beside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Covers {
    Nothing,
    /// That depends on the side and on the other block.
    Partly,
    /// The whole side of any block that isn't odd.
    All,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Model {
    Nothing,
    Part(u32),
    /// One of these by weight.
    One(Vec<(u32, Model)>),
    All(Vec<Model>),
    /// Another one at every place, which the land knows.
    Own,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offset {
    None,
    Aside { side: f64 },
    AsideAndDown { side: f64, down: f64 },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidState {
    pub fluid: u8,
    pub height: f32,
    pub falling: bool,
    pub source: bool,
    /// Otherwise it only counts as the fluid for those around it.
    pub drawn: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct State {
    pub emission: u8,
    pub emissive: bool,
    /// Light passes, so the corner behind it counts.
    pub clear: bool,
    /// Nothing shines through it.
    pub solid: bool,
    /// Its walls fill the whole block.
    pub full: bool,
    pub ambient: bool,
    /// Its material holds a fluid back.
    pub firm: bool,
    /// Nothing walks or flows through.
    pub blocks: bool,
    pub ice: bool,
    /// The sides on which a fluid behind it shows its other picture.
    pub overlay: u8,
    /// It covers a fluid below it.
    pub lid: bool,
    /// Where its own place is dark, it takes the light from below.
    pub slab: bool,
    /// Light gets through it.
    pub passes: bool,
    /// The sides on which it lets none of its own light out.
    pub closed: u8,
    pub covers: Covers,
    /// Its sides can be seen behind what covers them, or hidden behind what doesn't.
    pub odd: bool,
    /// Which sides are seen at it depends on more than two blocks, so the land is asked every time.
    pub asks: bool,
    pub sturdy: u8,
    pub shade: f32,
    pub layer: Option<u8>,
    pub offset: Offset,
    /// The block whose place decides its look.
    pub seed: [i8; 3],
    pub fluid: Option<FluidState>,
    /// The height up to which it hides each side of a fluid that looks at it.
    pub hides: [f32; 6],
    /// What it fills, where that has to be known as a whole.
    pub mass: Option<u16>,
    pub model: Model,
}

impl State {
    /// Whether it is drawn as a fluid.
    pub(crate) fn wet(&self) -> bool {
        self.fluid.is_some_and(|fluid| fluid.drawn)
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Sprite {
    pub u0: f32,
    pub u1: f32,
    pub v0: f32,
    pub v1: f32,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Fluid {
    pub layer: u8,
    pub overlay: bool,
    pub shrink: f32,
    pub still: Sprite,
    pub flowing: Sprite,
    pub behind: Sprite,
    /// The other picture is seen from both sides, as all others are.
    pub both: bool,
    /// Soft light falls on it where corners are packed.
    pub soft: bool,
    /// The numbers of the same three pictures, as far as they move.
    pub moves: [Option<u32>; 3],
}

pub(crate) const AMBIENT: u8 = 1;
/// It lies in the wall of its block, or would if the block were full.
pub(crate) const AT_WALL: u8 = 1;
pub(crate) const LEVEL: u8 = 2;
pub(crate) const PARTIAL: u8 = 4;
pub(crate) const WHITE: u8 = 8;
/// Its corners have light of their own, which lies where the light of a corner goes.
pub(crate) const LIT: u8 = 16;
pub(crate) const FLAT: u8 = 32;

#[derive(Clone, Debug)]
#[repr(C, align(64))]
pub(crate) struct Face {
    /// Place, colour, picture and direction of every corner; the light comes later.
    pub words: [[u32; 8]; 4],
    pub shade: f32,
    pub tint: u32,
    pub weights: u32,
    pub side: u8,
    pub flags: u8,
    pub layer: u8,
    pub emission: u8,
    pub packed: Packed,
}

/// What only [`Layout::Packed`] has to know about a face.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Packed {
    pub picture: [u32; 4],
    pub normal: u32,
    /// Its brightness where it lies inside its block.
    pub inner: f32,
    /// How far behind its side it lies.
    pub depth: f32,
    /// One more than the number of its picture if that moves.
    pub moves: u32,
    pub facing: u8,
    pub falls: u8,
}

/// Where a layer of the game goes when corners are packed.
#[derive(Clone, Copy, Debug, Default)]
pub struct Pass {
    pub pass: u8,
    /// What its corners say about it, and what they say after nothing shone through.
    pub bits: u8,
    pub cut: u8,
}

pub(crate) const NO_TINT: u32 = u32::MAX;
pub(crate) const NO_LAYER: u8 = u8::MAX;

#[derive(Clone, Debug, Default)]
pub(crate) struct Shape {
    /// Where the faces of each side begin; the last is the end.
    pub sides: [u32; 8],
    pub ambient: bool,
    /// Which kinds of light its faces take, a bit for each.
    pub kinds: u8,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Look {
    Nothing,
    Shape(u32),
    Node(u32),
    Own,
}

#[derive(Clone, Debug)]
pub(crate) enum Node {
    One(i32, Vec<(i32, Look)>),
    All(Vec<Look>),
}

// What a cell tells everybody, beside its light.
pub(crate) const SHADE: u32 = 0b11;
pub(crate) const CLEAR: u32 = 0b100;
pub(crate) const SOLID: u32 = 0b1000;
/// Light gets through it.
pub(crate) const PASSES: u32 = 0x100;
/// It counts as full light in soft light.
pub(crate) const GLOWS: u32 = 0x200;
/// What it says about the light of its place is more than that light.
pub(crate) const RARE: u32 = 0x400;
/// From this bit on it tells its tasks.
pub(crate) const TASK: u32 = 24;

// What has to be done for a state.
pub(crate) const HIDES: u8 = 1;
/// It hides some sides of some blocks.
pub(crate) const PARTLY: u8 = 128;
/// Its sides are seen wherever nothing hides them.
pub(crate) const EASY: u8 = 2;
/// Every one of its sides is a question.
pub(crate) const ODD: u8 = 4;
/// Some of its faces are always there.
pub(crate) const LOOSE: u8 = 8;
pub(crate) const WET: u8 = 16;
pub(crate) const OPAQUE: u8 = 32;

/// The same facts in the order in which they are needed. It grows with what is met.
pub struct Catalog {
    pub(crate) rules: Rules,
    pub(crate) faces: Vec<Face>,
    pub(crate) weights: Vec<[[f32; 4]; 4]>,
    /// The same for [`Lighting::Space`].
    pub(crate) spots: Vec<Spot>,
    places: HashMap<[[u32; 4]; 4], u32>,
    /// The number of every face whose shape is shared.
    quads: HashMap<Quad, u32>,
    /// The brightness of a block by its [`SHADE`].
    pub(crate) levels: [f32; 4],
    level_count: usize,
    pub(crate) shapes: Vec<Shape>,
    pub(crate) nodes: Vec<Node>,
    pub(crate) looks: Vec<Look>,
    pub(crate) states: Vec<State>,
    /// Light and the low bits of [`SHADE`], [`CLEAR`] and [`SOLID`].
    pub(crate) tells: Vec<u32>,
    pub(crate) tasks: Vec<u8>,
    /// Sides that have any faces.
    pub(crate) has: Vec<u8>,
    pub(crate) fluids: Vec<Fluid>,
    pub(crate) shades: [f32; 7],
    /// The brightness of a corner for the shades of the four blocks around it.
    pub(crate) corner: Box<[f32; 256]>,
    /// The finished colour of a white face without tint, by shade and corner.
    pub(crate) grey: Vec<u32>,
    /// The same in flat light.
    pub(crate) flat: [u32; 7],
    /// Some blocks take light from below.
    pub(crate) slabs: bool,
    pub(crate) partly: bool,
    pub(crate) layers: usize,
    pub(crate) passes: Vec<Pass>,
    /// How faces that look nowhere straight are lit.
    pub(crate) bent: Vec<Bent>,
    /// What blocks fill of their places.
    pub(crate) masses: Vec<crate::mass::Mass>,
}

/// Which two of the twelve measures of a face weigh each of the four lights, for each of its corners.
/// The measures are its bounds by side and, from six on, what they leave of the block.
const WEIGHTS: [[[usize; 8]; 4]; 6] = {
    const D: usize = DOWN;
    const U: usize = UP;
    const N: usize = NORTH;
    const S: usize = SOUTH;
    const W: usize = WEST;
    const E: usize = EAST;
    const FD: usize = 6;
    const FU: usize = 7;
    const FN: usize = 8;
    const FS: usize = 9;
    const FW: usize = 10;
    const FE: usize = 11;
    [
        [
            [FW, S, FW, FS, W, FS, W, S],
            [FW, N, FW, FN, W, FN, W, N],
            [FE, N, FE, FN, E, FN, E, N],
            [FE, S, FE, FS, E, FS, E, S],
        ],
        [
            [E, S, E, FS, FE, FS, FE, S],
            [E, N, E, FN, FE, FN, FE, N],
            [W, N, W, FN, FW, FN, FW, N],
            [W, S, W, FS, FW, FS, FW, S],
        ],
        [
            [U, FW, U, W, FU, W, FU, FW],
            [U, FE, U, E, FU, E, FU, FE],
            [D, FE, D, E, FD, E, FD, FE],
            [D, FW, D, W, FD, W, FD, FW],
        ],
        [
            [U, FW, FU, FW, FU, W, U, W],
            [D, FW, FD, FW, FD, W, D, W],
            [D, FE, FD, FE, FD, E, D, E],
            [U, FE, FU, FE, FU, E, U, E],
        ],
        [
            [U, S, U, FS, FU, FS, FU, S],
            [U, N, U, FN, FU, FN, FU, N],
            [D, N, D, FN, FD, FN, FD, N],
            [D, S, D, FS, FD, FS, FD, S],
        ],
        [
            [FD, S, FD, FS, D, FS, D, S],
            [FD, N, FD, FN, D, FN, D, N],
            [FU, N, FU, FN, U, FN, U, N],
            [FU, S, FU, FS, U, FS, U, S],
        ],
    ]
};

/// Which corner of a face gets each of the four results.
pub(crate) const PLACE: [[usize; 4]; 6] = [
    [0, 1, 2, 3],
    [2, 3, 0, 1],
    [3, 0, 1, 2],
    [0, 1, 2, 3],
    [3, 0, 1, 2],
    [1, 2, 3, 0],
];

impl Catalog {
    /// The shades are those of the six sides and of a face without any.
    pub fn new(rules: Rules, shades: [f32; 7]) -> Self {
        Self {
            rules,
            faces: Vec::new(),
            weights: Vec::new(),
            spots: Vec::new(),
            places: HashMap::new(),
            quads: HashMap::new(),
            levels: [0.0; 4],
            level_count: 0,
            shapes: Vec::new(),
            nodes: Vec::new(),
            looks: Vec::new(),
            states: Vec::new(),
            tells: Vec::new(),
            tasks: Vec::new(),
            has: Vec::new(),
            fluids: Vec::new(),
            shades,
            corner: Box::new([0.0; 256]),
            grey: Vec::new(),
            flat: shades.map(|shade| crate::build::colour(rules.colour, u32::MAX, shade, [1.0; 3])),
            slabs: false,
            partly: false,
            layers: 0,
            passes: Vec::new(),
            bent: Vec::new(),
            masses: Vec::new(),
        }
    }

    pub fn rules(&self) -> &Rules {
        &self.rules
    }

    /// Adds a part that models name by the number that comes back.
    pub fn part(&mut self, part: &Part) -> u32 {
        let mut shape = Shape {
            ambient: part.ambient,
            ..Shape::default()
        };
        for (side, quads) in part.sides.iter().enumerate() {
            shape.sides[side] = self.faces.len() as u32;
            for quad in quads {
                let face = self.face(quad);
                shape.kinds |= face.kind();
                self.faces.push(face);
            }
        }
        shape.sides[7] = self.faces.len() as u32;
        self.shapes.push(shape);
        self.shapes.len() as u32 - 1
    }

    fn face(&mut self, quad: &Quad) -> Face {
        let mut face = face(self.rules, quad, &self.shades, &mut self.weights);
        if let Lighting::Space { later } = self.rules.lighting {
            let place = face
                .words
                .map(|corner| [corner[0], corner[1], corner[2], corner[7]]);
            let spots = &mut self.spots;
            face.weights = *self.places.entry(place).or_insert_with(|| {
                spots.push(Spot::new(&face.words, [0.0; 3], later));
                spots.len() as u32 - 1
            });
        }
        if let Layout::Packed(_) = self.rules.layout {
            packed::prepare(
                quad,
                &mut face,
                (&self.shades, self.rules.slopes, self.rules.layout),
                &mut self.weights,
                &mut self.bent,
            );
        }
        if let Layout::Shared { colours } = self.rules.layout {
            // A shared shape is known by its number, which the last word keeps.
            let next = self.quads.len() as u32;
            let same = if colours {
                Quad {
                    words: quad.words.clone(),
                    ..Quad::default()
                }
            } else {
                quad.clone()
            };
            face.words[0][7] = *self.quads.entry(same).or_insert(next);
        }
        if face.layer != NO_LAYER {
            self.layers = self.layers.max(face.layer as usize + 1);
        }
        face
    }

    /// Says where the next layer goes.
    pub fn pass(&mut self, pass: Pass) {
        self.passes.push(pass);
    }

    pub fn fluid(&mut self, fluid: Fluid) -> u8 {
        self.layers = self.layers.max(fluid.layer as usize + 1);
        self.fluids.push(fluid);
        self.fluids.len() as u8 - 1
    }

    pub fn known(&self, number: u16) -> &State {
        &self.states[number as usize]
    }

    /// Adds a state, and says its number if there is room for it.
    pub fn state(&mut self, state: State) -> Option<u16> {
        let number = u16::try_from(self.states.len()).ok()?;
        let level = self.level(state.shade)?;
        let own = self.rules.glow != Glow::Asker;
        let glows = matches!(self.rules.blend, Blend::Least | Blend::Each) && state.emissive;
        let light = if state.emissive && !glows {
            0xF0_00F0
        } else if own {
            u32::from(state.emission) << 4
        } else {
            0
        };
        let rare = state.slab || state.wet() || state.emission > 0 && !own;
        let look = look(&state.model, &mut self.nodes);
        let has = sides(look, &self.nodes, &self.shapes);
        let seen = has & 63 != 0;
        let odd = state.odd || state.asks;
        let task: u8 = [
            (state.covers == Covers::All, HIDES),
            (state.covers == Covers::Partly, PARTLY),
            (seen && !odd, EASY),
            (seen && odd, ODD),
            (has & 64 != 0, LOOSE),
            (state.wet(), WET),
            (state.solid, OPAQUE),
        ]
        .iter()
        .map(|&(on, flag)| if on { flag } else { 0 })
        .sum();
        self.tells.push(
            light
                | level as u32
                | (u32::from(state.clear) * CLEAR)
                | (u32::from(state.solid) * SOLID)
                | (u32::from(state.passes) * PASSES)
                | (u32::from(rare) * RARE)
                | (u32::from(glows) * GLOWS)
                | u32::from(task) << TASK,
        );
        self.looks.push(look);
        self.has.push(has);
        self.tasks.push(task);
        self.slabs |= state.slab;
        self.partly |= state.covers == Covers::Partly;
        if let Some(layer) = state.layer {
            self.layers = self.layers.max(layer as usize + 1);
        }
        self.states.push(state);
        Some(number)
    }

    /// The number of a brightness. There are at most four of them.
    fn level(&mut self, shade: f32) -> Option<usize> {
        if let Some(known) = self.levels[..self.level_count]
            .iter()
            .position(|&level| level == shade)
        {
            return Some(known);
        }
        *self.levels.get_mut(self.level_count)? = shade;
        self.level_count += 1;
        let levels = self.levels;
        for (i, corner) in self.corner.iter_mut().enumerate() {
            // In the order of the game, as it decides the last bit.
            *corner =
                (levels[i & 3] + levels[i >> 2 & 3] + levels[i >> 4 & 3] + levels[i >> 6]) * 0.25;
        }
        self.grey.clear();
        for shade in self.shades {
            self.grey.extend(self.corner.iter().map(|corner| {
                crate::build::colour(self.rules.colour, u32::MAX, corner * shade, [1.0; 3])
            }));
        }
        Some(self.level_count - 1)
    }
}

fn look(model: &Model, nodes: &mut Vec<Node>) -> Look {
    let node = match model {
        Model::Nothing => return Look::Nothing,
        Model::Part(part) => return Look::Shape(*part),
        Model::Own => return Look::Own,
        Model::One(looks) => {
            let looks: Vec<(i32, Look)> = looks
                .iter()
                .map(|(weight, model)| (*weight as i32, look(model, nodes)))
                .collect();
            Node::One(looks.iter().map(|l| l.0).sum(), looks)
        }
        Model::All(looks) => Node::All(looks.iter().map(|model| look(model, nodes)).collect()),
    };
    nodes.push(node);
    Look::Node(nodes.len() as u32 - 1)
}

fn sides(look: Look, nodes: &[Node], shapes: &[Shape]) -> u8 {
    match look {
        Look::Nothing => 0,
        Look::Own => 127,
        Look::Shape(shape) => {
            let ends = &shapes[shape as usize].sides;
            (0..7)
                .filter(|&s| ends[s] != ends[s + 1])
                .map(|s| 1 << s)
                .sum()
        }
        Look::Node(node) => match &nodes[node as usize] {
            Node::One(_, looks) => looks
                .iter()
                .fold(0, |all, l| all | sides(l.1, nodes, shapes)),
            Node::All(looks) => looks
                .iter()
                .fold(0, |all, &l| all | sides(l, nodes, shapes)),
        },
    }
}

const DIRECTIONS: [u32; 6] = [0x8100, 0x7F00, 0x81_0000, 0x7F_0000, 0x81, 0x7F];

fn packed(direction: [f32; 3]) -> u32 {
    let part = |axis: usize| (direction[axis].clamp(-1.0, 1.0) * 127.0) as i32 as u32 & 0xFF;
    part(0) | part(1) << 8 | part(2) << 16
}

/// The side that a face looks at and its direction, both from where its corners lie.
fn by_corners(quad: &Quad, stride: usize) -> (usize, u32) {
    let corner = |i: usize, axis: usize| f32::from_bits(quad.words[i * stride + axis]);
    let across = [1, 1, 2, 2, 0, 0][quad.side as usize];
    if (1..4).all(|i| (corner(i, across) - corner(0, across)).abs() < 1.0E-5) {
        return (quad.side as usize, DIRECTIONS[quad.side as usize]);
    }
    let [a, b] = [[0, 2], [1, 3]].map(|[from, to]| {
        std::array::from_fn::<f32, 3, _>(|axis| corner(to, axis) - corner(from, axis))
    });
    let mut normal = [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ];
    let [x, y, z] = normal;
    let length = f64::from(x * x + y * y + z * z).sqrt() as f32;
    if length != 0.0 {
        normal = normal.map(|part| part / length);
    }
    let [x, y, z] = normal.map(f32::abs);
    let longest = if z > x.max(y) {
        2
    } else if x > y {
        0
    } else {
        1
    };
    let side =
        [[WEST, EAST], [DOWN, UP], [NORTH, SOUTH]][longest][usize::from(normal[longest] > 0.0)];
    (side, packed(normal))
}

/// How much of each of the four lights a corner has that lies at this place of a side.
fn by_place(side: usize, [x, y, z]: [f32; 3]) -> [f32; 4] {
    let (u, v) = match side {
        DOWN | UP => (x, z),
        NORTH | SOUTH => (y, x),
        _ => (y, z),
    };
    let (u, v) = (u.clamp(0.0, 1.0), v.clamp(0.0, 1.0));
    let (nu, nv) = (1.0 - u, 1.0 - v);
    match side {
        DOWN | EAST => [nu * v, nu * nv, u * nv, u * v],
        UP | WEST => [u * v, u * nv, nu * nv, nu * v],
        NORTH => [u * nv, u * v, nu * v, nu * nv],
        _ => [u * nv, nu * nv, nu * v, u * v],
    }
}

fn face(rules: Rules, quad: &Quad, shades: &[f32; 7], weights: &mut Vec<[[f32; 4]; 4]>) -> Face {
    let stride = quad.words.len() / 4;
    let mut words = [[0u32; 8]; 4];
    let (side, direction) = match rules.directions {
        Directions::Corners => by_corners(quad, stride),
        _ => (quad.side as usize, DIRECTIONS[quad.side as usize]),
    };
    for (corner, from) in words.iter_mut().zip(quad.words.chunks_exact(stride)) {
        corner[..3].copy_from_slice(&from[..3]);
        match rules.layout {
            _ if stride > 5 => corner[3..6].copy_from_slice(&from[3..6]),
            _ => {
                corner[3] = u32::MAX;
                corner[4..6].copy_from_slice(&from[3..5]);
            }
        }
        corner[7] = match from.get(7) {
            // Where a corner has its light, it doesn't say where it looks.
            Some(&none) if rules.lighting != Lighting::Faces => {
                corner[6] = from[6];
                none
            }
            None if rules.lighting != Lighting::Faces => from[6] & 0xFF_FFFF,
            Some(&own) if rules.directions == Directions::Model && own & 0xFF_FFFF != 0 => {
                packed(std::array::from_fn(|axis| {
                    f32::from((own >> (axis * 8)) as u8 as i8) / 127.0
                }))
            }
            _ => direction,
        };
        if let Layout::Packed(_) = rules.layout {
            // Its own light, and where the corner says that it looks.
            let glow = u32::from(quad.emission);
            corner[6] = from.get(6).copied().unwrap_or(glow << 20 | glow << 4);
            corner[7] = from.get(7).map_or(0, |own| own & 0xFF_FFFF);
        }
    }
    let (mut low, mut high) = ([32f32; 3], [-32f32; 3]);
    for corner in &words {
        for axis in 0..3 {
            low[axis] = low[axis].min(f32::from_bits(corner[axis]));
            high[axis] = high[axis].max(f32::from_bits(corner[axis]));
        }
    }
    const NEAR: f32 = 1.0E-4;
    const FAR: f32 = 0.9999;
    let across = [1, 1, 2, 2, 0, 0][side];
    let edge = |part: f32| part <= NEAR || part >= FAR;
    let partial = if rules.light_by_corner {
        let mut corners = [false; 4];
        for corner in &words {
            let mut place = 0;
            for axis in (0..3).filter(|&axis| axis != across) {
                let part = f32::from_bits(corner[axis]);
                place = place << 1 | usize::from(part >= FAR);
            }
            corners[place] = true;
        }
        !(corners.iter().all(|&seen| seen)
            && words
                .iter()
                .all(|c| (0..3).all(|axis| axis == across || edge(f32::from_bits(c[axis])))))
    } else {
        !(rules.even_tops && side < 2)
            && (0..3).any(|axis| axis != across && (low[axis] >= NEAR || high[axis] <= FAR))
    };
    // With two corners in one place it fills its side only in part, as far as it reaches.
    let partial = partial
        || rules.layout == Layout::Packed(Packing::Short)
            && words.windows(2).any(|pair| pair[0][..3] == pair[1][..3]);
    let wall = if side.is_multiple_of(2) {
        low[across] < NEAR
    } else {
        high[across] > FAR
    };
    let mut flags = 0;
    flags |= if wall { AT_WALL } else { 0 };
    let first = f32::from_bits(words[0][across]);
    let off = |corner: &[u32; 8]| (f32::from_bits(corner[across]) - first).abs();
    let level = if rules.light_by_corner {
        words.iter().all(|corner| off(corner) < 1.0E-5)
    } else {
        low[across] == high[across]
    };
    flags |= if level { LEVEL } else { 0 };
    flags |= if partial { PARTIAL } else { 0 };
    flags |= if quad.flat { FLAT } else { 0 };
    if rules.directions == Directions::Model && rules.lighting == Lighting::Faces {
        for (corner, from) in words.iter_mut().zip(quad.words.chunks_exact(stride)) {
            corner[6] = from[6];
            flags |= if from[6] != 0 { LIT } else { 0 };
        }
    }
    flags |= if words.iter().all(|c| c[3] & 0xFF_FFFF == 0xFF_FFFF) && quad.tint.is_none() {
        WHITE
    } else {
        0
    };
    let mut number = 0;
    if partial {
        let m = [low[1], high[1], low[2], high[2], low[0], high[0]];
        let measure = |i: usize| if i < 6 { m[i] } else { 1.0 - m[i - 6] };
        let mut by_corner = words.map(|corner| {
            by_place(
                side,
                std::array::from_fn(|axis| f32::from_bits(corner[axis])),
            )
        });
        for (result, pairs) in WEIGHTS[side]
            .iter()
            .enumerate()
            .take(if rules.light_by_corner { 0 } else { 4 })
        {
            by_corner[PLACE[side][result]] =
                std::array::from_fn(|i| measure(pairs[i * 2]) * measure(pairs[i * 2 + 1]));
        }
        number = weights.len() as u32;
        weights.push(by_corner);
    }
    let shade = if quad.shade == quad.side && !quad.even {
        side as u8
    } else {
        quad.shade
    };
    Face {
        words,
        shade: shades[shade as usize],
        tint: quad.tint.unwrap_or(NO_TINT),
        weights: number,
        // The shade is also an index into the table of greys.
        side: side as u8 | shade << 4,
        flags,
        layer: quad.layer.unwrap_or(NO_LAYER),
        emission: quad.emission,
        packed: Packed::default(),
    }
}
