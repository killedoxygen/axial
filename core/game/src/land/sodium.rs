//! Sodium builds sections too, in its own way. Its builder stays around the engine: it says what is
//! to be built, sorts what shines through and hands everything to the graphics card, while the
//! engine finds, lights and packs the faces.

use super::Changed;
use super::give::{Job, Made};
use super::know::{Known, Tint};
use super::read::{Copy, Lamp, Values, lamp};
use super::tint::{biome_of, put, put_blocks};
use crate::class::{Change, REST};
use crate::jvm::{Done, Env, Failed, Field, failed};
use crate::names::Names;
use crate::parts::{NONE, Now};
use crate::{Native, args, game};
use axial_land::{Biomes, FACE, FACINGS, Loose, PASSES, Packing, Pass, Shore};
use jni_sys::{JNIEnv, jobject};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;

/// Where its classes are, and where they were before its version 0.6. Embeddium has them there too.
const HOME: &str = "net/caffeinemc/mods/sodium/client/";
pub const EARLIER: &str = "me/jellysquid/mods/sodium/client/";
pub const HOMES: [&str; 2] = [HOME, EARLIER];

/// The places that count for this game.
pub fn homes(names: &Names) -> &'static [&'static str] {
    if names.has("SectionCompiler") {
        &HOMES
    } else if names.has("RenderRegionCache") {
        &HOMES[1..]
    } else {
        &[]
    }
}

/// What a class is called in the other place.
pub fn at(home: &str, class: &str) -> String {
    let part = class.strip_prefix(HOME).unwrap_or(class);
    let part = match part {
        "world/LevelSlice" if home == EARLIER => "world/WorldSlice",
        part => part,
    };
    format!("{home}{part}")
}

/// The name that a class of a mod has in this game.
pub fn called(class: &'static str) -> Cow<'static, str> {
    match game().sodium.get() {
        Some(&EARLIER) if class.starts_with(HOME) => at(EARLIER, class).into(),
        _ => class.into(),
    }
}

macro_rules! sodium {
    ($part:literal) => {
        concat!("net/caffeinemc/mods/sodium/client/", $part)
    };
}
pub(crate) use sodium;

macro_rules! embeddium {
    ($part:literal) => {
        concat!("org/embeddedt/embeddium/", $part)
    };
}

/// The versions that differ for the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sodium {
    /// The last one in the earlier place.
    Five,
    /// What Forge has of it.
    Embeddium,
    Six,
    Eight,
    Nine,
}

impl Sodium {
    /// Whether it is one of those in the earlier place.
    pub fn early(self) -> bool {
        matches!(self, Self::Five | Self::Embeddium)
    }
}

