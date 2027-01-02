//! What is different in the games before 1.14: how they keep their land, what they say about a block
//! and where a finished section goes. Their parts have the names of their community, where both of
//! them have a part the later name.

use super::give::{Job, Made};
use super::know::{Found, Known};
use super::read::{Copy, Lamp, UNKNOWN, rows};
use crate::args;
use crate::jvm::{Done, failed};
use crate::parts::{NONE, Now};
use axial_land::{
    CELLS, Colour, Corners, Covers, Directions, EAST, Fluid, FluidRules, FluidState, Glow, Layout,
    Lighting, Middle, Model, NORTH, Offset, Pick, Rules, SIDE, SOUTH, Sprite, State, WEST,
};
use jni_sys::jobject;

/// Asks a state about itself. The older of the two games asks its block instead.
macro_rules! ask {
    ($now:expr, $kind:ident, $state:expr, $name:literal) => {
        if $now.has("IBlockProperties") {
            $now.$kind($state, concat!("IBlockProperties.", $name), &[])
        } else {
            let block = $now.object($state, "IBlockState.getBlock", &[])?;
            $now.$kind(block, concat!("Block.", $name), &[])
        }
    };
}

pub fn rules(now: Now) -> Rules {
    let first = first(now);
    // Forge lights blocks itself unless its settings say otherwise.
    let forge = now.has("Forge")
        && now
            .get_flag(NONE, "Forge.forgeLightPipelineEnabled")
            .unwrap_or(true);
    Rules {
        pick: Pick::Place,
        layout: Layout::Plain,
        lighting: if forge {
            Lighting::Space { later: !first }
        } else {
            Lighting::Faces
        },
        first_corner: false,
        directions: Directions::Side,
        even_tops: first,
        height_offset: first,
        glow: if first { Glow::Place } else { Glow::Asker },
        middle: Middle::Corners,
        ..Rules::directed(
            Pick::Place,
            Colour::Painted,
            FluidRules {
                corners: Corners::Missing,
                short: false,
                sixteenths: true,
                shrinks: false,
                side_light: true,
                by_table: true,
                short_length: true,
                turned_first: first,
                rounds_angles: false,
                sums_in_turn: false,
                sides: [NORTH, SOUTH, WEST, EAST],
                still: 1.0E-4,
                touching: false,
                bare: false,
                shore: None,
            },
        )
    }
}

/// Whether this is the older one, where blocks and not states answer.
fn first(now: Now) -> bool {
    !now.has("IBlockProperties")
}

// ---- the land

const STATUS: &str = "ChunkCompileTaskGenerator.getStatus";

/// Runs something while the lock of a task or a chunk is held.
fn locked<T>(now: Now, lock: jobject, run: impl FnOnce() -> Done<T>) -> Done<T> {
    now.run(lock, "java/util/concurrent/locks/ReentrantLock.lock", &[])?;
    let found = run();
    now.run(lock, "java/util/concurrent/locks/ReentrantLock.unlock", &[])?;
    found
}

fn wanted(now: Now, task: jobject) -> Done<bool> {
    let status = now.object(task, STATUS, &[])?;
    let wanted = now.get(NONE, "ChunkCompileTaskGenerator$Status.COMPILING")?;
    Ok(now.env.same(status, wanted))
}

/// What a chunk and its task ask for, unless nobody waits for it any more.
pub fn job(now: Now, this: jobject, eye: [f32; 3], task: jobject) -> Done<Option<Job>> {
    let place = now.get(this, "RenderChunk.position")?;
    let at = |name| now.int(place, name, &[]);
    let from = [at("Vec3i.getX")?, at("Vec3i.getY")?, at("Vec3i.getZ")?];
    let lock = now.object(task, "ChunkCompileTaskGenerator.getLock", &[])?;
    let region = locked(now, lock, || {
        if !wanted(now, task)? {
            return Ok(NONE);
        }
        if !first(now) {
            return now.get(this, "RenderChunk.worldView");
        }
        let level = now.get(this, "RenderChunk.world")?;
        let corner = |by: i32| {
            let [x, y, z] = from.map(|i| i + by);
            now.make("BlockPos", "int,int,int", args![x, y, z])
        };
        let about = args![level, corner(-1)?, corner(16)?, 1];
        now.make("RegionRenderCache", "World,BlockPos,BlockPos,int", about)
    })?;
    if region.is_null() {
        return Ok(None);
    }
    Ok(Some(Job {
        this,
        region,
        at: from.map(|i| i >> 4),
        sorting: NONE,
        eye,
        result: task,
        pack: now.object(
            task,
            "ChunkCompileTaskGenerator.getRegionRenderCacheBuilder",
            &[],
        )?,
        sodium: None,
    }))
}

