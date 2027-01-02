//! The code of the game that the engine stands for. If a mod that nobody has looked at yet has
//! changed it, the game builds its land itself.

use super::sodium::{self, sodium};
use crate::names::Names;

/// Where the light lies. If a mod keeps it in another place, the engine asks for it.
const LIGHT: &[(&str, &[&str])] = &[
    (
        "LevelLightEngine",
        &["getLayerListener", "getRawBrightness"],
    ),
    ("LightEngine", &["getDataLayerData", "getLightValue"]),
    ("LayerLightEngine", &["getDataLayerData", "getLightValue"]),
    (
        "LayerLightSectionStorage",
        &[
            "getDataLayer",
            "getDataLayerData",
            "getLightValue",
            "swapSectionMap",
            "putSectionState",
        ],
    ),
    ("SkyLightSectionStorage", &["getLightValue"]),
    ("DataLayerStorageMap", &["getLayer"]),
];

/// The methods whose work the engine does, in all versions.
const STANDS: &[(&str, &[&str])] = &[
    ("SectionCompiler", &["compile", "handleBlockEntity"]),
    (
        "ChunkRenderDispatcher$RenderChunk$RebuildTask",
        &["compile", "handleBlockEntity"],
    ),
    ("RenderChunk", &["rebuildChunk"]),
    (
        "ModelBlockRenderer",
        &[
            "tesselateBlock",
            "tesselateWithAO",
            "tesselateWithoutAO",
            "tesselateAmbientOcclusion",
            "tesselateFlat",
            "renderModelFaceAO",
            "renderModelFaceFlat",
            "shouldRenderFace",
            "calculateShape",
            "putQuadData",
            "putQuadWithTint",
            "getTintColor",
            "computeTintColor",
            "forceOpaque",
        ],
    ),
    (
        "BlockModelRenderer",
        &[
            "renderModel",
            "renderModelSmooth",
            "renderModelFlat",
            "renderQuadsSmooth",
            "renderQuadsFlat",
            "fillQuadBounds",
        ],
    ),
    ("LiquidBlockRenderer", FLUID),
    ("FluidRenderer", FLUID),
    ("BlockFluidRenderer", &["renderFluid", "getFluidHeight"]),
    (
        "BlockRenderDispatcher",
        &["renderBatched", "renderLiquid", "getBlockModel"],
    ),
    (
        "BlockRendererDispatcher",
        &["renderBlock", "getModelForState", "getModelFromBlockState"],
    ),
    (
        "VisGraph",
        &[
            "setOpaque",
            "resolve",
            "floodFill",
            "addEdges",
            "setOpaqueCube",
            "computeVisibility",
        ],
    ),
    ("Block", &["shouldRenderFace"]),
    ("LevelRenderer", &["getLightColor"]),
    (
        "ClientLevel",
        &["getBlockTint", "calculateBlockTint", "getShade"],
    ),
    (
        "RenderChunkRegion",
        &["getBlockState", "getFluidState", "getBlockTint", "getShade"],
    ),
    ("BiomeColorHelper", &["getColorAtPos"]),
    (
        "ChunkCache",
        &[
            "getBlockState",
            "getCombinedLight",
            "getLightFor",
            "getLightForExt",
        ],
    ),
];

const FLUID: &[&str] = &[
    "tesselate",
    "isNeighborSameFluid",
    "isFaceOccludedByState",
    "isFaceOccludedByNeighbor",
    "isFaceOccludedBySelf",
    "shouldRenderFace",
    "calculateAverageHeight",
    "addWeightedHeight",
    "getHeight",
    "getWaterHeight",
    "addFace",
    "vertex",
    "getLightColor",
    "getLightCoords",
];

