//! Water, lava and whatever else flows.

use crate::build::{Work, parts_of, row};
use crate::catalog::{Catalog, Fluid, FluidState, GLOWS, Sprite};
use crate::light::LIGHT;
use crate::packed::Wave;
use crate::{Corners, Covers, DOWN, EAST, Layout, Mesh, NORTH, SOUTH, UP, WEST, cell, step};
use std::f64::consts::{FRAC_PI_2, PI};
use std::sync::OnceLock;

/// The tables with which the game measures angles.
struct Angles {
    sin: Vec<f32>,
    arc: Vec<(f64, f64)>,
}

fn angles() -> &'static Angles {
    static ANGLES: OnceLock<Angles> = OnceLock::new();
    ANGLES.get_or_init(|| Angles {
        sin: (0..65536)
            .map(|i| (f64::from(i) * PI * 2.0 / 65536.0).sin() as f32)
            .collect(),
        arc: (0..257)
            .map(|i| {
                let angle = (f64::from(i) / 256.0).asin();
                (angle, angle.cos())
            })
            .collect(),
    })
}

fn angle(mut a: f64, mut b: f64) -> f64 {
    const BIAS: f64 = f64::from_bits(4_805_340_802_404_319_232);
    let length = b * b + a * a;
    if length.is_nan() {
        return f64::NAN;
    }
    let (below, behind) = (a < 0.0, b < 0.0);
    a = a.abs();
    b = b.abs();
    let steep = a > b;
    if steep {
        std::mem::swap(&mut a, &mut b);
    }
    let half = 0.5 * length;
    let guess =
        f64::from_bits((6_910_469_410_427_058_090_i64 - (length.to_bits() as i64 >> 1)) as u64);
    let scale = guess * (1.5 - half * guess * guess);
    b *= scale;
    a *= scale;
    let biased = BIAS + a;
    let (arc, cos) = angles().arc[(biased.to_bits() & 0xFFFF_FFFF) as usize];
    let rest = a * cos - b * (biased - BIAS);
    let mut result = arc + (6.0 + rest * rest) * rest * 0.166_666_666_666_666_66;
    if steep {
        result = FRAC_PI_2 - result;
    }
    if behind {
        result = PI - result;
    }
    if below { -result } else { result }
}

fn sin_cos(rounds: bool, angle: f32) -> (f32, f32) {
    let sin = &angles().sin;
    if rounds {
        let (a, at) = (f64::from(angle), |v: f64| sin[(v as i64 & 0xFFFF) as usize]);
        let turns = a.abs() * 10430.378350470453;
        let s = at(turns + 0.5);
        return (if a >= 0.0 { s } else { -s }, at(turns + 16384.0 + 0.5));
    }
    let at = |v: f32| sin[(v as i32 & 0xFFFF) as usize];
    (at(angle * 10430.378), at(angle * 10430.378 + 16384.0))
}

/// The eight places of the two triangles on top, as pictures.
struct Picture<'a> {
    sprite: &'a Sprite,
    sixteenths: bool,
}

impl Picture<'_> {
    fn across(&self, part: f32, low: f32, high: f32) -> f32 {
        if self.sixteenths {
            low + (high - low) * part / 16.0
        } else {
            low + (high - low) * part
        }
    }
    fn u(&self, part: f32) -> f32 {
        self.across(part, self.sprite.u0, self.sprite.u1)
    }
    fn v(&self, part: f32) -> f32 {
        self.across(part, self.sprite.v0, self.sprite.v1)
    }
    /// A place around the middle, by how far it is turned away from it.
    fn turned(&self, by: f32) -> f32 {
        if self.sixteenths {
            8.0 + by * 16.0
        } else {
            0.5 + by
        }
    }
    fn half(&self) -> f32 {
        if self.sixteenths { 8.0 } else { 0.5 }
    }
    fn height(&self, height: f32) -> f32 {
        if self.sixteenths {
            (1.0 - height) * 16.0 * 0.5
        } else {
            (1.0 - height) * 0.5
        }
    }
}

type Corner = ([f64; 3], [f32; 2]);

struct Sides {
    light: u32,
    shade: f32,
    tint: [f32; 3],
    color: u32,
    side: usize,
}

