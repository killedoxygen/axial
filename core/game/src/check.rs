//! Tries the land engine in a running game: next to the code that it replaces, or against the clock.

use crate::class::{self, Change};
use crate::jvm::{Done, Env, Method};
use crate::land::give::Job;
use crate::land::level;
use crate::land::sodium::{self, Sodium, sodium};
use crate::names::{Member, Names};
use crate::parts::{NONE, Now};
use crate::shape;
use crate::{Native, Taken, Work, args, game, land, say};
use axial_terrain::Workshop;
use jni_sys::{JNIEnv, jboolean, jobject, jvalue};
use std::cell::Cell;
use std::collections::HashMap;
use std::ffi::c_void;
use std::fs::File;
use std::io::Write;
use std::sync::Mutex;
use std::time::Instant;

/// Writes down when every frame began and how long it took, and the same for every section.
static TIMES: Mutex<Option<File>> = Mutex::new(None);

pub fn watch_frames(path: &str, names: &Names, classes: &mut HashMap<String, Taken>) {
    *TIMES.lock().unwrap_or_else(|held| held.into_inner()) = File::create(path).ok();
    let Some((member, class)) = a_frame(names).zip(names.class("Minecraft")) else {
        return;
    };
    let (name, kind) = (member.name.clone(), member.form());
    let code = if kind == "(Z)V" {
        frame as *mut c_void
    } else {
        old_frame as *mut c_void
    };
    let taken = classes.entry(class).or_default();
    taken.changes.push(Change::Take {
        name: name.clone(),
        kind: kind.clone(),
    });
    taken.natives.push(Native { name, kind, code });
}

fn a_frame(names: &Names) -> Option<&Member> {
    let old = names.method_of("Minecraft.runGameLoop", 0);
    old.or_else(|| names.method_of("Minecraft.runTick", 1))
}

unsafe extern "system" fn frame(env: *mut JNIEnv, this: jobject, ticks: jboolean) {
    a_whole_frame(Now::new(Env(env)), this, args![ticks]);
}

unsafe extern "system" fn old_frame(env: *mut JNIEnv, this: jobject) {
    a_whole_frame(Now::new(Env(env)), this, &[]);
}

fn a_whole_frame(now: Now, this: jobject, given: &[jvalue]) {
    thread_local!(static WAY: Cell<Option<Method>> = const { Cell::new(None) });
    let way = WAY.get().or_else(|| {
        let member = a_frame(now.names)?;
        let class = now.class("Minecraft").ok()?;
        let name = class::original(&member.name);
        now.env.method(class, &name, &member.form()).ok()
    });
    WAY.set(way);
    let Some(way) = way else { return };
    let start = moment();
    now.env.pass(this, way, given);
    note("F", start, moment() - start, "");
}

/// The clock that Java reads too.
fn moment() -> u64 {
    read_clock(if cfg!(target_os = "macos") { 8 } else { 1 })
}

fn note(what: &str, start: u64, took: u64, place: &str) {
    let mut times = TIMES.lock().unwrap_or_else(|held| held.into_inner());
    if let Some(times) = &mut *times {
        let _ = times.write_all(format!("{what} {start} {took}{place}\n").as_bytes());
    }
}

/// What the game would draw.
#[derive(PartialEq)]
struct Seen {
    layers: Vec<Layer>,
    sight: u64,
    entities: usize,
}

#[derive(PartialEq)]
struct Layer {
    name: String,
    corners: Vec<u8>,
    order: Vec<u8>,
}

#[derive(Default)]
struct Sums {
    sections: u32,
    wrong: u32,
    moved: u32,
    shown: u32,
    colors: u32,
    wrong_colors: u32,
    times: Vec<[u32; 6]>,
}

static SUMS: Mutex<Option<Sums>> = Mutex::new(None);

fn sums<T>(with: impl FnOnce(&mut Sums) -> T) -> T {
    let mut sums = SUMS.lock().unwrap_or_else(|held| held.into_inner());
    with(sums.get_or_insert_default())
}

/// Chunks of new land: how many, how many were wrong, and how long the original and the engine
/// took for the last ones.
static SHAPES: Mutex<(u32, u32, Vec<[u32; 3]>)> = Mutex::new((0, 0, Vec::new()));

/// What a chunk holds after its shape was made.
struct Chunk {
    blocks: Vec<u16>,
    counts: Vec<i32>,
    heights: [Vec<i64>; 2],
    flowing: Vec<Vec<i16>>,
}

