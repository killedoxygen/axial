//! What the blocks of this installation look like, learned when they are first met.

use super::climate::{self, Climates};
use super::old;
use super::parts::{NONE, Now};
use super::sodium::{self, Sodium, sodium};
use super::tint::{self, Hue, Probe};
use crate::args;
use crate::jvm::{Done, Env, Failed, Kept, failed};
use axial_land::{
    BiomeBlend, Blend, Catalog, Colour, Corners, Covers, Directions, EAST, Fluid, FluidRules,
    FluidState, Glow, Layout, Lighting, Middle, Model, NO_DIRECTION, NORTH, Offset, Packing, Part,
    Pick, Quad, Rules, SOUTH, Shore, Slopes, Sprite, State, WEST,
};
use jni_sys::{JNIEnv, jobject};
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;

/// A block as the connection needs to know it, beside what the catalog says.
pub struct Met {
    pub state: Kept,
    /// Something else draws a part of it, like the lid of a chest.
    pub entity: bool,
    /// The game has to build it, because nothing else knows its model.
    pub foreign: bool,
    /// Its model is another one at every place.
    pub own: bool,
    /// So are its light and its shape.
    pub varies: bool,
    /// The colours that it asks for. That of its fluid has no number.
    pub tints: Vec<(Option<u32>, Tint)>,
    /// Whether one of them comes from biomes.
    pub blends: bool,
    pub block: Kept,
    /// Nothing shines through it.
    pub solid: bool,
    /// It is as bright as the brightest of its neighbours.
    pub borrows: bool,
    /// Its look is up to what lies beside it, and only its own code knows how.
    pub actual: bool,
}

/// What was found out about a state.
pub struct Found {
    pub state: State,
    pub foreign: bool,
    pub entity: bool,
    pub borrows: bool,
    pub actual: bool,
    pub block: Kept,
}

thread_local! {
    static ALONE: Cell<jobject> = const { Cell::new(NONE) };
    /// The land and the place where a state is looked at, if not by itself.
    static HERE: Cell<[jobject; 2]> = const { Cell::new([NONE; 2]) };
    /// The last place beside the first that it was asked for.
    static BESIDE: Cell<Option<[i32; 3]>> = const { Cell::new(None) };
}

/// The land and the place where a state is looked at, if not by itself.
pub fn looked_at() -> Option<[jobject; 2]> {
    Some(HERE.get()).filter(|here| !here[0].is_null())
}

unsafe extern "system" fn alone(env: *mut JNIEnv, _: jobject, place: jobject) -> jobject {
    let now = Now::new(Env(env));
    let at = |name| now.int(place, name, &[]).unwrap_or(i32::MIN);
    let place = [at("Vec3i.getX"), at("Vec3i.getY"), at("Vec3i.getZ")];
    if place != [0; 3] {
        BESIDE.set(Some(place));
    }
    ALONE.get()
}

const HIDES: &str = "Block.hidesNeighborFace";
const GLOWS: &str = "Block.getLightEmission";
const OVERLAYS: &str = "Block.shouldDisplayFluidOverlay";

/// Where a colour comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tint {
    /// The same everywhere.
    Fixed(u32),
    /// That of the biomes around a place beside the block.
    Blend {
        resolver: u8,
        by: [i32; 3],
        /// Only that of the place itself, and not blended.
        alone: bool,
        /// It goes over into the colours of the blocks beside it.
        flows: bool,
    },
    /// Only the game knows.
    Ask,
}

/// A plain model that several states share.
struct Shape {
    model: Kept,
    /// The layer a model chose itself, where Forge lets it.
    layer: Option<u8>,
    /// Its faces may be drawn in a simpler layer.
    falls: bool,
    part: u32,
    /// The sides at which it has faces.
    sides: u8,
    tints: Vec<u32>,
}

pub struct Known {
    pub catalog: Catalog,
    pub met: Vec<Met>,
    /// The layers of the game in the order in which they were met.
    pub layers: Vec<Kept>,
    /// The one that shines through.
    pub through: Option<u8>,
    fluids: Vec<Kept>,
    shapes: HashMap<i32, Vec<Shape>>,
    /// What states are like at single places, by their number.
    variants: HashMap<u16, Vec<u16>>,
    /// Parts that blocks have at single places.
    pub own: HashMap<Part, u32>,
    /// The sides at which the model that was read last has faces, and its colours.
    sides: u8,
    tints: Vec<u32>,
    probe: Option<Probe>,
    pub resolvers: Vec<Kept>,
    pub biomes: Vec<Kept>,
    /// Where every kind of colour comes from in every biome.
    pub hues: Vec<Vec<Hue>>,
    pub climates: Option<Climates>,
    pub blend: Option<BiomeBlend>,
    /// What it stands on, without holding it back from being thrown away.
    level: Kept,
    view: Kept,
    models: Kept,
    pub ambient: bool,
    /// Leaves are drawn without holes.
    full_leaves: bool,
    dirs: [Kept; 6],
    empty: Kept,
    zero: Kept,
    random: Kept,
    painter: Kept,
    /// A land with nothing but one block.
    alone: Option<Kept>,
    /// Who draws the land instead of the game, and its lists of colours.
    pub sodium: Option<Sodium>,
    pub colors: Kept,
    /// The pictures that move, as far as somebody has to be told that they are seen.
    pub moving: Vec<Kept>,
    /// Which catalog this is, so that older numbers are not taken for its own.
    pub round: u16,
}

/// Who else has a say in how blocks are drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Loader {
    Forge,
    /// The renderer that comes with the library of Fabric.
    Indigo,
    Other,
}

fn loader(now: Now) -> Loader {
    if now.has("Forge") {
        Loader::Forge
    } else if now
        .class("net/fabricmc/fabric/impl/client/indigo/renderer/IndigoRenderer")
        .is_ok()
    {
        Loader::Indigo
    } else {
        Loader::Other
    }
}

fn rules(now: Now, sodium: Option<Sodium>, shore: Option<Shore>) -> Rules {
    if now.old() {
        return old::rules(now);
    }
    let modern = FluidRules {
        corners: Corners::Between,
        short: true,
        sixteenths: false,
        shrinks: true,
        side_light: false,
        by_table: false,
        short_length: false,
        turned_first: false,
        rounds_angles: false,
        sums_in_turn: false,
        sides: [NORTH, EAST, SOUTH, WEST],
        still: 1.0E-4,
        touching: false,
        bare: false,
        shore: None,
    };
    if let Some(sodium) = sodium {
        return Rules {
            layout: Layout::Packed(match sodium {
                Sodium::Five => Packing::Apart,
                Sodium::Embeddium => Packing::Short,
                Sodium::Six | Sodium::Eight => Packing::Long,
                Sodium::Nine => Packing::Middle,
            }),
            blend: match sodium {
                Sodium::Five | Sodium::Embeddium | Sodium::Six => Blend::Least,
                Sodium::Eight | Sodium::Nine => Blend::Each,
            },
            parts_first: true,
            first_corner: false,
            edge_beside: true,
            own_middle: true,
            parts_decide: sodium == Sodium::Nine,
            slopes: if sodium.early() {
                Slopes::Side
            } else if now.has("Forge") {
                Slopes::Squares
            } else if now
                .class("net/fabricmc/fabric/impl/client/renderer/VanillaBlockModelPartEncoder")
                .is_ok()
            {
                Slopes::Side
            } else {
                Slopes::Parts
            },
            directions: if sodium.early() || sodium == Sodium::Nine {
                Directions::Side
            } else {
                Directions::Corners
            },
            ..Rules::directed(
                match sodium {
                    Sodium::Nine => Pick::Below,
                    // Embeddium asks a part for its layer first, which takes one too.
                    Sodium::Embeddium if now.has("ChunkRenderTypeSet") => Pick::Later,
                    _ => Pick::Long,
                },
                Colour::Apart,
                if sodium == Sodium::Nine {
                    FluidRules {
                        sums_in_turn: true,
                        sides: [NORTH, SOUTH, WEST, EAST],
                        shrinks: false,
                        rounds_angles: true,
                        still: f64::from(1.0E-5f32),
                        shore,
                        ..modern
                    }
                } else {
                    FluidRules {
                        sums_in_turn: !sodium.early(),
                        sixteenths: sodium.early(),
                        touching: sodium == Sodium::Embeddium,
                        bare: sodium == Sodium::Five,
                        sides: [NORTH, SOUTH, WEST, EAST],
                        ..modern
                    }
                },
            )
        };
    }
    if now.has("BlockStateModelSet") {
        let plain = Rules {
            pick: Pick::Below,
            layout: Layout::Shared { colours: false },
            colour: Colour::Apart,
            blend: Blend::Sky,
            lighting: Lighting::Faces,
            parts_first: true,
            first_part_decides: true,
            parts_decide: false,
            first_corner: true,
            edge_beside: false,
            own_middle: false,
            slopes: Slopes::Parts,
            directions: Directions::Side,
            light_by_corner: false,
            even_tops: false,
            height_offset: false,
            glow: Glow::Both,
            middle: Middle::Across,
            fluid: FluidRules {
                shrinks: false,
                rounds_angles: true,
                still: f64::from(1.0E-5f32),
                ..modern
            },
        };
        return match loader(now) {
            Loader::Indigo => Rules {
                layout: Layout::Shared { colours: true },
                colour: Colour::Steps,
                blend: Blend::Open,
                first_part_decides: false,
                parts_decide: true,
                first_corner: false,
                edge_beside: true,
                own_middle: true,
                directions: Directions::Corners,
                light_by_corner: true,
                ..plain
            },
            _ => plain,
        };
    }
    if now.has("SectionCompiler") {
        let plain = Rules::directed(Pick::Long, Colour::Whole, modern);
        return match loader(now) {
            Loader::Forge => Rules {
                first_corner: false,
                edge_beside: true,
                directions: Directions::Model,
                fluid: FluidRules {
                    sums_in_turn: true,
                    ..modern
                },
                ..plain
            },
            Loader::Indigo => Rules {
                blend: Blend::Least,
                colour: Colour::Steps,
                parts_first: true,
                first_corner: false,
                edge_beside: true,
                directions: Directions::Corners,
                light_by_corner: true,
                ..plain
            },
            Loader::Other => plain,
        };
    }
    let middle = FluidRules {
        short: false,
        sixteenths: true,
        ..modern
    };
    let directions = if loader(now) == Loader::Forge {
        Directions::Model
    } else {
        Directions::Side
    };
    if now.has("RenderChunk") {
        return Rules {
            directions,
            ..Rules::directed(Pick::Long, Colour::Unit, middle)
        };
    }
    Rules {
        middle: Middle::Corners,
        directions,
        ..Rules::directed(
            Pick::Long,
            Colour::Unit,
            FluidRules {
                corners: Corners::Around,
                side_light: true,
                short_length: true,
                sides: [NORTH, SOUTH, WEST, EAST],
                ..middle
            },
        )
    }
}

