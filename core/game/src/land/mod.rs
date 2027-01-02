//! Puts the land engine where the game builds its sections.

mod climate;
pub(crate) mod give;
pub mod guests;
pub(crate) mod know;
mod old;
mod own;
pub(crate) mod parts;
mod read;
pub(crate) mod sodium;
mod tint;

pub use parts::JAVA;

use crate::class::{Change, original};
use crate::jvm::{Done, Env, Failed, Method};
use crate::names::{Member, Names};
use crate::{Native, args, game, say};
use axial_land::{Biomes, Builder, Land, Mesh, Section};
use give::{Job, Made, chunk};
use jni_sys::{JNIEnv, jfloat, jobject, jvalue};
use know::{Ground, Known, Tint};
use own::Own;
use parts::{BIOME, NONE, Now, STATE, read as lock, write as lock_all};
use read::{Copy, Values};
use sodium::sodium;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashSet;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, RwLock};
use tint::{Colors, Places};

/// What is known about the blocks that the game shows now.
static KNOWN: RwLock<Option<Known>> = RwLock::new(None);

/// The memory of one thread that builds sections.
#[derive(Default)]
struct Desk {
    copy: Copy,
    builder: Builder,
    mesh: Mesh,
    biomes: Biomes,
    boxes: Values,
    places: Places,
    own: Own,
    round: u16,
}

thread_local! {
    static DESK: RefCell<Desk> = RefCell::default();
}

#[cfg(feature = "check")]
thread_local! {
    /// How long the last section took: reading, building and handing over.
    pub(crate) static SPENT: std::cell::Cell<[u32; 3]> = const { std::cell::Cell::new([0; 3]) };
    /// How often the game was asked about a side and about a colour.
    pub(crate) static ASKED: std::cell::Cell<[u32; 2]> = const { std::cell::Cell::new([0; 2]) };
}

/// Notes how long a part of the work took.
#[cfg(feature = "check")]
fn spent(part: usize, since: &mut u64) {
    let now = crate::check::clock();
    let mut all = SPENT.get();
    all[part] += (now - *since) as u32;
    SPENT.set(all);
    *since = now;
}

const LATE: &str = "SectionCompiler.compile";
const OLDEST: &str = "RenderChunk.rebuildChunk";
const EARLY: &str = "ChunkRenderDispatcher$RenderChunk$RebuildTask.compile";

/// The first places of the last copy that are not what the region of the game says.
#[cfg(feature = "check")]
pub(crate) fn unlike(now: Now, job: &Job) -> Done<String> {
    let mut all = String::new();
    DESK.with_borrow(|desk| {
        let known = lock(&KNOWN);
        let known = known
            .as_ref()
            .ok_or_else(|| Failed("nothing known".into()))?;
        let mut count = 0;
        for at in 0..axial_land::CELLS {
            let near = [at % 20, at / 400, at / 20 % 20].map(|i| i as i32 - 2);
            let [x, y, z]: [i32; 3] = std::array::from_fn(|i| job.at[i] * 16 + near[i]);
            now.env.within(8, || {
                let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
                let state =
                    now.object(job.land(now)?, "BlockGetter.getBlockState", args![place])?;
                let met = known.met.get(desk.copy.cells[at] as usize);
                let own = met.map_or(NONE, |met| met.state.0);
                if !now.env.same(state, own) {
                    count += 1;
                    if count < 4 {
                        let (own, game) = (now.env.name(own)?, now.env.name(state)?);
                        all += &format!("\n  0 0 copy at {near:?} has {own}, not {game}");
                    }
                }
                Ok(())
            })?;
        }
        all += &format!("\n  0 0 copy has {count} other blocks");
        Ok(())
    })?;
    Ok(all)
}

/// Empties the memory of the game for colours. A thread keeps its last chunk until it needs another.
#[cfg(feature = "check")]
pub(crate) fn forget_colors(now: Now, level: jobject) -> Done {
    now.run(level, "ClientLevel.clearTintCaches", &[])?;
    let known = lock(&KNOWN);
    let far = now.make("BlockPos", "int,int,int", args![1 << 24, 64, 1 << 24])?;
    for resolver in known.iter().flat_map(|known| &known.resolvers) {
        now.int(level, "ClientLevel.getBlockTint", args![far, resolver.0])?;
    }
    Ok(())
}