/// Makes the shape of a chunk with the original, next to it with the engine, or only with that.
pub fn shape(now: Now, job: &shape::Job, itself: &dyn Fn() -> jobject) -> Done<bool> {
    let mut shop = Workshop::default();
    let mut times = [0; 3];
    let mut wrong = None;
    let begun = clock();
    if game().own {
        itself();
        times[0] = clock() - begun;
    } else {
        shape::SHOP.with_borrow_mut(|own| std::mem::swap(own, &mut shop));
        let made = shape::shape(now, job, &mut shop)?;
        times[1] = clock() - begun;
        let Some(ready) = made else {
            land::once("a chunk that is left to the game");
            return Ok(false);
        };
        keep(&ready);
        if game().checks == Some(Work::Shape) {
            let begun = clock();
            itself();
            times[0] = clock() - begun;
            let mut states = Vec::new();
            let theirs = chunk(now, job, &mut states)?;
            empty(now, job)?;
            let begun = clock();
            shape::give::give(now, job, &ready, &shop)?;
            times[2] = clock() - begun;
            let ours = chunk(now, job, &mut states)?;
            wrong = unlike(now, &theirs, &ours, &states)?;
        } else {
            let begun = clock();
            shape::give::give(now, job, &ready, &shop)?;
            times[2] = clock() - begun;
        }
        shape::SHOP.with_borrow_mut(|own| std::mem::swap(own, &mut shop));
    }
    let mut all = SHAPES.lock().unwrap_or_else(|held| held.into_inner());
    all.0 += 1;
    if let Some(wrong) = wrong {
        all.1 += 1;
        if all.1 < 9 {
            let place = now.get(job.chunk, "ChunkAccess.chunkPos")?;
            let [x, z] = [
                now.get_int(place, "ChunkPos.x")?,
                now.get_int(place, "ChunkPos.z")?,
            ];
            say(&format!("new land {x} {z} is wrong: {wrong}"));
        }
    }
    all.2.push(times.map(|time| (time / 1000) as u32));
    if all.2.len() == 200 {
        let mut mean = [0; 3];
        for times in &all.2 {
            (0..3).for_each(|i| mean[i] += times[i]);
        }
        let [game, own, give] = mean.map(|all| all / 200);
        say(&format!(
            "new land {} wrong {}, mean: the game {game} us, the engine {own} us and {give} us to give",
            all.0, all.1
        ));
        all.2.clear();
    }
    Ok(true)
}

/// Takes everything out of the chunk again, so that only the engine fills it.
fn empty(now: Now, job: &shape::Job) -> Done {
    let air = now.object(now.get(NONE, "Blocks.AIR")?, "Block.defaultBlockState", &[])?;
    for section in now.items(now.get(job.chunk, "ChunkAccess.sections")?)? {
        for name in [
            "LevelChunkSection.nonEmptyBlockCount",
            "LevelChunkSection.tickingBlockCount",
            "LevelChunkSection.tickingFluidCount",
        ] {
            now.set_short(section, name, 0)?;
        }
        let states = now.get(section, "LevelChunkSection.states")?;
        let name = "PalettedContainer.createOrReuseData";
        let data = now.object(states, name, args![NONE, 0])?;
        let palette = now.get(data, "PalettedContainer$Data.palette")?;
        now.int(palette, "Palette.idFor", args![air])?;
        now.set(states, "PalettedContainer.data", data)?;
    }
    for kind in [
        "Heightmap$Types.OCEAN_FLOOR_WG",
        "Heightmap$Types.WORLD_SURFACE_WG",
    ] {
        let name = "ChunkAccess.getOrCreateHeightmapUnprimed";
        let map = now.object(job.chunk, name, args![now.get(NONE, kind)?])?;
        let raw = now.object(map, "Heightmap.getRawData", &[])?;
        now.env.set_longs(raw, &vec![0; now.env.length(raw)?])?;
    }
    let lists = now.get(job.chunk, "ChunkAccess.postProcessing")?;
    (0..now.env.length(lists)?).try_for_each(|i| now.env.put(lists, i, NONE))
}

/// Writes the world down for the lab, once for each.
fn keep(ready: &shape::Ready) {
    static KEPT: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let Ok(folder) = std::env::var("AXIAL_WORLDS") else {
        return;
    };
    let mut kept = KEPT.lock().unwrap_or_else(|held| held.into_inner());
    let own = (&raw const *ready).addr();
    if !kept.contains(&own) {
        kept.push(own);
        let _ = std::fs::write(format!("{folder}-{}", kept.len()), ready.world.put());
    }
}

fn chunk(now: Now, job: &shape::Job, states: &mut Vec<jobject>) -> Done<Chunk> {
    let mut all = Chunk {
        blocks: Vec::new(),
        counts: Vec::new(),
        heights: Default::default(),
        flowing: Vec::new(),
    };
    for section in now.items(now.get(job.chunk, "ChunkAccess.sections")?)? {
        for name in [
            "LevelChunkSection.nonEmptyBlockCount",
            "LevelChunkSection.tickingBlockCount",
            "LevelChunkSection.tickingFluidCount",
        ] {
            all.counts.push(now.get_short(section, name)?.into());
        }
        let data = now.get(
            now.get(section, "LevelChunkSection.states")?,
            "PalettedContainer.data",
        )?;
        let palette = now.get(data, "PalettedContainer$Data.palette")?;
        let storage = now.get(data, "PalettedContainer$Data.storage")?;
        let bits = now.int(storage, "BitStorage.getBits", &[])? as usize;
        let raw = now.object(storage, "BitStorage.getRaw", &[])?;
        let mut longs = vec![0; now.env.length(raw)?];
        now.env.longs(raw, &mut longs)?;
        let mut known: HashMap<u64, u16> = HashMap::new();
        for i in 0..4096 {
            let number = match bits {
                0 => 0,
                _ => {
                    let each = 64 / bits;
                    longs[i / each] as u64 >> (i % each * bits) & ((1 << bits) - 1)
                }
            };
            let block = match known.get(&number) {
                Some(block) => *block,
                None => {
                    let state = now.object(palette, "Palette.valueFor", args![number as i32])?;
                    let at = states.iter().position(|old| now.env.same(*old, state));
                    let at = at.unwrap_or_else(|| {
                        states.push(state);
                        states.len() - 1
                    });
                    known.insert(number, at as u16);
                    at as u16
                }
            };
            all.blocks.push(block);
        }
    }
    let kinds = [
        "Heightmap$Types.OCEAN_FLOOR_WG",
        "Heightmap$Types.WORLD_SURFACE_WG",
    ];
    for (heights, kind) in all.heights.iter_mut().zip(kinds) {
        let name = "ChunkAccess.getOrCreateHeightmapUnprimed";
        let map = now.object(job.chunk, name, args![now.get(NONE, kind)?])?;
        let raw = now.object(map, "Heightmap.getRawData", &[])?;
        heights.resize(now.env.length(raw)?, 0);
        now.env.longs(raw, heights)?;
    }
    for list in now.items(now.get(job.chunk, "ChunkAccess.postProcessing")?)? {
        let places = if list.is_null() {
            Vec::new()
        } else {
            let name = "it/unimi/dsi/fastutil/shorts/ShortCollection.toShortArray";
            now.env.shorts(now.object(list, name, &[])?)?
        };
        all.flowing.push(places);
    }
    Ok(all)
}