/// What the knowledge stands on. Another one of these means that blocks may look different.
pub struct Ground {
    pub level: jobject,
    /// Made again whenever the game draws all of its land again, after every setting for it.
    view: jobject,
    models: jobject,
    ambient: bool,
}

impl Ground {
    /// `compiler` is the object that knows the models, where a game or Sodium has one.
    pub fn new(now: Now, level: jobject, compiler: jobject) -> Done<Self> {
        let game = now.get(NONE, "Minecraft.instance")?;
        if now.old() {
            if now.get_flag(NONE, "EntityRenderer.anaglyphEnable")? {
                return failed("its colours are meant for two-coloured glasses");
            }
            let renderer = now.get(game, "Minecraft.renderGlobal")?;
            let view = now.get(renderer, "RenderGlobal.viewFrustum")?;
            return Ok(Self {
                level,
                view,
                // New models always come with a new view.
                models: view,
                ambient: now.flag(NONE, "Minecraft.isAmbientOcclusionEnabled", &[])?,
            });
        }
        let sodium = sodium::version(now).is_some();
        let view = if sodium {
            let name = sodium!("render/SodiumWorldRenderer.instance");
            let renderer = now.object(NONE, name, &[])?;
            let name = sodium!("render/SodiumWorldRenderer.renderSectionManager");
            now.get(renderer, name)?
        } else {
            let renderer = now.get(game, "Minecraft.levelRenderer")?;
            now.get(renderer, "LevelRenderer.viewArea")?
        };
        let newest = now.has("BlockStateModelSet");
        let models = if newest && sodium {
            let name = sodium!("render/chunk/compile/pipeline/BlockRenderCache.getBlockModels");
            now.object(compiler, name, &[])?
        } else if newest {
            now.get(compiler, "SectionCompiler.blockModelSet")?
        } else {
            let renderer = now.object(game, "Minecraft.getBlockRenderer", &[])?;
            let shaper = now.object(renderer, "BlockRenderDispatcher.getBlockModelShaper", &[])?;
            now.get(shaper, "BlockModelShaper.modelByStateCache")?
        };
        let ambient = if newest && sodium {
            let name = sodium!("render/chunk/compile/pipeline/BlockRenderCache.getWorldSlice");
            let land = now.object(compiler, name, &[])?;
            now.flag(land, sodium!("world/LevelSlice.useAmbientOcclusion"), &[])?
        } else if newest {
            now.get_flag(compiler, "SectionCompiler.ambientOcclusion")?
        } else {
            now.flag(NONE, "Minecraft.useAmbientOcclusion", &[])?
        };
        Ok(Self {
            level,
            view,
            models,
            ambient,
        })
    }
}

impl Known {
    pub fn new(now: Now, ground: &Ground, compiler: jobject, round: u16) -> Done<Self> {
        let env = now.env;
        let level = ground.level;
        let sodium = sodium::version(now);
        let tried = now.has("SectionCompiler");
        if loader(now) == Loader::Indigo && !tried && sodium.is_none() {
            return failed("the library of Fabric draws blocks here in a way not known yet");
        }
        if sodium.is_none() && now.class("net/irisshaders/iris/Iris").is_ok() {
            return failed("Iris draws the land without Sodium");
        }
        let all = "link/infra/indium/Indium.ALWAYS_TESSELLATE_INDIUM";
        if now.get_flag(NONE, all).unwrap_or(false) {
            return failed("Indium is set to draw every block");
        }
        let game = now.get(NONE, "Minecraft.instance")?;
        let all = now.object(NONE, "Direction.values", &[])?;
        let mut dirs = Vec::new();
        for i in 0..6 {
            dirs.push(env.keep(env.item(all, i)?));
        }
        let mut shades = [0.0; 7];
        for (i, shade) in shades.iter_mut().enumerate() {
            *shade = if now.old() {
                // It is already in the colours of its models.
                1.0
            } else if now.has("CardinalLighting") {
                let lighting = now.object(level, "ClientLevel.cardinalLighting", &[])?;
                match i {
                    6 => 1.0,
                    _ => now.float(lighting, "CardinalLighting.byFace", args![dirs[i].0])?,
                }
            } else {
                let dir = dirs[if i == 6 { 1 } else { i }].0;
                now.float(level, "ClientLevel.getShade", args![dir, i < 6])?
            };
        }
        let random = if now.old() {
            let kind = now.object(level, "World.getWorldType", &[])?;
            if env.same(kind, now.get(NONE, "WorldType.DEBUG_WORLD")?) {
                return failed("a land that shows all blocks");
            }
            NONE
        } else if now.has("RandomSource") {
            now.object(NONE, "RandomSource.create()", &[])?
        } else {
            now.make("java/util/Random", "", &[])?
        };
        let renderer = if sodium.is_some() {
            let name = sodium!("render/chunk/compile/pipeline/BlockRenderCache.getBlockRenderer");
            now.object(compiler, name, &[])?
        } else {
            NONE
        };
        let zero = now.make("BlockPos", "int,int,int", args![0, 0, 0])?;
        let kinds = if now.old() {
            Climates::kinds(now)?
        } else {
            Vec::new()
        };
        Ok(Self {
            catalog: Catalog::new(
                rules(
                    now,
                    sodium,
                    if sodium == Some(Sodium::Nine) {
                        Some(sodium::shore(now)?)
                    } else {
                        None
                    },
                ),
                shades,
            ),
            met: Vec::new(),
            layers: Vec::new(),
            through: None,
            fluids: Vec::new(),
            shapes: HashMap::new(),
            own: HashMap::new(),
            variants: HashMap::new(),
            sides: 0,
            tints: Vec::new(),
            probe: None,
            hues: kinds.iter().map(|_| Vec::new()).collect(),
            resolvers: kinds,
            biomes: Vec::new(),
            climates: if now.old() {
                Some(Climates::new(now)?)
            } else {
                None
            },
            blend: match tint::blend(now, level) {
                Ok(blend) => Some(BiomeBlend {
                    twice: sodium.is_some(),
                    ..blend
                }),
                Err(why) => {
                    crate::say(&format!("the game blends its biomes itself: {}", why.0));
                    None
                }
            },
            level: env.watch(level),
            view: env.watch(ground.view),
            models: env.watch(ground.models),
            ambient: ground.ambient,
            full_leaves: now.has("SectionCompiler.cutoutLeaves")
                && !if !renderer.is_null() {
                    now.get_flag(
                        renderer,
                        sodium!("render/chunk/compile/pipeline/BlockRenderer.cutoutLeaves"),
                    )?
                } else {
                    now.get_flag(compiler, "SectionCompiler.cutoutLeaves")?
                },
            dirs: dirs.try_into().expect("six sides"),
            empty: env.keep(if now.old() {
                NONE
            } else {
                now.get(NONE, "EmptyBlockGetter.INSTANCE")?
            }),
            zero: env.keep(zero),
            random: env.keep(random),
            painter: env.keep(if now.takes("Minecraft.getBlockColors", 0) {
                now.object(game, "Minecraft.getBlockColors", &[])?
            } else {
                NONE
            }),
            alone: None,
            colors: env.keep(if renderer.is_null() {
                NONE
            } else {
                let name =
                    sodium!("render/chunk/compile/pipeline/BlockRenderer.colorProviderRegistry");
                now.get(renderer, name)?
            }),
            sodium,
            moving: Vec::new(),
            round,
        })
    }

    /// Whether it still holds.
    pub fn fits(&self, now: Now, ground: &Ground) -> bool {
        now.env.same(ground.level, self.level.0)
            && now.env.same(ground.view, self.view.0)
            && now.env.same(ground.models, self.models.0)
            && ground.ambient == self.ambient
            // Too many kinds of faces are too much to keep.
            && self.own.len() < 100_000
    }

