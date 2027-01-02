//! The colours that blocks take from the biomes around them.

use super::climate::{self, Climate};
use super::know::{Known, Tint};
use super::parts::{NONE, Now};
use super::read::Values;
use crate::args;
use crate::jvm::{Done, Env, Failed, Kept};
use axial_land::{AROUND, BiomeBlend, Biomes, Palette, ROW, WIDE};
use jni_sys::{JNIEnv, jint, jobject};
use std::cell::Cell;
use std::ffi::c_void;

/// Where the blocks before, in and behind a section lie in their chunks, where they go, and how
/// many they are.
pub const PARTS: [(usize, usize, usize); 3] = [
    (16 - AROUND, 0, AROUND),
    (0, AROUND, 16),
    (0, 16 + AROUND, AROUND),
];

/// Stands for the land in front of a colour function, to see what it asks.
pub struct Probe {
    object: Kept,
}

/// The one question that it heard: for which kind of colour, and where.
#[derive(Clone, Copy)]
struct Heard {
    resolver: jobject,
    place: [i32; 3],
}

thread_local! {
    static ANSWER: Cell<u32> = const { Cell::new(0) };
    static HEARD: Cell<Option<Heard>> = const { Cell::new(None) };
}

unsafe extern "system" fn heard(
    env: *mut JNIEnv,
    _: jobject,
    place: jobject,
    resolver: jobject,
) -> jint {
    let now = Now::new(Env(env));
    let at = |name| now.int(place, name, &[]).unwrap_or(i32::MIN);
    HEARD.set(Some(Heard {
        resolver: now.env.keep(resolver).0,
        place: [at("Vec3i.getX"), at("Vec3i.getY"), at("Vec3i.getZ")],
    }));
    ANSWER.get() as jint
}

impl Probe {
    /// Any object of the game tells where its classes come from.
    pub fn new(now: Now, near: jobject) -> Done<Self> {
        let asked = [("BlockAndTintGetter.getBlockTint", 2, heard as *mut c_void)];
        let object = now.stand_in("axial/Probe", "BlockAndTintGetter", &asked, near)?;
        Ok(Self { object })
    }

    pub fn end(&self, now: Now) {
        now.env.give_back(&self.object);
    }

    /// Finds out what a colour function does by what it asks. `color` calls it with this land and
    /// a place.
    pub fn listen(
        &self,
        now: Now,
        number: &mut dyn FnMut(jobject) -> Done<u8>,
        color: &dyn Fn(jobject, jobject) -> Done<u32>,
    ) -> Done<Tint> {
        let mut found: Option<Tint> = None;
        for i in 0..16 {
            // Far from each other, and low as well as high.
            let place = [i * 1237 - 9000, (i * 53) % 300 - 40, 7000 - i * 919];
            let answer = 0x5A_3C69 ^ (i as u32 * 0x01_0703);
            ANSWER.set(answer);
            HEARD.set(None);
            let at = now.make(
                "BlockPos",
                "int,int,int",
                args![place[0], place[1], place[2]],
            )?;
            let Ok(given) = color(self.object.0, at) else {
                // It looked at the land itself.
                return Ok(Tint::Ask);
            };
            let tint = match HEARD.take() {
                None => Tint::Fixed(given),
                Some(heard) if given == answer => {
                    let by: [i32; 3] =
                        std::array::from_fn(|i| heard.place[i].wrapping_sub(place[i]));
                    if by.iter().any(|by| by.abs() > 1) {
                        return Ok(Tint::Ask);
                    }
                    let resolver = number(heard.resolver)?;
                    now.env.give_back(&Kept(heard.resolver));
                    Tint::Blend {
                        resolver,
                        by,
                        alone: false,
                        flows: false,
                    }
                }
                Some(_) => return Ok(Tint::Ask),
            };
            if *found.get_or_insert(tint) != tint {
                return Ok(Tint::Ask);
            }
        }
        Ok(found.unwrap_or(Tint::Ask))
    }
}

