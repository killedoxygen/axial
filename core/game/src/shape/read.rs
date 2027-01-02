//! Reads how a world is made: its sums with their noise, and what structures want.

use super::{Block, Job, Ready};
use crate::args;
use crate::jvm::{Done, Failed, failed};
use crate::parts::{NONE, Now};
use axial_terrain::{
    AIR, Bend, Blend, Chances, Change, Curve, Cut, Graph, Islands, KINDS, LAVA, Layer, Level, Node,
    Noise, OTHER, Old, Piece, Pools, Rarity, STONE, Sea, Shift, Stack, Structures, Sum, VEINS,
    Veins, WATER, World,
};
use jni_sys::jobject;
use std::collections::HashMap;

/// A part of the sums.
macro_rules! sums {
    ($part:literal) => {
        concat!("DensityFunctions$", $part)
    };
}

/// Reads a world, or says what in it the engine doesn't know.
pub fn world(now: Now, job: &Job, settings: jobject) -> Done<Ready> {
    let setting = |name| now.get(settings, name);
    let noise = setting("NoiseGeneratorSettings.noiseSettings")?;
    let [first, count] = job.cells;
    let size = |name| Ok(now.int(noise, name, &[])? as usize);
    let cut = Cut {
        wide: size("NoiseSettings.getCellWidth")?,
        high: size("NoiseSettings.getCellHeight")?,
        count: count as usize,
        first,
    };
    let mut reading = Reading {
        now,
        graph: Graph::default(),
        seen: HashMap::new(),
    };
    let router = now.get(job.random, "RandomState.router")?;
    let mut sum = |name| reading.node(now.get(router, name)?);
    let solid = sum("NoiseRouter.finalDensity")?;
    let surface = sum("NoiseRouter.initialDensityWithoutJaggedness")?;
    let pools = if now.get_flag(settings, "NoiseGeneratorSettings.aquifersEnabled")? {
        Some(Pools {
            wall: sum("NoiseRouter.barrierNoise")?,
            flooded: sum("NoiseRouter.fluidLevelFloodednessNoise")?,
            spread: sum("NoiseRouter.fluidLevelSpreadNoise")?,
            lava: sum("NoiseRouter.lavaNoise")?,
            erosion: sum("NoiseRouter.erosion")?,
            depth: sum("NoiseRouter.depth")?,
            chances: chances(now, now.get(job.random, "RandomState.aquiferRandom")?)?,
        })
    } else {
        None
    };
    let ore = now.get_flag(settings, "NoiseGeneratorSettings.oreVeinsEnabled")?;
    let veins = if ore {
        Some(Veins {
            toggle: sum("NoiseRouter.veinToggle")?,
            ridged: sum("NoiseRouter.veinRidged")?,
            gap: sum("NoiseRouter.veinGap")?,
            chances: chances(now, now.get(job.random, "RandomState.oreRandom")?)?,
        })
    } else {
        None
    };

    let plain = |name| now.object(now.get(NONE, name)?, "Block.defaultBlockState", &[]);
    let air = plain("Blocks.AIR")?;
    let mut states = [NONE; KINDS];
    states[WATER as usize] = plain("Blocks.WATER")?;
    states[LAVA as usize] = plain("Blocks.LAVA")?;
    states[STONE as usize] = setting("NoiseGeneratorSettings.defaultBlock")?;
    let sea = sea(now, job, air, &mut states)?;
    if ore {
        let kinds = ["OreVeinifier$VeinType.COPPER", "OreVeinifier$VeinType.IRON"];
        for (i, kind) in kinds.into_iter().enumerate() {
            let kind = now.get(NONE, kind)?;
            let parts = [
                "OreVeinifier$VeinType.ore",
                "OreVeinifier$VeinType.rawOreBlock",
                "OreVeinifier$VeinType.filler",
            ];
            for (j, part) in parts.into_iter().enumerate() {
                states[VEINS as usize + i * 3 + j] = now.get(kind, part)?;
            }
        }
    }
    let mut blocks = [const { None }; KINDS];
    for (block, state) in blocks.iter_mut().zip(states) {
        if !state.is_null() && !now.env.same(state, air) {
            *block = Some(self::block(now, state)?);
        }
    }
    let world = World::new(reading.graph, cut, solid, surface, sea, pools, veins);
    let world = world.map_err(|what| Failed(format!("new land with {}", what.0)))?;
    Ok(Ready { world, blocks })
}

