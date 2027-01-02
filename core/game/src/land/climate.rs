//! The colours of biomes in the games before 1.14, which change with temperature and height.

use super::know::{Known, Tint};
use super::parts::{NONE, Now};
use super::tint::{Hue, color_of};
use crate::args;
use crate::jvm::{Done, Kept};
use axial_land::{BiomeBlend, Biomes, LAYERS, ROW};
use jni_sys::{JNIEnv, jobject};
use std::cell::{Cell, RefCell};

/// The three kinds of colours, in the order in which [`Known`] has them.
const KINDS: [&str; 3] = [
    "BiomeColorHelper.GRASS_COLOR",
    "BiomeColorHelper.FOLIAGE_COLOR",
    "BiomeColorHelper.WATER_COLOR",
];

/// What the colours of all biomes come from.
pub struct Climates {
    tables: [Vec<u32>; 2],
    /// Makes the air warmer or colder from column to column.
    noise: Kept,
    /// Biomes whose colours are known, to find out which kind a block takes.
    samples: Vec<(Kept, [Hue; 3])>,
}

/// A colour that comes from a table by temperature and rain.
#[derive(Clone, Copy, Debug)]
pub struct Climate {
    table: u8,
    temperature: f32,
    rain: f32,
    /// Mixed with the dark green of the roofed forest.
    dark: bool,
}

/// From here on it gets colder.
const WARM: i32 = 64;

impl Climate {
    fn color(&self, climates: &Climates, y: i32, noise: f32) -> u32 {
        let temperature = if y > WARM {
            self.temperature - (noise + y as f32 - 64.0) * 0.05 / 30.0
        } else {
            self.temperature
        };
        let part = |part: f32| f64::from(part.clamp(0.0, 1.0));
        let (warm, wet) = (part(temperature), part(self.rain));
        let row = ((1.0 - wet * warm) * 255.0) as usize;
        let at = row << 8 | ((1.0 - warm) * 255.0) as usize;
        let table = &climates.tables[self.table as usize];
        let color = table.get(at).copied().unwrap_or(0xFFFF_00FF);
        if self.dark {
            (color & 0xFE_FEFE).wrapping_add(0x28_340A) >> 1
        } else {
            color
        }
    }
}

thread_local! {
    static BIOME: Cell<jobject> = const { Cell::new(NONE) };
    static HEARD: RefCell<Vec<[i32; 3]>> = const { RefCell::new(Vec::new()) };
}

/// The land with one block also has only one biome.
pub unsafe extern "system" fn heard(env: *mut JNIEnv, _: jobject, place: jobject) -> jobject {
    let now = Now::new(crate::jvm::Env(env));
    let at = |name| now.int(place, name, &[]).unwrap_or(i32::MIN);
    let place = [at("Vec3i.getX"), at("Vec3i.getY"), at("Vec3i.getZ")];
    HEARD.with_borrow_mut(|heard| heard.push(place));
    BIOME.get()
}

/// Places far from each other, the first of them low.
fn place(i: i32) -> [i32; 3] {
    let y = if i < 16 { 20 + i } else { i * 47 % 256 };
    [i * 12_347 - 90_000, y, 70_000 - i * 9_191]
}

/// Every biome is blended with those right beside it.
pub const BLEND: BiomeBlend = BiomeBlend {
    radius: 1,
    seed: 0,
    flat: false,
    opaque: false,
};

impl Climates {
    pub fn new(now: Now) -> Done<Self> {
        let table = |name| now.env.ints(now.get(NONE, name)?);
        let noise = now.get(NONE, "Biome.TEMPERATURE_NOISE")?;
        let mut all = Self {
            tables: [
                table("ColorizerGrass.grassBuffer")?,
                table("ColorizerFoliage.foliageBuffer")?,
            ],
            noise: now.env.keep(noise),
            samples: Vec::new(),
        };
        for id in 0..40 {
            now.env.within(32, || {
                let biome = now.object(NONE, "Biome.getBiome", args![id])?;
                if biome.is_null() {
                    return Ok(());
                }
                let mut hues = [Hue::Asked; 3];
                for (hue, kind) in hues.iter_mut().zip(KINDS) {
                    *hue = all.hue(now, now.get(NONE, kind)?, biome)?;
                }
                if !hues.iter().any(|hue| matches!(hue, Hue::Asked)) {
                    all.samples.push((now.env.keep(biome), hues));
                }
                Ok(())
            })?;
        }
        Ok(all)
    }

    pub fn kinds(now: Now) -> Done<Vec<Kept>> {
        let kinds = KINDS
            .iter()
            .map(|&kind| Ok(now.env.keep(now.get(NONE, kind)?)));
        kinds.collect()
    }

    pub fn end(&self, now: Now) {
        now.env.give_back(&self.noise);
        for (biome, _) in &self.samples {
            now.env.give_back(biome);
        }
    }

    /// How much colder a column is.
    pub fn noise(&self, now: Now, x: i32, z: i32) -> Done<f32> {
        let about = args![f64::from(x) / 8.0, f64::from(z) / 8.0];
        let noise = now.double(self.noise.0, "NoiseGeneratorPerlin.getValue", about)?;
        Ok((noise * 4.0) as f32)
    }

    pub fn color(&self, climate: &Climate, y: i32, noise: f32) -> u32 {
        climate.color(self, y, noise)
    }