/// How the land blends its biomes.
pub fn blend(now: Now, level: jobject) -> Done<BiomeBlend> {
    if now.old() {
        return Ok(climate::BLEND);
    }
    let game = now.get(NONE, "Minecraft.instance")?;
    let options = now.get(game, "Minecraft.options")?;
    let radius = if now.has("OptionInstance") {
        let option = now.object(options, "Options.biomeBlendRadius", &[])?;
        let number = now.object(option, "OptionInstance.get", &[])?;
        now.int(number, "java/lang/Integer.intValue", &[])?
    } else {
        now.get_int(options, "Options.biomeBlendRadius")?
    };
    let flat = "FuzzyOffsetConstantColumnBiomeZoomer";
    let mut blend = BiomeBlend {
        radius,
        seed: 0,
        flat: false,
        opaque: now.has("BlockStateModelSet"),
        twice: false,
    };
    // The newest game has no crooked borders.
    if now.has("Level.getBiomeManager") {
        let manager = now.object(level, "Level.getBiomeManager", &[])?;
        blend.seed = now
            .env
            .get_long(manager, now.field("BiomeManager.biomeZoomSeed")?)?;
        blend.flat =
            now.has(flat) && now.exactly(now.get(manager, "BiomeManager.zoomer")?, flat)?;
    }
    Ok(blend)
}

/// How a biome gets a kind of colour.
#[derive(Clone, Copy, Debug)]
pub enum Hue {
    /// It is the same everywhere.
    Even(u32),
    Climate(Climate),
    /// Only the biome itself knows, at every place again.
    Asked,
}

/// The same for the games from 1.14 on.
pub fn hue(now: Now, resolver: jobject, biome: jobject) -> Done<Hue> {
    let known = |name| Ok(now.has(name) && now.env.same(resolver, now.get(NONE, name)?));
    let fixed = known("BiomeColors.FOLIAGE_COLOR_RESOLVER")?
        || known("BiomeColors.WATER_COLOR_RESOLVER")?
        || known("BiomeColors.DRY_FOLIAGE_COLOR_RESOLVER")?
        || known("BiomeColors.GRASS_COLOR_RESOLVER")? && {
            let effects = now.get(biome, "Biome.specialEffects")?;
            let kind = now.get(effects, "BiomeSpecialEffects.grassColorModifier")?;
            let none = now.get(NONE, "BiomeSpecialEffects$GrassColorModifier.NONE")?;
            let dark = now.get(NONE, "BiomeSpecialEffects$GrassColorModifier.DARK_FOREST")?;
            now.env.same(kind, none) || now.env.same(kind, dark)
        };
    if !fixed {
        return Ok(Hue::Asked);
    }
    color_of(now, resolver, biome, [0; 3]).map(Hue::Even)
}

/// What a biome says about a place.
pub fn color_of(now: Now, resolver: jobject, biome: jobject, [x, y, z]: [i32; 3]) -> Done<u32> {
    if now.old() {
        let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
        let name = "BiomeColorHelper$ColorResolver.getColorAtPos";
        let color = now.int(resolver, name, args![biome, place])?;
        now.env.drop(place);
        return Ok(color as u32);
    }
    let about = args![biome, f64::from(x), f64::from(z)];
    now.int(resolver, "ColorResolver.getColor", about)
        .map(|color| color as u32)
}

