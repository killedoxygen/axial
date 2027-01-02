//! Blocks with another model at every place, as many mods have them. Their own code says which
//! faces they have there, and the engine does the rest.

use super::KNOWN;
use super::give::Job;
use super::know::{Known, model_of};
use super::read::Copy;
use super::sodium;
use crate::args;
use crate::jvm::{Done, failed};
use crate::parts::{NONE, Now, read as lock, write as lock_all};
use axial_land::{Part, SIDE};
use jni_sys::jobject;

/// The parts of such blocks of a section, by their cell.
pub type Own = Vec<(usize, Vec<u32>)>;

/// The faces that a model has in one layer, each with its side.
pub struct Look {
    pub layer: jobject,
    pub ambient: bool,
    pub quads: Vec<(usize, jobject)>,
}

/// Looks at blocks whose light and shape depend on their place, unless the models are new.
pub fn vary(now: Now, job: &Job, copy: &mut Copy, round: u16) -> Done<bool> {
    let mut wanted = Vec::new();
    {
        let known = lock(&KNOWN);
        let Some(known) = known.as_ref().filter(|known| known.round == round) else {
            return Ok(false);
        };
        let cells = copy.cells.iter().enumerate();
        wanted.extend(
            cells
                .filter(|(_, cell)| known.met[**cell as usize].varies)
                .map(|c| c.0),
        );
    }
    for at in wanted {
        let land = job.land(now)?;
        let place = [at % SIDE, at / (SIDE * SIDE), at / SIDE % SIDE];
        let [x, y, z]: [i32; 3] = std::array::from_fn(|i| job.at[i] * 16 + place[i] as i32 - 2);
        let number = now.env.within(64, || {
            let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
            let mut known = lock_all(&KNOWN);
            match known.as_mut().filter(|known| known.round == round) {
                Some(known) => known.variant(now, copy.cells[at], [land, place]).map(Some),
                None => Ok(None),
            }
        })?;
        let Some(number) = number else {
            return Ok(false);
        };
        copy.cells[at] = number;
    }
    Ok(true)
}

/// Asks all such blocks of a section for their faces, unless the models are new.
pub fn read(now: Now, job: &Job, copy: &Copy, round: u16, own: &mut Own) -> Done<bool> {
    own.clear();
    let mut wanted = Vec::new();
    {
        let known = lock(&KNOWN);
        let Some(known) = known.as_ref().filter(|known| known.round == round) else {
            return Ok(false);
        };
        for z in 0..16 {
            for y in 0..16 {
                for x in 0..16 {
                    let at = axial_land::cell(x, y, z);
                    let met = &known.met[copy.cells[at] as usize];
                    if met.own {
                        let place = std::array::from_fn(|i| job.at[i] * 16 + [x, y, z][i] as i32);
                        wanted.push((at, place, now.env.hold(met.state.0)));
                    }
                }
            }
        }
    }
    if wanted.is_empty() {
        return Ok(true);
    }
    let dirs = now.items(now.object(NONE, "Direction.values", &[])?)?;
    for (at, place, state) in wanted {
        let parts = now.env.within(64, || {
            let looks = looks(now, job, &dirs, place, state)?;
            let mut known = lock_all(&KNOWN);
            match known.as_mut().filter(|known| known.round == round) {
                Some(known) => known.parts(now, state, &looks).map(Some),
                None => Ok(None),
            }
        })?;
        let Some(parts) = parts else {
            return Ok(false);
        };
        own.push((at, parts));
        now.env.drop(state);
    }
    Ok(true)
}

fn looks(
    now: Now,
    job: &Job,
    dirs: &[jobject],
    [x, y, z]: [i32; 3],
    state: jobject,
) -> Done<Vec<Look>> {
    let place = now.make("BlockPos", "int,int,int", args![x, y, z])?;
    let mut model = model_of(now, state)?;
    if now.old() {
        return old(now, job, dirs, [place, state, model]);
    }
    let seed = now.long(state, "BlockBehaviour$BlockStateBase.getSeed", args![place])?;
    let random = if now.has("RandomSource") {
        now.object(NONE, "RandomSource.create", args![seed])?
    } else {
        now.make("java/util/Random", "long", args![seed])?
    };
    let land = job.land(now)?;
    let given = if let Some(asked) = &job.sodium {
        asked.model_data(now, job.this, land, place)?
    } else if now.has("RenderChunkRegion.getModelData") {
        now.object(land, "RenderChunkRegion.getModelData", args![place])?
    } else {
        let name = "ChunkRenderDispatcher$RenderChunk$ChunkCompileTask.getModelData";
        now.object(job.this, name, args![place])?
    };
    let about = args![land, place, state, given];
    if !now.has("ChunkRenderTypeSet") {
        let layers = now.list(now.object(NONE, "RenderType.chunkBufferLayers", &[])?)?;
        return by_layer(now, layers, |layer| {
            let about_layer = args![state, layer];
            let name = "ItemBlockRenderTypes.canRenderInLayer(BlockState,RenderType)";
            if !now.flag(NONE, name, about_layer)? {
                return Ok(None);
            }
            let data = now.object(model, "BakedModel.getModelData", about)?;
            let ambient = now.flag(model, "BakedModel.useAmbientOcclusion()", &[])?;
            let quads = quads(now, dirs, |dir| {
                now.run(random, "java/util/Random.setSeed", args![seed])?;
                now.object(
                    model,
                    "BakedModel.getQuads",
                    args![state, dir, random, data],
                )
            })?;
            Ok(Some((ambient, quads)))
        });
    }
    let data = now.object(model, "BakedModel.getModelData", about)?;
    if job.sodium.is_some() {
        model = sodium::inner(now, model, random)?;
        now.run(random, "RandomSource.setSeed", args![seed])?;
    }
    let about = args![state, random, data];
    let layers = now.object(model, "BakedModel.getRenderTypes", about)?;
    let mut looks = Vec::new();
    for layer in now.list(now.object(layers, "ChunkRenderTypeSet.asList", &[])?)? {
        let ambient = if now.has("TriState") {
            let about = args![state, data, layer];
            let says = now.object(model, "BakedModel.useAmbientOcclusion", about)?;
            let light = "BlockBehaviour$BlockStateBase.getLightEmission";
            if now.env.same(says, now.get(NONE, "TriState.TRUE")?)
                && now.int(state, light, &[])? > 0
            {
                return failed("it has soft light although it shines");
            }
            !now.env.same(says, now.get(NONE, "TriState.FALSE")?)
        } else {
            if job.sodium.is_some() && sodium::shines_softly(now, model, [state, layer])? {
                return failed("it has soft light although it shines");
            }
            now.flag(model, "BakedModel.useAmbientOcclusion", args![state, layer])?
        };
        let quads = quads(now, dirs, |dir| {
            now.run(random, "RandomSource.setSeed", args![seed])?;
            let about = args![state, dir, random, data, layer];
            now.object(model, "BakedModel.getQuads", about)
        })?;
        looks.push(Look {
            layer,
            ambient,
            quads,
        });
    }
    Ok(looks)
}