fn block(now: Now, state: jobject) -> Done<Block> {
    let asks = |name| now.flag(state, name, &[]);
    let fluid = now.object(state, "BlockBehaviour$BlockStateBase.getFluidState", &[])?;
    let top = |kind| {
        let counts = now.get(now.get(NONE, kind)?, "Heightmap$Types.isOpaque")?;
        now.flag(counts, "java/util/function/Predicate.test", args![state])
    };
    Ok(Block {
        state: now.env.keep(state),
        fluid: !now.flag(fluid, "FluidState.isEmpty", &[])?,
        ticks: asks("BlockBehaviour$BlockStateBase.isRandomlyTicking")?,
        tops: [
            top("Heightmap$Types.OCEAN_FLOOR_WG")?,
            top("Heightmap$Types.WORLD_SURFACE_WG")?,
        ],
    })
}

/// Which fluid stands where before there are pools.
fn sea(now: Now, job: &Job, air: jobject, states: &mut [jobject; KINDS]) -> Done<Sea> {
    let picker = now.get(job.maker, "NoiseBasedChunkGenerator.globalFluidPicker")?;
    let picker = now.object(picker, "java/util/function/Supplier.get", &[])?;
    let mut at = |y: i32| {
        let found = now.object(picker, "Aquifer$FluidPicker.computeFluid", args![0, y, 0])?;
        let state = now.get(found, "Aquifer$FluidStatus.fluidType")?;
        let same = |kind: u8| now.env.same(state, states[kind as usize]);
        let fluid = if now.env.same(state, air) {
            AIR
        } else if same(WATER) {
            WATER
        } else if same(LAVA) {
            LAVA
        } else {
            states[OTHER as usize] = state;
            OTHER
        };
        let top = now.get_int(found, "Aquifer$FluidStatus.fluidLevel")?;
        Ok(Level { top, fluid })
    };
    const FAR: i32 = 1 << 20;
    let sea = Sea {
        deep: at(-FAR)?,
        sea: at(FAR)?,
    };
    let border = sea.border();
    if at(border - 1)? != sea.deep || at(border)? != sea.sea {
        return failed("a sea of another kind");
    }
    Ok(sea)
}

fn chances(now: Now, random: jobject) -> Done<Chances> {
    let new = "XoroshiroRandomSource$XoroshiroPositionalRandomFactory";
    let old = "LegacyRandomSource$LegacyPositionalRandomFactory";
    if now.exactly(random, new)? {
        let half = |name| now.get_long(random, name);
        Ok(Chances::New([
            half("XoroshiroRandomSource$XoroshiroPositionalRandomFactory.seedLo")?,
            half("XoroshiroRandomSource$XoroshiroPositionalRandomFactory.seedHi")?,
        ]))
    } else if now.exactly(random, old)? {
        let seed = "LegacyRandomSource$LegacyPositionalRandomFactory.seed";
        Ok(Chances::Old(now.get_long(random, seed)?))
    } else {
        failed("new land with another kind of chance")
    }
}

/// What structures in and around a chunk want, or nothing if a mod has its own way.
pub fn ground(now: Now, from: jobject) -> Done<Option<Structures>> {
    let mut all = Structures::default();
    if now.exactly(from, sums!("BeardifierMarker"))? {
        return Ok(Some(all));
    }
    if !now.exactly(from, "Beardifier")? {
        return Ok(None);
    }
    // The game goes through these lists again and again, so they have to be at their beginning.
    let each = |name, with: &mut dyn FnMut(jobject) -> Done| {
        let list = now.get(from, name)?;
        while now.flag(list, "java/util/Iterator.hasNext", &[])? {
            let item = now.object(list, "java/util/Iterator.next", &[])?;
            with(item)?;
            now.env.drop(item);
        }
        let back = "it/unimi/dsi/fastutil/objects/ObjectListIterator.back";
        now.int(list, back, args![i32::MAX]).map(|_| ())
    };
    each("Beardifier.pieceIterator", &mut |piece| {
        now.env.within(8, || {
            let kind = now.get(piece, "Beardifier$Rigid.terrainAdjustment")?;
            let blend = match now.int(kind, "java/lang/Enum.ordinal", &[])? {
                0 => return Ok(()),
                1 => Blend::Bury,
                2 => Blend::Thin,
                3 => Blend::Box,
                4 => Blend::Inside,
                _ => return failed("a structure that blends in its own way"),
            };
            let block = now.get(piece, "Beardifier$Rigid.box")?;
            let side = |name| now.get_int(block, name);
            all.pieces.push(Piece {
                from: [
                    side("BoundingBox.minX")?,
                    side("BoundingBox.minY")?,
                    side("BoundingBox.minZ")?,
                ],
                to: [
                    side("BoundingBox.maxX")?,
                    side("BoundingBox.maxY")?,
                    side("BoundingBox.maxZ")?,
                ],
                blend,
                floor: now.get_int(piece, "Beardifier$Rigid.groundLevelDelta")?,
            });
            Ok(())
        })
    })?;
    each("Beardifier.junctionIterator", &mut |joint| {
        let side = |name| now.get_int(joint, name);
        all.joints.push([
            side("JigsawJunction.sourceX")?,
            side("JigsawJunction.sourceGroundY")?,
            side("JigsawJunction.sourceZ")?,
        ]);
        Ok(())
    })?;
    Ok(Some(all))
}

