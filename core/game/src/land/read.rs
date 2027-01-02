//! Copies the blocks and the light around a section out of the storage of the game.

use super::parts::{NONE, Now};
use crate::jvm::{Done, failed};
use crate::{args, game};
use axial_land::{CELLS, SIDE};
use jni_sys::jobject;
use std::sync::atomic::Ordering;

/// The sections around one, by width, depth and height.
pub const NEAR: usize = 27;

/// Where the rows of a section begin there, where they go and how many there are, for the section
/// before, the one in the middle and the one behind it.
const PARTS: [(usize, usize, usize); 3] = [(14, 0, 2), (0, 2, 16), (0, 18, 2)];

/// The memory of one thread, which every section uses again.
pub struct Copy {
    pub cells: Box<[u16; CELLS]>,
    pub light: Box<[u8; CELLS]>,
    pub(super) words: Vec<i64>,
    pub(super) known: Vec<u16>,
    /// The numbers of all states by the number that the game gives them.
    pub(super) direct: Vec<u16>,
    pub lamps: Lamps,
}

/// The light of the sections around, two values in a byte.
pub struct Lamps {
    pub sky: Box<[Lamp; NEAR]>,
    pub block: Box<[Lamp; NEAR]>,
}

/// The rows of the section at `near` that count: where each begins there and here, and their length.
pub(super) fn rows(near: [usize; 3]) -> (impl Iterator<Item = (usize, usize)>, usize) {
    let [
        (from_x, to_x, wide),
        (from_y, to_y, high),
        (from_z, to_z, deep),
    ] = near.map(|i| PARTS[i]);
    let rows = (0..high).flat_map(move |y| (0..deep).map(move |z| (y, z)));
    let rows = rows.map(move |(y, z)| {
        let from = (from_y + y) << 8 | (from_z + z) << 4 | from_x;
        (from, ((to_y + y) * SIDE + to_z + z) * SIDE + to_x)
    });
    (rows, wide)
}

#[derive(Clone, Copy)]
#[expect(
    clippy::large_enum_variant,
    reason = "they lie in a list of which every thread has one"
)]
pub enum Lamp {
    /// The same everywhere.
    Even(u8),
    Each([u8; 2048]),
}

impl Lamp {
    #[inline(always)]
    fn at(&self, at: usize) -> u8 {
        match self {
            Lamp::Even(light) => *light,
            Lamp::Each(light) => light[at >> 1] >> ((at & 1) * 4) & 15,
        }
    }
}

pub(super) const UNKNOWN: u16 = u16::MAX;

impl Default for Copy {
    fn default() -> Self {
        let dark = || vec![Lamp::Even(0); NEAR].try_into().ok().expect("as many");
        Self {
            cells: Box::new([0; CELLS]),
            light: Box::new([0; CELLS]),
            words: Vec::new(),
            known: Vec::new(),
            direct: Vec::new(),
            lamps: Lamps {
                sky: dark(),
                block: dark(),
            },
        }
    }
}

impl Lamps {
    /// Sky in the upper and block light in the lower half, by a place beside the section.
    #[inline(always)]
    pub fn at(&self, place: [i32; 3]) -> u8 {
        let [x, y, z] = place.map(|i| (i + 16) as usize);
        let near = (y >> 4) * 9 + (z >> 4) * 3 + (x >> 4);
        let at = (y & 15) << 8 | (z & 15) << 4 | x & 15;
        self.sky[near].at(at) << 4 | self.block[near].at(at)
    }
}

/// What the numbers of a container stand for.
struct Open {
    /// How long a number is. Nothing means that there is only one.
    bits: usize,
    palette: jobject,
    /// A list of objects rather than a palette that has to be asked.
    row: bool,
    /// The numbers are the same in all containers.
    whole: bool,
}