    /// Gives back what the machine keeps for us.
    pub fn end(&self, now: Now) {
        let states = self.met.iter().map(|met| &met.state);
        let shapes = self.shapes.values().flatten().map(|shape| &shape.model);
        let kinds = self.resolvers.iter().chain(&self.biomes);
        let others = [
            &self.empty,
            &self.zero,
            &self.random,
            &self.painter,
            &self.colors,
        ];
        let kinds = kinds.chain(&self.moving);
        let states = states.chain(self.met.iter().map(|met| &met.block));
        let all = states.chain(shapes).chain(others).chain(kinds);
        for kept in all
            .chain(&self.layers)
            .chain(&self.fluids)
            .chain(&self.dirs)
        {
            now.env.give_back(kept);
        }
        if let Some(probe) = &self.probe {
            probe.end(now);
        }
        if let Some(climates) = &self.climates {
            climates.end(now);
        }
        if let Some(alone) = &self.alone {
            now.env.give_back(alone);
        }
        for watched in [&self.level, &self.view, &self.models] {
            now.env.unwatch(watched);
        }
    }

    pub fn dir(&self, side: usize) -> jobject {
        self.dirs[side].0
    }

    /// Whether code that gets a land and the first place in it looks anywhere else.
    pub fn looks_around(
        &mut self,
        now: Now,
        state: jobject,
        code: impl FnOnce(jobject, jobject) -> Done,
    ) -> Done<bool> {
        let land = self.alone(now, state)?;
        BESIDE.set(None);
        Ok(code(land, self.zero.0).is_err() || BESIDE.take().is_some())
    }

    /// The land and the place that are looked at, or those that have nothing but this state.
    pub fn spot(&mut self, now: Now, state: jobject) -> Done<[jobject; 2]> {
        match looked_at() {
            Some(here) => Ok(here),
            None => Ok([self.alone(now, state)?, self.zero.0]),
        }
    }

    /// Whether the land with one state was asked for another place than this one.
    pub fn looked_beside(&self, place: [i32; 3]) -> bool {
        BESIDE.take().is_some_and(|other| other != place)
    }

    /// A land in which this state stands everywhere.
    pub fn alone(&mut self, now: Now, state: jobject) -> Done<jobject> {
        ALONE.set(state);
        if self.alone.is_none() {
            let mut asked = vec![("BlockGetter.getBlockState", 1, alone as *mut c_void)];
            if now.old() {
                asked.push(("BlockGetter.getBiome", 1, climate::heard as *mut c_void));
            }
            self.alone = Some(now.stand_in("axial/Alone", "BlockGetter", &asked, state)?);
        }
        Ok(self.alone.as_ref().map_or(NONE, |alone| alone.0))
    }

    pub fn layer(&mut self, now: Now, layer: jobject) -> Done<u8> {
        let known = self.layers.iter().position(|l| now.env.same(l.0, layer));
        if let Some(known) = known {
            return Ok(known as u8);
        }
        if self.sodium.is_some() {
            self.catalog.pass(sodium::pass(now, layer)?);
        }
        self.layers.push(now.env.keep(layer));
        let number = self.layers.len() as u8 - 1;
        let through = if now.old() {
            now.get(NONE, "BlockRenderLayer.TRANSLUCENT")?
        } else if now.has("ChunkSectionLayer") {
            now.get(NONE, "ChunkSectionLayer.TRANSLUCENT")?
        } else {
            now.object(NONE, "RenderType.translucent", &[])?
        };
        if now.env.same(layer, through) {
            self.through = Some(number);
        }
        Ok(number)
    }

    /// A question to a state that some versions ask without a place.
    fn says(&self, now: Now, state: jobject, name: &'static str) -> Done<bool> {
        if now.takes(name, 0) {
            now.flag(state, name, &[])
        } else {
            let [land, place] = self.here();
            now.flag(state, name, args![land, place])
        }
    }

    /// Learns a state and says its number.
    pub fn learn(&mut self, now: Now, state: jobject) -> Done<u16> {
        let learned = now.env.within(64, || self.learn_state(now, state));
        learned.or_else(|why| {
            let name = now.env.name(state)?;
            crate::say(&format!("{name} stays with the game: {}", why.0));
            let plain = State {
                emission: 0,
                emissive: false,
                clear: true,
                solid: false,
                full: false,
                ambient: false,
                firm: false,
                blocks: false,
                ice: false,
                overlay: 0,
                lid: false,
                slab: false,
                passes: false,
                closed: 0,
                covers: Covers::Nothing,
                odd: false,
                asks: false,
                sturdy: 0,
                shade: 1.0,
                layer: None,
                offset: Offset::None,
                seed: [0; 3],
                fluid: None,
                hides: [-1.0; 6],
                mass: None,
                model: Model::Nothing,
            };
            let number = self.catalog.state(plain);
            let number = number.ok_or_else(|| Failed(format!("no room for {name}")))?;
            self.met.push(Met {
                state: now.env.keep(state),
                entity: false,
                foreign: true,
                own: false,
                varies: false,
                tints: Vec::new(),
                blends: false,
                block: now.env.keep(NONE),
                solid: false,
                borrows: false,
                actual: false,
            });
            Ok(number)
        })
    }

    fn learn_state(&mut self, now: Now, state: jobject) -> Done<u16> {
        self.sides = 0;
        self.tints.clear();
        let found = if now.old() {
            old::describe(self, now, state)?
        } else {
            self.describe(now, state)?
        };
        let wet = found.state.fluid.is_some();
        let solid = found.state.solid;
        let own = found.state.model == Model::Own;
        let Some(number) = self.catalog.state(found.state) else {
            return failed(format!("no room for {}", now.env.name(state)?));
        };
        let mut asked: Vec<Option<u32>> = self.tints.drain(..).map(Some).collect();
        if wet {
            asked.push(None);
        }
        asked.sort_unstable();
        asked.dedup();
        let mut tints = Vec::new();
        for index in asked {
            let tint = self.tint(now, state, index).unwrap_or(Tint::Ask);
            tints.push((index, tint));
        }
        let varies = self.varies(now, state, found.block.0)?;
        self.met.push(Met {
            state: now.env.keep(state),
            entity: found.entity,
            foreign: found.foreign,
            own,
            varies,
            blends: tints
                .iter()
                .any(|(_, tint)| matches!(tint, Tint::Blend { .. })),
            tints,
            block: found.block,
            solid,
            borrows: found.borrows,
            actual: found.actual,
        });
        Ok(number)
    }

    fn here(&self) -> [jobject; 2] {
        looked_at().unwrap_or([self.empty.0, self.zero.0])
    }

    /// Whether a mod gives this block another light or shape at every place.
    fn varies(&mut self, now: Now, state: jobject, block: jobject) -> Done<bool> {
        if now.old() {
            return old::varies(self, now, state, block);
        }
        const SHADE: &str = "BlockBehaviour.getShadeBrightness";
        if now.has(GLOWS)
            && now.by_mod(block, GLOWS, 3)?
            && self.looks_around(now, state, |land, place| {
                now.int(block, GLOWS, args![state, land, place]).map(|_| ())
            })?
        {
            return Ok(true);
        }
        if now.has(OVERLAYS) && now.by_mod(block, OVERLAYS, 4)? {
            let water = self.water(now)?;
            if self.looks_around(now, state, |land, place| {
                let about = args![state, land, place, water];
                now.flag(block, OVERLAYS, about).map(|_| ())
            })? {
                return Ok(true);
            }
        }
        if now.by_mod(block, SHADE, 3)?
            && self.looks_around(now, state, |land, place| {
                now.float(block, SHADE, args![state, land, place])
                    .map(|_| ())
            })?
        {
            return Ok(true);
        }
        Ok(now.flag(block, "Block.hasDynamicShape", &[])?
            && now.by_mod(block, "BlockBehaviour.getShape", 4)?)
    }

    fn water(&self, now: Now) -> Done<jobject> {
        let water = now.get(NONE, "Blocks.WATER")?;
        let water = now.object(water, "Block.defaultBlockState", &[])?;
        now.object(water, "BlockBehaviour$BlockStateBase.getFluidState", &[])
    }

    /// The number of what a state is like at this place.
    pub fn variant(&mut self, now: Now, number: u16, here: [jobject; 2]) -> Done<u16> {
        HERE.set(here);
        let state = self.met[number as usize].state.0;
        let found = if now.old() {
            old::describe(self, now, state)
        } else {
            self.describe(now, state)
        };
        HERE.set([NONE; 2]);
        let state = found?.state;
        if *self.catalog.known(number) == state {
            return Ok(number);
        }
        let known = self.variants.entry(number).or_default();
        if let Some(&known) = known.iter().find(|&&n| *self.catalog.known(n) == state) {
            return Ok(known);
        }
        let solid = state.solid;
        let Some(new) = self.catalog.state(state) else {
            return failed("no room for what a block is like at one place");
        };
        known.push(new);
        let base = &self.met[number as usize];
        self.met.push(Met {
            state: now.env.keep(base.state.0),
            block: now.env.keep(base.block.0),
            tints: base.tints.clone(),
            solid,
            varies: false,
            ..*base
        });
        Ok(new)
    }