/// A class, what changes in it and the code for that.
pub type Changed = (Cow<'static, str>, Change, Option<Native>);

/// What has to change in the classes of this game.
pub fn changes(names: &Names) -> Vec<Changed> {
    let mut all = Vec::new();
    let mut take = |class: &'static str, member: Option<&Member>, code| {
        let Some(member) = member else { return };
        let (name, kind) = (member.name.clone(), member.form());
        let change = Change::Take {
            name: name.clone(),
            kind: kind.clone(),
        };
        all.push((class.into(), change, Some(Native { name, kind, code })));
    };
    if names.has("RenderGlobal") {
        take(
            "RenderChunk",
            names.method_of(OLDEST, 4),
            redo as *mut c_void,
        );
    } else if names.has("SectionCompiler") {
        // NeoForge hands the shapes that mods add to every section along.
        match names.method_of(LATE, 5) {
            Some(more) => take("SectionCompiler", Some(more), compile_more as *mut c_void),
            None => take(
                "SectionCompiler",
                names.method_of(LATE, 4),
                compile as *mut c_void,
            ),
        }
    } else {
        let class = "ChunkRenderDispatcher$RenderChunk$RebuildTask";
        take(class, names.method_of(EARLY, 4), rebuild as *mut c_void);
        take(class, names.method_of(EARLY, 5), refill as *mut c_void);
    }
    if !all.is_empty() {
        all.push(("BlockState".into(), Change::Number, None));
        all.push(("Biome".into(), Change::Number, None));
    }
    all.extend(sodium::changes(names));
    all
}

unsafe extern "system" fn compile(
    env: *mut JNIEnv,
    this: jobject,
    section: jobject,
    region: jobject,
    sorting: jobject,
    pack: jobject,
) -> jobject {
    let now = Now::new(Env(env));
    let job = || section_job(now, this, section, region, sorting, pack);
    let given = args![section, region, sorting, pack];
    answer(now, this, &|| old_way(now, LATE, 4), given, job)
}

unsafe extern "system" fn compile_more(
    env: *mut JNIEnv,
    this: jobject,
    section: jobject,
    region: jobject,
    sorting: jobject,
    pack: jobject,
    more: jobject,
) -> jobject {
    let now = Now::new(Env(env));
    let job = || {
        if now.int(more, "java/util/Collection.size", &[])? > 0 {
            return Ok(None);
        }
        section_job(now, this, section, region, sorting, pack)
    };
    let given = args![section, region, sorting, pack, more];
    answer(now, this, &|| old_way(now, LATE, 5), given, job)
}

fn section_job(
    now: Now,
    this: jobject,
    section: jobject,
    region: jobject,
    sorting: jobject,
    pack: jobject,
) -> Done<Option<Job>> {
    // What is known belongs to Sodium where that draws the land.
    if sodium::version(now).is_some() {
        return Ok(None);
    }
    let at = |name| now.int(section, name, &[]).map(|block| block >> 4);
    Ok(Some(Job {
        this,
        region,
        at: [
            at("SectionPos.minBlockX")?,
            at("SectionPos.minBlockY")?,
            at("SectionPos.minBlockZ")?,
        ],
        sorting,
        eye: [0.0; 3],
        result: NONE,
        pack,
        sodium: None,
    }))
}

unsafe extern "system" fn rebuild(
    env: *mut JNIEnv,
    this: jobject,
    x: jfloat,
    y: jfloat,
    z: jfloat,
    pack: jobject,
) -> jobject {
    let now = Now::new(Env(env));
    let job = || chunk_job(now, this, [x, y, z], NONE, pack);
    let given = args![x, y, z, pack];
    answer(now, this, &|| old_way(now, EARLY, 4), given, job)
}

unsafe extern "system" fn refill(
    env: *mut JNIEnv,
    this: jobject,
    x: jfloat,
    y: jfloat,
    z: jfloat,
    result: jobject,
    pack: jobject,
) -> jobject {
    let now = Now::new(Env(env));
    let job = || chunk_job(now, this, [x, y, z], result, pack);
    let given = args![x, y, z, result, pack];
    answer(now, this, &|| old_way(now, EARLY, 5), given, job)
}