impl Open {
    fn value(&self, now: Now, index: i32) -> Done<jobject> {
        if self.row {
            return now.env.item(self.palette, index as usize);
        }
        now.object(self.palette, "Palette.valueFor", args![index])
    }
}

/// Reads the numbers of a container. Nothing stands for air.
fn open(now: Now, container: jobject, to: &mut Vec<i64>) -> Done<Option<Open>> {
    if container.is_null() {
        return Ok(None);
    }
    let (storage, palette) = if now.has("PalettedContainer$Data") {
        let data = now.get(container, "PalettedContainer.data")?;
        (
            now.get(data, "PalettedContainer$Data.storage")?,
            now.get(data, "PalettedContainer$Data.palette")?,
        )
    } else {
        (
            now.get(container, "PalettedContainer.storage")?,
            now.get(container, "PalettedContainer.palette")?,
        )
    };
    if storage.is_null() {
        return Ok(None);
    }
    let mut open = Open {
        bits: 0,
        palette,
        row: false,
        whole: false,
    };
    if now.is(storage, "ZeroBitStorage")? {
        return Ok(Some(open));
    }
    let (bits, words) = if now.has("SimpleBitStorage") {
        if !now.is(storage, "SimpleBitStorage")? {
            return failed("blocks are kept in another way");
        }
        (
            now.get_int(storage, "SimpleBitStorage.bits")?,
            now.get(storage, "SimpleBitStorage.data")?,
        )
    } else {
        (
            now.get_int(storage, "BitStorage.bits")?,
            now.get(storage, "BitStorage.data")?,
        )
    };
    open.bits = bits as usize;
    to.resize(now.env.length(words)?, 0);
    now.env.longs(words, to)?;
    if now.is(palette, "HashMapPalette")? {
        let values = now.get(palette, "HashMapPalette.values")?;
        open.palette = now.get(values, "CrudeIncrementalIntIdentityHashBiMap.byId")?;
        open.row = true;
    } else if now.is(palette, "LinearPalette")? {
        open.palette = now.get(palette, "LinearPalette.values")?;
        open.row = true;
    } else {
        open.whole = now.is(palette, "GlobalPalette")?;
    }
    now.env.drop(words);
    now.env.drop(storage);
    Ok(Some(open))
}

/// Reads whole containers, like those of biomes.
#[derive(Default)]
pub struct Values {
    words: Vec<i64>,
    known: Vec<u16>,
    pub values: Vec<u16>,
}

impl Values {
    pub fn read(
        &mut self,
        now: Now,
        container: jobject,
        count: usize,
        number: &mut dyn FnMut(jobject) -> Done<u16>,
    ) -> Done {
        let Some(open) = open(now, container, &mut self.words)? else {
            return failed("a section without biomes");
        };
        self.values.clear();
        if open.bits == 0 {
            self.values.resize(count, number(open.value(now, 0)?)?);
            return Ok(());
        }
        self.known.clear();
        self.known.resize(1 << open.bits, UNKNOWN);
        let each = 64 / open.bits;
        for at in 0..count {
            let word = self.words[at / each] as u64;
            let index = word >> (at % each * open.bits) & ((1 << open.bits) - 1);
            let found = &mut self.known[index as usize];
            if *found == UNKNOWN {
                let value = open.value(now, index as i32)?;
                *found = number(value)?;
                now.env.drop(value);
            }
            self.values.push(*found);
        }
        Ok(())
    }
}

/// How this game keeps the sections beside the one that is built.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeps {
    /// A copy of every section.
    Sections,
    /// A copy of every column, in one row or in rows of rows.
    Columns,
    /// The land itself.
    Chunks,
}

impl Copy {
    /// Another catalog gives other numbers.
    pub fn forget(&mut self) {
        self.direct.clear();
    }

