//! What the blocks of one installation look like, ready for use.

use crate::space::Spot;
use crate::{Blend, DOWN, Directions, EAST, Glow, Layout, Lighting, NORTH, Rules, SOUTH, UP, WEST};
use std::collections::HashMap;

/// One face as the game keeps it.
#[derive(Clone, Debug)]
pub struct Quad {
    pub side: u8,
    /// Which colour of its block it takes.
    pub tint: Option<u32>,
    /// The side whose shade it has; six has none.
    pub shade: u8,
    /// Its own layer, where the game gives it one.
    pub layer: Option<u8>,
    pub emission: u8,
    /// The words of its four corners.
    pub words: Vec<u32>,
}

/// Faces on the six sides and, last, those that nothing hides.
#[derive(Clone, Debug, Default)]
pub struct Part {
    pub ambient: bool,
    pub sides: [Vec<u32>; 7],
}

#[derive(Clone, Debug)]
pub enum Model {
    Nothing,
    Part(u32),
    /// One of these by weight.
    One(Vec<(u32, Model)>),
    All(Vec<Model>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Offset {
    None,
    Aside { side: f64 },
    AsideAndDown { side: f64, down: f64 },
}

#[derive(Clone, Copy, Debug)]
pub struct FluidState {
    pub fluid: u8,
    pub height: f32,
    pub falling: bool,
}

#[derive(Clone, Debug)]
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
    /// Which of its sides are seen depends on more than its neighbours, so its section says it.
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
    pub model: Model,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Sprite {
    pub u0: f32,
    pub u1: f32,
    pub v0: f32,
    pub v1: f32,
}

#[derive(Clone, Copy, Debug)]
pub struct Fluid {
    pub layer: u8,
    pub overlay: bool,
    pub shrink: f32,
    pub still: Sprite,
    pub flowing: Sprite,
    pub behind: Sprite,
}

/// Everything that is read out of a game before its land is built.
pub struct Source<'a> {
    pub quads: &'a [Quad],
    pub parts: &'a [Part],
    pub states: &'a [State],
    /// For two states, which sides of the first are seen beside the second: a bit for each side.
    pub seen: &'a dyn Fn(usize, usize) -> u8,
    pub fluids: &'a [Fluid],
    pub shades: [f32; 7],
}

pub(crate) const AMBIENT: u8 = 1;
/// It lies in the wall of its block, or would if the block were full.
pub(crate) const AT_WALL: u8 = 1;
pub(crate) const LEVEL: u8 = 2;
pub(crate) const PARTIAL: u8 = 4;
pub(crate) const WHITE: u8 = 8;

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
}

pub(crate) const NO_TINT: u32 = u32::MAX;
pub(crate) const NO_LAYER: u8 = u8::MAX;