unsafe extern "system" fn redo(
    env: *mut JNIEnv,
    this: jobject,
    x: jfloat,
    y: jfloat,
    z: jfloat,
    task: jobject,
) {
    let now = Now::new(Env(env));
    let job = || old::job(now, this, [x, y, z], task);
    let given = args![x, y, z, task];
    answer(now, this, &|| old_way(now, OLDEST, 4), given, job);
}

const REGION: &str = "ChunkRenderDispatcher$RenderChunk$RebuildTask.region";

fn chunk_job(
    now: Now,
    this: jobject,
    eye: [f32; 3],
    result: jobject,
    pack: jobject,
) -> Done<Option<Job>> {
    let region = now.get(this, REGION)?;
    if region.is_null() || sodium::version(now).is_some() {
        return Ok(None);
    }
    let origin = now.get(
        chunk(now, this)?,
        "ChunkRenderDispatcher$RenderChunk.origin",
    )?;
    let at = |name| now.int(origin, name, &[]).map(|block| block >> 4);
    Ok(Some(Job {
        this,
        region,
        at: [at("Vec3i.getX")?, at("Vec3i.getY")?, at("Vec3i.getZ")?],
        sorting: NONE,
        eye,
        result,
        pack,
        sodium: None,
    }))
}

/// Builds a section, or has the game do it if something about it is not as expected.
fn answer(
    now: Now,
    this: jobject,
    way: &dyn Fn() -> Done<Method>,
    given: &[jvalue],
    job: impl FnOnce() -> Done<Option<Job>>,
) -> jobject {
    let itself = || match way() {
        Ok(method) => now.env.pass(this, method, given),
        Err(why) => {
            say(&why.0);
            NONE
        }
    };
    if game().guest.get().is_some() {
        return itself();
    }
    let made = catch_unwind(AssertUnwindSafe(|| {
        now.env.open(64)?;
        let made = job().and_then(|job| match job {
            #[cfg(feature = "check")]
            Some(job) => crate::check::build(now, &job, &itself),
            #[cfg(not(feature = "check"))]
            Some(job) => build(now, &job),
            None => Ok(NONE),
        });
        let kept = now.env.close(*made.as_ref().unwrap_or(&NONE));
        made.map(|_| kept)
    }));
    match made {
        Ok(Ok(made)) if !made.is_null() => made,
        Ok(Ok(_)) => itself(),
        Ok(Err(why)) => {
            once(&why.0);
            itself()
        }
        Err(_) => {
            once("the land engine gave up");
            itself()
        }
    }
}

/// The code of the game under its other name.
fn old_way(now: Now, name: &'static str, takes: usize) -> Done<Method> {
    static WAY: RwLock<Option<Method>> = RwLock::new(None);
    if let Some(way) = *lock(&WAY) {
        return Ok(way);
    }
    let member = now.names.method_of(name, takes);
    let member = member.ok_or_else(|| Failed(format!("no {name}")))?;
    let class = now.class(name.rsplit_once('.').map_or(name, |(class, _)| class))?;
    let way = now
        .env
        .method(class, &original(&member.name), &member.form())?;
    *lock_all(&WAY) = Some(way);
    Ok(way)
}

/// Says something only the first time.
pub(crate) fn once(why: &str) {
    static SAID: Mutex<Option<HashSet<String>>> = Mutex::new(None);
    let mut said = SAID.lock().unwrap_or_else(|held| held.into_inner());
    let said = said.get_or_insert_default();
    if said.len() < 100 && said.insert(why.to_owned()) {
        say(&format!("the game builds it itself: {why}"));
    }
}

pub(crate) fn level(now: Now, region: jobject) -> Done<jobject> {
    let level = if let Some(version) = sodium::version(now) {
        sodium::level(version)
    } else if now.old() {
        "ChunkCache.world"
    } else if now.has("RenderSectionRegion") {
        "RenderSectionRegion.level"
    } else {
        "RenderChunkRegion.level"
    };
    now.get(region, level)
}

