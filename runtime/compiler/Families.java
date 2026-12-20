package axial;

import java.io.IOException;
import java.util.*;
import org.objectweb.asm.Handle;
import org.objectweb.asm.tree.*;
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
        new Family("state_geometry", List.of(), Geometry::cache),
        new Family("wall_geometry", List.of("entry_bootstrap"), Geometry::walls),
        new Family("center_support", List.of("entry_bootstrap"), c -> Geometry.support(c, "$2")),
        new Family("rigid_support", List.of("entry_bootstrap"), c -> Geometry.support(c, "$3")),
        new Family("speech", List.of(), Speech::resolve),
        new Family("screen_narration", List.of("speech"), Speech::screen),
        new Family("initial_reload", List.of(), InitialReload::resolve),
        new Family("splash_exit", List.of(), Presentation::splash),
        new Family("initial_title", List.of("splash_exit"), Presentation::title),
        new Family("state_construction", List.of(), StateLink::resolve, StateLink::emit),
        new Family("resources_and_models", List.of(), Families::resources),
        new Family("preparation_cache", List.of(), Recipes::reload),
        new Family("pack_paths", List.of(), Recipes::paths),
        new Family("resource_readers", List.of(), Resources::reader),
        new Family("archive_index", List.of(), Resources::archives),
        new Family("texture_io", List.of(), Resources::textures),
        new Family("cutout_coverage", List.of(), Resources::cutout),
        new Family("shader_stages", List.of("preparation_cache"), Resources::stages),
        new Family("glyph_warmup", List.of(), Resources::fonts),
        new Family("unihex", List.of(), Resources::glyphs),
        new Family("model_recipes", List.of("resource_readers", "pack_paths", "preparation_cache"), Recipes::models),
        new Family("multipart_predicates", List.of(), Models::multipart),
        new Family("face_winding", List.of("preparation_cache"), Recipes::winding),
        new Family("model_roots", List.of(), Models::roots),
        new Family("parent_chains", List.of(), Models::parents),
        new Family("culled_faces", List.of(), Models::faces),
        new Family("palette_storage", List.of(), Families::palettes),
        new Family("collision_queries", List.of(), Families::collisions),
        new Family("voxel_motion", List.of(), Families::motion),
        new Family("block_traversal", List.of(), Families::traversal)
    );

    static String ref(String name) { return "L" + name + ";"; }

    private static String entry(Contracts c) {
        String main = CLIENT + "main/Main", boot = MC + "server/Bootstrap";
        c.hierarchy(main, "java/lang/Object");
        var entry = c.method(main, "main", PUBLIC | STATIC, "([Ljava/lang/String;)V");
        var bootstrap = c.method(boot, "bootStrap", PUBLIC | STATIC, "()V");
        c.calls(main, entry, boot, bootstrap);
        var owner = c.replace(main);
        var body = Resources.method(owner, entry);
        int calls = 0;
        for (var method : owner.methods) {
            if (method != body && (method.access & ACC_SYNTHETIC) == 0) continue;
            for (var node : method.instructions.toArray()) {
                if (node instanceof MethodInsnNode call && call.owner.equals(c.names.type(boot))
                        && call.name.equals(bootstrap.name()) && call.desc.equals(bootstrap.descriptor())
                        && call.getOpcode() == INVOKESTATIC) {
                    Geometry.wrap(method.instructions, call, "bootstrap", "");
                    calls++;
                }
            }
        }
        Resources.expect(calls == 1, main);
        var code = body.instructions;
        var report = "net/minecraft/CrashReport";
        var preload = c.names.symbol(report, "preload", "()V");
        for (var node : code.toArray()) {
            if (!(node instanceof MethodInsnNode call) || call.getOpcode() != INVOKESTATIC
                    || !call.owner.equals(c.names.type(report)) || !call.name.equals(preload.name())
                    || !call.desc.equals("()V")) continue;
            c.method(report, "preload", PUBLIC | STATIC, "()V");
            var warm = List.of(LEVEL + "block/Blocks", MC + "world/item/Items", LEVEL + "block/Block",
                LEVEL + "block/state/StateDefinition", MC + "world/entity/EntityType").stream()
                    .map(c.names::type).filter(n -> c.inputs.definition(n) != null)
                    .map(n -> n.replace('/', '.')).toList();
            code.insertBefore(call, new LdcInsnNode(new Handle(H_INVOKESTATIC, call.owner, call.name, call.desc, false)));
            code.insertBefore(call, new LdcInsnNode(String.join(",", warm)));
            code.set(call, Resources.helper("Startup", "preload", "(" + Resources.HANDLE + "Ljava/lang/String;)V"));
        }
        String nativeBoot = "com/mojang/blaze3d/platform/NativeLibrariesBootstrap";
        if (c.inputs.definition(nativeBoot) == null) return "registry";
        var load = c.method(nativeBoot, "loadLibraries", PUBLIC | STATIC, "()V");
        c.calls(main, entry, nativeBoot, load);
        String types = UTIL + "datafix/DataFixTypes";
        var field = c.field(types, "TYPES_FOR_LEVEL_LIST", PUBLIC | STATIC | ACC_FINAL, "Ljava/util/Set;");
        c.reads(main, entry, types, field);
        String fixers = UTIL + "datafix/DataFixers";
        c.calls(main, entry, fixers, c.method(fixers, "optimize", PUBLIC | STATIC, "(Ljava/util/Set;)" + FUTURE));
        int stage = 0;
        for (var node : code.toArray()) {
            if (node instanceof MethodInsnNode call && call.owner.equals(nativeBoot)
                    && call.name.equals(load.name()) && call.desc.equals(load.descriptor())) {
                Resources.expect(stage++ == 0, main);
                code.insertBefore(call, new LdcInsnNode(new Handle(
                    H_INVOKESTATIC, call.owner, call.name, call.desc, false)));
                code.set(call, Resources.helper("Startup", "load", "(" + Resources.HANDLE + ")V"));
            }
            if (node instanceof FieldInsnNode f && f.owner.equals(types) && f.name.equals(field.name())) {
                Resources.expect(stage++ == 1, main);
                code.insertBefore(f, Resources.helper("Startup", "check", "()V"));
            }
        }
        Resources.expect(stage == 2, main);
        return "native_overlap";
    }

    private static String resources(Contracts c) {
        String manager = MODELS + "ModelManager", bakery = MODELS + "ModelBakery";
        String mip = TEXTURE + "MipmapGenerator", font = CLIENT + "gui/font/providers/UnihexProvider";
        String listener = RELOAD + "PreparableReloadListener";
        String barrier = ref(listener + "$PreparationBarrier");
        String profiler = ref(UTIL + "profiling/ProfilerFiller");
        String image = "[Lcom/mojang/blaze3d/platform/NativeImage;";
        for (String owner : List.of(manager, bakery, mip, font)) c.type(owner);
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
        c.method(container, "getAndSetUnchecked", PUBLIC, "(III" + OBJECT + ")" + OBJECT);
        c.method(container, "copy", PUBLIC, "()" + ref(container));
        c.implementation(container, readOnly, "recreate", PUBLIC, "()" + ref(container));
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
        new Methods(c, container)
            .type("Strategy", layout)
            .type("Data", container + "$Data")
            .type("CountConsumer", container + "$CountConsumer")
            .type("Packed", readOnly + "$PackedData")
            .type("IdMap", MC + "core/IdMap")
            .types(UTIL, "BitStorage", "SimpleBitStorage", "ZeroBitStorage")
            .types(CHUNK, "Palette", "PaletteResize", "SingleValuePalette", "LinearPalette", "HashMapPalette", "Configuration")
            .declared("SimpleBitStorage", "getRaw", storage)
            .declared("HashMapPalette", "idFor", palette)
            .declared("HashMapPalette", "getSize", palette)
            .declared("Storage", "onResize", CHUNK + "PaletteResize")
            .declared("Storage", "maybeHas", readOnly)
            .declared("Storage", "getAll", readOnly)
            .declared("Storage", "count", readOnly)
            .declared("Storage", "pack", readOnly)
            .bind("Storage", separate ? "strategy" : "registry");
        return separate ? "standalone_strategy" : "registry_strategy";
    }

    private static Methods shapes(Contracts c, String owner) {
        return new Methods(c, owner)
            .types(SHAPES, "VoxelShape", "CubeVoxelShape", "ArrayVoxelShape", "SliceShape", "DiscreteVoxelShape",
                "BitSetDiscreteVoxelShape", "BooleanOp", "CollisionContext")
            .types(MC + "core/", "Direction", "AxisCycle")
            .type("Axis", MC + "core/Direction$Axis")
            .type("AxisDirection", MC + "core/Direction$AxisDirection")
            .type("AABB", MC + "world/phys/AABB");
    }

    private static String motion(Contracts c) {
        String voxel = SHAPES + "VoxelShape";
        c.owner(voxel, PUBLIC | ACC_ABSTRACT);
        c.method(voxel, "toAabbs", PUBLIC, "()Ljava/util/List;");
        shapes(c, voxel).bind("VoxelShape", "");
        return "axis_sweep";
    }

    private static String collisions(Contracts c) {
        String owner = SHAPES + "Shapes", shape = ref(SHAPES + "VoxelShape");
        var type = c.owner(owner, PUBLIC | ACC_FINAL);
        c.hierarchy(owner, "java/lang/Object");
        var face = c.names.symbol(owner, "blockOccludes", "(" + shape + shape + ref(MC + "core/Direction") + ")Z");
        boolean standard = type.methods.stream().anyMatch(m -> m.name.equals(face.name()) && m.desc.equals(face.descriptor()));
        shapes(c, owner).declared("BitSetDiscreteVoxelShape", "fill", SHAPES + "DiscreteVoxelShape")
            .bind("Queries", standard ? "standard" : "alternate");
        return "aligned_grid";
    }

    private static String traversal(Contracts c) {
        String owner = LEVEL + "BlockCollisions", base = LEVEL + "block/state/BlockBehaviour$BlockStateBase";
        c.owner(owner);
        c.hierarchy(owner, "com/google/common/collect/AbstractIterator");
        var next = c.method(owner, "computeNext", ACC_PROTECTED, "()" + OBJECT);
        boolean context = Contracts.calls(c.body(owner, next)).stream()
            .anyMatch(call -> call.owner().equals(c.names.type(SHAPES + "CollisionContext")));
        shapes(c, owner)
            .type("Queries", SHAPES + "Shapes")
            .types(LEVEL, "BlockGetter", "CollisionGetter")
            .types(LEVEL + "block/", "Blocks", "Block")
            .type("BlockState", LEVEL + "block/state/BlockState")
            .types(MC + "core/", "Vec3i", "BlockPos", "Cursor3D")
            .type("MutableBlockPos", MC + "core/BlockPos$MutableBlockPos")
            .declared("BlockState", "isSuffocating", base)
            .declared("BlockState", "hasLargeCollisionShape", base)
            .declared("BlockState", "getCollisionShape", base)
            .declared("BlockState", "is", context ? MC + "core/TypedInstance" : base)
            .bind("Traversal", context ? "context" : "state");
        return context ? "context_collision" : "state_collision";
    }
}