    /// The model of a state that has another one at every place.
    pub fn own_model(&mut self) -> (bool, Model, bool) {
        self.sides = 63;
        self.tints.clear();
        (self.ambient, Model::Own, false)
    }

    /// The model of a state, or that the game has to draw it.
    pub fn model_or_foreign(&mut self, now: Now, state: jobject) -> Done<(bool, Model, bool)> {
        match self.model(now, state) {
            Ok((ambient, model)) => Ok((ambient, model, false)),
            // Forge lets a model decide at every place.
            Err(_) if loader(now) == Loader::Forge => Ok(self.own_model()),
            Err(why) => {
                let name = now.env.name(state)?;
                crate::say(&format!("{name} stays with the game: {}", why.0));
                Ok((false, Model::Nothing, true))
            }
        }
    }

    fn describe(&mut self, now: Now, state: jobject) -> Done<Found> {
        let env = now.env;
        let [land, place] = self.here();
        let says = |known: &Self, name| known.says(now, state, name);
        let block = now.object(state, "BlockBehaviour$BlockStateBase.getBlock", &[])?;
        let emission = if now.has(GLOWS) {
            let about = self.spot(now, state)?;
            let about = args![about[0], about[1]];
            now.int(state, "BlockState.getLightEmission", about).ok()
        } else {
            None
        };
        let emission = match emission {
            Some(emission) => emission,
            None => now.int(state, "BlockBehaviour$BlockStateBase.getLightEmission", &[])?,
        };
        let solid = says(self, "BlockBehaviour$BlockStateBase.isSolidRender")?;
        let clear = if now.has("BlockBehaviour$BlockStateBase.isLightPermeable") {
            says(self, "BlockBehaviour$BlockStateBase.isLightPermeable")?
        } else {
            let open = args![land, place];
            now.int(state, "BlockBehaviour$BlockStateBase.getLightBlock", open)? == 0
                // Since 1.17 a block that doesn't block the view lets light around its corner too.
                || now.has("LevelHeightAccessor")
                    && !says(self, "BlockBehaviour$BlockStateBase.isViewBlocking")?
        };
        let (firm, blocks) = if now.has("BlockBehaviour$BlockStateBase.isSolid") {
            let firm = says(self, "BlockBehaviour$BlockStateBase.isSolid")?;
            let blocks = if now.has("BlockBehaviour$BlockStateBase.blocksMotion") {
                says(self, "BlockBehaviour$BlockStateBase.blocksMotion")?
            } else {
                // The newest game says it in the code of its fluids, by the names of both.
                let name = env.name(block)?;
                firm && !name.contains("cobweb") && !name.contains("bamboo_sapling")
            };
            (firm, blocks)
        } else {
            let material = now.object(state, "BlockBehaviour$BlockStateBase.getMaterial", &[])?;
            (
                now.flag(material, "Material.isSolid", &[])?,
                now.flag(material, "Material.blocksMotion", &[])?,
            )
        };
        let see_through = now.is(block, "HalfTransparentBlock")? || now.is(block, "LeavesBlock")?;
        let mut sturdy = 0;
        for (side, dir) in self.dirs.iter().enumerate() {
            let about = args![land, place, dir.0];
            let name = "BlockBehaviour$BlockStateBase.isFaceSturdy(BlockGetter,BlockPos,Direction)";
            sturdy |= u8::from(now.flag(state, name, about)?) << side;
        }
        let shade = if now.takes("BlockBehaviour$BlockStateBase.getShadeBrightness", 0) {
            now.float(
                state,
                "BlockBehaviour$BlockStateBase.getShadeBrightness",
                &[],
            )?
        } else {
            let name = "BlockBehaviour$BlockStateBase.getShadeBrightness";
            now.float(state, name, args![land, place])?
        };
        let shade = match self.sodium {
            None => shade,
            // What shines has no shade around it.
            Some(Sodium::Five | Sodium::Embeddium | Sodium::Six) if emission != 0 => 1.0,
            Some(_) => (shade * 4096.0) as i32 as f32 / 4096.0,
        };
        let shape = now.object(state, "BlockBehaviour$BlockStateBase.getRenderShape", &[])?;
        let modelled = env.same(shape, now.get(NONE, "RenderShape.MODEL")?);

        let (ambient, model, foreign) = if modelled {
            self.model_or_foreign(now, state)?
        } else {
            (false, Model::Nothing, false)
        };
        let layer = self.layer_of(now, state, block)?;
        let hiding = now.has(HIDES) && now.rewrites(block, HIDES, 5)?;
        let covers = if !now.flag(state, "BlockBehaviour$BlockStateBase.canOcclude", &[])? {
            if hiding {
                Covers::Partly
            } else {
                Covers::Nothing
            }
        } else if solid {
            Covers::All
        } else {
            Covers::Partly
        };
        let fluid_state = now.object(state, "BlockBehaviour$BlockStateBase.getFluidState", &[])?;
        let fluid = self.fluid(now, fluid_state)?;
        let overlay = match looked_at() {
            _ if now.has(OVERLAYS) => {
                let [land, place] = self.spot(now, state)?;
                let about = args![land, place, self.water(now)?];
                let shows = now.flag(state, "BlockState.shouldDisplayFluidOverlay", about);
                shows.unwrap_or(see_through)
            }
            _ if has_fluids(now) => now.flag(
                NONE,
                fluids!("FluidRenderingRegistry.isBlockTransparent"),
                args![block],
            )?,
            _ if of_fabric(now) => {
                let all = now.get(NONE, "FluidRenderHandlerRegistry.INSTANCE")?;
                let name = "FluidRenderHandlerRegistry.isBlockTransparent";
                now.flag(all, name, args![block])?
            }
            _ => see_through,
        };
        let found = State {
            emission: emission as u8,
            emissive: says(self, "BlockBehaviour$BlockStateBase.emissiveRendering")?,
            clear,
            solid,
            full: says(
                self,
                "BlockBehaviour$BlockStateBase.isCollisionShapeFullBlock",
            )?,
            ambient,
            firm,
            blocks,
            ice: now.is(block, "IceBlock")?,
            overlay: if overlay { 63 } else { 0 },
            lid: solid,
            slab: false,
            passes: false,
            closed: 0,
            covers,
            odd: now.rewrites(block, "BlockBehaviour.skipRendering", 3)?
                || self.stands_free(now, state)?,
            // The newest game decides by the two states alone.
            asks: hiding
                || !now.takes("Block.shouldRenderFace", 3)
                    && now.flag(block, "Block.hasDynamicShape", &[])?,
            sturdy,
            shade,
            layer,
            offset: self.offset(now, state, block)?,
            seed: self.seed(now, state)?,
            fluid,
            hides: self.hides(now, state)?,
            mass: if self.sodium == Some(Sodium::Nine) {
                self.mass(now, state)?
            } else {
                None
            },
            model,
        };
        let entity = if now.has("BlockBehaviour$BlockStateBase.hasBlockEntity") {
            now.flag(state, "BlockBehaviour$BlockStateBase.hasBlockEntity", &[])?
        } else if now.has("BlockState.hasTileEntity") {
            now.flag(state, "BlockState.hasTileEntity", &[])?
        } else {
            now.flag(block, "BlockBehaviour.isEntityBlock", &[])?
        };
        Ok(Found {
            state: found,
            foreign,
            entity,
            borrows: false,
            actual: false,
            block: env.keep(block),
        })
    }

    /// Finds out where a colour of a state comes from.
    fn tint(&mut self, now: Now, state: jobject, index: Option<u32>) -> Done<Tint> {
        if self.blend.is_none() {
            return Ok(Tint::Ask);
        }
        if now.old() {
            return climate::listen(self, now, state, index);
        }
        if self.sodium.is_some()
            && let Some(tint) = sodium::tint(self, now, state, index)?
        {
            return Ok(tint);
        }
        self.listen(now, state, &|known, land, place| {
            known.color_of(now, land, state, place, index)
        })
    }

    /// Finds out what a colour function does.
    pub fn listen(
        &mut self,
        now: Now,
        near: jobject,
        color: &dyn Fn(&Self, jobject, jobject) -> Done<u32>,
    ) -> Done<Tint> {
        let probe = match self.probe.take() {
            Some(probe) => probe,
            None => Probe::new(now, near)?,
        };
        let mut met = Vec::new();
        let found = probe.listen(
            now,
            &mut |resolver| {
                let all = self.resolvers.iter().chain(&met);
                let mut all = all.map(|known: &Kept| now.env.same(known.0, resolver));
                if let Some(at) = all.position(|same| same) {
                    return Ok(at as u8);
                }
                met.push(now.env.keep(resolver));
                Ok((self.resolvers.len() + met.len() - 1) as u8)
            },
            &|land, place| color(self, land, place),
        );
        self.probe = Some(probe);
        for resolver in met {
            self.add_resolver(now, resolver)?;
        }
        found
    }

    fn add_resolver(&mut self, now: Now, resolver: Kept) -> Done {
        let biomes = self.biomes.iter();
        let hues = biomes.map(|biome| tint::hue(now, resolver.0, biome.0));
        self.hues.push(hues.collect::<Done<_>>()?);
        self.resolvers.push(resolver);
        Ok(())
    }

