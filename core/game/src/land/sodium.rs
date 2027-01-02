//! Sodium builds sections too, in its own way. Its builder stays around the engine: it says what is
//! to be built, sorts what shines through and hands everything to the graphics card, while the
//! engine finds, lights and packs the faces.

use super::give::{Job, Made};
use super::know::{Known, Tint};
use super::parts::{NONE, Now};
use super::read::{Copy, Lamp, Values, lamp};
use super::tint::{biome_of, put, put_blocks};
use crate::class::{Change, REST};
use crate::jvm::{Done, Env, Failed, failed};
use crate::{Native, args, game};
use axial_land::{Biomes, FACE, FACINGS, Loose, PASSES, Pass, Shore};
use jni_sys::{JNIEnv, jobject};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::atomic::Ordering;

/// Where its classes are.
pub const HOME: &str = "net/caffeinemc/mods/sodium/client/";

macro_rules! sodium {
    ($part:literal) => {
        concat!("net/caffeinemc/mods/sodium/client/", $part)
    };
}
pub(crate) use sodium;

/// The versions that differ for the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sodium {
    Six,
    Eight,
    Nine,
}

/// The version that draws the land, if any does.
pub fn version(now: Now) -> Option<Sodium> {
    if !game().sodium.load(Ordering::Relaxed) {
        return None;
    }
    if now.has("BlockStateModelSet") {
        return Some(Sodium::Nine);
    }
    let blends = now.method(sodium!("world/LevelSlice.hasBiomeBlend"), 0);
    Some(if blends.is_ok() {
        Sodium::Eight
    } else {
        Sodium::Six
    })
}

const TASK: &str = sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask");
const CACHE: &str = sodium!("render/chunk/compile/pipeline/BlockRenderCache");
const RENDERER: &str = sodium!("render/chunk/compile/pipeline/BlockRenderer");

/// What has to change in its classes.
pub fn changes() -> Vec<(&'static str, Change, Option<Native>)> {
    let form = |takes: &str, gives: &str| {
        let takes = takes.split(' ').filter(|t| !t.is_empty());
        let takes: String = takes.map(|part| format!("L{HOME}{part};")).collect();
        format!("({takes}){gives}")
    };
    let execute = form(
        "render/chunk/compile/ChunkBuildContext util/task/CancellationToken",
        &format!("L{HOME}render/chunk/compile/ChunkBuildOutput;"),
    );
    let take = |class, name: &str, kind: String, code| {
        let change = Change::Take {
            name: name.into(),
            kind: kind.clone(),
        };
        let name = name.into();
        (class, change, Some(Native { name, kind, code }))
    };
    let rest = Change::Rest {
        name: "execute".into(),
        kind: execute.clone(),
    };
    vec![
        (TASK, rest, None),
        take(TASK, "execute", execute, self::execute as *mut c_void),
        take(
            CACHE,
            "init",
            form("world/cloned/ChunkRenderContext", "V"),
            fill as *mut c_void,
        ),
        take(RENDERER, "release", "()V".into(), release as *mut c_void),
    ]
}

unsafe extern "system" fn execute(
    env: *mut JNIEnv,
    this: jobject,
    context: jobject,
    token: jobject,
) -> jobject {
    let now = Now::new(Env(env));
    let name = sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask.axial$execute");
    let way = || now.method(name, 2);
    let given = args![context, token];
    super::answer(now, this, &way, given, || job(now, this, context, token))
}