#[derive(Clone, Debug, Default)]
pub(crate) struct Shape {
    /// Where the faces of each side begin; the last is the end.
    pub sides: [u32; 8],
    pub ambient: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Look {
    Nothing,
    Shape(u32),
    Node(u32),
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
/// Its sides are seen wherever nothing hides them.
pub(crate) const EASY: u8 = 2;
/// Its sides need the table.
pub(crate) const ODD: u8 = 4;
/// Some of its faces are always there.
pub(crate) const LOOSE: u8 = 8;
pub(crate) const WET: u8 = 16;
pub(crate) const OPAQUE: u8 = 32;
/// Its section knows which of its sides are seen.
pub(crate) const ASKS: u8 = 64;

/// The same facts in the order in which they are needed.
pub struct Catalog {
    pub(crate) rules: Rules,
    pub(crate) faces: Vec<Face>,
    pub(crate) weights: Vec<[[f32; 4]; 4]>,
    /// The same for [`Lighting::Space`].
    pub(crate) spots: Vec<Spot>,
    /// The brightness of a block by its [`SHADE`].
    pub(crate) levels: [f32; 4],
    pub(crate) shapes: Vec<Shape>,
    pub(crate) nodes: Vec<Node>,
    pub(crate) looks: Vec<Look>,
    pub(crate) states: Vec<State>,
    /// Light and the low bits of [`SHADE`], [`CLEAR`] and [`SOLID`].
    pub(crate) tells: Vec<u32>,
    pub(crate) tasks: Vec<u8>,
    /// Sides that have any faces.
    pub(crate) has: Vec<u8>,
    pub(crate) rows: Vec<u16>,
    pub(crate) columns: Vec<u16>,
    pub(crate) width: usize,
    pub(crate) seen: Vec<u8>,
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
    pub(crate) layers: usize,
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
    pub fn new(rules: Rules, source: &Source<'_>) -> Self {
        let shades = source.shades;
        let mut weights = Vec::new();
        let mut baked: Vec<Face> = source
            .quads
            .iter()
            .map(|quad| face(rules, quad, &shades, &mut weights))
            .collect();
        let mut spots = Vec::new();
        if let Lighting::Space { later } = rules.lighting {
            let mut known = HashMap::new();
            for face in &mut baked {
                let place = face
                    .words
                    .map(|corner| [corner[0], corner[1], corner[2], corner[7]]);
                face.weights = *known.entry(place).or_insert_with(|| {
                    spots.push(Spot::new(&face.words, [0.0; 3], later));
                    spots.len() as u32 - 1
                });
            }
        }

        let mut faces = Vec::new();
        let shapes = source
            .parts
            .iter()
            .map(|part| {
                let mut shape = Shape {
                    ambient: part.ambient,
                    ..Shape::default()
                };
                for (side, quads) in part.sides.iter().enumerate() {
                    shape.sides[side] = faces.len() as u32;
                    // A shared shape is known by its number, which the last word keeps.
                    faces.extend(quads.iter().map(|&q| {
                        let mut face = baked[q as usize].clone();
                        face.words[0][7] = if rules.layout == Layout::Shared {
                            q
                        } else {
                            face.words[0][7]
                        };
                        face
                    }));
                }
                shape.sides[7] = faces.len() as u32;
                shape
            })
            .collect::<Vec<Shape>>();

        let mut levels: Vec<f32> = Vec::new();
        let mut nodes = Vec::new();
        let mut looks = Vec::new();
        let mut tells = Vec::new();
        let mut has = Vec::new();
        for state in source.states {
            let level = levels
                .iter()
                .position(|&l| l == state.shade)
                .unwrap_or_else(|| {
                    levels.push(state.shade);
                    levels.len() - 1
                });
            assert!(level < 4, "more than four shades of blocks");
            let own = rules.glow != Glow::Asker;
            let glows = rules.blend == Blend::Least && state.emissive;
            let light = if state.emissive && !glows {
                0xF0_00F0
            } else if own {
                u32::from(state.emission) << 4
            } else {
                0
            };
            let rare = state.slab || state.fluid.is_some() || state.emission > 0 && !own;
            tells.push(
                light
                    | level as u32
                    | (u32::from(state.clear) * CLEAR)
                    | (u32::from(state.solid) * SOLID)
                    | (u32::from(state.passes) * PASSES)
                    | (u32::from(rare) * RARE)
                    | (u32::from(glows) * GLOWS),
            );
            let look = look(&state.model, &mut nodes);
            looks.push(look);
            has.push(sides(look, &nodes, &shapes));
        }
        levels.resize(4, 0.0);
        let levels: [f32; 4] = std::array::from_fn(|i| levels[i]);
        let corner: Box<[f32; 256]> = Box::new(std::array::from_fn(|i| {
            // In the order of the game, as it decides the last bit.
            (levels[i & 3] + levels[i >> 2 & 3] + levels[i >> 4 & 3] + levels[i >> 6]) * 0.25
        }));
        let grey = (0..7 * 256)
            .map(|i| {
                crate::build::colour(
                    rules.colour,
                    0xFFFF_FFFF,
                    corner[i & 255] * shades[i >> 8],
                    [1.0; 3],
                )
            })
            .collect();

        let count = source.states.len();
        let mut table = vec![0u8; count * count];
        for (s, row) in table.chunks_mut(count.max(1)).enumerate() {
            if has[s] & 63 != 0 || rules.fluid.by_table && source.states[s].fluid.is_some() {
                row.iter_mut()
                    .enumerate()
                    .for_each(|(t, seen)| *seen = (source.seen)(s, t));
            }
        }
        // What hides most blocks from all sides hides them without a look at the table.
        let blocks: Vec<usize> = (0..count).filter(|&s| has[s] & 63 != 0).collect();
        let hides: Vec<bool> = (0..count)
            .map(|t| {
                blocks
                    .iter()
                    .filter(|&&s| table[s * count + t] & has[s] & 63 == 0)
                    .count()
                    * 2
                    > blocks.len()
            })
            .collect();
        let mut tasks = Vec::with_capacity(count);
        for (s, state) in source.states.iter().enumerate() {
            let sides = has[s] & 63;
            let easy = (0..count)
                .all(|t| table[s * count + t] & sides == if hides[t] { 0 } else { sides });
            let flags = [
                (hides[s], HIDES),
                (sides != 0 && easy && !state.asks, EASY),
                (sides != 0 && !easy && !state.asks, ODD),
                (has[s] & 64 != 0, LOOSE),
                (state.fluid.is_some(), WET),
                (state.solid, OPAQUE),
                (sides != 0 && state.asks, ASKS),
            ];
            tasks.push(
                flags
                    .iter()
                    .map(|&(on, flag)| if on { flag } else { 0 })
                    .sum(),
            );
        }
        for (tell, &task) in tells.iter_mut().zip(&tasks) {
            *tell |= u32::from(task) << TASK;
        }
        let (rows, columns, width, seen) = fold(&table, count);
        let layers = (source.states.iter().filter_map(|s| s.layer))
            .chain(faces.iter().map(|f| f.layer).filter(|&l| l != NO_LAYER))
            .chain(source.fluids.iter().map(|f| f.layer))
            .max()
            .map_or(0, |last| last as usize + 1);

        Self {
            rules,
            faces,
            weights,
            spots,
            levels,
            shapes,
            nodes,
            looks,
            states: source.states.to_vec(),
            tells,
            tasks,
            has,
            rows,
            columns,
            width,
            seen,
            fluids: source.fluids.to_vec(),
            shades,
            corner,
            grey,
            flat: shades.map(|shade| crate::build::colour(rules.colour, u32::MAX, shade, [1.0; 3])),
            slabs: source.states.iter().any(|s| s.slab),
            layers,
        }
    }

    /// The sides of the first state that are seen beside the second.
    pub(crate) fn seen(&self, state: usize, beside: usize) -> u8 {
        self.seen[self.rows[state] as usize * self.width + self.columns[beside] as usize]
    }
}

/// States that behave alike share a row and a column, so the table stays small in large packs.
fn fold(table: &[u8], count: usize) -> (Vec<u16>, Vec<u16>, usize, Vec<u8>) {
    let mut kinds: HashMap<Vec<u8>, u16> = HashMap::new();
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut class = |line: Vec<u8>, lines: &mut Vec<Vec<u8>>| {
        *kinds.entry(line.clone()).or_insert_with(|| {
            lines.push(line);
            (lines.len() - 1) as u16
        })
    };
    let columns: Vec<u16> = (0..count)
        .map(|t| {
            class(
                (0..count).map(|s| table[s * count + t]).collect(),
                &mut lines,
            )
        })
        .collect();
    let width = lines.len();
    let mut kinds: HashMap<Vec<u8>, u16> = HashMap::new();
    let mut seen = Vec::new();
    let rows = (0..count)
        .map(|s| {
            let line: Vec<u8> = lines.iter().map(|column| column[s]).collect();
            let next = kinds.len() as u16;
            *kinds.entry(line).or_insert_with_key(|line| {
                seen.extend_from_slice(line);
                next
            })
        })
        .collect();
    (rows, columns, width, seen)
}

fn look(model: &Model, nodes: &mut Vec<Node>) -> Look {
    let node = match model {
        Model::Nothing => return Look::Nothing,
        Model::Part(part) => return Look::Shape(*part),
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
            Layout::Plain | Layout::Directed => corner[3..6].copy_from_slice(&from[3..6]),
            Layout::Shared => {
                corner[3] = u32::MAX;
                corner[4..6].copy_from_slice(&from[3..5]);
            }
        }
        corner[7] = match from.get(7) {
            _ if rules.lighting != Lighting::Faces => from[6],
            Some(&own) if rules.directions == Directions::Model && own & 0xFF_FFFF != 0 => {
                packed(std::array::from_fn(|axis| {
                    f32::from((own >> (axis * 8)) as u8 as i8) / 127.0
                }))
            }
            _ => direction,
        };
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
    let wall = if side.is_multiple_of(2) {
        low[across] < NEAR
    } else {
        high[across] > FAR
    };
    let mut flags = 0;
    flags |= if wall { AT_WALL } else { 0 };
    flags |= if low[across] == high[across] {
        LEVEL
    } else {
        0
    };
    flags |= if partial { PARTIAL } else { 0 };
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
    let shade = if quad.shade == quad.side {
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
    }
}