fn unlike(now: Now, theirs: &Chunk, ours: &Chunk, states: &[jobject]) -> Done<Option<String>> {
    let blocks = theirs.blocks.iter().zip(&ours.blocks).enumerate();
    let other: Vec<_> = blocks.filter(|(_, (a, b))| a != b).collect();
    let mut all = Vec::new();
    if !other.is_empty() {
        let mut what = format!("{} other blocks", other.len());
        for (at, (a, b)) in other.iter().step_by(other.len().div_ceil(4)) {
            let name = |i: u16| now.env.name(states[i as usize]);
            let (x, y, z) = (at % 16, at / 256, at / 16 % 16);
            what += &format!("; {x} {y} {z} is {}, not {}", name(**b)?, name(**a)?);
        }
        all.push(what);
    }
    if theirs.counts != ours.counts {
        all.push("other counts".into());
    }
    if theirs.heights != ours.heights {
        all.push("other heights".into());
    }
    if theirs.flowing != ours.flowing {
        let count = |all: &Chunk| all.flowing.iter().map(Vec::len).sum::<usize>();
        all.push(format!(
            "{} places flow, not {}",
            count(ours),
            count(theirs)
        ));
    }
    Ok((!all.is_empty()).then(|| all.join(", ")))
}

/// How long this thread has had a processor, in nanoseconds.
pub fn clock() -> u64 {
    read_clock(if cfg!(target_os = "macos") { 16 } else { 3 })
}

fn read_clock(which: i32) -> u64 {
    #[repr(C)]
    struct Time(i64, i64);
    unsafe extern "C" {
        fn clock_gettime(which: i32, time: *mut Time) -> i32;
    }
    let mut time = Time(0, 0);
    // SAFETY: the system writes the two numbers there.
    unsafe { clock_gettime(which, &raw mut time) };
    time.0 as u64 * 1_000_000_000 + time.1 as u64
}

pub fn build(now: Now, job: &Job, itself: &dyn Fn() -> jobject) -> Done<jobject> {
    if game().checks == Some(Work::Land) {
        return compare(now, job, itself);
    }
    let (start, began) = (clock(), moment());
    land::ASKED.set([0; 2]);
    land::SPENT.set([0; 3]);
    let made = if game().own {
        itself()
    } else {
        land::build(now, job)?
    };
    let whole = (clock() - start) as u32;
    let [x, y, z] = job.at;
    note("S", began, moment() - began, &format!(" {x} {y} {z}"));
    let [read, build, give] = land::SPENT.get();
    sums(|sums| {
        sums.sections += 1;
        let [seen, color] = land::ASKED.get();
        sums.times
            .push([whole, read, build, give, seen * 1000, color * 1000]);
        if sums.times.len() == 500 {
            let mean = |i: usize| sums.times.iter().map(|t| u64::from(t[i])).sum::<u64>() / 500_000;
            let (whole, read, build, give) = (mean(0), mean(1), mean(2), mean(3));
            let (sides, colours) = (mean(4), mean(5));
            sums.times.sort_unstable();
            let at = |i: usize| sums.times[i][0] / 1000;
            say(&format!(
                "sections {} mean {whole} us (read {read}, build {build}, give {give}), half {}, one in ten {}, most {}, asked {} sides {} colours",
                sums.sections,
                at(250),
                at(450),
                at(499),
                sides,
                colours
            ));
            sums.times.clear();
        }
    });
    Ok(made)
}