    /// The number of a kind of colour.
    pub fn resolver(&mut self, now: Now, resolver: jobject) -> Done<u8> {
        let mut all = self.resolvers.iter();
        if let Some(at) = all.position(|known| now.env.same(known.0, resolver)) {
            return Ok(at as u8);
        }
        self.add_resolver(now, now.env.keep(resolver))?;
        Ok(self.resolvers.len() as u8 - 1)
    }

    /// Learns a biome and says its number.
    pub fn learn_biome(&mut self, now: Now, biome: jobject) -> Done<u16> {
        for (resolver, hues) in self.resolvers.iter().zip(&mut self.hues) {
            hues.push(match &self.climates {
                Some(climates) => climates.hue(now, resolver.0, biome)?,
                None => tint::hue(now, resolver.0, biome)?,
            });
        }
        self.biomes.push(now.env.keep(biome));
        Ok(self.biomes.len() as u16 - 1)
    }

    /// Whether the model has faces at a side that the block itself doesn't touch, which no full
    /// block beside it hides in later games.
    fn stands_free(&self, now: Now, state: jobject) -> Done<bool> {
        const SHAPE: &str = "BlockBehaviour$BlockStateBase.getFaceOcclusionShape";
        let [land, place] = self.here();
        for side in (0..6).filter(|side| self.sides >> side & 1 != 0) {
            let dir = self.dirs[side].0;
            let shape = if now.takes(SHAPE, 1) {
                now.object(state, SHAPE, args![dir])?
            } else {
                now.object(state, SHAPE, args![land, place, dir])?
            };
            if now.flag(shape, "VoxelShape.isEmpty", &[])? {
                return Ok(true);
            }
            // A shape that sticks out of its place is not hidden either.
            for dir in [1, 3, 5] {
                let axis = args![now.object(self.dirs[dir].0, "Direction.getAxis", &[])?];
                if now.double(shape, "VoxelShape.max", axis)? > 1.0 + 1.0E-7
                    || now.double(shape, "VoxelShape.min", axis)? < -1.0E-7
                {
                    return Ok(true);
                }
            }
        }
        Ok(false)
    }

    /// The layer of a whole block. The newest games give every face its own, unless leaves are solid.
    fn layer_of(&mut self, now: Now, state: jobject, block: jobject) -> Done<Option<u8>> {
        if now.has("ChunkRenderTypeSet") {
            return Ok(None); // Forge asks the model.
        }
        if now.has("ForgeHooksClient") {
            let mut drawn = Vec::new();
            for layer in now.list(now.object(NONE, "RenderType.chunkBufferLayers", &[])?)? {
                let name = "ItemBlockRenderTypes.canRenderInLayer(BlockState,RenderType)";
                if now.flag(NONE, name, args![state, layer])? {
                    drawn.push(layer);
                }
            }
            return match drawn[..] {
                [layer] => self.layer(now, layer).map(Some),
                _ => failed("it is drawn in several layers"),
            };
        }
        if now.has("ItemBlockRenderTypes") {
            let layer = now.object(
                NONE,
                "ItemBlockRenderTypes.getChunkRenderType",
                args![state],
            )?;
            return self.layer(now, layer).map(Some);
        }
        if !self.full_leaves || !now.is(block, "LeavesBlock")? {
            return Ok(None);
        }
        let solid = now.get(NONE, "ChunkSectionLayer.SOLID")?;
        self.layer(now, solid).map(Some)
    }

    fn offset(&self, now: Now, state: jobject, block: jobject) -> Done<Offset> {
        let (mut aside, mut down) = (false, false);
        for i in 0..8 {
            let place = now.make("BlockPos", "int,int,int", args![i * 7, 3, i * 13 + 1])?;
            let name = "BlockBehaviour$BlockStateBase.getOffset";
            let offset = if now.takes(name, 1) {
                now.object(state, name, args![place])?
            } else {
                now.object(state, name, args![self.empty.0, place])?
            };
            aside |= now.env.get_double(offset, now.field("Vec3.x")?)? != 0.0;
            down |= now.env.get_double(offset, now.field("Vec3.y")?)? != 0.0;
        }
        if !aside && !down {
            return Ok(Offset::None);
        }
        let (side, most) = if now.has("BlockBehaviour.getMaxHorizontalOffset") {
            (
                f64::from(now.float(block, "BlockBehaviour.getMaxHorizontalOffset", &[])?),
                f64::from(now.float(block, "BlockBehaviour.getMaxVerticalOffset", &[])?),
            )
        } else {
            (0.25, 0.2)
        };
        Ok(if down {
            Offset::AsideAndDown { side, down: most }
        } else {
            Offset::Aside { side }
        })
    }

    /// Halves of one thing look alike because both ask for the place of one half.
    fn seed(&self, now: Now, state: jobject) -> Done<[i8; 3]> {
        const NEAR: [[i8; 3]; 7] = [
            [0, 0, 0],
            [0, -1, 0],
            [0, 1, 0],
            [0, 0, -1],
            [0, 0, 1],
            [-1, 0, 0],
            [1, 0, 0],
        ];
        let mut fits = [true; 7];
        for i in 0..3 {
            let [x, y, z] = [5 + i * 31, 9 + i, 77 - i * 12];
            let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
            let seed = now.long(state, "BlockBehaviour$BlockStateBase.getSeed", args![place])?;
            for (fits, by) in fits.iter_mut().zip(NEAR) {
                let [dx, dy, dz] = by.map(i32::from);
                let near = args![x + dx, y + dy, z + dz];
                *fits &= now.long(NONE, "Mth.getSeed(int,int,int)", near)? == seed;
            }
        }
        match fits.iter().position(|&fits| fits) {
            Some(at) => Ok(NEAR[at]),
            None => failed("its look comes from another place"),
        }
    }

    /// The number of what a state fills, if it hides anything.
    fn mass(&mut self, now: Now, state: jobject) -> Done<Option<u16>> {
        if !now.flag(state, "BlockBehaviour$BlockStateBase.canOcclude", &[])? {
            return Ok(None);
        }
        let name = "BlockBehaviour$BlockStateBase.getOcclusionShape";
        let shape = now.object(state, name, &[])?;
        let boxes = now.list(now.object(shape, "VoxelShape.toAabbs", &[])?)?;
        let boxes = boxes.into_iter().map(|there| {
            let end = |name| Ok(now.env.get_double(there, now.field(name)?)? as f32);
            Ok([
                end("net/minecraft/world/phys/AABB.minX")?,
                end("net/minecraft/world/phys/AABB.minY")?,
                end("net/minecraft/world/phys/AABB.minZ")?,
                end("net/minecraft/world/phys/AABB.maxX")?,
                end("net/minecraft/world/phys/AABB.maxY")?,
                end("net/minecraft/world/phys/AABB.maxZ")?,
            ])
        });
        let boxes = boxes.collect::<Done<Vec<_>>>()?;
        Ok((!boxes.is_empty()).then(|| self.catalog.mass(boxes)))
    }

    /// The height up to which a state hides each side of a fluid that looks at it.
    fn hides(&self, now: Now, state: jobject) -> Done<[f32; 6]> {
        let mut hides = [-1.0; 6];
        let [land, place] = self.here();
        for (side, most) in hides.iter_mut().enumerate() {
            let dir = self.dirs[side].0;
            for h in 1..=16 {
                let height = h as f32 / 16.0;
                let hidden = if now.has("FluidRenderer") {
                    let about = args![dir, height, state];
                    now.flag(NONE, "FluidRenderer.isFaceOccludedByState", about)?
                } else {
                    let about = args![land, dir, height, place, state];
                    now.flag(NONE, "LiquidBlockRenderer.isFaceOccludedByState", about)?
                };
                if hidden {
                    *most = height;
                }
            }
        }
        Ok(hides)
    }

    /// The number of a fluid that was met before.
    pub fn fluid_of(&self, now: Now, kind: jobject) -> Done<Option<u8>> {
        for (i, other) in self.fluids.iter().enumerate() {
            let same = now.env.same(other.0, kind)
                || now.has("Fluid.isSame") && now.flag(other.0, "Fluid.isSame", args![kind])?;
            if same {
                return Ok(Some(i as u8));
            }
        }
        Ok(None)
    }

    pub fn add_fluid(&mut self, now: Now, kind: jobject, row: Fluid) -> u8 {
        self.fluids.push(now.env.keep(kind));
        self.catalog.fluid(row)
    }

    fn fluid(&mut self, now: Now, fluid: jobject) -> Done<Option<FluidState>> {
        if now.flag(fluid, "FluidState.isEmpty", &[])? {
            return Ok(None);
        }
        let kind = now.object(fluid, "FluidState.getType", &[])?;
        let number = match self.fluid_of(now, kind)? {
            Some(known) => known,
            None => {
                let row = self.fluid_row(now, fluid)?;
                self.add_fluid(now, kind, row)
            }
        };
        let falling = now.has("FlowingFluid") && now.env.name(fluid)?.contains("falling=true");
        Ok(Some(FluidState {
            source: now.flag(fluid, "FluidState.isSource", &[])?,
            fluid: number,
            height: now.float(fluid, "FluidState.getOwnHeight", &[])?,
            falling,
            drawn: true,
        }))
    }

    /// Whether Sodium gives soft light to a fluid.
    fn soft_fluid(&self, now: Now, fluid: jobject) -> Done<bool> {
        match self.sodium {
            None => Ok(false),
            Some(Sodium::Embeddium) => {
                let [land, place] = self.here();
                Ok(sodium::glow(now, fluid, land, place)? == 0)
            }
            Some(_) => is_water(now, fluid),
        }
    }