thread_local! {
    /// What waits to be handed over.
    static READY: Cell<Option<*const (Made<'static>, Job)>> = const { Cell::new(None) };
    static WRONG: RefCell<Option<Failed>> = const { RefCell::new(None) };
    /// Whether its copy of the land belongs to the section that is built.
    static FILLED: Cell<bool> = const { Cell::new(false) };
}

/// It copies the land before it builds. The engine reads it by itself.
unsafe extern "system" fn fill(env: *mut JNIEnv, this: jobject, land: jobject) {
    if READY.get().is_none() {
        let now = Now::new(Env(env));
        if let Err(why) = now.run(this, FILL, args![land]) {
            super::once(&why.0);
        }
    }
}

const FILL: &str = sodium!("render/chunk/compile/pipeline/BlockRenderCache.axial$init");

/// It has gone over all blocks, and sorts next what shines through.
unsafe extern "system" fn release(env: *mut JNIEnv, this: jobject) {
    let now = Now::new(Env(env));
    if let Some(ready) = READY.get() {
        // SAFETY: it lies in the frame of `give` while that waits for this thread.
        let (made, job) = unsafe { &*ready };
        let poured = now.env.within(64, || pour(now, this, made, job));
        WRONG.replace(poured.err());
    }
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.axial$release");
    if let Err(why) = now.run(this, name, &[]) {
        super::once(&why.0);
    }
}

fn job(now: Now, this: jobject, context: jobject, token: jobject) -> Done<Option<Job>> {
    FILLED.set(false);
    let buffers = now.get(
        context,
        sodium!("render/chunk/compile/ChunkBuildContext.buffers"),
    )?;
    let corner = now.get(
        buffers,
        sodium!("render/chunk/compile/ChunkBuildBuffers.vertexType"),
    )?;
    let usual = now.class(sodium!(
        "render/chunk/vertex/format/impl/CompactChunkVertex"
    ))?;
    if !now.env.is(corner, usual) {
        return failed("corners are kept in another way");
    }
    let land = now.get(
        this,
        sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask.renderContext"),
    )?;
    let more = now.object(
        land,
        sodium!("world/cloned/ChunkRenderContext.getRenderers"),
        &[],
    )?;
    if now.int(more, "java/util/Collection.size", &[])? > 0 {
        return Ok(None);
    }
    let place = now.object(
        land,
        sodium!("world/cloned/ChunkRenderContext.getOrigin"),
        &[],
    )?;
    let at = |name| now.int(place, name, &[]).map(|block| block >> 4);
    let cache = now.get(
        context,
        sodium!("render/chunk/compile/ChunkBuildContext.cache"),
    )?;
    let section = now
        .get(
            this,
            sodium!("render/chunk/compile/tasks/ChunkBuilderTask.render"),
        )
        .or_else(|_| {
            let name = sodium!("render/chunk/compile/tasks/ChunkBuilderTask.section");
            now.get(this, name)
        })?;
    let name = sodium!("render/chunk/RenderSection.getSectionIndex");
    let slice = sodium!("render/chunk/compile/pipeline/BlockRenderCache.getWorldSlice");
    Ok(Some(Job {
        this,
        region: now.object(cache, slice, &[])?,
        at: [
            at("SectionPos.minBlockX")?,
            at("SectionPos.minBlockY")?,
            at("SectionPos.minBlockZ")?,
        ],
        sorting: NONE,
        eye: [0.0; 3],
        result: NONE,
        pack: NONE,
        sodium: Some(Asked {
            context,
            token,
            land,
            cache,
            named: now.int(section, name, &[])? as u8,
        }),
    }))
}

/// What Sodium said when it asked for a section.
#[derive(Clone, Copy)]
pub struct Asked {
    context: jobject,
    token: jobject,
    land: jobject,
    pub cache: jobject,
    /// The number that every corner keeps.
    pub named: u8,
}

impl Asked {
    /// Makes sure that its copy of the land can be asked.
    pub fn fill(&self, now: Now) -> Done {
        if !FILLED.replace(true) {
            now.run(self.cache, FILL, args![self.land])?;
        }
        Ok(())
    }

    fn sections(&self, now: Now) -> Done<jobject> {
        now.object(
            self.land,
            sodium!("world/cloned/ChunkRenderContext.getSections"),
            &[],
        )
    }

    /// The block entity at a place of the section.
    pub fn entity(&self, now: Now, [x, y, z]: [i32; 3]) -> Done<jobject> {
        let section = now.env.item(self.sections(now)?, 13)?;
        let name = sodium!("world/cloned/ClonedChunkSection.getBlockEntityMap");
        let all = now.object(section, name, &[])?;
        if all.is_null() {
            return Ok(NONE);
        }
        let at = (y & 15) << 8 | (z & 15) << 4 | x & 15;
        let name = "it/unimi/dsi/fastutil/ints/Int2ReferenceMap.get";
        now.object(all, name, args![at])
    }

    /// Reads blocks and light out of its copies of the sections around.
    pub fn read(
        &self,
        now: Now,
        copy: &mut Copy,
        number: &mut dyn FnMut(jobject) -> Done<u16>,
    ) -> Done {
        let env = now.env;
        let air = number(now.object(NONE, "Block.stateById", args![0])?)?;
        let kinds = ["LightLayer.SKY", "LightLayer.BLOCK"];
        let [sky, block] = kinds.map(|kind| now.get(NONE, kind));
        let (sky, block) = (sky?, block?);
        let sections = self.sections(now)?;
        for i in 0..27 {
            let section = env.item(sections, i)?;
            let name = sodium!("world/cloned/ClonedChunkSection.getBlockData");
            let blocks = now.object(section, name, &[])?;
            copy.section(now, blocks, air, [i % 3, i / 9, i / 3 % 3], number)?;
            env.drop(blocks);
            let name = sodium!("world/cloned/ClonedChunkSection.getLightArray");
            let light = |kind| lamp(now, now.object(section, name, args![kind])?);
            copy.lamps.sky[i] = light(sky)?.unwrap_or(Lamp::Even(0));
            copy.lamps.block[i] = light(block)?.unwrap_or(Lamp::Even(0));
            env.drop(section);
        }
        copy.spread();
        Ok(())
    }

    /// Reads the biomes of the same sections, if all of them have some.
    pub fn read_biomes(
        &self,
        now: Now,
        boxes: &mut Values,
        biomes: &mut Biomes,
        number: &mut dyn FnMut(jobject) -> Done<u16>,
    ) -> Done<bool> {
        let sections = self.sections(now)?;
        // The newest game keeps a biome for every block.
        let exact = now.takes("LevelChunkSection.getBiome", 3);
        for i in 0..27 {
            let section = now.env.item(sections, i)?;
            let name = sodium!("world/cloned/ClonedChunkSection.getBiomeData");
            let all = now.object(section, name, &[])?;
            if all.is_null() {
                return Ok(false);
            }
            let size = if exact { 4096 } else { 64 };
            boxes.read(now, all, size, &mut |holder| biome_of(now, holder, number))?;
            let [x, y, z] = [i % 3, i / 9, i / 3 % 3];
            if exact {
                put_blocks(biomes, [x, y, z], |row| row, &boxes.values);
            } else {
                for row in 0..4 {
                    put(biomes, [x, y * 4 + row, z], &boxes.values[row * 16..][..16]);
                }
            }
            now.env.drop(all);
            now.env.drop(section);
        }
        if exact {
            biomes.settle_blocks();
        } else {
            biomes.settle();
        }
        Ok(true)
    }
}

/// Lets its builder do everything but the blocks, and hands it those of the engine in between.
pub fn give(now: Now, made: Made<'_>, job: &Job, asked: &Asked) -> Done<jobject> {
    let wide = |sight: u64| {
        (0..6).fold(0, |all, from| {
            all | ((sight >> (from * 6) & 63) << (from * 8)) as i64
        })
    };
    let sight = wide(made.mesh.sight);
    let ways: Vec<i64> = made.mesh.ways.iter().map(|&way| wide(way)).collect();
    WRONG.take();
    let ready = (made, *job);
    // The one who reads it does so on this thread, before the call below comes back.
    READY.set(Some((&raw const ready).cast()));
    let name = sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask.axial$rest");
    debug_assert!(name.ends_with(REST));
    let output = now.object(job.this, name, args![asked.context, asked.token]);
    READY.set(None);
    let output = output?;
    if output.is_null() {
        return Ok(NONE);
    }
    if let Some(why) = WRONG.take() {
        throw_away(now, output)?;
        return Err(why);
    }
    let info = now.get(
        output,
        sodium!("render/chunk/compile/ChunkBuildOutput.info"),
    )?;
    let name = sodium!("render/chunk/data/BuiltSectionInfo.visibilityData");
    if ways.is_empty() {
        now.env.set_long(info, now.field(name)?, sight)?;
    } else {
        now.env
            .set(info, now.field(name)?, now.env.new_longs(&ways)?)?;
    }
    Ok(output)
}

/// Gives the memory of a finished section back.
pub fn throw_away(now: Now, output: jobject) -> Done {
    let name = sodium!("render/chunk/compile/ChunkBuildOutput.destroy");
    now.run(output, name, &[])
}

/// Lays the finished corners where its own builder would have laid them.
fn pour(now: Now, renderer: jobject, made: &Made<'_>, job: &Job) -> Done {
    let env = now.env;
    let (mesh, known) = (made.mesh, made.known);
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.buffers");
    let buffers = now.get(renderer, name)?;
    let passes = now.get(
        NONE,
        sodium!("render/chunk/terrain/DefaultTerrainRenderPasses.ALL"),
    )?;
    let facings = now.get(
        NONE,
        sodium!("model/quad/properties/ModelQuadFacing.VALUES"),
    )?;
    let facings = now.items(facings)?;
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.collector");
    let collector = now.get(renderer, name)?;
    let named = job.sodium.map_or(0, |asked| asked.named);
    let through = sort(now, made, collector, &facings, named)?;
    for pass in 0..PASSES {
        let name = sodium!("render/chunk/compile/ChunkBuildBuffers.get(TerrainRenderPass)");
        let model = now.object(buffers, name, args![env.item(passes, pass)?])?;
        for facing in 0..FACINGS {
            let list = pass * FACINGS + facing;
            let words = match &mesh.layers[list] {
                none if none.is_empty() && pass == PASSES - 1 => &through[facing],
                words => words,
            };
            if !words.is_empty() {
                let newest = known.sodium == Some(Sodium::Nine);
                lay(now, model, facings[facing], words, newest)?;
            }
        }
        if pass == 0 {
            for number in mesh.moving() {
                let sprite = known.moving[number as usize].0;
                let name = sodium!("render/chunk/compile/buffers/BakedChunkModelBuilder.addSprite");
                now.run(model, name, args![sprite])?;
            }
            for &entity in made.entities {
                show(now, model, entity, job)?;
            }
        }
    }
    Ok(())
}

/// Shows the faces that shine through to the one who sorts them, and packs those that it takes.
fn sort(
    now: Now,
    made: &Made<'_>,
    collector: jobject,
    facings: &[jobject],
    named: u8,
) -> Done<[Vec<u32>; FACINGS]> {
    let mut lists: [Vec<u32>; FACINGS] = Default::default();
    if made.mesh.loose.is_empty() {
        return Ok(lists);
    }
    let name = sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.uninitializedQuad");
    let quad = now.object(NONE, name, &[])?;
    let corners = now.items(quad)?;
    let name = sodium!("render/chunk/translucent_sorting/TranslucentGeometryCollector.appendQuad");
    let append = now.method(name, 3)?;
    let later = made.known.sodium == Some(Sodium::Nine);
    for loose in &made.mesh.loose {
        let facing = facings[loose.facing as usize];
        if !collector.is_null() {
            write(now, &corners, loose)?;
            let normal = loose.normal as i32;
            if append.gives == b'V' {
                now.env
                    .run(collector, append, args![normal, quad, facing])?;
            } else if now
                .env
                .flag(collector, append, args![quad, facing, normal])?
            {
                // It has no size.
                continue;
            }
        }
        lists[loose.facing as usize].extend_from_slice(&loose.pack(named, later));
    }
    Ok(lists)
}

fn write(now: Now, corners: &[jobject], loose: &Loose) -> Done {
    for (i, &corner) in corners.iter().enumerate() {
        let [x, y, z] = loose.place[i];
        let [u, v] = loose.picture[i];
        for (name, to) in [
            (
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.x"),
                x,
            ),
            (
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.y"),
                y,
            ),
            (
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.z"),
                z,
            ),
            (
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.u"),
                u,
            ),
            (
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.v"),
                v,
            ),
            (
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.ao"),
                loose.shade[i],
            ),
        ] {
            now.set_float(corner, name, to)?;
        }
        let color = sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.color");
        now.set_int(corner, color, loose.color[i] as i32)?;
        let light = sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.light");
        now.set_int(corner, light, loose.light[i] as i32)?;
    }
    Ok(())
}

/// Adds finished corners to one of its lists.
fn lay(now: Now, model: jobject, facing: jobject, words: &[u32], newest: bool) -> Done {
    const COUNT: &str = sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.vertexCount");
    const ROOM: &str = sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.vertexCapacity");
    let name = sodium!("render/chunk/compile/buffers/BakedChunkModelBuilder.getVertexBuffer");
    let list = now.object(model, name, args![facing])?;
    let count = now.get_int(list, COUNT)?;
    let after = count + (words.len() / FACE * 4) as i32;
    let room = now.get_int(list, ROOM)?;
    if after >= room {
        let name = sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.reallocate");
        now.run(list, name, args![(room * 2).max(after + 4)])?;
    }
    let name = sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.buffer");
    let buffer = now.get(list, name)?;
    let (memory, size) = if newest {
        let at = now.long(buffer, "java/lang/foreign/MemorySegment.address", &[])?;
        let size = now.long(buffer, "java/lang/foreign/MemorySegment.byteSize", &[])?;
        (at as *mut u8, size as usize)
    } else {
        now.env.memory(buffer)?
    };
    let (from, length) = (count as usize * 20, size_of_val(words));
    if from + length > size {
        return failed("no room for a list");
    }
    // SAFETY: that much room was just seen to be there.
    unsafe {
        std::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), memory.add(from), length);
    }
    now.set_int(list, COUNT, after)?;
    now.env.drop(list);
    Ok(())
}