/// Builds one section from the land to what the game draws.
pub(crate) fn build(now: Now, job: &Job) -> Done<jobject> {
    DESK.with_borrow_mut(|desk| {
        let level = level(now, job.region)?;
        // What knows the models, and with Sodium the colours.
        let by = job.sodium.map_or(job.this, |asked| asked.cache);
        let ground = Ground::new(now, level, by)?;
        // Another thread may find out in between that the models are new.
        for _ in 0..4 {
            let round = settle(now, &ground, by)?;
            if desk.round != round {
                desk.round = round;
                desk.copy.forget();
                desk.builder.forget();
                desk.places.forget();
            }
            let mut number = |state| numbered(now, state, STATE, round);
            #[cfg(feature = "check")]
            let mut since = crate::check::clock();
            if let Some(asked) = &job.sodium {
                asked.read(now, &mut desk.copy, &mut number)?;
            } else if now.old() {
                old::read(now, &mut desk.copy, job.region, job.at, &mut number)?;
            } else {
                desk.copy.read(now, job.region, job.at, &mut number)?;
            }
            if now.old() && !as_drawn(now, job, desk, round)? {
                continue;
            }
            #[cfg(feature = "check")]
            spent(0, &mut since);
            if !own::vary(now, job, &mut desk.copy, round)?
                || !own::read(now, job, &desk.copy, round, &mut desk.own)?
            {
                continue;
            }
            let tinted = biomes_around(now, level, job, desk, round);
            let known = lock(&KNOWN);
            if let Some(known) = known.as_ref().filter(|known| known.round == round) {
                return finish(now, job, known, desk, tinted);
            }
        }
        Err(Failed("the models change all the time".into()))
    })
}

/// Puts blocks and light as they are drawn in place of what the land keeps, unless the models are
/// new.
fn as_drawn(now: Now, job: &Job, desk: &mut Desk, round: u16) -> Done<bool> {
    let drawn = {
        let known = lock(&KNOWN);
        let Some(known) = known.as_ref().filter(|known| known.round == round) else {
            return Ok(false);
        };
        old::borrow(known, &mut desk.copy);
        old::actual(now, known, &desk.copy, job)?
    };
    for (at, state) in drawn {
        desk.copy.cells[at] = numbered(now, state, STATE, round)?;
        now.env.drop(state);
    }
    Ok(true)
}

/// Makes sure that what is known belongs to this land, and says which round of it that is.
fn settle(now: Now, ground: &Ground, compiler: jobject) -> Done<u16> {
    if let Some(known) = &*lock(&KNOWN)
        && known.fits(now, ground)
    {
        return Ok(known.round);
    }
    let mut known = lock_all(&KNOWN);
    let last = known.as_ref().map_or(0, |known| known.round);
    if let Some(known) = &*known
        && known.fits(now, ground)
    {
        return Ok(last);
    }
    let round = last % (u16::MAX - 1) + 1;
    let new = Known::new(now, ground, compiler, round)?;
    if let Some(old) = known.replace(new) {
        old.end(now);
    }
    Ok(round)
}

/// The number of a state or a biome, which it carries itself once it has one.
fn numbered(now: Now, object: jobject, field: &'static str, round: u16) -> Done<u16> {
    let number = now.env.get_int(object, now.field(field)?)? as u32;
    if number >> 16 == u32::from(round) {
        return Ok(number as u16);
    }
    learn(now, object, field, round)
}

/// Learns what no thread has met before. Zero is a number in no round.
#[cold]
fn learn(now: Now, object: jobject, field: &'static str, round: u16) -> Done<u16> {
    let mut known = lock_all(&KNOWN);
    let Some(known) = known.as_mut().filter(|known| known.round == round) else {
        // The models have changed, and this section starts again.
        return Ok(0);
    };
    let place = now.field(field)?;
    let found = now.env.get_int(object, place)? as u32;
    if found >> 16 == u32::from(round) {
        return Ok(found as u16);
    }
    let number = if field == STATE {
        known.learn(now, object)?
    } else {
        known.learn_biome(now, object)?
    };
    let whole = u32::from(round) << 16 | u32::from(number);
    now.env.set_int(object, place, whole as i32)?;
    Ok(number)
}