impl Work<'_> {
    fn fluid_at(&self, at: usize) -> Option<FluidState> {
        self.catalog.states[self.section.cells[at] as usize].fluid
    }

    pub(crate) fn same(&self, at: usize, fluid: u8) -> bool {
        self.fluid_at(at).is_some_and(|f| f.fluid == fluid)
    }

    fn hides(&self, at: usize, side: usize, height: f32) -> bool {
        let most = self.catalog.states[self.section.cells[at] as usize].hides[side];
        if side == UP {
            height >= 1.0 && most >= 1.0
        } else {
            height <= most
        }
    }

    /// The light of a fluid is that of its block or of the one above.
    pub(crate) fn fluid_light(&self, at: usize) -> u32 {
        let (a, b) = (self.tells[at], self.tells[step(at, UP)]);
        if (a | b) & GLOWS != 0 {
            return LIGHT;
        }
        (a & 0xF0).max(b & 0xF0) | (a & 0xF0_0000).max(b & 0xF0_0000)
    }

    pub(crate) fn height(&self, at: usize, fluid: u8) -> f32 {
        let state = &self.catalog.states[self.section.cells[at] as usize];
        match state.fluid {
            Some(own) if own.fluid == fluid => {
                if self.same(step(at, UP), fluid) {
                    1.0
                } else {
                    own.height
                }
            }
            _ => {
                if state.firm {
                    -1.0
                } else {
                    0.0
                }
            }
        }
    }

    /// The height of the corner towards north and west, over the four blocks around it.
    fn around(&self, at: usize, fluid: u8) -> f32 {
        let missing = self.catalog.rules.fluid.corners == Corners::Missing;
        let (mut sum, mut count) = (0f32, 0);
        for i in 0..4 {
            let near = at - (i & 1) - (i >> 1) * 20;
            if self.same(step(near, UP), fluid) {
                return 1.0;
            }
            let state = &self.catalog.states[self.section.cells[near] as usize];
            match state.fluid {
                Some(own) if own.fluid == fluid => {
                    if missing {
                        // A source, or what falls from one, counts eleven times.
                        if own.falling || own.height <= 1.0 / 9.0 {
                            sum += own.height * 10.0;
                            count += 10;
                        }
                        sum += own.height;
                        count += 1;
                    } else if own.height >= 0.8 {
                        sum += own.height * 10.0;
                        count += 10;
                    } else {
                        sum += own.height;
                        count += 1;
                    }
                }
                _ if state.firm => {}
                _ => {
                    sum += if missing { 1.0 } else { 0.0 };
                    count += 1;
                }
            }
        }
        if missing {
            1.0 - sum / count as f32
        } else {
            sum / count as f32
        }
    }

    fn between(&self, fluid: u8, own: f32, a: f32, b: f32, corner: usize) -> f32 {
        if a >= 1.0 || b >= 1.0 {
            return 1.0;
        }
        let (mut sum, mut count) = (0f32, 0f32);
        let mut add = |height: f32| {
            if height >= 0.8 {
                sum += height * 10.0;
                count += 10.0;
            } else if height >= 0.0 {
                sum += height;
                count += 1.0;
            }
        };
        if a > 0.0 || b > 0.0 {
            let height = self.height(corner, fluid);
            if height >= 1.0 {
                return 1.0;
            }
            add(height);
        }
        add(own);
        add(b);
        add(a);
        sum / count
    }

    /// Where the fluid flows to, without its depth.
    fn flow(&self, at: usize, own: FluidState) -> (f64, f64) {
        let catalog = self.catalog;
        let rules = &catalog.rules.fluid;
        let whole = rules.corners == Corners::Missing;
        let (mut fx, mut fz) = (0f64, 0f64);
        for (side, dx, dz) in [
            (NORTH, 0.0, -1.0),
            (EAST, 1.0, 0.0),
            (SOUTH, 0.0, 1.0),
            (WEST, -1.0, 0.0),
        ] {
            let near = step(at, side);
            let state = &catalog.states[self.section.cells[near] as usize];
            let distance = if whole {
                // Here heights count in ninths from above.
                let depth = |f: Option<FluidState>| {
                    f.filter(|f| f.fluid == own.fluid)
                        .map(|f| (f.height * 9.0).round() as i32 - 1)
                };
                let mine = depth(Some(own)).unwrap_or(0);
                match depth(state.fluid) {
                    Some(d) => (d - mine) as f32,
                    None if state.blocks => 0.0,
                    None => depth(self.fluid_at(step(near, DOWN)))
                        .map_or(0.0, |d| (d - (mine - 8)) as f32),
                }
            } else {
                let reach = |f: Option<FluidState>| match f {
                    None => Some(0.0),
                    Some(f) => (f.fluid == own.fluid).then_some(f.height),
                };
                match reach(state.fluid) {
                    None => continue,
                    Some(0.0) => match reach(self.fluid_at(step(near, DOWN))) {
                        Some(h) if !state.blocks && h > 0.0 => own.height - (h - 0.888_888_9),
                        _ => 0.0,
                    },
                    Some(h) => own.height - h,
                }
            };
            if distance != 0.0 {
                fx += f64::from(dx * distance);
                fz += f64::from(dz * distance);
            }
        }
        let length = |x: f64, y: f64, z: f64| {
            let l = (x * x + y * y + z * z).sqrt();
            if rules.short_length {
                f64::from(l as f32)
            } else {
                l
            }
        };
        let mut down = 0.0;
        if own.falling {
            let wall = |at: usize, side: usize| {
                let state = &catalog.states[self.section.cells[at] as usize];
                !self.same(at, own.fluid) && !state.ice && state.sturdy >> side & 1 != 0
            };
            if [NORTH, EAST, SOUTH, WEST]
                .into_iter()
                .any(|side| wall(step(at, side), side) || wall(step(step(at, side), UP), side))
            {
                let l = length(fx, 0.0, fz);
                (fx, fz) = if l < rules.still {
                    (0.0, 0.0)
                } else {
                    (fx / l, fz / l)
                };
                down = -6.0;
            }
        }
        let l = length(fx, down, fz);
        if l < rules.still {
            (0.0, 0.0)
        } else {
            (fx / l, fz / l)
        }
    }

    /// How high a fluid stands at the corners of its block: north-west, south-west, south-east and
    /// north-east.
    fn heights(&self, at: usize, fluid: u8) -> [f32; 4] {
        let mine = self.height(at, fluid);
        if mine >= 1.0 {
            return [1.0; 4];
        }
        let h = [NORTH, SOUTH, WEST, EAST].map(|side| self.height(step(at, side), fluid));
        let corner = |a: f32, b: f32, za: usize, xb: usize| {
            self.between(fluid, mine, a, b, step(step(at, za), xb))
        };
        [
            corner(h[0], h[2], NORTH, WEST),
            corner(h[1], h[2], SOUTH, WEST),
            corner(h[1], h[3], SOUTH, EAST),
            corner(h[0], h[3], NORTH, EAST),
        ]
    }

    /// The places in the picture for the same corners on top, and whether that is the one that
    /// flows.
    fn top_picture(&self, at: usize, own: FluidState, kind: &Fluid) -> ([[f32; 2]; 4], bool) {
        let rules = &self.catalog.rules.fluid;
        let (fx, fz) = self.flow(at, own);
        let flows = fx != 0.0 || fz != 0.0;
        let p = Picture {
            sprite: if flows { &kind.flowing } else { &kind.still },
            sixteenths: rules.sixteenths,
        };
        let mut uv = if flows {
            let turn = angle(fz, fx);
            let turn = if rules.turned_first {
                (turn - FRAC_PI_2) as f32
            } else {
                turn as f32 - FRAC_PI_2 as f32
            };
            let (s, c) = sin_cos(rules.rounds_angles, turn);
            let (s, c) = (s * 0.25, c * 0.25);
            let at = |u: f32, v: f32| [p.u(u), p.v(v)];
            let plus = |c: f32| {
                if rules.sums_in_turn {
                    p.turned(c) + s
                } else {
                    p.turned(c + s)
                }
            };
            [
                at(p.turned(-c - s), plus(-c)),
                at(plus(-c), plus(c)),
                at(plus(c), p.turned(c - s)),
                at(p.turned(c - s), p.turned(-c - s)),
            ]
        } else {
            let (low, high) = (p.u(0.0), p.u(p.half() * 2.0));
            let (near, far) = (p.v(0.0), p.v(p.half() * 2.0));
            [[low, near], [low, far], [high, far], [high, near]]
        };
        if rules.shrinks {
            for axis in 0..2 {
                let middle = (uv[0][axis] + uv[1][axis] + uv[2][axis] + uv[3][axis]) / 4.0;
                uv.iter_mut()
                    .for_each(|c| c[axis] += kind.shrink * (middle - c[axis]));
            }
        }
        (uv, flows)
    }

    /// Whether the top can be seen from below too.
    fn open_above(&self, above: usize, fluid: u8) -> bool {
        (0..9).any(|i| {
            let near = above - 21 + i % 3 + i / 3 * 20;
            let state = &self.catalog.states[self.section.cells[near] as usize];
            !self.same(near, fluid) && !state.lid
        })
    }

    /// The faces of a fluid where corners are packed.
    pub(crate) fn waves(&mut self, mesh: &mut Mesh, block: [usize; 3]) {
        /// How far a fluid stays away from its walls.
        const THIN: f32 = 0.001;
        let catalog = self.catalog;
        let at = cell(block[0], block[1], block[2]);
        let state = &catalog.states[self.section.cells[at] as usize];
        let Some(own) = state.fluid.filter(|fluid| fluid.drawn) else {
            return;
        };
        let fluid = own.fluid;
        let shore = catalog.rules.fluid.shore;
        let mut seen: [bool; 6] = std::array::from_fn(|side| {
            let near = step(at, side);
            if shore.is_some() {
                let height = if side == DOWN { 0.888_888_9 } else { 1.0 };
                return !self.same(near, fluid)
                    && (side == UP || self.touches(at, side) && self.touches(near, side ^ 1))
                    && (side != DOWN || self.open(at, side, height));
            }
            let seen = if catalog.rules.fluid.bare {
                let beside = &catalog.states[self.section.cells[near] as usize];
                let hides =
                    beside.covers != Covers::Nothing && beside.sturdy >> (side ^ 1) & 1 != 0;
                side == UP || !hides
            } else {
                !self.hides(at, side ^ 1, 1.0) && (side == UP || !self.hides(near, side, 1.0))
            };
            seen && !self.same(near, fluid)
                && (side != DOWN || !self.hides(near, DOWN, 0.888_888_9))
        });
        if !seen.contains(&true) {
            return;
        }
        let kind = &catalog.fluids[fluid as usize];
        // Whether its top is seen from below too.
        let mut inside = true;
        let mine = self.height(at, fluid);
        let [mut nw, mut sw, mut se, mut ne] = match shore {
            Some(_) if mine >= 1.0 => [1.0; 4],
            Some(shore) => {
                let near = [NORTH, SOUTH, WEST, EAST].map(|side| {
                    let reached = self.touches(at, side) && self.open(at, side, 1.0);
                    seen[side] &= reached;
                    (side, self.height(step(at, side), fluid), reached)
                });
                let [north, south, west, east] = near;
                [[north, west], [south, west], [south, east], [north, east]]
                    .map(|near| self.meets(at, fluid, mine, near, shore.shaped))
            }
            None => self.heights(at, fluid),
        };
        let low = nw.min(sw).min(se.min(ne));
        if let Some(shore) = shore
            && seen[UP]
        {
            let high = nw.max(sw).max(se.max(ne));
            seen[UP] = self.surfaces(at, low, high);
            if !seen.contains(&true) {
                return;
            }
            seen[UP] &= self.open(at, UP, low);
            if seen[UP] && own.source {
                let from = self.seen_from(at, fluid, shore.hides);
                seen[UP] = from != 0 || !shore.hides;
                inside = from == 3;
            }
        }
        let bottom = if seen[DOWN] { THIN } else { 0.0 };
        let moves = |picture: usize| kind.moves[picture].map_or(0, |number| number + 1);
        let wave = Wave {
            at,
            block,
            side: UP,
            corners: Default::default(),
            wall: false,
            straight: true,
            soft: kind.soft,
            shade: 1.0,
            layer: kind.layer as usize,
            moves: 0,
        };
        let above = step(at, UP);
        let touching = catalog.rules.fluid.touching;
        let covered = || {
            let full = catalog.states[self.section.cells[above] as usize].solid;
            self.hides(above, UP, low) && !(touching && full)
        };
        if seen[UP] && (shore.is_some() || !covered()) {
            [nw, sw, se, ne] = [nw, sw, se, ne].map(|h| h - THIN);
            let (uv, flows) = self.top_picture(at, own, kind);
            let even = |a: f32, b: f32| (a - b).abs() <= 0.011;
            let level = even(ne, nw) && even(nw, se) && even(se, sw) && even(sw, ne);
            let peak = |h: f32| h > nw && h > se || h < nw && h < se;
            let mut corners = [
                ([0.0, nw, 0.0], uv[0]),
                ([0.0, sw, 1.0], uv[1]),
                ([1.0, se, 1.0], uv[2]),
                ([1.0, ne, 0.0], uv[3]),
            ];
            // The fold goes through the corners that stick out.
            if level || peak(ne) || peak(sw) {
                corners.rotate_right(1);
            }
            let top = Wave {
                corners,
                straight: if catalog.rules.layout.turns() {
                    !flows
                } else {
                    level
                },
                moves: moves(usize::from(flows)),
                ..wave
            };
            let open = if shore.is_some() {
                inside
            } else {
                self.open_above(above, fluid)
            };
            self.packed_fluid(mesh, &top, open);
        }
        if seen[DOWN] {
            let s = &kind.still;
            let below = Wave {
                side: DOWN,
                corners: [
                    ([0.0, bottom, 1.0], [s.u0, s.v1]),
                    ([0.0, bottom, 0.0], [s.u0, s.v0]),
                    ([1.0, bottom, 0.0], [s.u1, s.v0]),
                    ([1.0, bottom, 1.0], [s.u1, s.v1]),
                ],
                moves: moves(0),
                ..wave
            };
            let open = shore.is_some() && self.seen_below(at, fluid);
            self.packed_fluid(mesh, &below, open);
        }
        const FAR: f32 = 1.0 - THIN;
        for side in catalog.rules.fluid.sides {
            let (h0, h1, x0, x1, z0, z1) = match side {
                NORTH => (nw, ne, 0.0, 1.0, THIN, THIN),
                SOUTH => (se, sw, 1.0, 0.0, FAR, FAR),
                WEST => (sw, nw, THIN, THIN, 1.0, 0.0),
                _ => (ne, se, FAR, FAR, 0.0, 1.0),
            };
            let near = step(at, side);
            let high = h0.max(h1);
            if !seen[side]
                || match shore {
                    Some(_) => !self.open(at, side, high),
                    None => self.hides(near, side, high),
                }
            {
                continue;
            }
            let beside = catalog.states[self.section.cells[near] as usize].overlay;
            let behind = kind.overlay && beside >> (side ^ 1) & 1 != 0;
            let p = Picture {
                sprite: if behind { &kind.behind } else { &kind.flowing },
                sixteenths: catalog.rules.fluid.sixteenths,
            };
            let (mut u0, mut u1, v) = (p.u(0.0), p.u(p.half()), p.v(p.half()));
            if shore.is_some() {
                // Its picture lies the other way round there.
                std::mem::swap(&mut u0, &mut u1);
            }
            let wall = Wave {
                side,
                corners: [
                    ([x1, h1, z1], [u1, p.v(p.height(h1))]),
                    ([x1, bottom, z1], [u1, v]),
                    ([x0, bottom, z0], [u0, v]),
                    ([x0, h0, z0], [u0, p.v(p.height(h0))]),
                ],
                wall: true,
                shade: if side == NORTH || side == SOUTH {
                    0.8
                } else {
                    0.6
                },
                moves: moves(if behind { 2 } else { 1 }),
                ..wave
            };
            self.packed_fluid(mesh, &wall, !behind);
        }
    }

    pub(crate) fn fluid(&mut self, mesh: &mut Mesh, place: [usize; 3]) {
        let (catalog, section) = (self.catalog, self.section);
        let rules = &catalog.rules.fluid;
        let at = cell(place[0], place[1], place[2]);
        let number = section.cells[at] as usize;
        let state = &catalog.states[number];
        let Some(own) = state.fluid.filter(|fluid| fluid.drawn) else {
            return;
        };
        let fluid = own.fluid;
        let seen: [bool; 6] = std::array::from_fn(|side| {
            let near = step(at, side);
            if rules.by_table {
                return self.seen(place, side);
            }
            if self.same(near, fluid) {
                return false;
            }
            // The block that holds the fluid can hide it itself.
            side == UP
                || !(self.hides(at, side ^ 1, 1.0)
                    || side == DOWN && self.hides(near, DOWN, 0.888_888_9))
        });
        if !seen.contains(&true) {
            return;
        }
        let kind = &catalog.fluids[fluid as usize];
        let color = self.color(place, None);
        let (south, east) = (step(at, SOUTH), step(at, EAST));
        let [mut nw, mut sw, mut se, mut ne] = if rules.corners == Corners::Between {
            self.heights(at, fluid)
        } else {
            [at, south, step(south, EAST), east].map(|at| self.around(at, fluid))
        };

        let add = |a: f64, b: f64| {
            if rules.short {
                f64::from(a as f32 + b as f32)
            } else {
                a + b
            }
        };
        let from: [f64; 3] = std::array::from_fn(|axis| match catalog.rules.layout {
            // A shared shape is as high as its fluid, wherever it stands.
            Layout::Shared { .. } if axis == 1 => 0.0,
            _ if rules.by_table => place[axis] as f64 + f64::from(section.origin[axis]),
            _ => place[axis] as f64,
        });
        const THIN: f64 = 0.001f32 as f64;
        let bottom = if seen[DOWN] && !rules.by_table {
            THIN
        } else {
            0.0
        };
        let shade = if rules.by_table {
            [0.5, 1.0, 0.8, 0.8, 0.6, 0.6]
        } else {
            std::array::from_fn(|side| catalog.shades[side])
        };
        let tint = parts_of(color);
        let layer = kind.layer as usize;
        let origin = if rules.by_table {
            section.origin.map(f64::from)
        } else {
            [0.0; 3]
        };
        let mut put = |corners: [Corner; 4], sides: &Sides, back: bool| {
            face(catalog, mesh, layer, place, origin, &corners, sides);
            if back {
                let [a, b, c, d] = corners;
                // The back of a top starts at the same corner, that of a wall at the last.
                let turned = if sides.side == UP || catalog.rules.shared() {
                    [a, d, c, b]
                } else {
                    [d, c, b, a]
                };
                face(
                    catalog,
                    mesh,
                    layer,
                    place,
                    origin,
                    &turned,
                    &Sides {
                        side: sides.side ^ 1,
                        ..*sides
                    },
                );
            }
        };
        let [x, y, z] = from;
        let above = step(at, UP);
        if seen[UP] && (rules.by_table || !self.hides(above, UP, nw.min(sw).min(se.min(ne)))) {
            [nw, sw, se, ne] = [nw, sw, se, ne].map(|h| h - 0.001);
            let (uv, _) = self.top_picture(at, own, kind);
            let top = |dx: f64, dz: f64, h: f32| [add(x, dx), add(y, f64::from(h)), add(z, dz)];
            let corners = [
                (top(0.0, 0.0, nw), uv[0]),
                (top(0.0, 1.0, sw), uv[1]),
                (top(1.0, 1.0, se), uv[2]),
                (top(1.0, 0.0, ne), uv[3]),
            ];
            let open = self.open_above(above, fluid);
            put(
                corners,
                &Sides {
                    light: self.fluid_light(at),
                    shade: shade[UP],
                    tint,
                    color,
                    side: UP,
                },
                open,
            );
        }
        if seen[DOWN] {
            let (s, low) = (&kind.still, add(y, bottom));
            let near = (add(x, 1.0), add(z, 1.0));
            let corners = if catalog.rules.shared() {
                [
                    ([x, low, z], [s.u0, s.v0]),
                    ([near.0, low, z], [s.u1, s.v0]),
                    ([near.0, low, near.1], [s.u1, s.v1]),
                    ([x, low, near.1], [s.u0, s.v1]),
                ]
            } else {
                [
                    ([x, low, near.1], [s.u0, s.v1]),
                    ([x, low, z], [s.u0, s.v0]),
                    ([near.0, low, z], [s.u1, s.v0]),
                    ([near.0, low, near.1], [s.u1, s.v1]),
                ]
            };
            let tint = if rules.by_table { [1.0; 3] } else { tint };
            put(
                corners,
                &Sides {
                    light: self.fluid_light(step(at, DOWN)),
                    shade: shade[DOWN],
                    tint,
                    color,
                    side: DOWN,
                },
                false,
            );
        }
        let (right, back) = (add(x, 1.0), add(z, 1.0));
        for side in rules.sides {
            let (h0, h1, x0, x1, z0, z1) = match side {
                NORTH => (nw, ne, x, right, add(z, THIN), add(z, THIN)),
                SOUTH => (se, sw, right, x, add(back, -THIN), add(back, -THIN)),
                WEST => (sw, nw, add(x, THIN), add(x, THIN), back, z),
                _ => (ne, se, add(right, -THIN), add(right, -THIN), z, back),
            };
            let near = step(at, side);
            if !seen[side] || !rules.by_table && self.hides(near, side, h0.max(h1)) {
                continue;
            }
            let beside = catalog.states[section.cells[near] as usize].overlay;
            let behind = kind.overlay && beside >> (side ^ 1) & 1 != 0;
            let p = Picture {
                sprite: if behind { &kind.behind } else { &kind.flowing },
                sixteenths: rules.sixteenths,
            };
            let (u0, u1, v) = (p.u(0.0), p.u(p.half()), p.v(p.half()));
            let corners = [
                ([x0, add(y, f64::from(h0)), z0], [u0, p.v(p.height(h0))]),
                ([x1, add(y, f64::from(h1)), z1], [u1, p.v(p.height(h1))]),
                ([x1, add(y, bottom), z1], [u1, v]),
                ([x0, add(y, bottom), z0], [u0, v]),
            ];
            let light = self.fluid_light(if rules.side_light { near } else { at });
            put(
                corners,
                &Sides {
                    light,
                    shade: shade[UP] * shade[side],
                    tint,
                    color,
                    side,
                },
                !behind || kind.both,
            );
        }
    }
}