fn compare(now: Now, job: &Job, itself: &dyn Fn() -> jobject) -> Done<jobject> {
    let start = Instant::now();
    let Some(theirs) = original(now, job, itself)? else {
        return Ok(NONE);
    };
    let middle = Instant::now();
    let made = land::build(now, job)?;
    if made.is_null() {
        return Ok(NONE);
    }
    let end = Instant::now();
    let ours = seen(now, job, made)?;
    let different = difference(&theirs, &ours);
    sums(|sums| {
        sums.sections += 1;
        sums.times.push([
            (middle - start).as_nanos() as u32,
            (end - middle).as_nanos() as u32,
            0,
            0,
            0,
            0,
        ]);
    });
    if let Some(what) = different {
        // The land may have moved on between the two.
        let unlike = land::unlike(now, job).unwrap_or_else(|why| why.0);
        release(now, job, made)?;
        // Nor does the game notice when a colour that it remembers is out of date.
        if !now.old() {
            land::forget_colors(now, level(now, job.land(now)?)?)?;
        }
        let again = original(now, job, itself)?;
        let other = again.and_then(|again| difference(&theirs, &again));
        let steady = other.is_none();
        sums(|sums| {
            if steady {
                sums.wrong += 1;
                sums.shown += 1;
                if sums.shown <= 60 {
                    say(&format!(
                        "differs at {:?}: {what}{}{unlike}",
                        job.at,
                        near(now, job, &what)
                    ));
                }
            } else {
                sums.moved += 1;
                if sums.moved <= 5 {
                    say(&format!(
                        "moved at {:?}: {}",
                        job.at,
                        other.unwrap_or_default()
                    ));
                }
            }
        });
        tell();
        return land::build(now, job);
    }
    tell();
    Ok(made)
}

/// Compares a blended colour with what the game calculates now, not with what it remembers.
pub fn color(
    now: Now,
    region: jobject,
    (known, resolver): (&land::know::Known, u8),
    place: [i32; 3],
    origin: [i32; 3],
    ours: u32,
) {
    let game = now.env.within(8, || {
        let [x, y, z]: [i32; 3] = std::array::from_fn(|i| origin[i] + place[i]);
        let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
        let about = args![place, known.resolvers[resolver as usize].0];
        now.int(level(now, region)?, "ClientLevel.calculateBlockTint", about)
    });
    let same = game.as_ref().is_ok_and(|game| *game as u32 == ours);
    sums(|sums| {
        sums.colors += 1;
        sums.wrong_colors += u32::from(!same);
        if !same && sums.wrong_colors < 10 {
            say(&format!(
                "colour at {origin:?} {place:?} is {ours:x}, not {game:x?}"
            ));
        }
    });
}

/// The blocks around the place where a layer began to differ.
fn near(now: Now, job: &Job, what: &str) -> String {
    let Some((_, place)) = what.split_once("from ") else {
        return String::new();
    };
    let place: Vec<f32> = place.split(' ').filter_map(|i| i.parse().ok()).collect();
    let mut all = String::new();
    let around = [
        [0.0; 3],
        [0.0, -0.9, 0.0],
        [0.0, 0.9, 0.0],
        [0.0, 0.0, -0.9],
        [0.0, 0.0, 0.9],
        [-0.9, 0.0, 0.0],
        [0.9, 0.0, 0.0],
        [-0.9, 0.0, -0.9],
        [-0.9, 0.0, 0.9],
        [0.9, 0.0, -0.9],
        [0.9, 0.0, 0.9],
    ];
    let (places, _) = place.as_chunks::<3>();
    let first = around.map(|by| [0, 1, 2].map(|i| place[i] + by[i]));
    for at in first.iter().chain(&places[1..]) {
        let [x, y, z] = [0, 1, 2].map(|i| job.at[i] * 16 + at[i].floor() as i32);
        let state = now
            .make("BlockPos", "int,int,int", args![x, y, z])
            .and_then(|place| Ok((job.land(now)?, place)))
            .and_then(|(land, place)| now.object(land, "BlockGetter.getBlockState", args![place]))
            .and_then(|state| now.env.name(state));
        all += &format!("\n  {x} {y} {z} {}", state.unwrap_or_else(|why| why.0));
    }
    all
}

fn tell() {
    sums(|sums| {
        if sums.sections % 50 == 0 {
            let mean = |i: usize| {
                let all = sums.times.iter().map(|t| u64::from(t[i])).sum::<u64>();
                all / 1000 / sums.times.len().max(1) as u64
            };
            say(&format!(
                "checked {} wrong {} moved {} theirs {} us ours {} us, {} of {} colours wrong",
                sums.sections,
                sums.wrong,
                sums.moved,
                mean(0),
                mean(1),
                sums.wrong_colors,
                sums.colors
            ));
            sums.times.clear();
        }
    });
}

/// The same section by the code of the game, which leaves nothing behind.
fn original(now: Now, job: &Job, itself: &dyn Fn() -> jobject) -> Done<Option<Seen>> {
    let made = itself();
    now.env.check()?;
    if made.is_null() {
        return Ok(None);
    }
    let found = seen(now, job, made)?;
    release(now, job, made)?;
    Ok(Some(found))
}

const TASK: &str = "ChunkRenderDispatcher$RenderChunk$RebuildTask.region";