    /// How a biome gets this kind of colour. Only what fits at many places is believed.
    pub fn hue(&self, now: Now, kind: jobject, biome: jobject) -> Done<Hue> {
        const PLACES: i32 = 64;
        let mut told = Vec::new();
        for i in 0..PLACES {
            let [x, y, z] = place(i);
            told.push(
                now.env
                    .within(8, || color_of(now, kind, biome, [x, y, z]))?,
            );
        }
        if told.iter().all(|&color| color == told[0]) {
            return Ok(Hue::Even(told[0]));
        }
        let mut noise = Vec::new();
        for i in 0..PLACES {
            let [x, _, z] = place(i);
            noise.push(self.noise(now, x, z)?);
        }
        for table in 0..2 {
            for dark in [false, true] {
                let climate = Climate {
                    table,
                    temperature: now.get_float(biome, "Biome.temperature")?,
                    rain: now.get_float(biome, "Biome.rainfall")?,
                    dark,
                };
                let mut all = told.iter().zip(&noise).enumerate();
                if all.all(|(i, (&told, &noise))| {
                    climate.color(self, place(i as i32)[1], noise) == told
                }) {
                    return Ok(Hue::Climate(climate));
                }
            }
        }
        Ok(Hue::Asked)
    }

    fn low(&self, hue: &Hue) -> Option<u32> {
        match hue {
            Hue::Even(color) => Some(*color),
            Hue::Climate(climate) => Some(climate.color(self, WARM, 0.0)),
            Hue::Asked => None,
        }
    }
}

/// Finds out which kind of colour a block takes, and from where, in lands of one biome each.
pub fn listen(known: &mut Known, now: Now, state: jobject, index: Option<u32>) -> Done<Tint> {
    let land = known.alone(now, state)?;
    let Some(climates) = &known.climates else {
        return Ok(Tint::Ask);
    };
    let mut fits = [true; 3];
    let mut found: Option<([i32; 3], bool)> = None;
    let mut fixed = None;
    for (i, (biome, hues)) in (0..16).zip(climates.samples.iter().cycle()) {
        let [x, y, z] = place(i);
        BIOME.set(biome.0);
        HEARD.with_borrow_mut(Vec::clear);
        let color = now.env.within(32, || {
            let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
            known.color_of(now, land, state, place, index)
        });
        let Ok(color) = color else {
            return Ok(Tint::Ask);
        };
        let heard = HEARD.take();
        if known.looked_beside([x, y, z]) {
            return Ok(Tint::Ask);
        }
        let Some(&first) = heard.first() else {
            if found.is_some() || *fixed.get_or_insert(color) != color {
                return Ok(Tint::Ask);
            }
            continue;
        };
        // All nine places around one, or only that.
        let middle = match heard.len() {
            1 => first,
            9 => [first[0] + 1, first[1], first[2] + 1],
            _ => return Ok(Tint::Ask),
        };
        let by = [middle[0] - x, middle[1] - y, middle[2] - z];
        let now_found = (by, heard.len() == 1);
        if fixed.is_some() || *found.get_or_insert(now_found) != now_found {
            return Ok(Tint::Ask);
        }
        for (fits, hue) in fits.iter_mut().zip(hues) {
            *fits &= climates
                .low(hue)
                .is_some_and(|own| (own ^ color) & 0xFF_FFFF == 0);
        }
    }
    if let Some(color) = fixed {
        return Ok(Tint::Fixed(color));
    }
    let kinds: Vec<usize> = (0..3).filter(|&kind| fits[kind]).collect();
    match (found, &kinds[..]) {
        (Some((by, alone)), &[kind]) if by.iter().all(|by| by.abs() <= 1) => Ok(Tint::Blend {
            resolver: kind as u8,
            by,
            alone,
        }),
        _ => Ok(Tint::Ask),
    }
}

/// Reads the biomes around a section, if all of them are known.
pub fn read(
    now: Now,
    region: jobject,
    biomes: &mut Biomes,
    number: &mut dyn FnMut(jobject) -> Done<u16>,
) -> Done<bool> {
    let env = now.env;
    const NEW: u16 = u16::MAX;
    let mut numbers = [NEW; 256];
    let chunks = now.get(region, "ChunkCache.chunkArray")?;
    for column in 0..9 {
        let (x, z) = (column % 3, column / 3);
        let mut ids = [0; 256];
        env.within(8, || {
            let chunk = env.item(env.item(chunks, x)?, z)?;
            env.bytes(now.get(chunk, "Chunk.blockBiomeArray")?, &mut ids)
        })?;
        // Where the blocks before, in and behind the section lie, and where they go.
        let parts = [(8, 0, 8), (0, 8, 16), (0, 24, 8)];
        let ((from_x, to_x, wide), (from_z, to_z, deep)) = (parts[x], parts[z]);
        for z in 0..deep {
            for x in 0..wide {
                let id = ids[(from_z + z) * 16 + from_x + x];
                if id == 255 {
                    // The game hasn't looked here yet.
                    return Ok(false);
                }
                let known = &mut numbers[id as usize];
                if *known == NEW {
                    *known = env.within(8, || {
                        let biome = now.object(NONE, "Biome.getBiome", args![i32::from(id)])?;
                        if biome.is_null() {
                            Ok(NEW)
                        } else {
                            number(biome)
                        }
                    })?;
                }
                if *known == NEW {
                    return Ok(false);
                }
                biomes.blocks()[(to_z + z) * ROW + to_x + x] = *known;
            }
        }
    }
    let (first, others) = biomes.blocks().split_at_mut(ROW * ROW);
    debug_assert_eq!(others.len(), ROW * ROW * (LAYERS - 1));
    others
        .chunks_exact_mut(ROW * ROW)
        .for_each(|layer| layer.copy_from_slice(first));
    biomes.settle_blocks();
    Ok(true)
}