/// Reads the blocks and the light around a section.
pub fn read(
    now: Now,
    copy: &mut Copy,
    region: jobject,
    at: [i32; 3],
    number: &mut dyn FnMut(jobject) -> Done<u16>,
) -> Done {
    let env = now.env;
    let air = number(now.object(NONE, "Block.getStateById", args![0])?)?;
    let provider = now.get(now.get(region, "ChunkCache.world")?, "World.provider")?;
    let sky = if now.has("WorldProvider.hasSkyLight") {
        now.flag(provider, "WorldProvider.hasSkyLight", &[])?
    } else {
        !now.flag(provider, "WorldProvider.getHasNoSky", &[])?
    };
    let chunks = now.get(region, "ChunkCache.chunkArray")?;
    for column in 0..9 {
        let (x, z) = (column % 3, column / 3);
        env.within(48, || {
            let chunk = env.item(env.item(chunks, x)?, z)?;
            let nothing = now.is(chunk, "EmptyChunk")?;
            if !nothing && !now.exactly(chunk, "Chunk")? {
                return failed("chunks are kept in another way");
            }
            let sections = now.get(chunk, "Chunk.storageArrays")?;
            for height in 0..3 {
                let place = height * 9 + z * 3 + x;
                let y = at[1] + height as i32 - 1;
                let section = if (0..16).contains(&y) && !nothing {
                    env.item(sections, y as usize)?
                } else {
                    NONE
                };
                let near = [x, height, z];
                let (mut above, mut block) = (Lamp::Even(15), Lamp::Even(0));
                if section.is_null() {
                    let (rows, wide) = rows(near);
                    rows.for_each(|(_, to)| copy.cells[to..to + wide].fill(air));
                    if (0..16).contains(&y) && !nothing {
                        above = open_sky(now, chunk, y * 16)?;
                    }
                } else {
                    blocks(now, copy, section, near, air, number)?;
                    block = light(now, now.get(section, "ExtendedBlockStorage.blockLight")?)?;
                    if sky {
                        above = light(now, now.get(section, "ExtendedBlockStorage.skyLight")?)?;
                    }
                }
                copy.lamps.sky[place] = if sky { above } else { Lamp::Even(0) };
                copy.lamps.block[place] = block;
            }
            Ok(())
        })?;
    }
    copy.spread();
    Ok(())
}

fn light(now: Now, layer: jobject) -> Done<Lamp> {
    let mut light = [0; 2048];
    now.env
        .bytes(now.get(layer, "NibbleArray.data")?, &mut light)?;
    Ok(Lamp::Each(light))
}

/// Where nothing is built, the sky shines down to the highest block of every column.
fn open_sky(now: Now, chunk: jobject, low: i32) -> Done<Lamp> {
    let tops = now.env.ints(now.get(chunk, "Chunk.heightMap")?)?;
    if tops.iter().all(|&top| top as i32 <= low) {
        return Ok(Lamp::Even(15));
    }
    let mut light = [0; 2048];
    for at in 0..4096 {
        if low + (at >> 8) as i32 >= tops[at & 255] as i32 {
            light[at >> 1] |= 15 << ((at & 1) * 4);
        }
    }
    Ok(Lamp::Each(light))
}