    fn fluid_row(&mut self, now: Now, fluid: jobject) -> Done<Fluid> {
        let env = now.env;
        let game = now.get(NONE, "Minecraft.instance")?;
        if now.has("FluidStateModelSet") {
            let manager = now.object(game, "Minecraft.getModelManager", &[])?;
            let all = now.object(manager, "ModelManager.getFluidStateModelSet", &[])?;
            let model = now.object(all, "FluidStateModelSet.get", args![fluid])?;
            let still = now.object(model, "FluidModel.stillMaterial", &[])?;
            let flowing = now.object(model, "FluidModel.flowingMaterial", &[])?;
            let over = now.object(model, "FluidModel.overlayMaterial", &[])?;
            let layer = now.object(model, "FluidModel.layer", &[])?;
            let behind = if over.is_null() { still } else { over };
            let picture = |material| now.object(material, "Material$Baked.sprite", &[]);
            let pictures = [picture(still)?, picture(flowing)?, picture(behind)?];
            if draws_itself(now, fluid)? {
                return failed("a fluid that draws itself");
            }
            return Ok(Fluid {
                layer: self.layer(now, layer)?,
                overlay: !over.is_null(),
                still: sprite(now, pictures[0])?,
                flowing: sprite(now, pictures[1])?,
                behind: sprite(now, pictures[2])?,
                soft: self.ambient && self.soft_fluid(now, fluid)?,
                moves: [
                    self.moves(now, pictures[0])?,
                    self.moves(now, pictures[1])?,
                    self.moves(now, pictures[2])?,
                ],
                ..Fluid::default()
            });
        }
        let lava = is_lava(now, fluid)?;
        let renderer = now.get(
            now.object(game, "Minecraft.getBlockRenderer", &[])?,
            "BlockRenderDispatcher.liquidBlockRenderer",
        )?;
        let usual = now.get(renderer, "LiquidBlockRenderer.waterOverlay")?;
        let forge = now.has("FluidSpriteCache");
        let handler = handler(now, fluid)?;
        let [region, place] = self.here();
        let about = args![region, place, fluid];
        let icons = if !handler.is_null() {
            if now.by_mod(handler, "FluidRenderHandler.renderFluid", 5)? {
                return failed("a fluid that draws itself");
            }
            now.object(handler, "FluidRenderHandler.getFluidSprites", about)?
        } else if forge {
            if self.sodium == Some(Sodium::Embeddium) {
                if sodium::draws_as_game(now, fluid)? {
                    return failed("a fluid that draws itself");
                }
            } else if now.has("IClientFluidTypeExtensions.renderFluid") {
                let kind = now.object(NONE, "IClientFluidTypeExtensions.of", args![fluid])?;
                if now.by_mod(kind, "IClientFluidTypeExtensions.renderFluid", 5)? {
                    return failed("a fluid that draws itself");
                }
            }
            now.object(NONE, "FluidSpriteCache.getFluidSprites", about)?
        } else if lava {
            now.get(renderer, "LiquidBlockRenderer.lavaIcons")?
        } else {
            now.get(renderer, "LiquidBlockRenderer.waterIcons")?
        };
        let icons = now.items(icons)?;
        let &[still, flowing, ..] = &icons[..] else {
            return failed("a fluid without pictures");
        };
        let over = match icons.get(2) {
            Some(&over) => over,
            None if lava || !handler.is_null() => NONE,
            None => usual,
        };
        let shrink = if now.has("TextureAtlasSprite.uvShrinkRatio") {
            now.float(still, "TextureAtlasSprite.uvShrinkRatio", &[])?
        } else {
            let size = |size, low, high| -> Done<f32> {
                let wide = now.int(still, size, &[])? as f32;
                Ok(wide / (now.float(still, high, &[])? - now.float(still, low, &[])?))
            };
            let width = size(
                "TextureAtlasSprite.getWidth",
                "TextureAtlasSprite.getU0",
                "TextureAtlasSprite.getU1",
            )?;
            let height = size(
                "TextureAtlasSprite.getHeight",
                "TextureAtlasSprite.getV0",
                "TextureAtlasSprite.getV1",
            )?;
            4.0 / height.max(width)
        };
        let layer = now.object(NONE, "ItemBlockRenderTypes.getRenderLayer", args![fluid])?;
        Ok(Fluid {
            layer: self.layer(now, layer)?,
            overlay: !over.is_null(),
            shrink,
            still: sprite(now, still)?,
            flowing: sprite(now, flowing)?,
            behind: sprite(now, if over.is_null() { usual } else { over })?,
            both: forge && !env.same(over, usual),
            soft: self.ambient && self.soft_fluid(now, fluid)?,
            moves: [
                self.moves(now, still)?,
                self.moves(now, flowing)?,
                self.moves(now, if over.is_null() { usual } else { over })?,
            ],
        })
    }

    /// Whether the whole model wants soft light, and the model.
    fn model(&mut self, now: Now, state: jobject) -> Done<(bool, Model)> {
        let model = model_of(now, state)?;
        // A lamp in the block itself makes soft light flat.
        let ambient = self.ambient
            && if now.has("BlockStateModelSet") {
                true
            } else if now.old() {
                now.flag(model, "IBakedModel.isAmbientOcclusion", &[])?
            } else {
                now.flag(model, "BakedModel.useAmbientOcclusion()", &[])?
            };
        Ok((ambient, self.node(now, model, state)?))
    }

    fn node(&mut self, now: Now, model: jobject, state: jobject) -> Done<Model> {
        let weighs = now.old() && now.is(model, "WeightedBakedModel")? && of_forge(now, model)?;
        if weighs
            || now.exactly(model, "WeightedBakedModel")?
            || now.exactly(model, "WeightedVariants")?
        {
            let mut looks = Vec::new();
            for (weight, inner) in weighted(now, model)? {
                looks.push((weight as u32, self.node(now, inner, state)?));
            }
            return Ok(Model::One(looks));
        }
        if now.exactly(model, "MultiPartBakedModel")? || now.exactly(model, "MultiPartModel")? {
            let mut looks = Vec::new();
            for part in chosen(now, model, state)? {
                looks.push(self.node(now, part, state)?);
            }
            return Ok(Model::All(looks));
        }
        let single = now.exactly(model, "SingleVariant")?;
        let plain = now.exactly(model, "SimpleBakedModel")? || now.old() && of_forge(now, model)?;
        if !(single || plain) {
            let class = now.env.name(now.env.class_of(model))?;
            return failed(format!("its model is a {class}"));
        }
        let own_layer = self.own_layer(now, model, state)?;
        let falls = self.sodium.is_some()
            && match own_layer {
                Some(layer) => self.usual_layer(now, state)? == layer,
                None => true,
            };
        // Equal models are often one object, and the code of an object never changes.
        let code = now.int(NONE, "java/lang/System.identityHashCode", args![model])?;
        let same = self.shapes.get(&code).into_iter().flatten();
        for shape in same {
            let alike = shape.layer == own_layer && shape.falls == falls;
            if alike && now.env.same(shape.model.0, model) {
                self.sides |= shape.sides;
                self.tints.extend_from_slice(&shape.tints);
                return Ok(Model::Part(shape.part));
            }
        }
        let mut part = Part::default();
        let inner = if single {
            now.get(model, "SingleVariant.model")?
        } else {
            model
        };
        part.ambient = self.ambient
            && if single {
                now.flag(inner, "BlockStateModelPart.useAmbientOcclusion", &[])?
            } else if now.old() {
                now.flag(inner, "IBakedModel.isAmbientOcclusion", &[])?
            } else {
                now.flag(inner, "BakedModel.useAmbientOcclusion()", &[])?
            };
        for side in 0..7 {
            let dir = if side == 6 { NONE } else { self.dirs[side].0 };
            let quads = if single {
                now.object(inner, "BlockStateModelPart.getQuads", args![dir])?
            } else if now.has("IBakedModel.getGeneralQuads") {
                match side {
                    6 => now.object(inner, "IBakedModel.getGeneralQuads", &[])?,
                    _ => now.object(inner, "IBakedModel.getFaceQuads", args![dir])?,
                }
            } else if now.old() {
                now.object(inner, "IBakedModel.getQuads", args![state, dir, 0i64])?
            } else {
                let about = args![state, dir, self.random.0];
                now.object(inner, "BakedModel.getQuads", about)?
            };
            for quad in now.list(quads)? {
                let mut found = self.quad(now, quad, falls)?;
                found.layer = found.layer.or(own_layer);
                part.sides[side].push(found);
                now.env.drop(quad);
            }
            now.env.drop(quads);
        }
        let number = self.catalog.part(&part);
        let all = part.sides[..6].iter().enumerate();
        let sides = all
            .map(|(side, quads)| u8::from(!quads.is_empty()) << side)
            .sum();
        self.sides |= sides;
        let tints = part.sides.iter().flatten().filter_map(|quad| quad.tint);
        let tints: Vec<u32> = tints.collect();
        self.tints.extend_from_slice(&tints);
        self.shapes.entry(code).or_default().push(Shape {
            model: now.env.keep(model),
            layer: own_layer,
            falls,
            part: number,
            sides,
            tints,
        });
        Ok(Model::Part(number))
    }