    /// Reads blocks and light. `number` says which number a state has.
    pub fn read(
        &mut self,
        now: Now,
        region: jobject,
        at: [i32; 3],
        number: &mut dyn FnMut(jobject) -> Done<u16>,
    ) -> Done {
        let boxes = boxes(now, region, at[1])?;
        let air = number(now.object(NONE, "Block.stateById", args![0])?)?;
        for (i, &container) in boxes.iter().enumerate() {
            self.section(now, container, air, [i % 3, i / 9, i / 3 % 3], number)?;
        }
        self.read_light(now, region, at)?;
        self.spread();
        Ok(())
    }

    /// Writes the part of a section that lies around the one in the middle.
    pub(super) fn section(
        &mut self,
        now: Now,
        container: jobject,
        air: u16,
        near: [usize; 3],
        number: &mut dyn FnMut(jobject) -> Done<u16>,
    ) -> Done {
        let env = now.env;
        let (rows, wide) = rows(near);
        let Some(open) = open(now, container, &mut self.words)? else {
            rows.for_each(|(_, to)| self.cells[to..to + wide].fill(air));
            return Ok(());
        };
        if open.bits == 0 {
            // One state fills the whole section.
            let state = open.value(now, 0)?;
            let one = number(state)?;
            env.drop(state);
            rows.for_each(|(_, to)| self.cells[to..to + wide].fill(one));
            return Ok(());
        }
        let bits = open.bits;
        let known = if open.whole {
            self.direct.resize(1 << bits, UNKNOWN);
            &mut self.direct
        } else {
            self.known.clear();
            self.known.resize(1 << bits, UNKNOWN);
            &mut self.known
        };
        let each = 64 / bits;
        let mask = (1u64 << bits) - 1;
        // A division by a number that is known only now, but always the same one here.
        let part = (1u64 << 32).div_ceil(each as u64);
        for (from, to) in rows {
            for x in 0..wide {
                let at = from + x;
                let word = ((at as u64 * part) >> 32) as usize;
                let index = self.words[word] as u64 >> ((at - word * each) * bits) & mask;
                let mut found = known[index as usize];
                if found == UNKNOWN {
                    let state = open.value(now, index as i32)?;
                    found = if state.is_null() { air } else { number(state)? };
                    env.drop(state);
                    known[index as usize] = found;
                }
                self.cells[to + x] = found;
            }
        }
        env.drop(open.palette);
        Ok(())
    }

    /// The light as the engines of the game show it to everybody but themselves.
    fn read_light(&mut self, now: Now, region: jobject, at: [i32; 3]) -> Done {
        let getter = if now.has("BlockAndLightGetter") {
            "BlockAndLightGetter.getLightEngine"
        } else {
            "BlockAndTintGetter.getLightEngine"
        };
        let lights = now.object(region, getter, &[])?;
        if game().own_light.load(Ordering::Relaxed) {
            return self.ask_light(now, lights, at);
        }
        let (engine, storage) = if now.has("LayerLightEngine") {
            ("LayerLightEngine", "LayerLightEngine.storage")
        } else {
            ("LightEngine", "LightEngine.storage")
        };
        for sky in [true, false] {
            let kind = if sky {
                "LevelLightEngine.skyEngine"
            } else {
                "LevelLightEngine.blockEngine"
            };
            let light = now.get(lights, kind)?;
            let to = if sky {
                &mut self.lamps.sky
            } else {
                &mut self.lamps.block
            };
            if light.is_null() {
                to.fill(Lamp::Even(0));
                continue;
            }
            if !now.is(light, engine)? {
                return failed("light is kept in another way");
            }
            let map = now.get(
                now.get(light, storage)?,
                "LayerLightSectionStorage.visibleSectionData",
            )?;
            for (i, lamp) in to.iter_mut().enumerate() {
                let near = [
                    at[0] + i as i32 % 3 - 1,
                    at[1] + i as i32 / 9 - 1,
                    at[2] + i as i32 / 3 % 3 - 1,
                ];
                *lamp = if sky {
                    sky_lamp(now, map, near)?
                } else {
                    layer(now, map, near)?.unwrap_or(Lamp::Even(0))
                };
            }
        }
        Ok(())
    }