/// Reads the biomes if a block of the section takes a colour from them.
fn biomes_around(now: Now, level: jobject, job: &Job, desk: &mut Desk, round: u16) -> bool {
    let flat = {
        let known = lock(&KNOWN);
        let Some(known) = known.as_ref().filter(|known| known.round == round) else {
            return false;
        };
        let Some(blend) = &known.blend else {
            return false;
        };
        let tinted = desk
            .copy
            .cells
            .iter()
            .any(|&cell| known.met[cell as usize].blends);
        if !tinted {
            return false;
        }
        blend.flat
    };
    let mut number = |biome| numbered(now, biome, BIOME, round);
    let (boxes, biomes) = (&mut desk.boxes, &mut desk.biomes);
    let read = if let Some(asked) = &job.sodium {
        asked.read_biomes(now, boxes, biomes, &mut number)
    } else if now.old() {
        climate::read(now, job.region, biomes, &mut number)
    } else {
        tint::read(now, level, job.at, flat, boxes, biomes, &mut number)
    };
    read.unwrap_or_else(|why| {
        once(&why.0);
        false
    })
}

fn finish(now: Now, job: &Job, known: &Known, desk: &mut Desk, tinted: bool) -> Done<jobject> {
    let origin = job.at.map(|at| at * 16);
    let cells = &desk.copy.cells;
    let section = Section {
        origin,
        cells,
        light: &desk.copy.light,
        named: job.sodium.map_or(0, |asked| asked.named),
    };
    #[cfg(feature = "check")]
    let mut since = crate::check::clock();
    let mut entities = Vec::new();
    for z in 0..16 {
        for y in 0..16 {
            for x in 0..16 {
                let met = &known.met[cells[axial_land::cell(x, y, z)] as usize];
                if met.foreign {
                    return Err(Failed(format!(
                        "{} has its own shape",
                        now.env.name(met.state.0)?
                    )));
                }
                if met.entity {
                    let place = [x, y, z].map(|i| i as i32);
                    let place = std::array::from_fn(|i| origin[i] + place[i]);
                    let entity = entity(now, job, place)?;
                    if !entity.is_null() {
                        entities.push(entity);
                    }
                }
            }
        }
    }
    let mut ask = Ask {
        now,
        known,
        job,
        origin,
        cells,
        biomes: tinted.then_some(&mut desk.biomes),
        places: &mut desk.places,
        own: &desk.own,
        failed: None,
    };
    desk.builder
        .build(&known.catalog, &section, &mut ask, &mut desk.mesh);
    if let Some(why) = ask.failed {
        return Err(why);
    }
    #[cfg(feature = "check")]
    spent(1, &mut since);
    let made = Made {
        known,
        mesh: &desk.mesh,
        entities: &entities,
    }
    .give(now, job);
    #[cfg(feature = "check")]
    spent(2, &mut since);
    made
}

fn entity(now: Now, job: &Job, [x, y, z]: [i32; 3]) -> Done<jobject> {
    if let Some(asked) = &job.sodium {
        return asked.entity(now, [x, y, z]);
    }
    let region = job.region;
    let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
    let found = if now.takes("ChunkCache.getTileEntity", 2) {
        let check = now.get(NONE, "Chunk$EnumCreateEntityType.CHECK")?;
        now.object(region, "ChunkCache.getTileEntity", args![place, check])
    } else if now.old() {
        now.object(region, "ChunkCache.getTileEntity", args![place])
    } else if now.has("RenderSectionRegion") {
        now.object(region, "RenderSectionRegion.getBlockEntity", args![place])
    } else if now.takes("RenderChunkRegion.getBlockEntity", 2) {
        let check = now.get(NONE, "LevelChunk$EntityCreationType.CHECK")?;
        now.object(
            region,
            "RenderChunkRegion.getBlockEntity",
            args![place, check],
        )
    } else {
        now.object(region, "RenderChunkRegion.getBlockEntity", args![place])
    };
    now.env.drop(place);
    found
}

/// Answers the questions of the engine with the code of the game.
struct Ask<'a> {
    now: Now,
    known: &'a Known,
    job: &'a Job,
    origin: [i32; 3],
    cells: &'a [u16; axial_land::CELLS],
    /// Those around the section, if they could be read.
    biomes: Option<&'a mut Biomes>,
    places: &'a mut Places,
    own: &'a Own,
    failed: Option<Failed>,
}