    /// The layer that the game has for a state, whatever its model says.
    pub fn usual_layer(&mut self, now: Now, state: jobject) -> Done<u8> {
        let about = args![state];
        let layer = now.object(NONE, "ItemBlockRenderTypes.getChunkRenderType", about)?;
        self.layer(now, layer)
    }

    /// The number of a picture that moves, if somebody has to know about it.
    fn moves(&mut self, now: Now, sprite: jobject) -> Done<Option<u32>> {
        if self.sodium.is_none() || sprite.is_null() || !sodium::moves(now, sprite)? {
            return Ok(None);
        }
        let mut all = self.moving.iter();
        if let Some(at) = all.position(|known| now.env.same(known.0, sprite)) {
            return Ok(Some(at as u32));
        }
        self.moving.push(now.env.keep(sprite));
        Ok(Some(self.moving.len() as u32 - 1))
    }

    /// Forge lets a model choose its layer.
    fn own_layer(&mut self, now: Now, model: jobject, state: jobject) -> Done<Option<u8>> {
        if !now.has("ChunkRenderTypeSet") {
            return Ok(None);
        }
        let about = args![state, self.random.0, now.get(NONE, "ModelData.EMPTY")?];
        let all = now.object(model, "BakedModel.getRenderTypes", about)?;
        match now.list(now.object(all, "ChunkRenderTypeSet.asList", &[])?)?[..] {
            [layer] => self.layer(now, layer).map(Some),
            _ => failed("its model is drawn in several layers"),
        }
    }

    /// `falls` says that it may be drawn in a simpler layer if its picture allows that.
    pub fn quad(&mut self, now: Now, quad: jobject, falls: bool) -> Done<Quad> {
        let env = now.env;
        if now.has("BakedQuad.packedUV") {
            let info = now.object(quad, "BakedQuad.materialInfo", &[])?;
            let side = self.side(now, now.object(quad, "BakedQuad.direction", &[])?)?;
            let over = now.object(info, "BakedQuad$MaterialInfo.shadeDirectionOverride", &[])?;
            let tint = now.int(info, "BakedQuad$MaterialInfo.tintIndex", &[])?;
            let layer = now.object(info, "BakedQuad$MaterialInfo.layer", &[])?;
            let emission = now.int(info, "BakedQuad$MaterialInfo.lightEmission", &[])?;
            let mut words = Vec::with_capacity(20);
            for corner in 0..4 {
                let place = now.object(quad, "BakedQuad.position", args![corner])?;
                for axis in [
                    "org/joml/Vector3fc.x",
                    "org/joml/Vector3fc.y",
                    "org/joml/Vector3fc.z",
                ] {
                    words.push(now.float(place, axis, &[])?.to_bits());
                }
                let uv = now.long(quad, "BakedQuad.packedUV", args![corner])?;
                words.extend([uv as u32, (uv >> 32) as u32]);
                env.drop(place);
            }
            let layer = self.layer(now, layer)?;
            let picture = now.object(info, "BakedQuad$MaterialInfo.sprite", &[])?;
            return Ok(Quad {
                side,
                moves: self.moves(now, picture)?,
                tint: u32::try_from(tint).ok(),
                shade: if over.is_null() {
                    side
                } else {
                    self.side(now, over)?
                },
                even: !over.is_null(),
                layer: Some(layer),
                emission: emission as u8,
                words,
                ..Quad::default()
            });
        }
        if now.old() {
            let side = self.side(now, now.object(quad, "BakedQuad.getFace", &[])?)?;
            let tinted = now.flag(quad, "BakedQuad.hasTintIndex", &[])?;
            let mut words = env.ints(now.object(quad, "BakedQuad.getVertexData", &[])?)?;
            if now.has("BakedQuad.getFormat") {
                let format = now.object(quad, "BakedQuad.getFormat", &[])?;
                let is = |name| Ok(env.same(format, now.get(NONE, name)?));
                if is("DefaultVertexFormats.BLOCK")? {
                    let corners = words.chunks_exact(7);
                    let corners = corners.flat_map(|c| c.iter().copied().chain([NO_DIRECTION]));
                    words = corners.collect();
                } else if !is("DefaultVertexFormats.ITEM")? {
                    return failed("its faces are kept in another way");
                }
            }
            let shaded = now.has("BakedQuad.shouldApplyDiffuseLighting")
                && now.flag(quad, "BakedQuad.shouldApplyDiffuseLighting", &[])?;
            return Ok(Quad {
                side,
                tint: if tinted {
                    Some(now.int(quad, "BakedQuad.getTintIndex", &[])? as u32)
                } else {
                    None
                },
                shade: if shaded { side } else { 6 },
                words,
                ..Quad::default()
            });
        }
        let side = self.side(now, now.object(quad, "BakedQuad.getDirection", &[])?)?;
        let tinted = now.flag(quad, "BakedQuad.isTinted", &[])?;
        let words = env.ints(now.object(quad, "BakedQuad.getVertices", &[])?)?;
        let (mut moves, mut simpler) = (None, 0);
        if self.sodium.is_some() {
            let picture = now.object(quad, "BakedQuad.getSprite", &[])?;
            moves = self.moves(now, picture)?;
            let Sprite { u0, u1, v0, v1 } = sprite(now, picture)?;
            let inside = words.chunks_exact(words.len() / 4).all(|corner| {
                let [u, v] = [corner[4], corner[5]].map(f32::from_bits);
                (u0..=u1).contains(&u) && (v0..=v1).contains(&v)
            });
            if falls && inside {
                simpler = sodium::falls(now, picture)?;
            }
        }
        Ok(Quad {
            side,
            falls: simpler,
            moves,
            tint: if tinted {
                Some(now.int(quad, "BakedQuad.getTintIndex", &[])? as u32)
            } else {
                None
            },
            shade: if now.flag(quad, "BakedQuad.isShade", &[])? {
                side
            } else {
                6
            },
            flat: now.has("BakedQuad.hasAmbientOcclusion")
                && !now.flag(quad, "BakedQuad.hasAmbientOcclusion", &[])?,
            words,
            ..Quad::default()
        })
    }

    fn side(&self, now: Now, dir: jobject) -> Done<u8> {
        let side = now.int(dir, "java/lang/Enum.ordinal", &[])? as u8;
        now.env.drop(dir);
        Ok(side)
    }

    /// The colour that a block asks for at its place.
    pub fn color(
        &self,
        now: Now,
        region: jobject,
        state: u16,
        place: jobject,
        index: Option<u32>,
    ) -> Done<u32> {
        self.color_of(now, region, self.met[state as usize].state.0, place, index)
    }

    pub fn color_of(
        &self,
        now: Now,
        region: jobject,
        own: jobject,
        place: jobject,
        index: Option<u32>,
    ) -> Done<u32> {
        if now.old() {
            let block = now.object(own, "IBlockState.getBlock", &[])?;
            return old::color(now, region, self.painter.0, [own, block], place, index);
        }
        let color = match index {
            Some(index) if now.has("BlockColors.getTintSource") => {
                let about = args![own, index as i32];
                let source = now.object(self.painter.0, "BlockColors.getTintSource", about)?;
                tinted(now, source, own, region, place)?
            }
            Some(index) => {
                let about = args![own, region, place, index as i32];
                let name = "BlockColors.getColor(BlockState,BlockAndTintGetter,BlockPos,int)";
                now.int(self.painter.0, name, about)?
            }
            None => {
                let fluid = now.object(own, "BlockBehaviour$BlockStateBase.getFluidState", &[])?;
                let handler = handler(now, fluid)?;
                if !handler.is_null() {
                    let about = args![region, place, fluid];
                    now.int(handler, "FluidRenderHandler.getFluidColor", about)? & !SOLID
                } else if now.has("FluidStateModelSet") {
                    let game = now.get(NONE, "Minecraft.instance")?;
                    let manager = now.object(game, "Minecraft.getModelManager", &[])?;
                    let all = now.object(manager, "ModelManager.getFluidStateModelSet", &[])?;
                    let model = now.object(all, "FluidStateModelSet.get", args![fluid])?;
                    let source = now.object(model, "FluidModel.tintSource", &[])?;
                    tinted(now, source, own, region, place)?
                } else if now.has("IClientFluidTypeExtensions") {
                    let kind = now.object(NONE, "IClientFluidTypeExtensions.of", args![fluid])?;
                    let about = args![fluid, region, place];
                    now.int(kind, "IClientFluidTypeExtensions.getTintColor", about)? ^ SOLID
                } else if now.has("FluidAttributes") {
                    let kind = now.object(fluid, "FluidState.getType", &[])?;
                    let kind = now.object(kind, "Fluid.getAttributes", &[])?;
                    let about = args![region, place];
                    now.int(kind, "FluidAttributes.getColor", about)? ^ SOLID
                } else if is_lava(now, fluid)? {
                    0xFF_FFFF
                } else {
                    now.int(
                        NONE,
                        "BiomeColors.getAverageWaterColor",
                        args![region, place],
                    )?
                }
            }
        };
        Ok(color as u32)
    }