/// Gives the memory back and the question of the game its first state.
fn release(now: Now, job: &Job, made: jobject) -> Done {
    if job.sodium.is_some() {
        return sodium::throw_away(now, made);
    }
    if now.old() {
        return Ok(());
    }
    if now.has("SectionCompiler") {
        return now.run(made, "SectionCompiler$Results.release", &[]);
    }
    now.set(job.this, TASK, job.region)?;
    if now.has("RenderRegionCache") {
        let layers = now.get(
            made,
            "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.renderedLayers",
        )?;
        for entry in now.list(now.object(layers, "java/util/Map.entrySet", &[])?)? {
            let data = now.object(entry, "java/util/Map$Entry.getValue", &[])?;
            now.run(data, "BufferBuilder$RenderedBuffer.release", &[])?;
        }
        return Ok(());
    }
    let begun = now.get(job.result, "ChunkRenderDispatcher$CompiledChunk.hasLayer")?;
    for layer in now.list(begun)? {
        let builder = now.object(job.pack, "ChunkBufferBuilderPack.builder", args![layer])?;
        now.object(builder, "BufferBuilder.popNextBuffer", &[])?;
    }
    for set in [
        begun,
        now.get(job.result, "ChunkRenderDispatcher$CompiledChunk.hasBlocks")?,
        now.get(
            job.result,
            "ChunkRenderDispatcher$CompiledChunk.renderableBlockEntities",
        )?,
    ] {
        now.run(set, "java/util/Collection.clear", &[])?;
    }
    now.set_flag(
        job.result,
        "ChunkRenderDispatcher$CompiledChunk.isCompletelyEmpty",
        true,
    )?;
    now.set(
        job.result,
        "ChunkRenderDispatcher$CompiledChunk.transparencyState",
        NONE,
    )?;
    let sight = now.make("VisibilitySet", "", &[])?;
    now.set(
        job.result,
        "ChunkRenderDispatcher$CompiledChunk.visibilitySet",
        sight,
    )
}

fn bytes(now: Now, buffer: jobject) -> Done<Vec<u8>> {
    if buffer.is_null() {
        return Ok(Vec::new());
    }
    let size = now.int(buffer, "java/nio/Buffer.remaining", &[])? as usize;
    if size == 0 {
        return Ok(Vec::new());
    }
    let (at, _) = now.env.memory(buffer)?;
    // SAFETY: the buffer begins there and has that much left.
    Ok(unsafe { std::slice::from_raw_parts(at, size) }.to_vec())
}

/// The same for what Sodium builds, where a layer is one of its passes.
fn seen_sodium(now: Now, made: jobject) -> Done<Seen> {
    let passes = now.items(now.get(
        NONE,
        sodium!("render/chunk/terrain/DefaultTerrainRenderPasses.ALL"),
    )?)?;
    let mut layers = Vec::new();
    for (i, pass) in passes.into_iter().enumerate() {
        let name = sodium!("render/chunk/compile/ChunkBuildOutput.getMesh");
        let mesh = now.object(made, name, args![pass])?;
        if mesh.is_null() {
            continue;
        }
        let name = sodium!("render/chunk/data/BuiltSectionMeshParts.getVertexData");
        let data = now.object(mesh, name, &[])?;
        let name = sodium!("util/NativeBuffer.getDirectBuffer");
        let data = now.object(data, name, &[])?;
        let ranges = sodium!("render/chunk/data/BuiltSectionMeshParts.getVertexRanges");
        let lists = if sodium::version(now).is_some_and(Sodium::early) {
            let mut lists = Vec::new();
            for range in now.items(now.object(mesh, ranges, &[])?)? {
                let count = sodium!("gl/util/VertexRange.vertexCount");
                lists.push(match range.is_null() {
                    true => 0,
                    false => now.int(range, count, &[])? as u32,
                });
            }
            lists
        } else {
            let lists = now
                .object(
                    mesh,
                    sodium!("render/chunk/data/BuiltSectionMeshParts.getVertexSegments"),
                    &[],
                )
                .or_else(|_| {
                    let name = sodium!("render/chunk/data/BuiltSectionMeshParts.getVertexCounts");
                    now.object(mesh, name, &[])
                })?;
            now.env.ints(lists)?
        };
        layers.push(Layer {
            name: format!("pass {i}"),
            corners: bytes(now, data)?,
            order: lists.iter().flat_map(|part| part.to_le_bytes()).collect(),
        });
    }
    let info = now.get(made, sodium!("render/chunk/compile/ChunkBuildOutput.info"))?;
    let name = sodium!("render/chunk/data/BuiltSectionInfo.visibilityData");
    let newest = now.has("ChunkSectionLayer");
    let sight = if newest {
        let all = now.env.get(info, now.field(name)?)?;
        let mut ways = vec![0; now.env.length(all)?];
        now.env.longs(all, &mut ways)?;
        // The layers of this list are never compared with others.
        let ways = ways.iter().flat_map(|way| way.to_le_bytes());
        layers.push(Layer {
            name: "ways".into(),
            corners: ways.collect(),
            order: Vec::new(),
        });
        0
    } else {
        now.env.get_long(info, now.field(name)?)?
    };
    let flags = now.get_int(info, sodium!("render/chunk/data/BuiltSectionInfo.flags"))?;
    let mut others = flags as usize;
    for name in [
        sodium!("render/chunk/data/BuiltSectionInfo.globalBlockEntities"),
        sodium!("render/chunk/data/BuiltSectionInfo.culledBlockEntities"),
        sodium!("render/chunk/data/BuiltSectionInfo.animatedSprites"),
    ] {
        let all = now.get(info, name)?;
        let count = if all.is_null() {
            0
        } else {
            now.env.length(all)?
        };
        others = others * 1000 + count;
    }
    Ok(Seen {
        layers,
        sight: sight as u64,
        entities: others,
    })
}