/// Reads the biomes around a section, if all of them are there.
pub fn read(
    now: Now,
    level: jobject,
    at: [i32; 3],
    flat: bool,
    boxes: &mut Values,
    biomes: &mut Biomes,
    number: &mut dyn FnMut(jobject) -> Done<u16>,
) -> Done<bool> {
    let env = now.env;
    let low = if now.has("LevelHeightAccessor.getMinBuildHeight") {
        now.int(level, "LevelHeightAccessor.getMinBuildHeight", &[])? >> 4
    } else if now.has("LevelHeightAccessor.getMinY") {
        now.int(level, "LevelHeightAccessor.getMinY", &[])? >> 4
    } else {
        0
    };
    let mut value = |holder: jobject| biome_of(now, holder, number);
    // The newest game keeps a biome for every block.
    let exact = now.takes("LevelChunkSection.getBiome", 3);
    for column in 0..9 {
        let (x, z) = (column % 3, column / 3);
        let whole = env.within(64, || {
            let place = args![at[0] + x as i32 - 1, at[2] + z as i32 - 1];
            let chunk = now.object(level, "Level.getChunk", place)?;
            if !now.exactly(chunk, "LevelChunk")? {
                // Behind the edge of the land the game has one biome for everything.
                let beyond = [
                    "LevelReader.getUncachedNoiseBiome",
                    "LevelReader.getUncachedBiome",
                ];
                let Some(beyond) = beyond.into_iter().find(|name| now.has(name)) else {
                    return Ok(false);
                };
                if chunk.is_null() || !now.flag(chunk, "LevelChunk.isEmpty", &[])? {
                    return Ok(false);
                }
                let biome = value(now.object(level, beyond, args![0, 0, 0])?)?;
                if exact {
                    let ((_, to_x, wide), (_, to_z, deep)) = (PARTS[x], PARTS[z]);
                    for (at, row) in biomes.blocks().chunks_exact_mut(ROW).enumerate() {
                        if (to_z..to_z + deep).contains(&(at % ROW)) {
                            row[to_x..to_x + wide].fill(biome);
                        }
                    }
                } else {
                    (0..WIDE).for_each(|y| put(biomes, [x, y, z], &[biome; 16]));
                }
                return Ok(true);
            }
            if now.has("ChunkBiomeContainer") {
                column_before(now, chunk, [x, z], at[1], flat, biomes, &mut value)?;
                return Ok(true);
            }
            let sections = now.get(chunk, "ChunkAccess.sections")?;
            let count = env.length(sections)? as i32;
            let container = |section: i32| {
                let section = env.item(sections, section as usize)?;
                now.get(section, "LevelChunkSection.biomes")
            };
            if exact {
                for near in -1..=1 {
                    let section = at[1] - low + near;
                    let there = section.clamp(0, count - 1);
                    boxes.read(now, container(there)?, 4096, &mut value)?;
                    // Above and below the land lie the biomes of its last rows.
                    let row = |y| match section - there {
                        0 => y,
                        ..0 => 0,
                        _ => 15,
                    };
                    put_blocks(biomes, [x, (near + 1) as usize, z], row, &boxes.values);
                }
                return Ok(true);
            }
            let mut last = i32::MIN;
            for y in 0..WIDE {
                let quarter = (at[1] - low) * 4 + y as i32 - 4;
                let quarter = quarter.clamp(0, count * 4 - 1);
                if quarter >> 2 != last {
                    last = quarter >> 2;
                    boxes.read(now, container(last)?, 64, &mut value)?;
                }
                let row = (quarter & 3) as usize * 16;
                put(biomes, [x, y, z], &boxes.values[row..row + 16]);
            }
            Ok(true)
        })?;
        if !whole {
            return Ok(false);
        }
    }
    if exact {
        biomes.settle_blocks();
    } else {
        biomes.settle();
    }
    Ok(true)
}

/// The number of a biome, which later games keep in a holder.
pub fn biome_of(
    now: Now,
    holder: jobject,
    number: &mut dyn FnMut(jobject) -> Done<u16>,
) -> Done<u16> {
    if !now.has("Holder") {
        return number(holder);
    }
    let biome = now.object(holder, "Holder.value", &[])?;
    let found = number(biome);
    now.env.drop(biome);
    found
}

/// Lays the biomes of the blocks of one section where they belong. `row` says from which of its
/// rows they come.
pub fn put_blocks(
    biomes: &mut Biomes,
    [x, y, z]: [usize; 3],
    row: impl Fn(usize) -> usize,
    values: &[u16],
) {
    let ((from_x, to_x, wide), (from_z, to_z, deep)) = (PARTS[x], PARTS[z]);
    // Only one row of the sections above and below counts.
    let (first, to_y, high) = [(15, 0, 1), (0, 1, 16), (0, 17, 1)][y];
    for y in 0..high {
        for z in 0..deep {
            let from = (row(first + y) * 16 + from_z + z) * 16 + from_x;
            let to = ((to_y + y) * ROW + to_z + z) * ROW + to_x;
            biomes.blocks()[to..to + wide].copy_from_slice(&values[from..from + wide]);
        }
    }
}

/// Lays one layer of a chunk where it belongs.
pub fn put(biomes: &mut Biomes, [x, y, z]: [usize; 3], row: &[u16]) {
    for (i, part) in row.chunks_exact(4).enumerate() {
        let to = (y * WIDE + z * 4 + i) * WIDE + x * 4;
        biomes.cells[to..to + 4].copy_from_slice(part);
    }
}

