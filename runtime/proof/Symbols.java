package axial;

import com.google.gson.Gson;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

/** Generate the independent JVM probe's reflection names from the mappings of the request. */
public final class Symbols {
    private record Mappings(String namespace, Inputs.FileSpec official, Inputs.FileSpec srg, Inputs.FileSpec mappings) {}

    private final Names names;
    private final Map<String, String> labels = new TreeMap<>();

    private Symbols(Names names) { this.names = names; }

    private String type(String name) {
        String owner = "net/minecraft/" + name;
        labels.put(name.substring(name.lastIndexOf('/') + 1), names.type(owner).replace('/', '.'));
        return owner;
    }

    private static String ref(String type) { return "L" + type + ";"; }

    /** Releases disagree on some result types. The first descriptor that the mappings know wins. */
    private void member(String owner, String name, String... descriptors) {
        labels.put(owner.substring(owner.lastIndexOf('/') + 1) + "." + name, Arrays.stream(descriptors)
            .map(descriptor -> names.symbol(owner, name, descriptor).name()).filter(found -> !found.equals(name)).findFirst().orElse(name));
    }

    private void gameplay(boolean separate) {
        String level = "world/level/", chunk = level + "chunk/", shapes = "world/phys/shapes/";
        String container = type(chunk + "PalettedContainer"), ro = type(chunk + "PalettedContainerRO");
        String layout = type(chunk + (separate ? "Strategy" : "PalettedContainer$Strategy"));
        String data = type(chunk + "PalettedContainer$Data"), packed = type(chunk + "PalettedContainerRO$PackedData");
        String storage = type("util/BitStorage"), id = type("core/IdMap"), buffer = type("network/FriendlyByteBuf");
        String object = "Ljava/lang/Object;", codec = "Lcom/mojang/serialization/Codec;";
        String state = type(level + "block/state/BlockState"), block = type(level + "block/Block");
        member(block, "BLOCK_STATE_REGISTRY", ref(type("core/IdMapper")));
        member(state, "CODEC", codec);
        if (separate) member(layout, "createForBlockStates", "(" + ref(id) + ")" + ref(layout));
        else member(layout, "SECTION_STATES", ref(layout));
        String map = separate ? "" : ref(id);
        member(container, "codecRW", "(" + map + codec + ref(layout) + object + ")" + codec);
        member(container, "data", ref(data));
        member(data, "storage", ref(storage));
        member(data, "palette", ref(type(chunk + "Palette")));
        member(data, "configuration", ref(type(chunk + (separate ? "Configuration" : "PalettedContainer$Configuration"))));
        member(storage, "unpack", "([I)V");
        member(ro, "get", "(III)" + object);
        member(ro, "maybeHas", "(Ljava/util/function/Predicate;)Z");
        member(ro, "getAll", "(Ljava/util/function/Consumer;)V");
        member(ro, "count", "(" + ref(type(chunk + "PalettedContainer$CountConsumer")) + ")V");
        member(container, "copy", "()" + ref(container));
        member(ro, "recreate", "()" + ref(container));
        member(ro, "write", "(" + ref(buffer) + ")V");
        member(container, "read", "(" + ref(buffer) + ")V");
        member(container, "set", "(III" + object + ")V");
        for (String op : List.of("getAndSet", "getAndSetUnchecked")) member(container, op, "(III" + object + ")" + object);
        for (String op : List.of("acquire", "release")) member(container, op, "()V");
        member(ro, "pack", "(" + map + ref(layout) + ")" + ref(packed));
        member(packed, "paletteEntries", "()Ljava/util/List;");
        member(packed, "storage", "()Ljava/util/Optional;");
        member(container, "unpack", "(" + map + ref(layout) + ref(packed) + ")Lcom/mojang/serialization/DataResult;");
        String nbt = type("nbt/NbtIo"), compound = ref(type("nbt/CompoundTag"));
        member(nbt, "read", "(Ljava/io/DataInput;)" + compound);
        member(nbt, "write", "(" + compound + "Ljava/io/DataOutput;)V");
        member(type("nbt/NbtOps"), "INSTANCE", "Lnet/minecraft/nbt/NbtOps;");

        String shape = type(shapes + "VoxelShape"), query = type(shapes + "Shapes"), op = type(shapes + "BooleanOp");
        String axis = ref(type("core/Direction$Axis")), face = ref(type("core/Direction")), box = ref(type("world/phys/AABB"));
        String pair = "(" + ref(shape) + ref(shape), merge = pair + ref(op) + ")";
        for (String operation : List.of("OR", "AND", "ONLY_FIRST", "ONLY_SECOND", "NOT_SAME"))
            member(op, operation, ref(op));
        member(shape, "collide", "(" + axis + box + "D)D");
        member(query, "collide", "(" + axis + box + "Ljava/lang/Iterable;D)D");
        member(query, "joinIsNotEmpty", merge + "Z");
        member(query, "joinUnoptimized", merge + ref(shape));
        member(query, "faceShapeOccludes", pair + ")Z");
        member(query, "box", "(DDDDDD)" + ref(shape));
        for (String f : List.of("mergedFaceOccludes", separate ? "blockOccludes" : "blockOccudes"))
            member(query, f, pair + face + ")Z");
        String stateBase = type(level + "block/state/BlockBehaviour$BlockStateBase");
        String getter = type(level + "BlockGetter"), pos = ref(type("core/BlockPos"));
        String args = "(" + ref(getter) + pos + ")";
        for (String f : List.of("getShape", "getCollisionShape", "getBlockSupportShape"))
            member(stateBase, f, args + ref(shape));
        member(stateBase, "getOcclusionShape", (separate ? "()" : args) + ref(shape));
        String view = type(level + "CollisionGetter");
        member(view, "getChunkForCollisions", "(II)" + ref(getter));
        member(getter, "getBlockState", "(" + pos + ")" + ref(state));
        type(level + "BlockCollisions");
        String contact = "(" + ref(type("world/entity/Entity")) + box + ")";
        member(view, "noCollision", contact + "Z");
        member(view, "getEntityCollisions", contact + "Ljava/util/List;");
        member(query, "block", "()" + ref(shape));
        String section = type(chunk + "LevelChunkSection");
        member(section, "getBlockState", "(III)" + ref(state));
        String fluid = ref(type(level + "material/FluidState"));
        member(getter, "getFluidState", "(" + pos + ")" + fluid);
        member(section, "getFluidState", "(III)" + fluid);
        for (String coordinate : List.of("getX", "getY", "getZ")) member(type("core/Vec3i"), coordinate, "()I");
    }