    /// Whether a side of a block is seen, as the game answers it in its land.
    pub fn seen(
        &self,
        now: Now,
        region: jobject,
        [own, other]: [u16; 2],
        [place, beside]: [jobject; 2],
        side: usize,
    ) -> Done<bool> {
        let (met, dir) = (&self.met[own as usize], self.dirs[side].0);
        let own = met.state.0;
        if now.old() {
            return old::seen(now, region, [own, met.block.0], [place, beside], dir);
        }
        if now.takes("Block.shouldRenderFace", 3) {
            let other = self.met[other as usize].state.0;
            return now.flag(NONE, "Block.shouldRenderFace", args![own, other, dir]);
        }
        if now.takes("Block.shouldRenderFace", 5) {
            let about = args![own, region, place, dir, beside];
            return now.flag(NONE, "Block.shouldRenderFace", about);
        }
        now.flag(
            NONE,
            "Block.shouldRenderFace",
            args![own, region, place, dir],
        )
    }
}

fn tinted(now: Now, source: jobject, state: jobject, region: jobject, place: jobject) -> Done<i32> {
    if source.is_null() {
        return Ok(-1);
    }
    now.int(
        source,
        "BlockTintSource.colorInWorld",
        args![state, region, place],
    )
}

/// Whether the library of Fabric draws the fluids.
fn of_fabric(now: Now) -> bool {
    now.has("FluidRenderHandlerRegistry")
        && match loader(now) {
            Loader::Forge => false,
            Loader::Indigo => true,
            // Sodium brings this part of it along.
            Loader::Other => sodium::version(now).is_some(),
        }
}

/// A name in the newer library of Fabric for fluids.
macro_rules! fluids {
    ($name:literal) => {
        concat!("net/fabricmc/fabric/api/client/render/fluid/v1/", $name)
    };
}
use fluids;

/// Whether that library is there.
fn has_fluids(now: Now) -> bool {
    now.has("FluidStateModelSet")
        && loader(now) != Loader::Forge
        && now.class(fluids!("FluidRenderingRegistry")).is_ok()
}

/// Whether a mod draws this fluid in its own way.
fn draws_itself(now: Now, fluid: jobject) -> Done<bool> {
    if !has_fluids(now) {
        return Ok(false);
    }
    let kind = now.object(fluid, "FluidState.getType", &[])?;
    let name = fluids!("FluidRenderingRegistry.getOverride");
    Ok(!now.object(NONE, name, args![kind])?.is_null())
}

/// What draws a fluid for the library of Fabric, if that is there and knows it.
fn handler(now: Now, fluid: jobject) -> Done<jobject> {
    if !of_fabric(now) {
        return Ok(NONE);
    }
    let kind = now.object(fluid, "FluidState.getType", &[])?;
    let all = now.get(NONE, "FluidRenderHandlerRegistry.INSTANCE")?;
    now.object(all, "FluidRenderHandlerRegistry.get", args![kind])
}

/// The top byte of a colour that lets no light through.
const SOLID: i32 = 0xFF << 24;

fn is_lava(now: Now, fluid: jobject) -> Done<bool> {
    let block = now.object(fluid, "FluidState.createLegacyBlock", &[])?;
    Ok(now.env.name(block)?.contains("lava"))
}

/// Whether it counts as water, which Sodium gives soft light.
fn is_water(now: Now, fluid: jobject) -> Done<bool> {
    let water = now.get(
        NONE,
        if now.has("FluidTags") {
            "FluidTags.WATER"
        } else {
            "net/minecraft/tags/FluidTags.WATER"
        },
    )?;
    let name = if now.has("FluidStateModelSet") {
        "net/minecraft/core/TypedInstance.is(TagKey)"
    } else {
        "FluidState.is(TagKey)"
    };
    now.flag(fluid, name, args![water])
}

fn sprite(now: Now, sprite: jobject) -> Done<Sprite> {
    Ok(Sprite {
        u0: now.float(sprite, "TextureAtlasSprite.getU0", &[])?,
        u1: now.float(sprite, "TextureAtlasSprite.getU1", &[])?,
        v0: now.float(sprite, "TextureAtlasSprite.getV0", &[])?,
        v1: now.float(sprite, "TextureAtlasSprite.getV1", &[])?,
    })
}

/// The model that the game keeps for a state.
pub fn model_of(now: Now, state: jobject) -> Done<jobject> {
    let game = now.get(NONE, "Minecraft.instance")?;
    if now.has("BlockStateModelSet") {
        let manager = now.object(game, "Minecraft.getModelManager", &[])?;
        let all = now.object(manager, "ModelManager.getBlockStateModelSet", &[])?;
        return now.object(all, "BlockStateModelSet.get", args![state]);
    }
    if now.old() {
        let all = now.object(game, "Minecraft.getBlockRendererDispatcher", &[])?;
        let shapes = now.object(all, "BlockRendererDispatcher.getBlockModelShapes", &[])?;
        return now.object(shapes, "BlockModelShapes.getModelForState", args![state]);
    }
    let all = now.object(game, "Minecraft.getBlockRenderer", &[])?;
    let shaper = now.object(all, "BlockRenderDispatcher.getBlockModelShaper", &[])?;
    now.object(shaper, "BlockModelShaper.getBlockModel", args![state])
}

/// Whether a model is one of those in which old Forge wraps those of the game.
fn of_forge(now: Now, model: jobject) -> Done<bool> {
    let class = now.env.name(now.env.class_of(model))?;
    Ok(class.contains(" net.minecraftforge.client.model.ModelLoader$"))
}

/// The looks of a model that takes one of them, with their weights.
fn weighted(now: Now, model: jobject) -> Done<Vec<(i32, jobject)>> {
    let mut all = Vec::new();
    if now.has("WeightedVariants") {
        let list = now.get(model, "WeightedVariants.list")?;
        for entry in now.list(now.object(list, "WeightedList.unwrap", &[])?)? {
            let weight = now.int(entry, "Weighted.weight", &[])?;
            all.push((weight, now.object(entry, "Weighted.value", &[])?));
        }
        return Ok(all);
    }
    if now.old() {
        let options = now.get(
            now.get(NONE, "Minecraft.instance")?,
            "Minecraft.gameSettings",
        )?;
        let one = "GameSettings.allowBlockAlternatives";
        if now.has(one) && !now.get_flag(options, one)? {
            return Ok(vec![(1, now.get(model, "WeightedBakedModel.baseModel")?)]);
        }
        let inner = if now.has("WeightedBakedModel$MyWeighedRandomItem") {
            "WeightedBakedModel$MyWeighedRandomItem.model"
        } else {
            "WeightedBakedModel$WeightedModel.model"
        };
        for entry in now.list(now.get(model, "WeightedBakedModel.models")?)? {
            let weight = now.get_int(entry, "WeightedRandom$Item.itemWeight")?;
            all.push((weight, now.get(entry, inner)?));
        }
        return Ok(all);
    }
    for entry in now.list(now.get(model, "WeightedBakedModel.list")?)? {
        if now.has("WeightedBakedModel$WeightedModel") {
            all.push((
                now.get_int(entry, "WeighedRandom$WeighedRandomItem.weight")?,
                now.get(entry, "WeightedBakedModel$WeightedModel.model")?,
            ));
            continue;
        }
        let weight = if now.has("WeightedEntry$Wrapper.getWeight") {
            now.object(entry, "WeightedEntry$Wrapper.getWeight", &[])?
        } else {
            now.object(entry, "WeightedEntry$IntrusiveBase.getWeight", &[])?
        };
        let inner = if now.names.field("WeightedEntry$Wrapper.data").is_some() {
            now.get(entry, "WeightedEntry$Wrapper.data")?
        } else {
            now.object(entry, "WeightedEntry$Wrapper.getData", &[])?
        };
        all.push((now.int(weight, "Weight.asInt", &[])?, inner));
    }
    Ok(all)
}

/// The models that a state chooses out of many.
fn chosen(now: Now, model: jobject, state: jobject) -> Done<Vec<jobject>> {
    if now.has("MultiPartModel") {
        let shared = now.get(model, "MultiPartModel.shared")?;
        let about = args![state];
        return now.list(now.object(
            shared,
            "MultiPartModel$SharedBakedState.selectModels",
            about,
        )?);
    }
    let mut all = Vec::new();
    if now.old() {
        let parts = now.get(model, "MultiPartBakedModel.selectors")?;
        for entry in now.list(now.object(parts, "java/util/Map.entrySet", &[])?)? {
            let fits = now.object(entry, "java/util/Map$Entry.getKey", &[])?;
            if now.flag(fits, "com/google/common/base/Predicate.apply", args![state])? {
                all.push(now.object(entry, "java/util/Map$Entry.getValue", &[])?);
            }
        }
        return Ok(all);
    }
    for pair in now.list(now.get(model, "MultiPartBakedModel.selectors")?)? {
        // A pair of a condition and a model.
        let (left, right) = if now
            .env
            .is(pair, now.class("org/apache/commons/lang3/tuple/Pair")?)
        {
            (
                now.object(pair, "org/apache/commons/lang3/tuple/Pair.getLeft", &[])?,
                now.object(pair, "org/apache/commons/lang3/tuple/Pair.getRight", &[])?,
            )
        } else {
            (
                now.object(pair, "java/util/Map$Entry.getKey", &[])?,
                now.object(pair, "java/util/Map$Entry.getValue", &[])?,
            )
        };
        if now.flag(left, "java/util/function/Predicate.test", args![state])? {
            all.push(right);
        }
    }
    Ok(all)
}