/// Before 1.18 a chunk keeps its biomes in one list.
fn column_before(
    now: Now,
    chunk: jobject,
    [x, z]: [usize; 2],
    height: i32,
    flat: bool,
    biomes: &mut Biomes,
    number: &mut dyn FnMut(jobject) -> Done<u16>,
) -> Done {
    let container = now.get(chunk, "LevelChunk.biomes")?;
    let all = now.get(container, "ChunkBiomeContainer.biomes")?;
    let mut last = usize::MAX;
    let mut row = [0; 16];
    for y in 0..WIDE {
        let from = if flat {
            0
        } else {
            (height * 4 + y as i32 - 4).clamp(0, 63) as usize
        };
        if from != last {
            last = from;
            for (i, to) in row.iter_mut().enumerate() {
                let biome = now.env.item(all, from * 16 + i)?;
                *to = number(biome)?;
                now.env.drop(biome);
            }
        }
        put(biomes, [x, y, z], &row);
    }
    Ok(())
}

/// Colours that differ from place to place, as they were asked for last.
pub struct Places {
    colors: Box<[(u64, i32, u32); 1024]>,
    /// How much colder a column is, in old games.
    noise: Box<[(u64, f32); 1024]>,
}

impl Default for Places {
    fn default() -> Self {
        let colors = vec![(u64::MAX, 0, 0); 1024].into_boxed_slice();
        let noise = vec![(u64::MAX, 0.0); 1024].into_boxed_slice();
        Self {
            colors: colors.try_into().expect("as many"),
            noise: noise.try_into().expect("as many"),
        }
    }
}

impl Places {
    pub fn forget(&mut self) {
        self.colors.fill((u64::MAX, 0, 0));
        self.noise.fill((u64::MAX, 0.0));
    }
}

impl Colors<'_> {
    fn climate(&mut self, climate: &Climate, [x, y, z]: [i32; 3]) -> u32 {
        let Some(climates) = &self.known.climates else {
            return 0;
        };
        let key = u64::from(x as u32) << 32 | u64::from(z as u32);
        let slot = &mut self.places.noise[(x as usize & 31) << 5 | z as usize & 31];
        if slot.0 != key {
            match climates.noise(self.now, x, z) {
                Ok(noise) => *slot = (key, noise),
                Err(why) => {
                    self.failed.get_or_insert(why);
                }
            }
        }
        climates.color(climate, y, slot.1)
    }
}

/// The colours of one kind in all biomes.
pub struct Colors<'a> {
    pub now: Now,
    pub known: &'a Known,
    pub resolver: u8,
    pub places: &'a mut Places,
    pub failed: Option<Failed>,
}

impl Palette for Colors<'_> {
    fn number(&self) -> u8 {
        self.resolver
    }

    fn even(&mut self, biome: u16) -> Option<u32> {
        match self.known.hues[self.resolver as usize][biome as usize] {
            Hue::Even(color) => Some(color),
            _ => None,
        }
    }

    fn at(&mut self, biome: u16, [x, y, z]: [i32; 3]) -> u32 {
        if let Hue::Climate(climate) = &self.known.hues[self.resolver as usize][biome as usize] {
            return self.climate(climate, [x, y, z]);
        }
        // No two places around one section share a key, and the whole world has room in it.
        let key = (x as u64 & 0xFF_FFFF)
            | (z as u64 & 0xFF_FFFF) << 24
            | u64::from(biome & 0xFFF) << 48
            | u64::from(self.resolver & 15) << 60;
        let slot = (x as usize & 31) << 5 | z as usize & 31;
        // Only old games ask for the height.
        let (known, height, color) = self.places.colors[slot];
        if known == key && (height == y || !self.now.old()) {
            return color;
        }
        let resolver = self.known.resolvers[self.resolver as usize].0;
        let biome = self.known.biomes[biome as usize].0;
        match color_of(self.now, resolver, biome, [x, y, z]) {
            Ok(color) => {
                self.places.colors[slot] = (key, y, color);
                color
            }
            Err(why) => {
                self.failed.get_or_insert(why);
                0
            }
        }
    }
}