impl Ask<'_> {
    fn place(&self, [x, y, z]: [i32; 3]) -> Done<jobject> {
        let [ox, oy, oz] = self.origin;
        let place = args![ox + x, oy + y, oz + z];
        self.now.make("BlockPos", "int,int,int", place)
    }

    /// A colour that the game doesn't have to be asked for.
    fn own_color(
        &mut self,
        [x, y, z]: [usize; 3],
        index: Option<u32>,
        near: [i32; 3],
    ) -> Option<u32> {
        let met = &self.known.met[self.cells[axial_land::cell(x, y, z)] as usize];
        let (_, tint) = met.tints.iter().find(|(known, _)| *known == index)?;
        let (resolver, by, alone) = match *tint {
            Tint::Fixed(color) => return Some(color),
            Tint::Ask => return None,
            Tint::Blend {
                resolver,
                by,
                alone,
                ..
            } => (resolver, by, alone),
        };
        let mut colors = Colors {
            now: self.now,
            known: self.known,
            resolver,
            places: self.places,
            failed: None,
        };
        let place = [x as i32, y as i32, z as i32];
        let place = std::array::from_fn(|i| place[i] + by[i] + near[i]);
        let mut blend = self.known.blend?;
        if alone {
            blend.radius = 0;
        }
        let biomes = self.biomes.as_mut()?;
        let color = biomes.tint(&blend, self.origin, place, &mut colors);
        if colors.failed.is_some() {
            return None;
        }
        #[cfg(feature = "check")]
        if crate::game().checks
            && !self.now.old()
            && self.job.sodium.is_none()
            && let Some(color) = color
        {
            crate::check::color(
                self.now,
                self.job.region,
                (self.known, resolver),
                place,
                self.origin,
                color,
            );
        }
        color
    }

    /// Runs a question and forgets what it needed.
    fn ask<T>(&mut self, other: T, question: impl FnOnce(&Self) -> Done<T>) -> T {
        let answer = self.now.env.within(8, || question(self));
        answer.unwrap_or_else(|why| {
            self.failed.get_or_insert(why);
            other
        })
    }
}

impl Land for Ask<'_> {
    fn own(&mut self, [x, y, z]: [usize; 3], parts: &mut Vec<u32>) {
        let cell = axial_land::cell(x, y, z);
        let own = self.own.iter().find(|(at, _)| *at == cell);
        parts.extend(own.into_iter().flat_map(|(_, parts)| parts));
    }

    fn seen(&mut self, place: [usize; 3], side: usize) -> bool {
        #[cfg(feature = "check")]
        ASKED.set([ASKED.get()[0] + 1, ASKED.get()[1]]);
        self.ask(true, |ask| {
            const BY: [[i32; 3]; 6] = [
                [0, -1, 0],
                [0, 1, 0],
                [0, 0, -1],
                [0, 0, 1],
                [-1, 0, 0],
                [1, 0, 0],
            ];
            let near = place.map(|i| i as i32);
            let next: [i32; 3] = std::array::from_fn(|i| near[i] + BY[side][i]);
            let state =
                |[x, y, z]: [i32; 3]| ask.cells[(((y + 2) * 20 + z + 2) * 20 + x + 2) as usize];
            let places = [ask.place(near)?, ask.place(next)?];
            let states = [state(near), state(next)];
            ask.known
                .seen(ask.now, ask.job.land(ask.now)?, states, places, side)
        })
    }

    fn flows(&mut self, [x, y, z]: [usize; 3], index: Option<u32>) -> bool {
        let met = &self.known.met[self.cells[axial_land::cell(x, y, z)] as usize];
        let mut tints = met.tints.iter();
        tints
            .any(|(known, tint)| *known == index && matches!(tint, Tint::Blend { flows: true, .. }))
    }

    fn color(&mut self, place: [usize; 3], index: Option<u32>) -> u32 {
        self.color_near(place, index, [0; 3])
    }

    fn color_near(&mut self, place: [usize; 3], index: Option<u32>, near: [i32; 3]) -> u32 {
        if let Some(color) = self.own_color(place, index, near) {
            return color;
        }
        #[cfg(feature = "check")]
        ASKED.set([ASKED.get()[0], ASKED.get()[1] + 1]);
        self.ask(u32::MAX, |ask| {
            let state = ask.cells[axial_land::cell(place[0], place[1], place[2])];
            let place = std::array::from_fn(|i| place[i] as i32 + near[i]);
            let place = ask.place(place)?;
            ask.known
                .color(ask.now, ask.job.land(ask.now)?, state, place, index)
        })
    }
}