fn blocks(
    now: Now,
    copy: &mut Copy,
    section: jobject,
    near: [usize; 3],
    air: u16,
    number: &mut dyn FnMut(jobject) -> Done<u16>,
) -> Done {
    let env = now.env;
    let data = now.get(section, "ExtendedBlockStorage.data")?;
    let of_all = |index: i32| {
        let all = now.get(NONE, "Block.BLOCK_STATE_IDS")?;
        now.object(all, "ObjectIntIdentityMap.getByValue", args![index])
    };
    let mut value = |state: jobject| {
        let found = if state.is_null() {
            Ok(air)
        } else {
            number(state)
        };
        env.drop(state);
        found
    };
    let Copy {
        cells,
        words,
        known,
        direct,
        ..
    } = copy;
    if first(now) {
        let mut all = [0; 4096];
        env.chars(data, &mut all)?;
        direct.resize(1 << 16, UNKNOWN);
        return put(
            cells,
            near,
            direct,
            |at| all[at].into(),
            |index| value(of_all(index)?),
        );
    }
    let storage = now.get(data, "BlockStateContainer.storage")?;
    let palette = now.get(data, "BlockStateContainer.palette")?;
    let bits = now.get_int(storage, "BitArray.bitsPerEntry")? as usize;
    let longs = now.get(storage, "BitArray.longArray")?;
    words.resize(env.length(longs)?, 0);
    env.longs(longs, words)?;
    let table = if now.is(palette, "BlockStatePaletteRegistry")? {
        direct.resize(1 << 16, UNKNOWN);
        direct
    } else {
        known.clear();
        known.resize(1 << bits, UNKNOWN);
        known
    };
    // Here a number may begin in one word and end in the next.
    let index = |at: usize| {
        let (word, by) = (at * bits / 64, at * bits % 64);
        let mut index = words[word] as u64 >> by;
        if by + bits > 64 {
            index |= (words[word + 1] as u64) << (64 - by);
        }
        (index & ((1 << bits) - 1)) as usize
    };
    put(cells, near, table, index, |index| {
        value(now.object(palette, "IBlockStatePalette.getBlockState", args![index])?)
    })
}

/// Writes the part of a section that lies around the one in the middle.
fn put(
    cells: &mut [u16; CELLS],
    near: [usize; 3],
    table: &mut [u16],
    index: impl Fn(usize) -> usize,
    mut value: impl FnMut(i32) -> Done<u16>,
) -> Done {
    let (rows, wide) = rows(near);
    for (from, to) in rows {
        for x in 0..wide {
            let index = index(from + x);
            if table[index] == UNKNOWN {
                table[index] = value(index as i32)?;
            }
            cells[to + x] = table[index];
        }
    }
    Ok(())
}

/// The blocks of a section whose look is up to what lies beside them, as they are drawn.
pub fn actual(now: Now, known: &Known, copy: &Copy, job: &Job) -> Done<Vec<(usize, jobject)>> {
    let solid = |at: usize| known.met[copy.cells[at] as usize].solid;
    let mut all = Vec::new();
    for y in 0..16 {
        for z in 0..16 {
            for x in 0..16 {
                let at = axial_land::cell(x, y, z);
                let met = &known.met[copy.cells[at] as usize];
                let beside = [
                    at - 1,
                    at + 1,
                    at - SIDE,
                    at + SIDE,
                    at - SIDE * SIDE,
                    at + SIDE * SIDE,
                ];
                if !met.actual || met.solid && beside.into_iter().all(solid) {
                    continue;
                }
                let [x, y, z]: [i32; 3] =
                    std::array::from_fn(|i| job.at[i] * 16 + [x, y, z][i] as i32);
                let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
                let own = met.state.0;
                let found = if first(now) {
                    let about = args![own, job.region, place];
                    now.object(met.block.0, "Block.getActualState", about)
                } else {
                    let about = args![job.region, place];
                    now.object(own, "IBlockProperties.getActualState", about)
                };
                now.env.drop(place);
                // Where it throws, the game draws the block as it is.
                let Ok(found) = found else { continue };
                if now.env.same(found, own) {
                    now.env.drop(found);
                } else {
                    all.push((at, found));
                }
            }
        }
    }
    Ok(all)
}