/// Sums that are being read. What the game uses in several places is read once.
struct Reading {
    now: Now,
    graph: Graph,
    /// Objects by the number that Java gives them.
    seen: HashMap<i32, Vec<(jobject, Node)>>,
}

impl Reading {
    fn node(&mut self, of: jobject) -> Done<Node> {
        let now = self.now;
        let number = now.int(NONE, "java/lang/System.identityHashCode", args![of])?;
        let same = self.seen.get(&number).into_iter().flatten();
        let mut same = same.filter(|(seen, _)| now.env.same(*seen, of));
        if let Some((_, node)) = same.next() {
            return Ok(*node);
        }
        let node = self.read(of)?;
        self.seen.entry(number).or_default().push((of, node));
        Ok(node)
    }

    fn part(&mut self, of: jobject, name: &'static str) -> Done<Node> {
        self.node(self.now.get(of, name)?)
    }

    fn held(&mut self, of: jobject, name: &'static str) -> Done<Node> {
        let holder = self.now.get(of, name)?;
        self.node(self.now.object(holder, "Holder.value", &[])?)
    }

    fn read(&mut self, of: jobject) -> Done<Node> {
        let now = self.now;
        let is = |name| now.exactly(of, name);
        let number = |name| now.get_double(of, name);
        let kind = |name| now.int(now.get(of, name)?, "java/lang/Enum.ordinal", &[]);
        let sum = if is(sums!("Constant"))? {
            Sum::Constant(number(sums!("Constant.value"))?)
        } else if is(sums!("HolderHolder"))? {
            return self.held(of, sums!("HolderHolder.function"));
        } else if is(sums!("Marker"))? {
            let inner = self.part(of, sums!("Marker.wrapped"))?;
            match kind(sums!("Marker.type"))? {
                0 => Sum::Between(inner),
                1 => return Ok(self.graph.flat(inner)),
                2 => Sum::Column(inner),
                3 => Sum::Once(inner),
                _ => return failed("new land that is remembered in another way"),
            }
        } else if is(sums!("Ap2"))? {
            let a = self.part(of, sums!("Ap2.argument1"))?;
            let second = now.get(of, sums!("Ap2.argument2"))?;
            let b = self.node(second)?;
            match kind(sums!("Ap2.type"))? {
                0 => Sum::Add(a, b),
                1 => Sum::Multiply(a, b),
                2 => Sum::Least(a, b, now.double(second, "DensityFunction.minValue", &[])?),
                _ => Sum::Most(a, b, now.double(second, "DensityFunction.maxValue", &[])?),
            }
        } else if is(sums!("MulOrAdd"))? {
            let input = self.part(of, sums!("MulOrAdd.input"))?;
            let by = number(sums!("MulOrAdd.argument"))?;
            match kind(sums!("MulOrAdd.specificType"))? {
                0 => Sum::Times(input, by),
                _ => Sum::Plus(input, by),
            }
        } else if is(sums!("Mapped"))? {
            let input = self.part(of, sums!("Mapped.input"))?;
            let change = match kind(sums!("Mapped.type"))? {
                0 => Change::Abs,
                1 => Change::Square,
                2 => Change::Cube,
                3 => Change::HalfNegative,
                4 => Change::QuarterNegative,
                5 => Change::Squeeze,
                _ => return failed("new land with an unknown sum"),
            };
            Sum::Change(change, input)
        } else if is(sums!("Clamp"))? {
            Sum::Clamp {
                input: self.part(of, sums!("Clamp.input"))?,
                least: number(sums!("Clamp.minValue"))?,
                most: number(sums!("Clamp.maxValue"))?,
            }
        } else if is(sums!("RangeChoice"))? {
            Sum::Choice {
                input: self.part(of, sums!("RangeChoice.input"))?,
                from: number(sums!("RangeChoice.minInclusive"))?,
                to: number(sums!("RangeChoice.maxExclusive"))?,
                inside: self.part(of, sums!("RangeChoice.whenInRange"))?,
                outside: self.part(of, sums!("RangeChoice.whenOutOfRange"))?,
            }
        } else if is(sums!("Spline"))? {
            match self.bend(now.get(of, sums!("Spline.spline"))?)? {
                Bend::Value(value) => Sum::Constant(value.into()),
                Bend::Curve(curve) => Sum::Spline(curve),
            }
        } else if is(sums!("YClampedGradient"))? {
            Sum::Slope {
                heights: [
                    now.get_int(of, sums!("YClampedGradient.fromY"))?,
                    now.get_int(of, sums!("YClampedGradient.toY"))?,
                ],
                values: [
                    number(sums!("YClampedGradient.fromValue"))?,
                    number(sums!("YClampedGradient.toValue"))?,
                ],
            }
        } else if is(sums!("Noise"))? {
            Sum::Noise {
                noise: self.noise(of, sums!("Noise.noise"))?,
                across: number(sums!("Noise.xzScale"))?,
                up: number(sums!("Noise.yScale"))?,
            }
        } else if is(sums!("ShiftedNoise"))? {
            Sum::Moved {
                by: [
                    self.part(of, sums!("ShiftedNoise.shiftX"))?,
                    self.part(of, sums!("ShiftedNoise.shiftY"))?,
                    self.part(of, sums!("ShiftedNoise.shiftZ"))?,
                ],
                noise: self.noise(of, sums!("ShiftedNoise.noise"))?,
                across: number(sums!("ShiftedNoise.xzScale"))?,
                up: number(sums!("ShiftedNoise.yScale"))?,
            }
        } else if is(sums!("ShiftA"))? {
            Sum::Shift(self.noise(of, sums!("ShiftA.offsetNoise"))?, Shift::X)
        } else if is(sums!("ShiftB"))? {
            Sum::Shift(self.noise(of, sums!("ShiftB.offsetNoise"))?, Shift::Z)
        } else if is(sums!("Shift"))? {
            Sum::Shift(self.noise(of, sums!("Shift.offsetNoise"))?, Shift::Whole)
        } else if is(sums!("WeirdScaledSampler"))? {
            let rarity = match kind(sums!("WeirdScaledSampler.rarityValueMapper"))? {
                0 => Rarity::Caves,
                1 => Rarity::Tunnels,
                _ => return failed("new land with an unknown kind of cave"),
            };
            Sum::Rare {
                input: self.part(of, sums!("WeirdScaledSampler.input"))?,
                noise: self.noise(of, sums!("WeirdScaledSampler.noise"))?,
                rarity,
            }
        } else if is(sums!("EndIslandDensityFunction"))? {
            let noise = now.get(of, sums!("EndIslandDensityFunction.islandNoise"))?;
            let spots = now.env.ints(now.get(noise, "SimplexNoise.p")?)?;
            let Some(spots) = spots.first_chunk::<256>() else {
                return failed("islands with less noise");
            };
            let spots = Box::new(spots.map(|spot| spot as u8));
            Sum::Islands(self.graph.islands(Islands(spots)))
        } else if is("BlendedNoise")? {
            let old = self.old(of)?;
            Sum::Old(self.graph.old(old))
        } else if is(sums!("BlendAlpha"))? {
            Sum::Constant(1.0)
        } else if is(sums!("BlendOffset"))? {
            Sum::Constant(0.0)
        } else if is(sums!("BlendDensity"))? {
            return self.part(of, sums!("BlendDensity.input"));
        } else if is(sums!("BeardifierMarker"))? {
            Sum::Ground
        } else {
            let class = now.env.class_of(of);
            return failed(format!("new land with a sum of {}", now.env.name(class)?));
        };
        Ok(self.graph.add(sum))
    }