/// Has a block entity drawn, if anything draws it and no mod is against it.
fn show(now: Now, model: jobject, entity: jobject, job: &Job) -> Done {
    let kind = now.object(entity, "BlockEntity.getType", &[])?;
    let name = sodium!("render/chunk/ExtendedBlockEntityType.sodium$getRenderPredicates");
    let against = now.object(kind, name, &[])?;
    if now.env.length(against)? > 0 {
        let place = now.object(entity, "BlockEntity.getBlockPos", &[])?;
        let name = sodium!("render/chunk/ExtendedBlockEntityType.shouldRender");
        let about = args![kind, job.land(now)?, place, entity];
        if !now.flag(NONE, name, about)? {
            return Ok(());
        }
    }
    let game = now.get(NONE, "Minecraft.instance")?;
    let all = now.object(game, "Minecraft.getBlockEntityRenderDispatcher", &[])?;
    let about = args![entity];
    let renderer = now.object(all, "BlockEntityRenderDispatcher.getRenderer", about)?;
    if renderer.is_null() {
        return Ok(());
    }
    let name = "BlockEntityRenderer.shouldRenderOffScreen";
    let about = &about[..if now.takes(name, 0) { 0 } else { 1 }];
    let far = now.flag(renderer, name, about)?;
    let name = sodium!("render/chunk/compile/buffers/BakedChunkModelBuilder.renderData");
    let data = now.get(model, name)?;
    let name = sodium!("render/chunk/data/BuiltSectionInfo$Builder.addBlockEntity");
    now.run(data, name, args![entity, !far])
}