    /** A client with separate palette strategies also keeps occlusion shapes on the state itself. */
    private void collect(boolean separate) {
        gameplay(separate);
        String def = type("world/level/block/state/StateDefinition");
        String state = type("world/level/block/state/StateHolder");
        String property = type("world/level/block/state/properties/Property");
        String bool = type("world/level/block/state/properties/BooleanProperty");
        String registry = type("core/registries/BuiltInRegistries");
        String client = type("client/Minecraft");
        String world = "world/level/";
        String base = type(world + "block/state/BlockBehaviour$BlockStateBase");
        String cache = type(world + "block/state/BlockBehaviour$BlockStateBase$Cache");
        String voxel = type("world/phys/shapes/VoxelShape");
        String box = type("world/phys/AABB");
        member(base, "cache", ref(cache));
        member(cache, "collisionShape", ref(voxel));
        if (separate) {
            member(base, "occlusionShape", ref(voxel));
            member(base, "occlusionShapesByFace", "[" + ref(voxel));
        } else {
            member(cache, "occlusionShapes", "[" + ref(voxel));
        }
        member(cache, "faceSturdy", "[Z");
        member(cache, "isCollisionShapeFullBlock", "Z");
        member(cache, "largeCollisionShape", "Z");
        type(world + "block/WallBlock");
        String view = type(world + "BlockGetter");
        String pos = type("core/BlockPos");
        String context = type("world/phys/shapes/CollisionContext");
        member(type(world + "EmptyBlockGetter"), "INSTANCE", "Lnet/minecraft/world/level/EmptyBlockGetter;");
        member(pos, "ZERO", ref(pos));
        member(context, "empty", "()" + ref(context));
        member(type(world + "block/state/BlockBehaviour"), "getShape", "(" + ref(type(world + "block/state/BlockState"))
            + ref(view) + ref(pos) + ref(context) + ")" + ref(voxel));
        member(voxel, "toAabbs", "()Ljava/util/List;");
        for (String coord : List.of("minX", "minY", "minZ", "maxX", "maxY", "maxZ")) member(box, coord, "D");
        member(type("core/IdMap"), "getId", "(Ljava/lang/Object;)I");
        String object = "Ljava/lang/Object;", value = "Ljava/lang/Comparable;", prop = ref(property);
        type("client/gui/screens/TitleScreen");
        member(client, "getOverlay", "()Lnet/minecraft/client/gui/screens/Overlay;");
        member(client, "screen", "Lnet/minecraft/client/gui/screens/Screen;");
        member(client, "player", "Lnet/minecraft/client/player/LocalPlayer;");
        member(client, "getInstance", "()" + ref(client));
        member(client, "run", "()V");
        member(client, "stop", "()V");
        member(type("SharedConstants"), "tryDetectVersion", "()V");
        member(type("server/Bootstrap"), "bootStrap", "()V");
        member(type("core/Registry"), "getKey", "(" + object + ")Lnet/minecraft/resources/ResourceLocation;",
            "(" + object + ")Lnet/minecraft/resources/Identifier;");
        for (String field : List.of("BLOCK", "FLUID"))
            member(registry, field, "Lnet/minecraft/core/DefaultedRegistry;");
        for (String owner : List.of("block/Block", "material/Fluid"))
            member(type(world + owner), "getStateDefinition", "()" + ref(def));
        member(def, "getPossibleStates", "()Lcom/google/common/collect/ImmutableList;");
        member(def, "getProperties", "()Ljava/util/Collection;");
        member(bool, "create", "(Ljava/lang/String;)" + ref(bool));
        member(property, "getPossibleValues", "()Ljava/util/Collection;", "()Ljava/util/List;");
        member(property, "getName", "()Ljava/lang/String;");
        labels.put("Property.value", names.symbol(property, "getName", "(" + value + ")Ljava/lang/String;").name());
        member(state, "cycle", "(" + prop + ")" + object);
        member(state, "getValue", "(" + prop + ")" + value);
        member(state, "getProperties", "()Ljava/util/Collection;");
        for (String name : List.of("setValue", "trySetValue"))
            member(state, name, "(" + prop + value + ")" + object);
    }

    public static void main(String[] args) throws Exception {
        Path path = Path.of(args[0]).toAbsolutePath();
        String text = Files.readString(path);
        var types = new Inputs(path.getParent(), new Gson().fromJson(text, Inputs.Request.class)).types();
        var given = new Gson().fromJson(text, Mappings.class);
        var probe = new Symbols(Names.read(given.namespace, text(path.getParent(), given.official),
            text(path.getParent(), given.srg != null ? given.srg : given.mappings), types));
        probe.collect(types.contains(probe.names.type("net/minecraft/world/level/chunk/Strategy")));
        probe.labels.forEach((key, value) -> System.out.println(key + "=" + value));
    }

    private static String text(Path root, Inputs.FileSpec item) throws IOException {
        if (item == null) return null;
        Path path = root.resolve(item.path());
        try (var zip = new ZipFile(path.toFile())) {
            var entry = zip.getEntry("mappings/mappings.tiny");
            if (entry == null) entry = zip.getEntry("config/joined.tsrg");
            return new String(zip.getInputStream(entry).readAllBytes(), StandardCharsets.UTF_8);
        } catch (ZipException plain) {
            return Files.readString(path);
        }
    }
}
