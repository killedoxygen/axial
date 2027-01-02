//! The code of the game that the engine stands for. If a mod that nobody has looked at yet has
//! changed it, the game builds its land itself.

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
];

/// The methods of one class of the game by their names and kinds.
pub type Methods = Vec<(String, String)>;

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
    classes.collect()
}

pub fn known(names: &Names) -> Vec<&'static str> {
    let mut known = KNOWN.to_vec();
    if !names.has("Forge") {
        known.push("net/fabricmc/fabric/");
    }
    known
}
