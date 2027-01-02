//! Hands the finished shapes of a section to the game, in the way in which its own builder does.

use super::know::Known;
use super::parts::{NONE, Now};
use super::sodium::{self, Asked};
use crate::args;
use crate::jvm::{Done, failed};
use axial_land::Mesh;
use jni_sys::jobject;

/// What the game said when it asked for a section.
#[derive(Clone, Copy)]
pub struct Job {
    /// The object whose method was called.
    pub this: jobject,
    pub region: jobject,
    /// Its place among the sections.
    pub at: [i32; 3],
    /// How the game sorts what shines through, where it already knows.
    pub sorting: jobject,
    pub eye: [f32; 3],
    /// Where 1.16 wants the result.
    pub result: jobject,
    pub pack: jobject,
    pub sodium: Option<Asked>,
}

impl Job {
    /// The land for a question to the game.
    pub fn land(&self, now: Now) -> Done<jobject> {
        if let Some(asked) = &self.sodium {
            asked.fill(now)?;
        }
        Ok(self.region)
    }
}

/// A section that is ready.
pub struct Made<'a> {
    pub known: &'a Known,
    pub mesh: &'a Mesh,
    pub entities: &'a [jobject],
}

impl Made<'_> {
    pub fn give(self, now: Now, job: &Job) -> Done<jobject> {
        if let Some(asked) = &job.sodium {
            sodium::give(now, self, job, asked)
        } else if now.old() {
            super::old::give(&self, now, job)
        } else if now.has("SectionCompiler") {
            self.give_section(now, job)
        } else if now.has("RenderRegionCache") {
            self.give_chunk(now, job)
        } else {
            self.fill_chunk(now, job)
        }
    }

    /// The layers that have faces, with their bytes and how many faces they are.
    pub(super) fn layers(&self) -> impl Iterator<Item = (usize, jobject, &[u8], i32)> {
        let layers = self.mesh.layers.iter().zip(&self.mesh.faces).enumerate();
        layers
            .filter(|(_, (_, faces))| **faces > 0)
            .map(|(i, (words, faces))| {
                // SAFETY: every number is four bytes, and no byte has a wrong value.
                let bytes = unsafe {
                    std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), size_of_val(&words[..]))
                };
                (i, self.known.layers[i].0, bytes, *faces as i32)
            })
    }

    fn through(&self, layer: usize) -> bool {
        self.known.through == Some(layer as u8)
    }

    /// From 1.21 on: an own builder for every layer, over memory of the game.
    fn give_section(&self, now: Now, job: &Job) -> Done<jobject> {
        let newest = now.has("SectionBufferBuilder");
        let results = now.make("SectionCompiler$Results", "", &[])?;
        let layers = now.get(results, "SectionCompiler$Results.renderedLayers")?;
        for (i, layer, bytes, faces) in self.layers() {
            let name = "SectionBufferBuilderPack.buffer";
            let buffer = now.object(job.pack, name, args![layer])?;
            let to = now.long(
                buffer,
                "ByteBufferBuilder.reserve",
                args![bytes.len() as i32],
            )?;
            // SAFETY: the game has just reserved as many bytes there.
            unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), to as *mut u8, bytes.len()) };
            let corners = faces * 4;
            let data = if newest {
                let faces = now.get(NONE, "PrimitiveTopology.QUADS")?;
                let kinds = "ByteBufferBuilder,PrimitiveTopology,ChunkSectionLayer";
                let builder =
                    now.make("SectionBufferBuilder", kinds, args![buffer, faces, layer])?;
                now.set_int(builder, "SectionBufferBuilder.vertices", corners)?;
                now.object(builder, "SectionBufferBuilder.build", &[])?
            } else {
                let faces = now.get(NONE, "VertexFormat$Mode.QUADS")?;
                let format = now.get(NONE, "DefaultVertexFormat.BLOCK")?;
                let kinds = "ByteBufferBuilder,VertexFormat$Mode,VertexFormat";
                let builder = now.make("BufferBuilder", kinds, args![buffer, faces, format])?;
                now.set_int(builder, "BufferBuilder.vertices", corners)?;
                now.object(builder, "BufferBuilder.build", &[])?
            };
            if self.through(i) {
                let order = if newest {
                    now.object(
                        data,
                        "MeshData.sortQuads",
                        args![buffer, job.sorting, layer],
                    )?
                } else {
                    now.object(data, "MeshData.sortQuads", args![buffer, job.sorting])?
                };
                now.set(results, "SectionCompiler$Results.transparencyState", order)?;
            }
            now.object(layers, "java/util/Map.put", args![layer, data])?;
        }
        let sight = now.get(results, "SectionCompiler$Results.visibilitySet")?;
        self.see(now, sight)?;
        for &entity in self.entities {
            let name = "SectionCompiler.handleBlockEntity";
            now.run(job.this, name, args![results, entity])?;
        }
        Ok(results)
    }

    /// Before 1.21: builders that the game keeps, and a result that holds what they made.
    fn give_chunk(&self, now: Now, job: &Job) -> Done<jobject> {
        const RESULT: &str = "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults";
        let chunk = chunk(now, job.this)?;
        let results = now.make(RESULT, "", &[])?;
        let name = "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.renderedLayers";
        let layers = now.get(results, name)?;
        for (i, layer, bytes, faces) in self.layers() {
            let builder = fill(now, job, chunk, layer, bytes, faces)?;
            if self.through(i) {
                let [x, y, z] = eye(job);
                let name = "VertexSorting.byDistance(float,float,float)";
                let sorting = now.object(NONE, name, args![x, y, z])?;
                now.run(builder, "BufferBuilder.setQuadSorting", args![sorting])?;
                let order = now.object(builder, "BufferBuilder.getSortState", &[])?;
                let name = "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.transparencyState";
                now.set(results, name, order)?;
            }
            let data = now.object(builder, "BufferBuilder.endOrDiscardIfEmpty", &[])?;
            now.object(layers, "java/util/Map.put", args![layer, data])?;
        }
        let name = "ChunkRenderDispatcher$RenderChunk$RebuildTask$CompileResults.visibilitySet";
        self.see(now, now.get(results, name)?)?;
        for &entity in self.entities {
            let name = "ChunkRenderDispatcher$RenderChunk$RebuildTask.handleBlockEntity";
            now.run(job.this, name, args![results, entity])?;
        }
        Ok(results)
    }

    /// Before 1.19: what was made stays in the builders, and the chunk says which ones to take.
    fn fill_chunk(&self, now: Now, job: &Job) -> Done<jobject> {
        let chunk = chunk(now, job.this)?;
        let result = job.result;
        let begun = now.get(result, "ChunkRenderDispatcher$CompiledChunk.hasLayer")?;
        let shown = now.get(result, "ChunkRenderDispatcher$CompiledChunk.hasBlocks")?;
        for (i, layer, bytes, faces) in self.layers() {
            let builder = fill(now, job, chunk, layer, bytes, faces)?;
            if self.through(i) {
                let [x, y, z] = eye(job);
                now.run(builder, "BufferBuilder.sortQuads", args![x, y, z])?;
                let order = now.object(builder, "BufferBuilder.getState", &[])?;
                now.set(
                    result,
                    "ChunkRenderDispatcher$CompiledChunk.transparencyState",
                    order,
                )?;
            }
            now.run(builder, "BufferBuilder.end", &[])?;
            for set in [begun, shown] {
                now.flag(set, "java/util/Collection.add", args![layer])?;
            }
            now.set_flag(
                result,
                "ChunkRenderDispatcher$CompiledChunk.isCompletelyEmpty",
                false,
            )?;
        }
        let sight = now.get(result, "ChunkRenderDispatcher$CompiledChunk.visibilitySet")?;
        self.see(now, sight)?;
        let everywhere = now.make("java/util/HashSet", "", &[])?;
        for &entity in self.entities {
            let name = "ChunkRenderDispatcher$RenderChunk$RebuildTask.handleBlockEntity";
            now.run(job.this, name, args![result, everywhere, entity])?;
        }
        Ok(everywhere)
    }

    /// Tells the game which sides see each other through this section.
    fn see(&self, now: Now, set: jobject) -> Done {
        self.see_by(now, set, ["VisibilitySet.setAll", "VisibilitySet.set"])
    }

    pub(super) fn see_by(&self, now: Now, set: jobject, [all, one]: [&'static str; 2]) -> Done {
        const ALL: u64 = (1 << 36) - 1;
        if self.mesh.sight == ALL {
            return now.run(set, all, args![true]);
        }
        for a in 0..6 {
            for b in a..6 {
                if self.mesh.sight >> (a * 6 + b) & 1 != 0 {
                    let sides = args![self.known.dir(a), self.known.dir(b), true];
                    now.run(set, one, sides)?;
                }
            }
        }
        Ok(())
    }
}

