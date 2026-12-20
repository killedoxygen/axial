package axial;

import java.io.IOException;
import java.util.*;
import java.util.function.Function;
import static org.objectweb.asm.Opcodes.*;

/** Structural choices describe APIs, never a release number or a loader brand. */
final class Families {
    private static final String MC = "net/minecraft/";
    private static final String LEVEL = MC + "world/level/";
    private static final String CHUNK = LEVEL + "chunk/";
    private static final String PACK = MC + "server/packs/";
    private static final String RELOAD = PACK + "resources/";
    private static final String CLIENT = MC + "client/";
    private static final String TEXTURE = CLIENT + "renderer/texture/";
    private static final String MODELS = CLIENT + "resources/model/";
    private static final String SHAPES = MC + "world/phys/shapes/";
    private static final String UTIL = MC + "util/";
    private static final String CONCURRENT = "Ljava/util/concurrent/";
    private static final String EXEC = CONCURRENT + "Executor;";
    private static final String FUTURE = CONCURRENT + "CompletableFuture;";
    private static final String OBJECT = "Ljava/lang/Object;";
    private static final String CODEC = "Lcom/mojang/serialization/Codec;";
    private static final int PUBLIC = ACC_PUBLIC, STATIC = ACC_STATIC, ABSTRACT = ACC_ABSTRACT;

    interface Emitter {
        Map<String, byte[]> emit(Inputs inputs, String adapter) throws IOException;
    }

    record Family(String id, List<String> requires, Function<Contracts, String> resolver, Emitter emitter) {
        Family(String id, List<String> requires, Function<Contracts, String> resolver) {
            this(id, requires, resolver, null);
        }
    }

    static final List<Family> ALL = List.of(
        new Family("entry_bootstrap", List.of(), Families::entry),
        new Family("state_construction", List.of(), StateLink::resolve, StateLink::emit),
        new Family("resources_and_models", List.of("entry_bootstrap"), Families::resources),
        new Family("palette_storage", List.of(), Families::palettes),
        new Family("collision_queries", List.of(), Families::collisions)
    );

    static String ref(String name) { return "L" + name + ";"; }

    private static String entry(Contracts c) {
        String main = CLIENT + "main/Main", client = CLIENT + "Minecraft", boot = MC + "server/Bootstrap";
        c.owner(main);
        c.owner(boot);
        c.hierarchy(main, "java/lang/Object");
        c.hierarchy(boot, "java/lang/Object");
        var entry = c.method(main, "main", PUBLIC | STATIC, "([Ljava/lang/String;)V");
        var bootstrap = c.method(boot, "bootStrap", PUBLIC | STATIC, "()V");
        c.calls(main, entry, boot, bootstrap);
        c.method(client, "<init>", PUBLIC, "(" + ref(CLIENT + "main/GameConfig") + ")V");
        c.method(client, "run", PUBLIC, "()V");
        c.method(client, "reloadResourcePacks", PUBLIC, "()" + FUTURE);
        c.method(RELOAD + "ReloadableResourceManager", "createReload", PUBLIC,
            "(" + EXEC + EXEC + FUTURE + "Ljava/util/List;)" + ref(RELOAD + "ReloadInstance"));
        String util = c.inputs.definition(c.names.type(UTIL + "Util")) == null ? MC + "Util" : UTIL + "Util";
        var executor = c.method(util, "backgroundExecutor", PUBLIC | STATIC, "()" + CONCURRENT + "ExecutorService;",
            "()" + ref(MC + "TracingExecutor"));
        c.method(UTIL + "datafix/DataFixers", "getDataFixer", PUBLIC | STATIC, "()Lcom/mojang/datafixers/DataFixer;");
        return executor.descriptor().endsWith("ExecutorService;") ? "executor_service" : "tracing_executor";
    }

    private static String resources(Contracts c) {
        String manager = MODELS + "ModelManager", bakery = MODELS + "ModelBakery";
        String mip = TEXTURE + "MipmapGenerator", font = CLIENT + "gui/font/providers/UnihexProvider";
        String listener = RELOAD + "PreparableReloadListener";
        String barrier = ref(listener + "$PreparationBarrier");
        String profiler = ref(UTIL + "profiling/ProfilerFiller");
        String image = "[Lcom/mojang/blaze3d/platform/NativeImage;";
        for (String owner : List.of(manager, bakery, mip, font)) c.owner(owner);
        c.hierarchy(bakery, "java/lang/Object");
        c.hierarchy(mip, "java/lang/Object");
        c.hierarchy(font, "java/lang/Object", "com/mojang/blaze3d/font/GlyphProvider");
        c.method(TEXTURE + "TextureAtlas", "upload", PUBLIC, "(" + ref(TEXTURE + "SpriteLoader$Preparations") + ")V");
        c.method(PACK + "PackResources", "listResources", PUBLIC | ABSTRACT,
            "(" + ref(PACK + "PackType") + "Ljava/lang/String;Ljava/lang/String;" + ref(PACK + "PackResources$ResourceOutput") + ")V");
        c.method(RELOAD + "ResourceManager", "listResources", PUBLIC | ABSTRACT,
            "(Ljava/lang/String;Ljava/util/function/Predicate;)Ljava/util/Map;",
            "(Ljava/lang/String;" + ref(RELOAD + "ResourceManager$Selector") + ")Ljava/util/Map;");
        c.implementation(manager, listener, "reload", PUBLIC,
            "(" + barrier + ref(RELOAD + "ResourceManager") + profiler + profiler + EXEC + EXEC + ")" + FUTURE,
            "(" + ref(listener + "$SharedState") + EXEC + barrier + EXEC + ")" + FUTURE);
        var bake = c.method(bakery, "bakeModels", PUBLIC, "(Ljava/util/function/BiFunction;)V",
            "(" + ref(bakery + "$TextureGetter") + ")V", "(" + ref(MODELS + "sprite/MaterialBaker") + EXEC + ")" + FUTURE);
        c.method(mip, "generateMipLevels", PUBLIC | STATIC, "(" + image + "I)" + image,
            "(" + ref(MC + "resources/Identifier") + image + "I" + ref(TEXTURE + "MipmapStrategy") +
            "FLcom/mojang/blaze3d/platform/Transparency;)" + image);
        c.method(font, "readFromStream", STATIC, "(Ljava/io/InputStream;" + ref(font + "$ReaderOutput") + ")V");
        if (bake.descriptor().endsWith(FUTURE)) {
            c.hierarchy(manager, "java/lang/Object", listener);
            return "material_baker";
        }
        c.hierarchy(manager, "java/lang/Object", listener, "java/lang/AutoCloseable");
        return bake.descriptor().contains("BiFunction") ? "texture_function" : "texture_getter";
    }