    /// The light as the game tells it to everybody, wherever it lies. A section without any sky
    /// light has that of the next one above it.
    fn ask_light(&mut self, now: Now, lights: jobject, [x, y, z]: [i32; 3]) -> Done {
        let top = if now.has("LevelLightEngine.getMaxLightSection") {
            now.int(lights, "LevelLightEngine.getMaxLightSection", &[])?
        } else {
            17
        };
        for sky in [true, false] {
            let kind = now.get(
                NONE,
                if sky {
                    "LightLayer.SKY"
                } else {
                    "LightLayer.BLOCK"
                },
            )?;
            let about = args![kind];
            let light = now.object(lights, "LevelLightEngine.getLayerListener", about)?;
            let to = if sky {
                &mut self.lamps.sky
            } else {
                &mut self.lamps.block
            };
            let layer = |x: i32, y: i32, z: i32| {
                let place = now.object(NONE, "SectionPos.of(int,int,int)", args![x, y, z])?;
                let name = "LayerLightEventListener.getDataLayerData";
                let layer = now.object(light, name, args![place])?;
                now.env.drop(place);
                lamp(now, layer)
            };
            for column in 0..9 {
                let (x, z) = (x + column % 3 - 1, z + column / 3 - 1);
                let mut above = None;
                for height in (0..3).rev() {
                    let own = y - 1 + height;
                    let found = match layer(x, own, z)? {
                        Some(lamp) => lamp,
                        None if !sky => Lamp::Even(0),
                        None => match above {
                            Some(above) => below(&above),
                            None => {
                                let mut next = Lamp::Even(15);
                                for y in own + 1..=top {
                                    if let Some(lamp) = layer(x, y, z)? {
                                        next = below(&lamp);
                                        break;
                                    }
                                }
                                next
                            }
                        },
                    };
                    to[(height * 9 + column) as usize] = found;
                    above = Some(found);
                }
            }
        }
        Ok(())
    }

    /// Lays the light of every place beside its block.
    pub(super) fn spread(&mut self) {
        for (i, (sky, block)) in self.lamps.sky.iter().zip(&*self.lamps.block).enumerate() {
            let (rows, wide) = rows([i % 3, i / 9, i / 3 % 3]);
            for (from, to) in rows {
                for x in 0..wide {
                    self.light[to + x] = sky.at(from + x) << 4 | block.at(from + x);
                }
            }
        }
    }
}

/// The containers of the blocks around, by width, depth and height; nothing stands for air.
fn boxes(now: Now, region: jobject, y: i32) -> Done<[jobject; NEAR]> {
    let env = now.env;
    let keeps = if now.has("SectionCopy") {
        Keeps::Sections
    } else if now.has("RenderChunk") {
        Keeps::Columns
    } else {
        Keeps::Chunks
    };
    let mut boxes = [NONE; NEAR];
    if keeps == Keeps::Sections {
        let sections = now.get(region, "RenderSectionRegion.sections")?;
        for (i, to) in boxes.iter_mut().enumerate() {
            // Here height comes before depth.
            let from = i % 3 + i / 9 * 3 + i / 3 % 3 * 9;
            let copy = env.item(sections, from)?;
            *to = now.get(copy, "SectionCopy.section")?;
            env.drop(copy);
        }
        return Ok(boxes);
    }
    let low = if now.has("LevelHeightAccessor.getMinBuildHeight") {
        now.int(region, "LevelHeightAccessor.getMinBuildHeight", &[])? >> 4
    } else {
        0
    };
    let chunks = now.get(region, "RenderChunkRegion.chunks")?;
    let flat = keeps == Keeps::Columns && env.length(chunks)? == 9;
    for column in 0..9 {
        let (x, z) = (column % 3, column / 3);
        let chunk = if flat {
            env.item(chunks, column)?
        } else {
            let row = env.item(chunks, x)?;
            let chunk = env.item(row, z)?;
            env.drop(row);
            chunk
        };
        let sections = if keeps == Keeps::Columns {
            let list = now.get(chunk, "RenderChunk.sections")?;
            if list.is_null() {
                continue;
            }
            list
        } else {
            now.get(chunk, "LevelChunk.sections")?
        };
        let list = if keeps == Keeps::Columns {
            now.list(sections)?
        } else {
            (0..env.length(sections)?)
                .map(|i| env.item(sections, i))
                .collect::<Done<Vec<_>>>()?
        };
        for height in 0..3 {
            let index = y - 1 + height as i32 - low;
            let Some(&section) = usize::try_from(index).ok().and_then(|i| list.get(i)) else {
                continue;
            };
            boxes[height * 9 + z * 3 + x] = match keeps {
                Keeps::Chunks if !section.is_null() => {
                    now.get(section, "LevelChunkSection.states")?
                }
                _ => section,
            };
        }
        env.drop(chunk);
    }
    Ok(boxes)
}