fn eye(job: &Job) -> [f32; 3] {
    std::array::from_fn(|i| job.eye[i] - (job.at[i] * 16) as f32)
}

/// The chunk that a task belongs to.
pub fn chunk(now: Now, task: jobject) -> Done<jobject> {
    let name = "ChunkRenderDispatcher$RenderChunk$RebuildTask";
    now.outer(task, name, "ChunkRenderDispatcher$RenderChunk")
}

/// Starts the builder of a layer and lays all of its corners there at once.
fn fill(
    now: Now,
    job: &Job,
    chunk: jobject,
    layer: jobject,
    bytes: &[u8],
    faces: i32,
) -> Done<jobject> {
    /// The game makes room for one more corner after each.
    const MORE: usize = 32;
    let builder = now.object(job.pack, "ChunkBufferBuilderPack.builder", args![layer])?;
    let name = "ChunkRenderDispatcher$RenderChunk.beginLayer";
    now.run(chunk, name, args![builder])?;
    let room = (bytes.len() + MORE) as i32;
    now.run(builder, "BufferBuilder.ensureCapacity", args![room])?;
    let (memory, size) = now.env.memory(now.get(builder, "BufferBuilder.buffer")?)?;
    let at = now.get_int(builder, "BufferBuilder.nextElementByte")? as usize;
    if at + bytes.len() > size {
        return failed("no room for a layer");
    }
    // SAFETY: that much room was just seen to be there.
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), memory.add(at), bytes.len()) };
    now.set_int(
        builder,
        "BufferBuilder.nextElementByte",
        (at + bytes.len()) as i32,
    )?;
    now.set_int(builder, "BufferBuilder.vertices", faces * 4)?;
    Ok(builder)
}