/// The first face that Sodium would draw in another way.
fn packed(theirs: &Layer, ours: &Layer) -> Option<String> {
    const FACE: usize = 20 * 4;
    let [a, b] = [theirs, ours].map(|layer| layer.corners.as_chunks::<FACE>().0);
    let words = |bytes: &[u8]| -> Vec<u32> {
        let words = bytes.as_chunks::<4>().0.iter();
        words.map(|word| u32::from_le_bytes(*word)).collect()
    };
    let lists = [theirs, ours].map(|layer| words(&layer.order));
    let at = a.iter().zip(b).position(|(a, b)| a != b);
    let at = at.or((a.len() != b.len()).then(|| a.len().min(b.len())));
    let Some(at) = at else {
        return (lists[0] != lists[1]).then(|| format!("lists {:?}, not {:?}", lists[1], lists[0]));
    };
    let text = |all: &[[u8; FACE]]| {
        let Some(face) = all.get(at) else {
            return "nothing".to_owned();
        };
        let words: Vec<_> = words(face).iter().map(|w| format!("{w:08x}")).collect();
        let corners: Vec<_> = words.chunks(5).map(|corner| corner.join(" ")).collect();
        corners.join(" | ")
    };
    let of = a.get(at).or(b.get(at))?;
    let of = words(of);
    let short =
        crate::game().names.has("Forge") && crate::game().sodium.get() == Some(&sodium::EARLIER);
    let place = [0, 10, 20].map(|by| {
        if short {
            let part = |c: usize| of[c * 5 + by / 20] >> (by % 20 / 10 * 16) & 0xFFFF;
            return (0..4).map(|c| part(c) as f32 / 2048.0 - 8.0).sum::<f32>() / 4.0;
        }
        let part = |c: usize| (of[c * 5] >> by & 1023) << 10 | of[c * 5 + 1] >> by & 1023;
        let sum: f32 = (0..4).map(|c| part(c) as f32 / 32768.0 - 8.0).sum();
        sum / 4.0
    });
    Some(format!(
        "face {at} of {} and {}, lists {:?} and {:?}:\n  game {}\n  ours {}\n from {} {} {}",
        a.len(),
        b.len(),
        lists[0],
        lists[1],
        text(a),
        text(b),
        place[0],
        place[1],
        place[2]
    ))
}

fn seen(now: Now, job: &Job, made: jobject) -> Done<Seen> {
    if job.sodium.is_some() {
        return seen_sodium(now, made);
    }
    let mut layers = Vec::new();
    let (sight, entities);
    if now.old() {
        let compiled = now.object(
            job.result,
            "ChunkCompileTaskGenerator.getCompiledChunk",
            &[],
        )?;
        let all = now.object(NONE, "BlockRenderLayer.values", &[])?;
        for i in 0..now.env.length(all)? {
            let layer = now.env.item(all, i)?;
            if !now.flag(compiled, "CompiledChunk.isLayerStarted", args![layer])? {
                continue;
            }
            let name = "RegionRenderCacheBuilder.getWorldRendererByLayer";
            let builder = now.object(job.pack, name, args![layer])?;
            let (memory, _) = now
                .env
                .memory(now.get(builder, "BufferBuilder.byteBuffer")?)?;
            let size = now.get_int(builder, "BufferBuilder.vertexCount")? as usize * 28;
            if size > 0 {
                layers.push(Layer {
                    name: now.env.name(layer)?,
                    // SAFETY: the builder has just written these bytes.
                    corners: unsafe { std::slice::from_raw_parts(memory, size) }.to_vec(),
                    order: Vec::new(),
                });
            }
        }
        sight = now.get(compiled, "CompiledChunk.setVisibility")?;
        let all = now.object(compiled, "CompiledChunk.getTileEntities", &[])?;
        entities = now.list(all)?.len();
    } else if now.has("SectionCompiler") || now.has("RenderRegionCache") {
        let late = now.has("SectionCompiler");
        let names: [&'static str; 5] = if late {
            [
                "SectionCompiler$Results.renderedLayers",
                "SectionCompiler$Results.visibilitySet",
                "SectionCompiler$Results.blockEntities",
                "MeshData.vertexBuffer",
                "MeshData.indexBuffer",
            ]
        } else {
            [
                "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.renderedLayers",
                "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.visibilitySet",
                "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.blockEntities",
                "BufferBuilder$RenderedBuffer.vertexBuffer",
                "BufferBuilder$RenderedBuffer.indexBuffer",
            ]
        };
        let all = now.object(now.get(made, names[0])?, "java/util/Map.entrySet", &[])?;
        for entry in now.list(all)? {
            let layer = now.object(entry, "java/util/Map$Entry.getKey", &[])?;
            let data = now.object(entry, "java/util/Map$Entry.getValue", &[])?;
            layers.push(Layer {
                name: now.env.name(layer)?,
                corners: bytes(now, now.object(data, names[3], &[])?)?,
                order: bytes(now, now.object(data, names[4], &[])?)?,
            });
        }
        sight = now.get(made, names[1])?;
        entities = now.list(now.get(made, names[2])?)?.len();
    } else {
        let all = now.get(job.result, "ChunkRenderDispatcher$CompiledChunk.hasLayer")?;
        for layer in now.list(all)? {
            let builder = now.object(job.pack, "ChunkBufferBuilderPack.builder", args![layer])?;
            let (memory, _) = now.env.memory(now.get(builder, "BufferBuilder.buffer")?)?;
            let from = now.get_int(builder, "BufferBuilder.totalUploadedBytes")? as usize;
            let to = now.get_int(builder, "BufferBuilder.totalRenderedBytes")? as usize;
            if to > from {
                layers.push(Layer {
                    name: now.env.name(layer)?,
                    // SAFETY: the builder has just written these bytes.
                    corners: unsafe { std::slice::from_raw_parts(memory.add(from), to - from) }
                        .to_vec(),
                    order: Vec::new(),
                });
            }
        }
        sight = now.get(
            job.result,
            "ChunkRenderDispatcher$CompiledChunk.visibilitySet",
        )?;
        entities = now
            .list(now.get(
                job.result,
                "ChunkRenderDispatcher$CompiledChunk.renderableBlockEntities",
            )?)?
            .len();
    }
    layers.sort_by(|a, b| a.name.cmp(&b.name));
    let dirs = now.object(NONE, "Direction.values", &[])?;
    let mut sees = 0;
    for a in 0..6 {
        for b in 0..6 {
            let (from, to) = (now.env.item(dirs, a)?, now.env.item(dirs, b)?);
            let name = if now.old() {
                "SetVisibility.isVisible"
            } else {
                "VisibilitySet.visibilityBetween"
            };
            sees |= u64::from(now.flag(sight, name, args![from, to])?) << (a * 6 + b);
            now.env.drop(from);
            now.env.drop(to);
        }
    }
    Ok(Seen {
        layers,
        sight: sees,
        entities,
    })
}