    fn bend(&mut self, of: jobject) -> Done<Bend> {
        let now = self.now;
        if now.exactly(of, "CubicSpline$Constant")? {
            return Ok(Bend::Value(
                now.get_float(of, "CubicSpline$Constant.value")?,
            ));
        }
        let along = now.get(of, "CubicSpline$Multipoint.coordinate")?;
        if !now.exactly(along, sums!("Spline$Coordinate"))? {
            return failed("a curve along something unknown");
        }
        let along = self.held(along, sums!("Spline$Coordinate.function"))?;
        let values = now.list(now.get(of, "CubicSpline$Multipoint.values")?)?;
        let values = values.into_iter().map(|value| self.bend(value));
        let values = values.collect::<Done<_>>()?;
        let numbers = |name| now.env.floats(now.get(of, name)?);
        Ok(Bend::Curve(self.graph.curve(Curve {
            along,
            places: numbers("CubicSpline$Multipoint.locations")?,
            values,
            slopes: numbers("CubicSpline$Multipoint.derivatives")?,
        })))
    }

    fn noise(&mut self, of: jobject, name: &'static str) -> Done<u32> {
        let now = self.now;
        let noise = now.get(now.get(of, name)?, "DensityFunction$NoiseHolder.noise")?;
        if !now.exactly(noise, "NormalNoise")? {
            return failed("new land with an unknown noise");
        }
        let noise = now.env.within(64, || {
            Ok(Noise {
                first: self.stack(now.get(noise, "NormalNoise.first")?)?,
                second: self.stack(now.get(noise, "NormalNoise.second")?)?,
                strength: now.get_double(noise, "NormalNoise.valueFactor")?,
            })
        })?;
        Ok(self.graph.noise(noise))
    }