/// Gives the blocks that are as bright as their neighbours the light of the brightest of them.
pub fn borrow(known: &Known, copy: &mut Copy) {
    for at in 0..CELLS {
        if !known.met[copy.cells[at] as usize].borrows {
            continue;
        }
        let place = [at % SIDE, at / (SIDE * SIDE), at / SIDE % SIDE].map(|i| i as i32 - 2);
        let (mut sky, mut block) = (0, 0);
        for side in 0..6 {
            let mut beside = place;
            beside[side / 2] += side as i32 % 2 * 2 - 1;
            let light = copy.lamps.at(beside);
            sky = sky.max(light >> 4);
            block = block.max(light & 15);
        }
        copy.light[at] = sky << 4 | block;
    }
}

// ---- the blocks

fn is_fluid(now: Now, block: jobject) -> Done<bool> {
    now.is(block, "BlockLiquid")
}

/// Everything about a state except for its colours.
pub fn describe(known: &mut Known, now: Now, state: jobject) -> Done<Found> {
    let env = now.env;
    let first = first(now);
    let block = now.object(state, "IBlockState.getBlock", &[])?;
    let material = ask!(now, object, state, "getMaterial")?;
    let clear = ask!(now, flag, state, "isTranslucent")?;
    let solid = ask!(now, flag, state, "isOpaqueCube")?;
    let full = ask!(now, flag, state, "isFullCube")?;
    let firm = now.flag(material, "Material.isSolid", &[])?;
    let [land, place] = known.spot(now, state)?;
    let at_place = |name: &'static str| {
        let on = if first { block } else { state };
        let asks = now.takes(name, 2);
        asks.then(|| now.int(on, name, args![land, place]).ok())?
    };
    let (emission, opacity) = if first {
        (at_place("Block.getLightValue"), None)
    } else {
        (
            at_place("IBlockProperties.getLightValue"),
            at_place("IBlockProperties.getLightOpacity"),
        )
    };
    let emission = match emission {
        Some(emission) => emission,
        None => ask!(now, int, state, "getLightValue")?,
    };
    let passes = if first {
        clear
    } else {
        let opacity = match opacity {
            Some(opacity) => opacity,
            None => now.int(state, "IBlockProperties.getLightOpacity", &[])?,
        };
        opacity < 15
    };
    let ice = if first {
        "Material.ice"
    } else {
        "Material.ICE"
    };
    let glass = !first && {
        let name = env.name(block)?;
        ["minecraft:glass}", "minecraft:stained_glass}"]
            .iter()
            .any(|glass| name.ends_with(glass))
    };
    let wet = is_fluid(now, block)?;
    let modelled = if first {
        now.int(block, "Block.getRenderType", &[])? == 3
    } else {
        let kind = now.object(state, "IBlockProperties.getRenderType", &[])?;
        env.same(kind, now.get(NONE, "EnumBlockRenderType.MODEL")?)
    };
    let parted = now.has(LAYERS) && now.rewrites(block, LAYERS, if first { 1 } else { 2 })?;
    let (ambient, model, foreign) = if modelled && parted {
        known.own_model()
    } else if modelled {
        known.model_or_foreign(now, state)?
    } else {
        (false, Model::Nothing, false)
    };
    let fluid = fluid(known, now, state, material, wet)?;
    let layer = if model == Model::Own {
        None
    } else {
        let layer = now.object(block, "Block.getRenderLayer", &[])?;
        Some(known.layer(now, layer)?)
    };
    let closed = closed(known, now, state, [solid, full])?;
    let hides = if first { 3 } else { 4 };
    let partly = now.has(HIDES) && now.rewrites(block, HIDES, hides)?;
    let overlay = if glass && !now.has(HIDES) {
        63
    } else if now.has(HIDES) && !first {
        solid_sides(known, now, state, block)?
    } else {
        0
    };
    let own = now.rewrites(block, SEEN, if first { 3 } else { 4 })?;
    let odd = modelled && (own || !full);
    let offset = now.object(block, "Block.getOffsetType", &[])?;
    let described = State {
        emission: emission as u8,
        emissive: false,
        clear,
        solid,
        full,
        ambient,
        firm,
        blocks: now.flag(material, "Material.blocksMovement", &[])?,
        ice: env.same(material, now.get(NONE, ice)?),
        overlay,
        lid: ask!(now, flag, state, "isFullBlock")?,
        slab: now.is(block, "BlockSlab")?,
        passes,
        closed,
        covers: match (solid, partly) {
            (true, _) => Covers::All,
            (false, true) => Covers::Partly,
            _ => Covers::Nothing,
        },
        odd,
        asks: odd
            && (own && from_mod(now, block)? || first && bounds_ask(known, now, state, block)?),
        sturdy: sturdy(known, now, state, block, firm)?,
        shade: ask!(now, float, state, "getAmbientOcclusionLightValue")?,
        layer,
        offset: match now.int(offset, "java/lang/Enum.ordinal", &[])? {
            0 => Offset::None,
            1 => Offset::Aside { side: 0.25 },
            _ => Offset::AsideAndDown {
                side: 0.25,
                down: 0.2,
            },
        },
        seed: [0; 3],
        fluid,
        hides: [-1.0; 6],
        mass: None,
        model,
    };
    Ok(Found {
        state: described,
        foreign,
        entity: if now.has(LAYERS) {
            now.flag(block, "Block.hasTileEntity", args![state])?
        } else {
            now.flag(block, "Block.hasTileEntity", &[])?
        },
        borrows: ask!(now, flag, state, "useNeighborBrightness")?,
        actual: now.rewrites(block, "Block.getActualState", 3)?,
        block: env.keep(block),
    })
}