/// The blocks where the two have another number of faces, by the middle of each of them.
fn odd_faces(game: &[[u8; 32]], own: &[[u8; 32]]) -> String {
    let mut count = std::collections::BTreeMap::<_, [i32; 2]>::new();
    for (side, rows) in [game, own].into_iter().enumerate() {
        for face in rows.as_chunks::<4>().0 {
            let middle = [0, 4, 8].map(|i| {
                let float = |r: &[u8; 32]| f32::from_le_bytes([r[i], r[i + 1], r[i + 2], r[i + 3]]);
                (face.iter().map(float).sum::<f32>() * 250.0) as i32
            });
            count.entry(middle).or_default()[side] += 1;
        }
    }
    count.retain(|_, [a, b]| a != b);
    let cells = count.keys().map(|at| at.map(|at| at / 1000));
    let cells: std::collections::BTreeSet<_> = cells.collect();
    let name = |[x, y, z]: &[i32; 3]| format!(" {x} {y} {z}");
    cells.iter().take(30).map(name).collect()
}

/// The first thing that isn't the same, apart from bytes that the game never writes.
fn difference(theirs: &Seen, ours: &Seen) -> Option<String> {
    let names = |seen: &Seen| {
        let names = seen
            .layers
            .iter()
            .map(|l| l.name.split(':').next().unwrap_or("").to_owned());
        names.collect::<Vec<_>>()
    };
    if theirs.layers.len() != ours.layers.len() || names(theirs) != names(ours) {
        return Some(format!("layers {:?}, not {:?}", names(ours), names(theirs)));
    }
    if theirs.sight != ours.sight {
        return Some(format!("sight {:x}, not {:x}", ours.sight, theirs.sight));
    }
    if theirs.entities != ours.entities {
        return Some(format!(
            "{} block entities, not {}",
            ours.entities, theirs.entities
        ));
    }
    for (a, b) in theirs.layers.iter().zip(&ours.layers) {
        let name = a.name.split(':').next().unwrap_or("");
        if name == "ways" {
            if a.corners != b.corners {
                let words = |l: &Layer| {
                    let words = l.corners.as_chunks::<8>().0.iter();
                    words
                        .map(|w| format!(" {:x}", u64::from_le_bytes(*w)))
                        .collect::<String>()
                };
                return Some(format!("ways{}, not{}", words(b), words(a)));
            }
            continue;
        }
        if name.starts_with("pass ") {
            if let Some(what) = packed(a, b) {
                return Some(format!("{name} {what}"));
            }
            continue;
        }
        if game().names.has("RenderGlobal") {
            if let Some(what) = plain(&a.corners, &b.corners) {
                return Some(format!("{name} {what}"));
            }
            continue;
        }
        let faces = |l: &Layer| {
            let mut faces = l.corners.as_chunks::<128>().0.to_vec();
            // The last byte of a corner says nothing.
            faces
                .iter_mut()
                .flatten()
                .skip(31)
                .step_by(32)
                .for_each(|b| *b = 0);
            faces.sort_unstable();
            faces
        };
        if game().any_order {
            let (game, own) = (faces(a), faces(b));
            let Some(at) = game.iter().zip(&own).position(|(a, b)| a != b) else {
                continue;
            };
            let text = |face: &[u8; 128]| {
                let words = face.as_chunks::<4>().0.iter();
                let words = words.map(|w| format!("{:08x}", u32::from_le_bytes(*w)));
                words.collect::<Vec<_>>().join(" ")
            };
            let (a, b) = (text(&game[at]), text(&own[at]));
            return Some(format!("{name} face {at} sorted:\n  game {a}\n  ours {b}"));
        }
        if a.corners.len() != b.corners.len() {
            let rows = |l: &Layer| l.corners.as_chunks::<32>().0.to_vec();
            let (game, own) = (rows(a), rows(b));
            let at = game.iter().zip(&own).position(|(a, b)| a[..24] != b[..24]);
            // The middle of the first face that is not the same.
            let face = game.as_chunks::<4>().0.get(at.unwrap_or(0) / 4)?;
            let [x, y, z] = [0, 4, 8].map(|i| {
                let float = |r: &[u8; 32]| f32::from_le_bytes([r[i], r[i + 1], r[i + 2], r[i + 3]]);
                face.iter().map(float).sum::<f32>() / 4.0
            });
            let (a, b) = (game.len(), own.len());
            return Some(format!(
                "{name} has {b} rows, not {a}, from {x} {y} {z}{}",
                odd_faces(&game, &own)
            ));
        }
        // Where the newest game ends its rows and begins the shapes that they name.
        let rows = a.corners.as_chunks::<32>().0;
        let mut shapes = 0;
        let shared = game().names.has("SectionBufferBuilder");
        let end = rows.iter().enumerate().position(|(i, row)| {
            if i > 0 && i + shapes * 4 >= rows.len() {
                return true;
            }
            let shape = u32::from_le_bytes([row[20], row[21], row[22], row[23]]) as usize;
            shapes = shapes.max(shape.saturating_add(1));
            false
        });
        let end = end.unwrap_or(rows.len()) * 32;
        // With the library of Fabric these places say something too.
        let colours = b.corners.get(end + 20) == Some(&0xFF);
        let wrong = a
            .corners
            .iter()
            .zip(&b.corners)
            .enumerate()
            .position(|(i, (a, b))| {
                let quiet = match (shared, i < end) {
                    (true, true) => i % 32 == 4 && !colours || i % 32 >= 24,
                    (true, false) => i % 32 >= if colours { 24 } else { 20 },
                    _ => i % 32 == 31,
                };
                a != b && !quiet
            });
        if let Some(at) = wrong {
            let row = at / 32 * 32;
            let text = |bytes: &[u8]| {
                let words = bytes[row..row + 32].as_chunks::<4>().0.iter();
                let words = words.map(|w| format!("{:08x}", u32::from_le_bytes(*w)));
                words.collect::<Vec<_>>().join(" ")
            };
            let place = |i: usize| {
                f32::from_bits(u32::from_le_bytes(
                    rows[at / 32][i..i + 4].try_into().expect("four"),
                ))
            };
            let place = if shared {
                [0, 1, 2].map(|i| (f32::from(rows[at / 32][i]) - 7.0) / 15.0 + 0.5)
            } else {
                [place(0), place(4), place(8)]
            };
            return Some(format!(
                "{name} byte {} of row {} of {}:\n  game {}\n  ours {}\n from {} {} {}",
                at % 32,
                at / 32,
                a.corners.len() / 32,
                text(&a.corners),
                text(&b.corners),
                place[0],
                place[1],
                place[2],
            ));
        }
        if a.order != b.order {
            return Some(format!("{name} has another order"));
        }
    }
    None
}