/// Where it draws a layer of the game.
pub fn pass(now: Now, layer: jobject) -> Done<Pass> {
    let name = if now.has("ChunkSectionLayer") {
        sodium!("render/chunk/terrain/material/DefaultMaterials.forChunkLayer")
    } else {
        sodium!("render/chunk/terrain/material/DefaultMaterials.forRenderLayer")
    };
    let of = |material| {
        now.get(
            material,
            sodium!("render/chunk/terrain/material/Material.pass"),
        )
    };
    let mut material = now.object(NONE, name, args![layer])?;
    let through = now.get(
        NONE,
        sodium!("render/chunk/terrain/material/DefaultMaterials.TRANSLUCENT"),
    )?;
    let pass = of(material)?;
    let clear = now.env.same(pass, of(through)?);
    if clear {
        // It knows only one kind of block that shines through.
        material = through;
    }
    let all = now.items(now.get(
        NONE,
        sodium!("render/chunk/terrain/DefaultTerrainRenderPasses.ALL"),
    )?)?;
    let number = all.iter().position(|&other| now.env.same(other, pass));
    let number = number.ok_or_else(|| Failed("a layer that Sodium doesn't have".into()))?;
    let name = sodium!("render/chunk/terrain/material/Material.bits");
    let bits = now.int(material, name, &[])? as u8;
    // The newest version draws every face where its layer goes.
    let cut = if clear && !now.has("ChunkSectionLayer") {
        let least = now.get(
            NONE,
            sodium!("render/chunk/terrain/material/parameters/AlphaCutoffParameter.ONE_TENTH"),
        )?;
        let mipped = now.get_flag(
            material,
            sodium!("render/chunk/terrain/material/Material.mipped"),
        )?;
        let name = sodium!("render/chunk/terrain/material/parameters/MaterialParameters.pack");
        now.int(NONE, name, args![least, mipped])? as u8
    } else {
        bits
    };
    Ok(Pass {
        pass: number as u8,
        bits,
        cut,
    })
}