/// The version that draws the land, if any does.
pub fn version(now: Now) -> Option<Sodium> {
    if *game().sodium.get()? == EARLIER {
        return Some(if now.has("Forge") {
            Sodium::Embeddium
        } else {
            Sodium::Five
        });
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

const TASK: &str = "render/chunk/compile/tasks/ChunkBuilderMeshingTask";
const CACHE: &str = "render/chunk/compile/pipeline/BlockRenderCache";
const RENDERER: &str = "render/chunk/compile/pipeline/BlockRenderer";
const BUFFERS: &str = "render/chunk/compile/ChunkBuildBuffers";

/// What has to change in its classes.
pub fn changes(names: &Names) -> Vec<Changed> {
    let homes = homes(names).iter();
    homes.flat_map(|home| changes_at(home)).collect()
}

fn changes_at(home: &str) -> Vec<Changed> {
    let form = |takes: &str, gives: &str| {
        let takes = takes.split(' ').filter(|t| !t.is_empty());
        let takes: String = takes.map(|part| format!("L{home}{part};")).collect();
        format!("({takes}){gives}")
    };
    let execute = form(
        "render/chunk/compile/ChunkBuildContext util/task/CancellationToken",
        &format!("L{home}render/chunk/compile/ChunkBuildOutput;"),
    );
    let take = |class: &str, name: &str, kind: String, code| -> Changed {
        let change = Change::Take {
            name: name.into(),
            kind: kind.clone(),
        };
        let name = name.into();
        let native = Native { name, kind, code };
        (at(home, class).into(), change, Some(native))
    };
    let rest = Change::Rest {
        name: "execute".into(),
        kind: execute.clone(),
    };
    vec![
        (at(home, TASK).into(), rest, None),
        take(TASK, "execute", execute, self::execute as *mut c_void),
        take(
            CACHE,
            "init",
            form("world/cloned/ChunkRenderContext", "V"),
            fill as *mut c_void,
        ),
        // After the last block.
        if home == EARLIER {
            let mesh = format!("L{home}render/chunk/data/BuiltSectionMeshParts;");
            let takes = "render/chunk/terrain/TerrainRenderPass";
            take(
                BUFFERS,
                "createMesh",
                form(takes, &mesh),
                finish as *mut c_void,
            )
        } else {
            take(RENDERER, "release", "()V".into(), release as *mut c_void)
        },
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
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.buffers");
    poured(now, this, || now.get(this, name));
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.axial$release");
    if let Err(why) = now.run(this, name, &[]) {
        super::once(&why.0);
    }
}

/// The earlier one asks for the finished lists of one pass after the other.
unsafe extern "system" fn finish(env: *mut JNIEnv, this: jobject, pass: jobject) -> jobject {
    let now = Now::new(Env(env));
    poured(now, NONE, || Ok(this));
    let name = sodium!("render/chunk/compile/ChunkBuildBuffers.axial$createMesh");
    match now.method(name, 1) {
        Ok(method) => now.env.pass(this, method, args![pass]),
        Err(why) => {
            super::once(&why.0);
            NONE
        }
    }
}

/// Hands over what is ready, once.
fn poured(now: Now, renderer: jobject, buffers: impl FnOnce() -> Done<jobject>) {
    if let Some(ready) = READY.get() {
        // SAFETY: it lies in the frame of `give` while that waits for this thread.
        let (made, job) = unsafe { &*ready };
        let poured = now
            .env
            .within(64, || pour(now, renderer, buffers()?, made, job));
        WRONG.replace(poured.err());
        READY.set(None);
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
    let version = version(now).ok_or_else(|| Failed("no Sodium".into()))?;
    let more = match version {
        Sodium::Five => None,
        Sodium::Embeddium => Some(sodium!("world/cloned/ChunkRenderContext.getMeshAppenders")),
        _ => Some(sodium!("world/cloned/ChunkRenderContext.getRenderers")),
    };
    if let Some(more) = more {
        let more = now.object(land, more, &[])?;
        if now.int(more, "java/util/Collection.size", &[])? > 0 {
            return Ok(None);
        }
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
    if version == Sodium::Embeddium {
        as_known(now, cache)?;
    }
    let section = now
        .get(
            this,
            if version.early() {
                sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask.render")
            } else {
                sodium!("render/chunk/compile/tasks/ChunkBuilderTask.render")
            },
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

/// Makes sure that Embeddium draws in its usual way.
fn as_known(now: Now, cache: jobject) -> Done {
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderCache.getBlockRenderer");
    let renderer = now.object(cache, name, &[])?;
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.colorEncoder");
    let usual = now.get(NONE, embeddium!("render/chunk/ChunkColorWriter.EMBEDDIUM"))?;
    if !now.env.same(now.get(renderer, name)?, usual) {
        return failed("a shader wants its colours in another way");
    }
    let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.lighters");
    let lighters = now.get(renderer, name)?;
    let smooth = now.get(NONE, sodium!("model/light/LightMode.SMOOTH"))?;
    let name = sodium!("model/light/LightPipelineProvider.getLighter");
    let lighter = now.object(lighters, name, args![smooth])?;
    let usual = now.class(sodium!("model/light/smooth/SmoothLightPipeline"))?;
    let name = sodium!("model/light/smooth/SmoothLightPipeline.useQuadNormalsForShading");
    if !now.env.is(lighter, usual) || now.get_flag(lighter, name)? {
        return failed("its settings want another light");
    }
    let all = now.object(NONE, embeddium!("api/BlockRendererRegistry.instance"), &[])?;
    let all = now.get(
        all,
        embeddium!("api/BlockRendererRegistry.renderPopulators"),
    )?;
    if now.int(all, "java/util/Collection.size", &[])? > 0 {
        return failed("a mod draws blocks in its own way");
    }
    Ok(())
}

/// Where its copy of the land keeps the level.
pub fn level(version: Sodium) -> &'static str {
    match version {
        Sodium::Five | Sodium::Embeddium => sodium!("world/LevelSlice.world"),
        _ => sodium!("world/LevelSlice.level"),
    }
}

/// The model that stands in another one, which Embeddium looks for first.
pub fn inner(now: Now, model: jobject, random: jobject) -> Done<jobject> {
    if version(now) != Some(Sodium::Embeddium) {
        return Ok(model);
    }
    if now.get_flag(
        NONE,
        embeddium!("render/frapi/FRAPIRenderHandler.INDIGO_PRESENT"),
    )? && now.flag(
        NONE,
        embeddium!("render/frapi/FRAPIModelUtils.isFRAPIModel"),
        args![model],
    )? {
        return failed("a model that draws itself");
    }
    let name = embeddium!("model/UnwrappableBakedModel.unwrapIfPossible");
    now.object(NONE, name, args![model, random])
}

/// Whether a model wants soft light although its block shines.
pub fn shines_softly(now: Now, model: jobject, [state, layer]: [jobject; 2]) -> Done<bool> {
    if version(now) != Some(Sodium::Embeddium) {
        return Ok(false);
    }
    let name =
        embeddium!("api/model/EmbeddiumBakedModelExtension.useAmbientOcclusionWithLightEmission");
    let light = "BlockBehaviour$BlockStateBase.getLightEmission";
    Ok(now.flag(model, name, args![state, layer])? && now.int(state, light, &[])? > 0)
}

/// Whether Embeddium leaves this fluid to the game.
pub fn draws_as_game(now: Now, fluid: jobject) -> Done<bool> {
    let tag = now.get(NONE, embeddium!("tags/EmbeddiumTags.RENDERS_WITH_VANILLA"))?;
    now.flag(fluid, "FluidState.is(TagKey)", args![tag])
}

/// How much a fluid shines by its kind, by which Embeddium chooses its light.
pub fn glow(now: Now, fluid: jobject, land: jobject, place: jobject) -> Done<i32> {
    let kind = now.object(fluid, "FluidState.getType", &[])?;
    let name = "net/minecraftforge/common/extensions/IForgeFluid.getFluidType";
    let kind = now.object(kind, name, &[])?;
    let name = "net/minecraftforge/fluids/FluidType.getLightLevel";
    now.int(kind, name, args![fluid, land, place])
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

    /// What mods say about the model at a place.
    pub fn model_data(
        &self,
        now: Now,
        task: jobject,
        land: jobject,
        place: jobject,
    ) -> Done<jobject> {
        if version(now) != Some(Sodium::Embeddium) {
            let name = sodium!("world/LevelSlice.getPlatformModelData");
            return now.object(land, name, args![place]);
        }
        let name = sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask.modelDataMap");
        let data = now.object(now.get(task, name)?, "java/util/Map.get", args![place])?;
        if data.is_null() {
            now.get(NONE, "ModelData.EMPTY")
        } else {
            Ok(data)
        }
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
    let name = if version(now).is_some_and(Sodium::early) {
        sodium!("render/chunk/compile/ChunkBuildOutput.delete")
    } else {
        sodium!("render/chunk/compile/ChunkBuildOutput.destroy")
    };
    now.run(output, name, &[])
}

/// Lays the finished corners where its own builder would have laid them.
fn pour(now: Now, renderer: jobject, buffers: jobject, made: &Made<'_>, job: &Job) -> Done {
    let env = now.env;
    let (mesh, known) = (made.mesh, made.known);
    let version = known.sodium.unwrap_or(Sodium::Six);
    let passes = now.get(
        NONE,
        sodium!("render/chunk/terrain/DefaultTerrainRenderPasses.ALL"),
    )?;
    let facings = now.get(
        NONE,
        sodium!("model/quad/properties/ModelQuadFacing.VALUES"),
    )?;
    let facings = now.items(facings)?;
    let of = |pass| {
        let pass = args![env.item(passes, pass)?];
        if version == Sodium::Five {
            let name = sodium!("render/chunk/compile/ChunkBuildBuffers.builders");
            return now.object(now.get(buffers, name)?, "java/util/Map.get", pass);
        }
        let name = sodium!("render/chunk/compile/ChunkBuildBuffers.get(TerrainRenderPass)");
        now.object(buffers, name, pass)
    };
    let mut moves: Vec<u32> = mesh.moving().collect();
    let through = if version == Sodium::Embeddium {
        push(now, &mesh.loose, of(PASSES - 1)?, facings[FACINGS - 1])?;
        let all = mesh.loose.iter().map(|loose| loose.moves);
        moves.extend(all.filter_map(|moves| moves.checked_sub(1)));
        Default::default()
    } else {
        // The earlier one doesn't sort what shines through.
        let collector = if version == Sodium::Five {
            None
        } else {
            let name = sodium!("render/chunk/compile/pipeline/BlockRenderer.collector");
            Some(now.get(renderer, name)?).filter(|collector| !collector.is_null())
        };
        let named = job.sodium.map_or(0, |asked| asked.named);
        sort(now, made, collector, &facings, named, &mut moves)?
    };
    moves.sort_unstable();
    moves.dedup();
    for pass in 0..PASSES {
        let model = of(pass)?;
        for facing in 0..FACINGS {
            let list = pass * FACINGS + facing;
            let words = match &mesh.layers[list] {
                none if none.is_empty() && pass == PASSES - 1 => &through[facing],
                words => words,
            };
            if !words.is_empty() {
                lay(now, model, facings[facing], words, version)?;
            }
        }
        if pass == 0 {
            for &number in &moves {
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
    collector: Option<jobject>,
    facings: &[jobject],
    named: u8,
    moves: &mut Vec<u32>,
) -> Done<[Vec<u32>; FACINGS]> {
    let mut lists: [Vec<u32>; FACINGS] = Default::default();
    if made.mesh.loose.is_empty() {
        return Ok(lists);
    }
    let sorter = match collector {
        Some(collector) => {
            let name =
                sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.uninitializedQuad");
            let quad = now.object(NONE, name, &[])?;
            let name =
                sodium!("render/chunk/translucent_sorting/TranslucentGeometryCollector.appendQuad");
            let append = now.method(name, 3)?;
            let corners = now.items(quad)?;
            Some((collector, quad, corners, Spots::new(now, true)?, append))
        }
        None => None,
    };
    let packing = match made.known.sodium {
        Some(Sodium::Nine) => Packing::Middle,
        Some(Sodium::Five) => Packing::Apart,
        _ => Packing::Long,
    };
    for loose in &made.mesh.loose {
        let facing = facings[loose.facing as usize];
        if let Some((collector, quad, corners, spots, append)) = &sorter {
            let (collector, quad, append) = (*collector, *quad, *append);
            spots.fill(now, corners, loose)?;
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
        lists[loose.facing as usize].extend_from_slice(&loose.pack(named, packing));
        moves.extend(loose.moves.checked_sub(1));
    }
    Ok(lists)
}

/// Hands the faces that shine through to the one who packs and sorts them.
fn push(now: Now, all: &[Loose], model: jobject, facing: jobject) -> Done {
    if all.is_empty() {
        return Ok(());
    }
    let name = sodium!("render/chunk/vertex/format/ChunkVertexEncoder$Vertex.uninitializedQuad");
    let quad = now.object(NONE, name, &[])?;
    let corners = now.items(quad)?;
    let spots = Spots::new(now, false)?;
    let material = now.get(
        NONE,
        sodium!("render/chunk/terrain/material/DefaultMaterials.TRANSLUCENT"),
    )?;
    let name = sodium!("render/chunk/compile/buffers/BakedChunkModelBuilder.getVertexBuffer");
    let list = now.object(model, name, args![facing])?;
    let name = sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.push");
    let push = now.method(name, 2)?;
    for loose in all {
        spots.fill(now, &corners, loose)?;
        now.env.run(list, push, args![quad, material])?;
    }
    Ok(())
}

/// Where a corner keeps its numbers.
struct Spots {
    floats: [Field; 5],
    /// Without it the shade is part of the colour.
    shade: Option<Field>,
    color: Field,
    light: Field,
}

impl Spots {
    fn new(now: Now, shade: bool) -> Done<Self> {
        macro_rules! at {
            ($name:literal) => {
                now.field(concat!(
                    "net/caffeinemc/mods/sodium/client/",
                    "render/chunk/vertex/format/ChunkVertexEncoder$Vertex.",
                    $name
                ))?
            };
        }
        Ok(Self {
            floats: [at!("x"), at!("y"), at!("z"), at!("u"), at!("v")],
            shade: if shade { Some(at!("ao")) } else { None },
            color: at!("color"),
            light: at!("light"),
        })
    }

    fn fill(&self, now: Now, corners: &[jobject], loose: &Loose) -> Done {
        for (i, &corner) in corners.iter().enumerate() {
            let [x, y, z] = loose.place[i];
            let [u, v] = loose.picture[i];
            for (&spot, to) in self.floats.iter().zip([x, y, z, u, v]) {
                now.env.set_float(corner, spot, to)?;
            }
            let color = match self.shade {
                Some(shade) => {
                    now.env.set_float(corner, shade, loose.shade[i])?;
                    loose.color[i]
                }
                None => loose.shaded(i),
            };
            now.env.set_int(corner, self.color, color as i32)?;
            now.env.set_int(corner, self.light, loose.light[i] as i32)?;
        }
        Ok(())
    }
}

/// Adds finished corners to one of its lists.
fn lay(now: Now, model: jobject, facing: jobject, words: &[u32], version: Sodium) -> Done {
    let [number, room, more] = if version == Sodium::Embeddium {
        [
            sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.count"),
            sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.capacity"),
            sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.setBufferSize"),
        ]
    } else {
        [
            sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.vertexCount"),
            sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.vertexCapacity"),
            sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.reallocate"),
        ]
    };
    let name = sodium!("render/chunk/compile/buffers/BakedChunkModelBuilder.getVertexBuffer");
    let list = now.object(model, name, args![facing])?;
    let count = now.get_int(list, number)?;
    let after = count + (words.len() / FACE * 4) as i32;
    let room = now.get_int(list, room)?;
    if after >= room {
        now.run(list, more, args![(room * 2).max(after + 4)])?;
    }
    let name = sodium!("render/chunk/vertex/builder/ChunkMeshBufferBuilder.buffer");
    let buffer = now.get(list, name)?;
    let (memory, size) = if version == Sodium::Nine {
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
    now.set_int(list, number, after)?;
    now.env.drop(list);
    Ok(())
}

/// Has a block entity drawn, if anything draws it and no mod is against it.
fn show(now: Now, model: jobject, entity: jobject, job: &Job) -> Done {
    let kind = now.object(entity, "BlockEntity.getType", &[])?;
    let name = sodium!("render/chunk/ExtendedBlockEntityType.sodium$getRenderPredicates");
    let against = if version(now).is_some_and(Sodium::early) {
        NONE
    } else {
        now.object(kind, name, &[])?
    };
    if !against.is_null() && now.env.length(against)? > 0 {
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
    // The newest and the earlier version draw every face where its layer goes.
    let same = now.has("ChunkSectionLayer") || version(now).is_some_and(Sodium::early);
    let cut = if clear && !same {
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
    if version(now).is_some_and(Sodium::early) {
        return Ok(0);
    }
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
    } else if now.has("Forge") || known.sodium == Some(Sodium::Five) {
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
    let flows = |known: &Known| {
        matches!(known.sodium, Some(Sodium::Five | Sodium::Six))
            || known.blend.is_some_and(|blend| blend.radius > 0)
    };
    if class.ends_with("$VertexBlendedBiomeColorAdapter") {
        let name = sodium!(
            "model/color/DefaultColorProviders$VertexBlendedBiomeColorAdapter.vanillaGetter"
        );
        let getter = now.get(from, name)?;
        let name = sodium!(
            "model/color/DefaultColorProviders$VertexBlendedBiomeColorAdapter$VanillaBiomeColor.getAverageColor"
        );
        let method = now.method(name, 2)?;
        let found = known.listen(now, state, &|_, land, place| {
            let color = now.env.int(getter, method, args![land, place])? as u32;
            // A fluid says with its top byte what it lacks to be solid.
            Ok(match index {
                Some(_) => color & 0xFF_FFFF,
                None => color ^ 0xFF00_0000,
            })
        })?;
        return match found {
            Tint::Blend {
                resolver,
                by,
                alone,
                ..
            } => Ok(Some(Tint::Blend {
                resolver,
                by,
                alone,
                flows: flows(known),
            })),
            Tint::Fixed(color) => Ok(Some(Tint::Fixed(color))),
            Tint::Ask => failed(format!("nobody knows where {class} looks")),
        };
    }
    let kind = if class.ends_with("$GrassColorProvider") {
        "BiomeColors.GRASS_COLOR_RESOLVER"
    } else if class.ends_with("$FoliageColorProvider") {
        "BiomeColors.FOLIAGE_COLOR_RESOLVER"
    } else if class.contains("FluidRendererImpl$") || class.ends_with("$WaterColorProvider") {
        "BiomeColors.WATER_COLOR_RESOLVER"
    } else {
        return failed(format!("its colours come from {class}"));
    };
    let kind = now.get(NONE, kind)?;
    let resolver = known.resolver(now, kind)?;
    Ok(Some(Tint::Blend {
        resolver,
        by: [0; 3],
        alone: false,
        flows: flows(known),
    }))
}