/// Whether nothing differs but what nobody sees: old Forge keeps the directions of some mods' faces
/// finer than a quad holds them, which moves their colour and light by a step or two.
fn alike(a: &[u8], b: &[u8]) -> bool {
    let mut both = a.iter().zip(b).enumerate();
    both.all(|(i, (a, b))| {
        a.abs_diff(*b)
            <= match i % 28 {
                12..16 => 3,
                24..28 => 1,
                _ => 0,
            }
    })
}

/// The first face of 28 bytes a corner that isn't the same.
fn plain(theirs: &[u8], ours: &[u8]) -> Option<String> {
    const FACE: usize = 28 * 4;
    let count = [theirs.len() / FACE, ours.len() / FACE];
    let (a, b) = (theirs.chunks_exact(FACE), ours.chunks_exact(FACE));
    let at = a.zip(b).position(|(a, b)| !alike(a, b));
    let at = at.or((count[0] != count[1]).then(|| count[0].min(count[1]) - 1))?;
    let row = |all: &[u8]| {
        let words = all[at * FACE..][..FACE].as_chunks::<4>().0.iter();
        let words: Vec<String> = words
            .map(|w| format!("{:08x}", u32::from_le_bytes(*w)))
            .collect();
        words
            .chunks(7)
            .map(|c| c.join(" "))
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let middle = |i: usize| {
        let corners = theirs[at * FACE..][..FACE].as_chunks::<28>().0.iter();
        let place = |c: &[u8; 28]| f32::from_le_bytes([c[i], c[i + 1], c[i + 2], c[i + 3]]);
        corners.map(place).sum::<f32>() / 4.0
    };
    let (x, y, z) = (middle(0), middle(4), middle(8));
    Some(format!(
        "face {at} of {} and {}:\n  game {}\n  ours {}\n from {x} {y} {z}",
        count[0],
        count[1],
        row(theirs),
        row(ours),
    ))
}