/// The number that the game makes out of the place of a section.
fn packed([x, y, z]: [i32; 3]) -> i64 {
    (i64::from(x) & 0x3F_FFFF) << 42 | (i64::from(z) & 0x3F_FFFF) << 20 | i64::from(y) & 0xF_FFFF
}

/// The light of one section, if the game keeps any there.
fn layer(now: Now, map: jobject, at: [i32; 3]) -> Done<Option<Lamp>> {
    lamp(
        now,
        now.object(map, "DataLayerStorageMap.getLayer", args![packed(at)])?,
    )
}

/// What shines out of a section into those below it that have no light of their own.
fn below(lamp: &Lamp) -> Lamp {
    match lamp {
        Lamp::Even(_) => *lamp,
        Lamp::Each(light) => {
            let mut rows = [0; 2048];
            for row in rows.chunks_exact_mut(128) {
                row.copy_from_slice(&light[..128]);
            }
            Lamp::Each(rows)
        }
    }
}

pub(super) fn lamp(now: Now, layer: jobject) -> Done<Option<Lamp>> {
    let env = now.env;
    if layer.is_null() {
        return Ok(None);
    }
    let data = now.get(layer, "DataLayer.data")?;
    let lamp = if !data.is_null() {
        let mut light = [0; 2048];
        env.bytes(data, &mut light)?;
        env.drop(data);
        Lamp::Each(light)
    } else if now.has("DataLayer.defaultValue") {
        Lamp::Even(now.get_int(layer, "DataLayer.defaultValue")? as u8 & 15)
    } else {
        Lamp::Even(0)
    };
    env.drop(layer);
    Ok(Some(lamp))
}

/// Sky light: what lies above the last section with light is as bright as the sky, and a section
/// without any light has that of the next one above it.
fn sky_lamp(now: Now, map: jobject, at: [i32; 3]) -> Done<Lamp> {
    let tops = now.get(
        map,
        "SkyLightSectionStorage$SkyDataLayerStorageMap.topSections",
    )?;
    let column = packed([at[0], 0, at[2]]);
    let top = now.int(
        tops,
        "it/unimi/dsi/fastutil/longs/Long2IntOpenHashMap.get",
        args![column],
    )?;
    now.env.drop(tops);
    let lowest = now.get_int(
        map,
        "SkyLightSectionStorage$SkyDataLayerStorageMap.currentLowestY",
    )?;
    if top == lowest || at[1] >= top {
        return Ok(Lamp::Even(15));
    }
    if let Some(lamp) = layer(now, map, at)? {
        return Ok(lamp);
    }
    for y in at[1] + 1..top {
        if let Some(lamp) = layer(now, map, [at[0], y, at[2]])? {
            return Ok(below(&lamp));
        }
    }
    Ok(Lamp::Even(15))
}