fn face(
    catalog: &Catalog,
    mesh: &mut Mesh,
    layer: usize,
    place: [usize; 3],
    origin: [f64; 3],
    corners: &[Corner; 4],
    sides: &Sides,
) {
    if let Layout::Shared { colours } = catalog.rules.layout {
        let mut words = [0u32; 32];
        for ((at, uv), to) in corners.iter().zip(words.chunks_exact_mut(8)) {
            to[0] = (at[0] as f32 - place[0] as f32).to_bits();
            to[1] = (at[1] as f32).to_bits();
            to[2] = (at[2] as f32 - place[2] as f32).to_bits();
            to[3] = uv[0].to_bits();
            to[4] = uv[1].to_bits();
            to[5] = if colours { u32::MAX } else { 0 };
        }
        let index = mesh.fluid_shape(layer, words);
        let shade = (sides.shade * 255.0 + 0.5).floor() as u32 & 0xFF;
        return row(
            &mut mesh.layers[layer],
            place.map(|p| p as f32),
            sides.color,
            [shade; 4],
            [sides.light; 4],
            index,
            colours,
        );
    }
    let light = sides.shade;
    let color = [0, 1, 2].map(|i| ((light * sides.tint[i]) * 255.0) as i32 as u32 & 0xFF);
    let solid = ((!sides.color >> 24) as f32 / 255.0 * 255.0) as u32;
    let color = solid << 24 | color[2] << 16 | color[1] << 8 | color[0];
    for (at, uv) in corners {
        let at: [f32; 3] = std::array::from_fn(|axis| (at[axis] - origin[axis]) as f32);
        let words = [
            at[0].to_bits(),
            at[1].to_bits(),
            at[2].to_bits(),
            color,
            uv[0].to_bits(),
            uv[1].to_bits(),
            sides.light,
            0x7F00,
        ];
        mesh.layers[layer].extend_from_slice(
            &words[..if catalog.rules.layout == Layout::Plain {
                7
            } else {
                8
            }],
        );
    }
}