/// Whose code may be there: the game and its libraries, and what the engine does in the same way.
const KNOWN: &[&str] = &[
    "java/",
    "javax/",
    "net/minecraft/",
    "net/minecraftforge/",
    "net/neoforged/",
    "com/mojang/",
    "com/google/",
    "it/unimi/",
    "org/apache/",
    "org/joml/",
    "org/lwjgl/",
    "org/slf4j/",
    "org/spongepowered/",
    "com/llamalad7/mixinextras/",
    // Keeps a list of layers instead of making it again.
    "org/embeddedt/modernfix/common/mixin/perf/chunk_meshing/",
    // Gives blocks that shine soft light, which the engine asks the model for.
    "xfacthd/framedblocks/",
    // Asks for colours of its own on the thread that draws its map.
    "xaero/map/core/",
    // Build sections with their own code, in which the engine stands too.
    "net/caffeinemc/",
    "me/jellysquid/mods/sodium/",
    "org/embeddedt/embeddium/",
    // Draws the models that draw themselves, which are left to it.
    "link/infra/indium/",
    // Changes the land only for a pack of shaders, which also keeps corners in another way.
    "net/irisshaders/iris/",
    // What it brings along to speak with mods.
    "net/fabricmc/fabric/api/",
];

/// The methods of one class of the game by their names and kinds.
pub type Methods = Vec<(String, String)>;

/// The same in Sodium, in every version.
const SODIUM: &[(&str, &[&str])] = &[
    (
        sodium!("render/chunk/compile/tasks/ChunkBuilderMeshingTask"),
        &["execute"],
    ),
    (
        sodium!("render/chunk/compile/pipeline/BlockRenderer"),
        &[
            "renderModel",
            "processQuad",
            "colorizeQuad",
            "tintQuad",
            "bufferQuad",
            "attemptPassDowngrade",
            "getDowngradedPass",
            "getBufferLayer",
            "getGeometry",
            "isFaceVisible",
            "renderQuadList",
            "getVertexLight",
            "getVertexColors",
            "writeGeometry",
            "getLightingMode",
        ],
    ),
    (
        sodium!("render/frapi/render/AbstractBlockRenderContext"),
        QUADS,
    ),
    (sodium!("render/model/AbstractBlockRenderContext"), QUADS),
    (
        sodium!("render/chunk/compile/pipeline/DefaultFluidRenderer"),
        WAVES,
    ),
    (
        sodium!("render/chunk/compile/pipeline/FluidRenderer"),
        WAVES,
    ),
    (
        sodium!("model/light/smooth/SmoothLightPipeline"),
        &["calculate"],
    ),
    (sodium!("model/light/smooth/AoFaceData"), &["initLightData"]),
    (
        sodium!("model/light/flat/FlatLightPipeline"),
        &["calculate"],
    ),
    (sodium!("model/light/data/LightDataAccess"), &["compute"]),
    (
        sodium!("world/LevelSlice"),
        &["copyData", "getBlockState", "getBrightness", "getColor"],
    ),
];

const WAVES: &[&str] = &[
    "render",
    "isFullBlockFluidOccluded",
    "isFluidOccluded",
    "isSideExposed",
    "updateQuad",
    "writeQuad",
    "setVertex",
    "fluidHeight",
    "fluidCornerHeight",
    "modifyHeight",
];

const QUADS: &[&str] = &[
    "shadeQuad",
    "isFaceCulled",
    "bufferDefaultModel",
    "prepareAoInfo",
];

/// The classes that count, with their methods and whether they are about light alone.
pub fn stands(names: &Names) -> Vec<(String, Methods, bool)> {
    let all = STANDS.iter().map(|class| (class, false));
    let all = all.chain(LIGHT.iter().map(|class| (class, true)));
    let classes = all.filter_map(|((class, methods), light)| {
        let methods = methods
            .iter()
            .flat_map(|method| names.methods(&format!("{class}.{method}")));
        let methods = methods.map(|m| (m.name.clone(), m.form())).collect();
        Some((names.class(class)?, methods, light))
    });
    let sodium = SODIUM.iter().map(|(class, methods)| {
        let methods = methods.iter();
        let methods = methods.map(|method| ((*method).to_owned(), String::new()));
        ((*class).to_owned(), methods.collect::<Methods>(), false)
    });
    let sodium = sodium.flat_map(|(class, methods, light)| {
        let homes = sodium::homes(names).iter();
        homes.map(move |home| (sodium::at(home, &class), methods.clone(), light))
    });
    classes.chain(sodium).collect()
}

pub fn known(names: &Names) -> Vec<&'static str> {
    let mut known = KNOWN.to_vec();
    if !names.has("Forge") {
        known.push("net/fabricmc/fabric/");
    }
    known
}
