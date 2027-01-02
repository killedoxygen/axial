//! Hands the blocks of new land to the game.

use super::{Block, Job, Ready};
use crate::args;
use crate::jvm::{Done, failed};
use crate::parts::{NONE, Now};
use axial_terrain::{KINDS, Workshop};
use jni_sys::jobject;

/// Blocks in a section.
const SECTION: usize = 4096;

/// Whether there is nothing in a chunk yet.
pub fn is_empty(now: Now, chunk: jobject) -> Done<bool> {
    let sections = now.get(chunk, "ChunkAccess.sections")?;
    for i in 0..now.env.length(sections)? {
        let section = now.env.item(sections, i)?;
        let empty = now.flag(section, "LevelChunkSection.hasOnlyAir", &[])?;
        now.env.drop(section);
        if !empty {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn give(now: Now, job: &Job, ready: &Ready, shop: &Workshop) -> Done {
    let blocks = &shop.blocks;
    let low = now.int(job.chunk, "ChunkAccess.getMinBuildHeight", &[])?;
    let bottom = ready.world.cut.bottom();
    let sections = now.get(job.chunk, "ChunkAccess.sections")?;
    let count = now.env.length(sections)?;
    let first = (bottom - low) / 16;
    if bottom < low
        || (bottom - low) % 16 != 0
        || !blocks.len().is_multiple_of(SECTION)
        || first as usize + blocks.len() / SECTION > count
    {
        return failed("new land of another height");
    }
    let mut layers = Vec::with_capacity(blocks.len() / SECTION);
    for (i, blocks) in blocks.chunks_exact(SECTION).enumerate() {
        let used = used(blocks);
        layers.push(used);
        if (0..KINDS).any(|kind| used[kind] > 0 && ready.blocks[kind].is_some()) {
            let section = now.env.item(sections, first as usize + i)?;
            now.env
                .within(16, || fill(now, section, ready, blocks, &used))?;
            now.env.drop(section);
        }
    }
    let up = (bottom - low) as usize;
    let kinds = [
        "Heightmap$Types.OCEAN_FLOOR_WG",
        "Heightmap$Types.WORLD_SURFACE_WG",
    ];
    for (which, kind) in kinds.into_iter().enumerate() {
        let tops = tops(ready, blocks, &layers, which);
        let most = now.int(job.chunk, "ChunkAccess.getHeight()", &[])? as usize + 1;
        let packed = packed(&tops.map(|top| if top == 0 { 0 } else { top + up }), most);
        let name = "ChunkAccess.getOrCreateHeightmapUnprimed";
        let map = now.object(job.chunk, name, args![now.get(NONE, kind)?])?;
        let data = now.object(map, "Heightmap.getRawData", &[])?;
        if now.env.length(data)? != packed.len() {
            return failed("heights of another size");
        }
        now.env.set_longs(data, &packed)?;
    }
    flow(now, job, shop, low)
}

/// How many blocks of each kind a section has.
fn used(blocks: &[u8]) -> [u16; KINDS] {
    let mut used = [0; KINDS];
    for row in blocks.as_chunks::<16>().0 {
        if row == &[row[0]; 16] {
            used[usize::from(row[0])] += 16;
        } else {
            row.iter().for_each(|&kind| used[usize::from(kind)] += 1);
        }
    }
    used
}

fn fill(now: Now, section: jobject, ready: &Ready, blocks: &[u8], used: &[u16; KINDS]) -> Done {
    let states = now.get(section, "LevelChunkSection.states")?;
    let whole = used.iter().any(|&count| usize::from(count) == SECTION);
    let name = "PalettedContainer.createOrReuseData";
    // With no bits for a block, all of them are the same.
    let data = now.object(states, name, args![NONE, if whole { 0 } else { 4 }])?;
    let palette = now.get(data, "PalettedContainer$Data.palette")?;
    let air = now.get(NONE, "Blocks.AIR")?;
    let mut numbers = [0; KINDS];
    let (mut all, mut ticks, mut fluid) = (0, 0, 0);
    for (kind, &count) in used.iter().enumerate().filter(|(_, count)| **count > 0) {
        let block = ready.blocks[kind].as_ref();
        let state = match block {
            Some(Block { state, .. }) => state.0,
            None => now.object(air, "Block.defaultBlockState", &[])?,
        };
        numbers[kind] = now.int(palette, "Palette.idFor", args![state])? as u64;
        if let Some(block) = block {
            all += count;
            ticks += if block.ticks { count } else { 0 };
            fluid += if block.fluid { count } else { 0 };
        }
    }
    if !whole {
        let storage = now.get(data, "PalettedContainer$Data.storage")?;
        let raw = now.object(storage, "BitStorage.getRaw", &[])?;
        if now.env.length(raw)? != SECTION / 16 || numbers.iter().any(|number| *number > 15) {
            return failed("blocks that are kept in another way");
        }
        let rows = blocks.as_chunks::<16>().0;
        let mut longs = [0; SECTION / 16];
        for (long, row) in longs.iter_mut().zip(rows) {
            let blocks = row.iter().rev();
            *long = blocks.fold(0, |long, &kind| long << 4 | numbers[usize::from(kind)]) as i64;
        }
        now.env.set_longs(raw, &longs)?;
    }
    now.set(states, "PalettedContainer.data", data)?;
    let counts = [
        ("LevelChunkSection.nonEmptyBlockCount", all),
        ("LevelChunkSection.tickingBlockCount", ticks),
        ("LevelChunkSection.tickingFluidCount", fluid),
    ];
    for (name, count) in counts {
        now.set_short(section, name, count as i16)?;
    }
    Ok(())
}

/// One more than the height of the highest block that counts, for every column.
fn tops(ready: &Ready, blocks: &[u8], layers: &[[u16; KINDS]], which: usize) -> [usize; 256] {
    let counts: [bool; KINDS] =
        std::array::from_fn(|kind| ready.blocks[kind].as_ref().is_some_and(|b| b.tops[which]));
    let mut tops = [0; 256];
    let mut left = 256;
    for (i, blocks) in blocks.chunks_exact(SECTION).enumerate().rev() {
        if !(0..KINDS).any(|kind| counts[kind] && layers[i][kind] > 0) {
            continue;
        }
        for (y, layer) in blocks.chunks_exact(256).enumerate().rev() {
            for (top, &kind) in tops.iter_mut().zip(layer) {
                if *top == 0 && counts[usize::from(kind)] {
                    *top = i * 16 + y + 1;
                    left -= 1;
                }
            }
            if left == 0 {
                return tops;
            }
        }
    }
    tops
}

/// Numbers below `most` in the way that the game keeps them.
fn packed(numbers: &[usize; 256], most: usize) -> Vec<i64> {
    let bits = most.next_power_of_two().trailing_zeros() as usize;
    let each = 64 / bits;
    let longs = numbers.chunks(each).map(|numbers| {
        let numbers = numbers.iter().rev();
        numbers.fold(0, |long, &number| long << bits | number as u64) as i64
    });
    longs.collect()
}

/// Tells the game which fluids may flow.
fn flow(now: Now, job: &Job, shop: &Workshop, low: i32) -> Done {
    if shop.flowing.is_empty() {
        return Ok(());
    }
    let lists = now.get(job.chunk, "ChunkAccess.postProcessing")?;
    let mut all: Vec<Vec<i16>> = vec![Vec::new(); now.env.length(lists)?];
    for [x, y, z] in &shop.flowing {
        let place = x & 15 | (y & 15) << 4 | (z & 15) << 8;
        all[((y - low) >> 4) as usize].push(place as i16);
    }
    for (i, places) in all.iter().enumerate().filter(|(_, all)| !all.is_empty()) {
        let old = now.env.item(lists, i)?;
        if !old.is_null() {
            return failed("fluids that flow before there is land");
        }
        let places = now.env.new_shorts(places)?;
        let list = now.make(
            "it/unimi/dsi/fastutil/shorts/ShortArrayList",
            "short[]",
            args![places],
        )?;
        now.env.put(lists, i, list)?;
    }
    Ok(())
}