/// The games before 1.14, where a model learns about its place from the state.
fn old(now: Now, job: &Job, dirs: &[jobject], of: [jobject; 3]) -> Done<Vec<Look>> {
    let [place, state, model] = of;
    let block = now.object(state, "IBlockState.getBlock", &[])?;
    let first = now.has("ISmartBlockModel");
    let extended = || {
        now.object(
            block,
            "Block.getExtendedState",
            args![state, job.region, place],
        )
    };
    let seed = now.long(NONE, "MathHelper.getPositionRandom", args![place])?;
    let layers = now.items(now.object(NONE, "BlockRenderLayer.values", &[])?)?;
    by_layer(now, layers, |layer| {
        let drawn = if first {
            now.flag(block, "Block.canRenderInLayer", args![layer])?
        } else {
            now.flag(block, "Block.canRenderInLayer", args![state, layer])?
        };
        if !drawn {
            return Ok(None);
        }
        let mut model = model;
        let quads = if first {
            if now.is(model, "WeightedBakedModel")? {
                let name = "WeightedBakedModel.getAlternativeModel";
                model = now.object(model, name, args![seed])?;
            }
            if now.is(model, "ISmartBlockModel")? {
                let name = "ISmartBlockModel.handleBlockState";
                model = now.object(model, name, args![extended()?])?;
            }
            quads(now, dirs, |dir| match dir.is_null() {
                true => now.object(model, "IBakedModel.getGeneralQuads", &[]),
                false => now.object(model, "IBakedModel.getFaceQuads", args![dir]),
            })?
        } else {
            let state = extended()?;
            quads(now, dirs, |dir| {
                now.object(model, "IBakedModel.getQuads", args![state, dir, seed])
            })?
        };
        let ambient = now.flag(model, "IBakedModel.isAmbientOcclusion", &[])?;
        Ok(Some((ambient, quads)))
    })
}

type Quads = Vec<(usize, jobject)>;

/// Asks once for every layer, which the thread has to know meanwhile.
fn by_layer(
    now: Now,
    layers: Vec<jobject>,
    ask: impl Fn(jobject) -> Done<Option<(bool, Quads)>>,
) -> Done<Vec<Look>> {
    let set = |layer| now.run(NONE, "ForgeHooksClient.setRenderLayer", args![layer]);
    let mut looks = Vec::new();
    for layer in layers {
        set(layer)?;
        let found = ask(layer);
        if found.is_err() {
            set(NONE)?;
        }
        if let Some((ambient, quads)) = found? {
            looks.push(Look {
                layer,
                ambient,
                quads,
            });
        }
    }
    set(NONE)?;
    Ok(looks)
}

fn quads(now: Now, dirs: &[jobject], ask: impl Fn(jobject) -> Done<jobject>) -> Done<Quads> {
    let mut all = Vec::new();
    for side in 0..7 {
        let quads = ask(dirs.get(side).copied().unwrap_or(NONE))?;
        all.extend(now.list(quads)?.into_iter().map(|quad| (side, quad)));
    }
    Ok(all)
}

impl Known {
    /// The numbers of the parts that a block has at one place.
    fn parts(&mut self, now: Now, state: jobject, looks: &[Look]) -> Done<Vec<u32>> {
        let mut parts = Vec::new();
        // Sodium draws a face in a simpler layer only where nothing about the layer is special.
        let usual = match looks {
            [only] if self.sodium.is_some() => {
                self.layer(now, only.layer)? == self.usual_layer(now, state)?
            }
            _ => false,
        };
        for look in looks.iter().filter(|look| !look.quads.is_empty()) {
            if look.ambient != looks[0].ambient {
                return failed("only a part of it has soft light");
            }
            let layer = self.layer(now, look.layer)?;
            let mut part = Part {
                ambient: look.ambient && self.ambient,
                ..Part::default()
            };
            for &(side, quad) in &look.quads {
                let mut quad = self.quad(now, quad, usual)?;
                quad.layer = Some(layer);
                part.sides[side].push(quad);
            }
            let number = match self.own.get(&part) {
                Some(&number) => number,
                None => {
                    let number = self.catalog.part(&part);
                    self.own.insert(part, number);
                    number
                }
            };
            parts.push(number);
        }
        Ok(parts)
    }
}