/// Where a face may do with less than its layer: nothing in its picture shines through, and nothing
/// in it is missing.
pub fn falls(now: Now, sprite: jobject) -> Done<u8> {
    let depth = now.get(
        NONE,
        sodium!(
            "compatibility/workarounds/Workarounds$Reference.INTEL_DEPTH_BUFFER_COMPARISON_UNRELIABLE"
        ),
    )?;
    let name = sodium!("compatibility/workarounds/Workarounds.isWorkaroundEnabled");
    if now.flag(NONE, name, args![depth])? {
        return Ok(0);
    }
    let all = now.items(now.get(
        NONE,
        sodium!("render/chunk/terrain/DefaultTerrainRenderPasses.ALL"),
    )?)?;
    let falls = |from: usize| {
        let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.getDowngradedPass");
        let to = now.object(NONE, name, args![sprite, all[from]])?;
        Ok(u8::from(!now.env.same(to, all[from])))
    };
    Ok(falls(2)? | falls(1)? << 1)
}

/// How its settings want the land at the edge of a fluid.
pub fn shore(now: Now) -> Done<Shore> {
    let all = now.object(NONE, sodium!("SodiumClientMod.options"), &[])?;
    let all = now.get(all, sodium!("gui/SodiumOptions.quality"))?;
    let hides = sodium!("gui/SodiumOptions$QualitySettings.hiddenFluidCulling");
    let shaped = sodium!("gui/SodiumOptions$QualitySettings.improvedFluidShaping");
    Ok(Shore {
        hides: now.get_flag(all, hides)?,
        shaped: now.get_flag(all, shaped)?,
    })
}