    fn stack(&self, of: jobject) -> Done<Stack> {
        let now = self.now;
        let strengths = now.get(of, "PerlinNoise.amplitudes")?;
        let layers = self.layers(of)?.into_iter().enumerate().map(|(i, layer)| {
            let name = "it/unimi/dsi/fastutil/doubles/DoubleList.getDouble";
            let strength = |layer| Ok((layer, now.double(strengths, name, args![i as i32])?));
            layer.map(strength).transpose()
        });
        Ok(Stack::new(
            layers.collect::<Done<_>>()?,
            now.get_double(of, "PerlinNoise.lowestFreqInputFactor")?,
            now.get_double(of, "PerlinNoise.lowestFreqValueFactor")?,
        ))
    }

    fn layers(&self, of: jobject) -> Done<Vec<Option<Layer>>> {
        let now = self.now;
        let layers = now.items(now.get(of, "PerlinNoise.noiseLevels")?)?;
        let layers = layers.into_iter().map(|layer| {
            if layer.is_null() {
                return Ok(None);
            }
            let mut spots = [0; 256];
            now.env
                .bytes(now.get(layer, "ImprovedNoise.p")?, &mut spots)?;
            let at = [
                now.get_double(layer, "ImprovedNoise.xo")?,
                now.get_double(layer, "ImprovedNoise.yo")?,
                now.get_double(layer, "ImprovedNoise.zo")?,
            ];
            Ok(Some(Layer::new(spots, at)))
        });
        layers.collect()
    }

    fn old(&self, of: jobject) -> Done<Old> {
        let now = self.now;
        let layers = |name, count| {
            let mut layers = self.layers(now.get(of, name)?)?;
            if layers.len() != count {
                return failed("new land with another number of layers");
            }
            layers.reverse();
            Ok(layers)
        };
        let number = |name| now.get_double(of, name);
        Ok(Old {
            low: layers("BlendedNoise.minLimitNoise", 16)?,
            high: layers("BlendedNoise.maxLimitNoise", 16)?,
            choice: layers("BlendedNoise.mainNoise", 8)?,
            scale: [
                number("BlendedNoise.xzMultiplier")?,
                number("BlendedNoise.yMultiplier")?,
            ],
            factor: [
                number("BlendedNoise.xzFactor")?,
                number("BlendedNoise.yFactor")?,
            ],
            smear: number("BlendedNoise.smearScaleMultiplier")?,
        })
    }
}
