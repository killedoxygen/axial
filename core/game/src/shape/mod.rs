//! Puts the terrain engine where the game makes the shape of new land.

pub(crate) mod give;
mod read;

use crate::class::{Change, original};
use crate::jvm::{Done, Env, Failed, Kept, Method};
use crate::land::once;
use crate::names::Names;
use crate::parts::{NONE, Now, read as lock, write as lock_all};
use crate::{Changed, Native, Work, args, game, say};
use axial_terrain::{KINDS, Workshop, World};
use jni_sys::{JNIEnv, jint, jobject};
use std::cell::RefCell;
use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, RwLock};

const FILL: &str = "NoiseBasedChunkGenerator.doFill";

/// A world that the game makes land for, and what its blocks are.
struct Known {
    /// Chance and sums of this world, and its settings. The game may throw them away.
    random: Kept,
    settings: Kept,
    cells: [i32; 2],
    /// Nothing, if the engine can't make this world.
    ready: Option<Arc<Ready>>,
}

pub(crate) struct Ready {
    pub world: World,
    blocks: [Option<Block>; KINDS],
}

/// A block that the land is made of.
struct Block {
    state: Kept,
    fluid: bool,
    /// Whether something happens to it by chance.
    ticks: bool,
    /// Whether it counts for the height of the ground, and for that of everything.
    tops: [bool; 2],
}

static WORLDS: RwLock<Vec<Known>> = RwLock::new(Vec::new());

thread_local! {
    pub(crate) static SHOP: RefCell<Workshop> = RefCell::default();
}

/// What has to change in the classes of this game.
pub fn changes(names: &Names) -> Vec<Changed> {
    let fill = names.method_of(FILL, 6).map(|member| {
        let (name, kind) = (member.name.clone(), member.form());
        let change = Change::Take {
            name: name.clone(),
            kind: kind.clone(),
        };
        let code = fill as *mut c_void;
        let native = Native { name, kind, code };
        ("NoiseBasedChunkGenerator".into(), change, Some(native))
    });
    fill.into_iter().collect()
}

/// A chunk that the game wants to have filled.
#[derive(Clone, Copy)]
pub(crate) struct Job {
    maker: jobject,
    blender: jobject,
    random: jobject,
    pub chunk: jobject,
    /// The first cell above the ground, and how many there are.
    cells: [i32; 2],
}

unsafe extern "system" fn fill(
    env: *mut JNIEnv,
    maker: jobject,
    blender: jobject,
    structures: jobject,
    random: jobject,
    chunk: jobject,
    first: jint,
    count: jint,
) -> jobject {
    let now = Now::new(Env(env));
    let given = args![blender, structures, random, chunk, first, count];
    let itself = || match old_way(now) {
        Ok(method) => now.env.pass(maker, method, given),
        Err(why) => {
            say(&why.0);
            NONE
        }
    };
    if game().guest(Work::Shape).is_some() {
        return itself();
    }
    let job = Job {
        maker,
        blender,
        random,
        chunk,
        cells: [first, count],
    };
    let made = catch_unwind(AssertUnwindSafe(|| {
        now.env.within(64, || {
            #[cfg(feature = "check")]
            let done = crate::check::shape(now, &job, &itself);
            #[cfg(not(feature = "check"))]
            let done = make(now, &job);
            done
        })
    }));
    match made {
        Ok(Ok(true)) => return chunk,
        Ok(Ok(false)) => {}
        Ok(Err(why)) => once(&why.0),
        Err(_) => once("the terrain engine gave up"),
    }
    itself()
}

/// The code of the game under its other name.
fn old_way(now: Now) -> Done<Method> {
    static WAY: RwLock<Option<Method>> = RwLock::new(None);
    if let Some(way) = *lock(&WAY) {
        return Ok(way);
    }
    let member = now.names.method_of(FILL, 6);
    let member = member.ok_or_else(|| Failed(format!("no {FILL}")))?;
    let class = now.class("NoiseBasedChunkGenerator")?;
    let way = now
        .env
        .method(class, &original(&member.name), &member.form())?;
    *lock_all(&WAY) = Some(way);
    Ok(way)
}

#[cfg(not(feature = "check"))]
/// Makes the chunk, unless it is one that the engine leaves to the game.
fn make(now: Now, job: &Job) -> Done<bool> {
    SHOP.with_borrow_mut(|shop| {
        let Some(ready) = shape(now, job, shop)? else {
            return Ok(false);
        };
        give::give(now, job, &ready, shop)?;
        Ok(true)
    })
}

/// Makes the blocks without handing them over.
pub(crate) fn shape(now: Now, job: &Job, shop: &mut Workshop) -> Done<Option<Arc<Ready>>> {
    // Land next to chunks of an older game bends towards them.
    let none = now.object(NONE, "Blender.empty", &[])?;
    if !now.env.same(job.blender, none) || !give::is_empty(now, job.chunk)? {
        return Ok(None);
    }
    let noise = now.get(job.chunk, "ChunkAccess.noiseChunk")?;
    if noise.is_null() {
        return Ok(None);
    }
    let Some(ready) = known(now, job)? else {
        return Ok(None);
    };
    let Some(ground) = read::ground(now, now.get(noise, "NoiseChunk.beardifier")?)? else {
        return Ok(None);
    };
    let place = now.get(job.chunk, "ChunkAccess.chunkPos")?;
    let at = [
        now.get_int(place, "ChunkPos.x")? * 16,
        now.get_int(place, "ChunkPos.z")? * 16,
    ];
    ready.world.make(shop, at, &ground);
    Ok(Some(ready))
}

/// The world of a chunk, which is read only once.
fn known(now: Now, job: &Job) -> Done<Option<Arc<Ready>>> {
    static READING: Mutex<()> = Mutex::new(());
    let holder = now.get(job.maker, "NoiseBasedChunkGenerator.settings")?;
    let settings = now.object(holder, "Holder.value", &[])?;
    let find = || {
        let worlds = lock(&WORLDS);
        let mut worlds = worlds.iter();
        let same = worlds.find(|known| {
            known.cells == job.cells
                && now.env.same(known.random.0, job.random)
                && now.env.same(known.settings.0, settings)
        });
        same.map(|known| known.ready.clone())
    };
    if let Some(ready) = find() {
        return Ok(ready);
    }
    let _one = READING.lock().unwrap_or_else(|held| held.into_inner());
    if let Some(ready) = find() {
        return Ok(ready);
    }
    let ready = now.env.within(4096, || read::world(now, job, settings));
    let ready = match ready {
        Ok(ready) => Some(Arc::new(ready)),
        Err(why) => {
            once(&why.0);
            None
        }
    };
    let mut worlds = lock_all(&WORLDS);
    worlds.retain(|known| {
        let there = !now.env.same(known.random.0, NONE) && !now.env.same(known.settings.0, NONE);
        if !there {
            now.env.unwatch(&known.random);
            now.env.unwatch(&known.settings);
        }
        there
    });
    worlds.push(Known {
        random: now.env.watch(job.random),
        settings: now.env.watch(settings),
        cells: job.cells,
        ready: ready.clone(),
    });
    Ok(ready)
}