/// Whether a mod draws this fluid in its own way.
pub fn draws_fluid(now: Now, fluid: jobject) -> Done<bool> {
    if now.has("Forge") {
        return Ok(false);
    }
    let kind = now.object(fluid, "FluidState.getType", &[])?;
    let name = "net/fabricmc/fabric/api/client/render/fluid/v1/FluidRenderingRegistry.getOverride";
    Ok(!now.object(NONE, name, args![kind])?.is_null())
}

pub fn moves(now: Now, sprite: jobject) -> Done<bool> {
    let name = sodium!("render/texture/SpriteUtil.hasAnimation");
    now.flag(NONE, name, args![sprite])
}

/// What its lists of colours say about a block or, without a number, about a fluid. Nothing means
/// that the game itself is asked.
pub fn tint(known: &mut Known, now: Now, state: jobject, index: Option<u32>) -> Done<Option<Tint>> {
    let (list, of) = if index.is_some() {
        (
            sodium!("model/color/ColorProviderRegistry.blocks"),
            now.object(state, "BlockBehaviour$BlockStateBase.getBlock", &[])?,
        )
    } else if now.has("Forge") {
        let fluid = now.object(state, "BlockBehaviour$BlockStateBase.getFluidState", &[])?;
        (
            sodium!("model/color/ColorProviderRegistry.fluids"),
            now.object(fluid, "FluidState.getType", &[])?,
        )
    } else {
        // Fabric asks whoever draws the fluid.
        return Ok(None);
    };
    let list = now.get(known.colors.0, list)?;
    let from = now.object(list, "java/util/Map.get", args![of])?;
    if from.is_null() {
        return Ok(index.map(|_| Tint::Fixed(u32::MAX)));
    }
    let blended = now.class(sodium!("model/quad/blender/BlendedColorProvider"))?;
    if !now.env.is(from, blended) {
        return Ok(None);
    }
    let class = now.env.name(now.env.class_of(from))?;
    let kind = if class.ends_with("$GrassColorProvider") {
        "BiomeColors.GRASS_COLOR_RESOLVER"
    } else if class.ends_with("$FoliageColorProvider") {
        "BiomeColors.FOLIAGE_COLOR_RESOLVER"
    } else if class.contains("FluidRendererImpl$") {
        "BiomeColors.WATER_COLOR_RESOLVER"
    } else {
        return failed(format!("its colours come from {class}"));
    };
    let kind = now.get(NONE, kind)?;
    let resolver = known.resolver(now, kind)?;
    let flows =
        known.sodium == Some(Sodium::Six) || known.blend.is_some_and(|blend| blend.radius > 0);
    Ok(Some(Tint::Blend {
        resolver,
        by: [0; 3],
        alone: false,
        flows,
    }))
}