    private static String palettes(Contracts c) {
        String container = CHUNK + "PalettedContainer", readOnly = CHUNK + "PalettedContainerRO";
        String palette = CHUNK + "Palette", storage = UTIL + "BitStorage";
        String id = ref(MC + "core/IdMap"), buffer = ref(MC + "network/FriendlyByteBuf");
        c.owner(container);
        c.hierarchy(container, "java/lang/Object", CHUNK + "PaletteResize", readOnly);
        var strategy = c.field(container, "strategy", ACC_PRIVATE | ACC_FINAL,
            ref(CHUNK + "Strategy"), ref(container + "$Strategy"));
        boolean separate = strategy.descriptor().equals(c.names.descriptor(ref(CHUNK + "Strategy")));
        String layout = separate ? CHUNK + "Strategy" : container + "$Strategy";
        c.method(layout, "getIndex", PUBLIC, "(III)I");
        var data = c.field(container, "data", ACC_PRIVATE | ACC_VOLATILE, ref(container + "$Data"));
        var get = c.method(container, "get", ACC_PROTECTED, "(I)" + OBJECT);
        c.reads(container, get, container, data);
        c.implementation(container, readOnly, "get", PUBLIC, "(III)" + OBJECT);
        c.method(container, "set", PUBLIC, "(III" + OBJECT + ")V");
        c.method(container, "getAndSet", PUBLIC, "(III" + OBJECT + ")" + OBJECT);
        c.method(container, "read", PUBLIC, "(" + buffer + ")V");
        c.implementation(container, readOnly, "write", PUBLIC, "(" + buffer + ")V");
        String params = (separate ? "" : id) + ref(layout);
        String packed = ref(readOnly + "$PackedData");
        c.type(readOnly + "$PackedData");
        c.implementation(container, readOnly, "pack", PUBLIC, "(" + params + ")" + packed);
        c.method(container, "unpack", (separate ? PUBLIC : ACC_PRIVATE) | STATIC,
            "(" + params + packed + ")Lcom/mojang/serialization/DataResult;");
        for (String codec : List.of("codecRO", "codecRW"))
            c.method(container, codec, PUBLIC | STATIC, "(" + (separate ? "" : id) + CODEC + ref(layout) + OBJECT + ")" + CODEC);
        for (String kind : List.of("SingleValuePalette", "LinearPalette", "HashMapPalette", "GlobalPalette")) {
            c.hierarchy(CHUNK + kind, "java/lang/Object", palette);
            c.implementation(CHUNK + kind, palette, "valueFor", PUBLIC, "(I)" + OBJECT);
            c.implementation(CHUNK + kind, palette, "idFor", PUBLIC,
                "(" + OBJECT + (separate ? ref(CHUNK + "PaletteResize") : "") + ")I");
        }
        for (String kind : List.of("SimpleBitStorage", "ZeroBitStorage")) {
            c.hierarchy(UTIL + kind, "java/lang/Object", storage);
            c.implementation(UTIL + kind, storage, "get", PUBLIC, "(I)I");
            c.implementation(UTIL + kind, storage, "set", PUBLIC, "(II)V");
            c.implementation(UTIL + kind, storage, "unpack", PUBLIC, "([I)V");
        }
        return separate ? "standalone_strategy" : "registry_strategy";
    }

    private static String collisions(Contracts c) {
        String voxel = SHAPES + "VoxelShape", shapes = SHAPES + "Shapes", query = LEVEL + "BlockCollisions";
        String box = ref(MC + "world/phys/AABB"), axis = ref(MC + "core/Direction$Axis");
        c.owner(query);
        c.owner(shapes, PUBLIC | ACC_FINAL);
        c.hierarchy(shapes, "java/lang/Object");
        c.hierarchy(query, "com/google/common/collect/AbstractIterator");
        c.method(query, "computeNext", ACC_PROTECTED, "()" + OBJECT);
        c.method(LEVEL + "CollisionGetter", "getBlockCollisions", PUBLIC,
            "(" + ref(MC + "world/entity/Entity") + box + ")Ljava/lang/Iterable;");
        c.method(shapes, "joinUnoptimized", PUBLIC | STATIC,
            "(" + ref(voxel) + ref(voxel) + ref(SHAPES + "BooleanOp") + ")" + ref(voxel));
        c.method(shapes, "collide", PUBLIC | STATIC, "(" + axis + box + "Ljava/lang/Iterable;D)D");
        c.method(voxel, "collide", PUBLIC, "(" + axis + box + "D)D");
        c.method(voxel, "toAabbs", PUBLIC, "()Ljava/util/List;");
        return "voxel_iterator";
    }
}