/// Whether a mod gives this block another light or other walls at every place.
pub fn varies(known: &mut Known, now: Now, state: jobject, block: jobject) -> Done<bool> {
    let first = first(now);
    for name in ["Block.getLightValue", "Block.getLightOpacity"] {
        let takes = if first { 2 } else { 3 };
        if now.takes(name, takes)
            && now.by_mod(block, name, takes)?
            && known.looks_around(now, state, |land, place| {
                let light = if first {
                    now.int(block, name, args![land, place])
                } else {
                    now.int(block, name, args![state, land, place])
                };
                light.map(|_| ())
            })?
        {
            return Ok(true);
        }
    }
    if first || !now.has(HIDES) {
        return Ok(false);
    }
    const WALLS: &str = "Block.getBlockFaceShape";
    let (walls, hides) = (now.by_mod(block, WALLS, 4)?, now.by_mod(block, HIDES, 4)?);
    for side in (0..6).filter(|_| walls || hides) {
        let dir = known.dir(side);
        if known.looks_around(now, state, |land, place| {
            if walls {
                now.object(block, WALLS, args![land, state, place, dir])?;
            }
            if hides {
                now.flag(block, HIDES, args![state, land, place, dir])?;
            }
            Ok(())
        })? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What Forge added to blocks.
const HIDES: &str = "Block.doesSideBlockRendering";
const LAYERS: &str = "Block.canRenderInLayer";

/// The sides at which a block lets none of its own light out.
fn closed(known: &mut Known, now: Now, state: jobject, [solid, full]: [bool; 2]) -> Done<u8> {
    if first(now) {
        return Ok(if full { 63 } else { 0 });
    }
    let block = now.object(state, "IBlockState.getBlock", &[])?;
    if solid || !now.has("IBlockProperties.doesSideBlockRendering") {
        return Ok(if solid { 63 } else { 0 });
    }
    if !now.is(block, "BlockStairs")? || now.by_mod(block, HIDES, 4)? {
        let mut closed = 0;
        for side in 0..6 {
            let [land, place] = known.spot(now, state)?;
            let about = args![land, place, known.dir(side)];
            let hides = now.flag(state, "IBlockProperties.doesSideBlockRendering", about);
            closed |= u8::from(hides.unwrap_or(false)) << side;
        }
        return Ok(closed);
    }
    stairs(now, state)
}

/// The whole walls of stairs. They work out their shape from what lies around them, but this state
/// has it already.
fn stairs(now: Now, state: jobject) -> Done<u8> {
    const ROUND: [&str; 4] = ["north", "east", "south", "west"];
    let name = now.env.name(state)?;
    let has = |text: &str| name.contains(text);
    let mut closed = if has("half=top") { 2 } else { 1 };
    if has("shape=outer") {
        return Ok(closed);
    }
    let faces = ROUND
        .iter()
        .position(|side| name.contains(&format!("facing={side}")));
    let faces = faces.unwrap_or(0);
    let mut close = |at: usize| closed |= [1 << 2, 1 << 5, 1 << 3, 1 << 4][at % 4];
    close(faces);
    if has("shape=inner_left") {
        close(faces + 3);
    } else if has("shape=inner_right") {
        close(faces + 1);
    }
    Ok(closed)
}

/// The sides at which Forge shows the other picture of a fluid.
fn solid_sides(known: &mut Known, now: Now, state: jobject, block: jobject) -> Done<u8> {
    if now.is(block, "BlockStairs")? {
        return Ok(stairs(now, state)? & 0b11_1100);
    }
    let whole = now.get(NONE, "BlockFaceShape.SOLID")?;
    let mut solid = 0;
    for side in 2..6 {
        let [land, place] = known.spot(now, state)?;
        let about = args![land, place, known.dir(side)];
        let shape = now.object(state, "IBlockProperties.getBlockFaceShape", about);
        // A box that misses its lid is closed.
        solid |= u8::from(shape.map_or(true, |shape| now.env.same(shape, whole))) << side;
    }
    Ok(solid)
}

/// Whether the bounds of a block, which decide about its sides, come from what lies around it.
fn bounds_ask(known: &mut Known, now: Now, state: jobject, block: jobject) -> Done<bool> {
    known.looks_around(now, state, |land, place| {
        now.run(
            block,
            "Block.setBlockBoundsBasedOnState",
            args![land, place],
        )
    })
}

/// Whether the class of an object isn't one of the game.
fn from_mod(now: Now, object: jobject) -> Done<bool> {
    let class = now.env.name(now.env.class_of(object))?;
    Ok(class.contains('.') && !class.contains(" net.minecraft."))
}

/// The walls down which a fluid beside them falls.
fn sturdy(known: &mut Known, now: Now, state: jobject, block: jobject, firm: bool) -> Done<u8> {
    if first(now) {
        return Ok(if firm { 0b11_1100 } else { 0 });
    }
    let loose = now.flag(NONE, "Block.isExceptBlockForAttachWithPiston", args![block])?;
    if loose || now.is(block, "BlockStairs")? {
        return Ok(0);
    }
    let whole = now.get(NONE, "BlockFaceShape.SOLID")?;
    let mut sturdy = 0;
    for side in 2..6 {
        let [land, place] = known.spot(now, state)?;
        let about = args![land, place, known.dir(side)];
        let shape = now.object(state, "IBlockProperties.getBlockFaceShape", about);
        // Nothing stands around it here, and some blocks don't like that.
        let holds = shape.is_ok_and(|shape| now.env.same(shape, whole));
        sturdy |= u8::from(holds) << side;
    }
    Ok(sturdy)
}

/// Some plants of mods are of water and have its level, but no shape of a fluid.
fn fluid(
    known: &mut Known,
    now: Now,
    state: jobject,
    material: jobject,
    drawn: bool,
) -> Done<Option<FluidState>> {
    let kinds = if first(now) {
        ["Material.water", "Material.lava"]
    } else {
        ["Material.WATER", "Material.LAVA"]
    };
    let lava = now.env.same(material, now.get(NONE, kinds[1])?);
    if !drawn && !lava && !now.env.same(material, now.get(NONE, kinds[0])?) {
        return Ok(None);
    }
    let level = args![now.get(NONE, "BlockLiquid.LEVEL")?];
    let level = match now.object(state, "IBlockState.getValue", level) {
        Err(_) if !drawn => return Ok(None),
        level => level?,
    };
    let level = now.int(level, "java/lang/Integer.intValue", &[])?;
    let fluid = match known.fluid_of(now, material)? {
        Some(fluid) => fluid,
        None => {
            let row = fluid_row(known, now, lava)?;
            known.add_fluid(now, material, row)
        }
    };
    let own = if level >= 8 { 0 } else { level };
    Ok(Some(FluidState {
        source: level == 0,
        fluid,
        height: (own + 1) as f32 / 9.0,
        falling: level >= 8,
        drawn,
    }))
}

fn fluid_row(known: &mut Known, now: Now, lava: bool) -> Done<Fluid> {
    let first = first(now);
    let block = match (first, lava) {
        (true, true) => "Blocks.lava",
        (true, false) => "Blocks.water",
        (false, true) => "Blocks.LAVA",
        (false, false) => "Blocks.WATER",
    };
    let block = now.get(NONE, block)?;
    let game = now.get(NONE, "Minecraft.instance")?;
    let all = now.object(game, "Minecraft.getBlockRendererDispatcher", &[])?;
    let renderer = now.get(all, "BlockRendererDispatcher.fluidRenderer")?;
    let icons = if lava {
        "BlockFluidRenderer.atlasSpritesLava"
    } else {
        "BlockFluidRenderer.atlasSpritesWater"
    };
    let icons = now.get(renderer, icons)?;
    let flowing = now.env.item(icons, 1)?;
    let behind = if first {
        flowing
    } else {
        now.get(renderer, "BlockFluidRenderer.atlasSpriteWaterOverlay")?
    };
    let layer = now.object(block, "Block.getRenderLayer", &[])?;
    Ok(Fluid {
        layer: known.layer(now, layer)?,
        overlay: !lava && !first,
        shrink: 0.0,
        still: sprite(now, now.env.item(icons, 0)?)?,
        flowing: sprite(now, flowing)?,
        behind: sprite(now, behind)?,
        ..Fluid::default()
    })
}

fn sprite(now: Now, sprite: jobject) -> Done<Sprite> {
    Ok(Sprite {
        u0: now.float(sprite, "TextureAtlasSprite.getMinU", &[])?,
        u1: now.float(sprite, "TextureAtlasSprite.getMaxU", &[])?,
        v0: now.float(sprite, "TextureAtlasSprite.getMinV", &[])?,
        v1: now.float(sprite, "TextureAtlasSprite.getMaxV", &[])?,
    })
}

const SEEN: &str = "Block.shouldSideBeRendered";

/// Whether a side of a block is seen.
pub fn seen(
    now: Now,
    region: jobject,
    [state, block]: [jobject; 2],
    [place, beside]: [jobject; 2],
    dir: jobject,
) -> Done<bool> {
    if first(now) {
        now.run(
            block,
            "Block.setBlockBoundsBasedOnState",
            args![region, place],
        )?;
        return now.flag(block, SEEN, args![region, beside, dir]);
    }
    let about = args![region, place, dir];
    now.flag(state, "IBlockProperties.shouldSideBeRendered", about)
}

/// The colour that a block asks for at its place.
pub fn color(
    now: Now,
    region: jobject,
    painter: jobject,
    [state, block]: [jobject; 2],
    place: jobject,
    index: Option<u32>,
) -> Done<u32> {
    let name = "Block.colorMultiplier";
    let color = match index {
        _ if !first(now) => {
            let about = args![state, region, place, index.unwrap_or(0) as i32];
            now.int(painter, "BlockColors.colorMultiplier", about)?
        }
        Some(index) => now.int(block, name, args![region, place, index as i32])?,
        None => now.int(block, name, args![region, place])?,
    };
    // These games never ask how solid a colour is.
    Ok(color as u32 & 0xFF_FFFF)
}

// ---- the way back

/// Lays what was made into the builders of the game and tells it what became of the chunk.
pub fn give(made: &Made, now: Now, job: &Job) -> Done<jobject> {
    let (chunk, task) = (job.this, job.result);
    let compiled = now.make("CompiledChunk", "", &[])?;
    let lock = now.object(task, "ChunkCompileTaskGenerator.getLock", &[])?;
    let waits = locked(now, lock, || {
        let waits = wanted(now, task)?;
        if waits {
            let name = "ChunkCompileTaskGenerator.setCompiledChunk";
            now.run(task, name, args![compiled])?;
        }
        Ok(waits)
    })?;
    if !waits {
        return Ok(chunk);
    }
    let count = now.get_int(NONE, "RenderChunk.renderChunksUpdated")?;
    now.set_int(
        NONE,
        "RenderChunk.renderChunksUpdated",
        count.wrapping_add(1),
    )?;
    let place = now.get(chunk, "RenderChunk.position")?;
    for (_, layer, bytes, faces) in made.layers() {
        let name = "RegionRenderCacheBuilder.getWorldRendererByLayer";
        let builder = now.object(job.pack, name, args![layer])?;
        let filled = fill(now, job, [builder, layer, compiled, place], bytes, faces);
        if filled.is_err() {
            // The game would find it still at work.
            let _ = now.run(builder, "BufferBuilder.finishDrawing", &[]);
        }
        filled?;
    }
    let sight = now.make("SetVisibility", "", &[])?;
    made.see_by(
        now,
        sight,
        ["SetVisibility.setAllVisible", "SetVisibility.setVisible"],
    )?;
    now.run(compiled, "CompiledChunk.setVisibility", args![sight])?;
    entities(made, now, chunk, compiled)?;
    Ok(chunk)
}

fn fill(
    now: Now,
    job: &Job,
    [builder, layer, compiled, place]: [jobject; 4],
    bytes: &[u8],
    faces: i32,
) -> Done {
    now.run(compiled, "CompiledChunk.setLayerStarted", args![layer])?;
    now.run(
        job.this,
        "RenderChunk.preRenderBlocks",
        args![builder, place],
    )?;
    let memory = || {
        now.env
            .memory(now.get(builder, "BufferBuilder.byteBuffer")?)
    };
    let mut to = memory()?;
    if to.1 < bytes.len() {
        now.run(
            builder,
            "BufferBuilder.growBuffer",
            args![bytes.len() as i32],
        )?;
        to = memory()?;
    }
    if to.1 < bytes.len() {
        return failed("no room for a layer");
    }
    // SAFETY: that much room was just seen to be there.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.0, bytes.len()) };
    now.set_int(builder, "BufferBuilder.vertexCount", faces * 4)?;
    now.run(compiled, "CompiledChunk.setLayerUsed", args![layer])?;
    let [x, y, z] = job.eye;
    let about = args![layer, x, y, z, builder, compiled];
    now.run(job.this, "RenderChunk.postRenderBlocks", about)
}

/// Blocks that something else draws. Those that are seen from everywhere belong to the whole land.
fn entities(made: &Made, now: Now, chunk: jobject, compiled: jobject) -> Done {
    let everywhere = now.make("java/util/HashSet", "", &[])?;
    let mut any = false;
    for &entity in made.entities {
        let all = now.get(NONE, "TileEntityRendererDispatcher.instance")?;
        let name = "TileEntityRendererDispatcher.getRenderer(TileEntity)";
        let renderer = now.object(all, name, args![entity])?;
        if renderer.is_null() {
            continue;
        }
        let far = if now.has("TileEntitySpecialRenderer.isGlobalRenderer") {
            let name = "TileEntitySpecialRenderer.isGlobalRenderer";
            now.flag(renderer, name, args![entity])?
        } else {
            now.flag(
                renderer,
                "TileEntitySpecialRenderer.forceTileEntityRender",
                &[],
            )?
        };
        if far {
            any = true;
            now.flag(everywhere, "java/util/Collection.add", args![entity])?;
        }
        // The last Forge draws those only once.
        if !far || first(now) || !now.has("Forge") {
            now.run(compiled, "CompiledChunk.addTileEntity", args![entity])?;
        }
    }
    let lock = now.object(chunk, "RenderChunk.getLockCompileTask", &[])?;
    locked(now, lock, || {
        let before = now.get(chunk, "RenderChunk.setTileEntities")?;
        if !any && now.int(before, "java/util/Collection.size", &[])? == 0 {
            return Ok(());
        }
        let less = |from: jobject, by: jobject| {
            let set = now.make("java/util/HashSet", "", &[])?;
            now.flag(set, "java/util/Collection.addAll", args![from])?;
            now.flag(set, "java/util/Collection.removeAll", args![by])?;
            Ok(set)
        };
        let (gone, new) = (less(before, everywhere)?, less(everywhere, before)?);
        now.run(before, "java/util/Collection.clear", &[])?;
        now.flag(before, "java/util/Collection.addAll", args![everywhere])?;
        let land = now.get(chunk, "RenderChunk.renderGlobal")?;
        now.run(land, "RenderGlobal.updateTileEntities", args![gone, new])
    })
}
