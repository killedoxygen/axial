package axial;

import com.google.gson.Gson;
import java.nio.file.*;
import java.util.*;

import static axial.Families.ref;

/** Generate the independent JVM probe's reflection names from the same namespace edges. */
public final class Symbols {
    private final Names names;
    private final Map<String, String> labels = new TreeMap<>();

    private Symbols(Names names) { this.names = names; }

    private String type(String name) {
        String owner = "net/minecraft/" + name;
        labels.put(name.substring(name.lastIndexOf('/') + 1), names.type(owner).replace('/', '.'));
        return owner;
    }

    private void member(String owner, String name, String descriptor) {
        labels.put(owner.substring(owner.lastIndexOf('/') + 1) + "." + name,
            names.symbol(owner, name, descriptor).name());
    }

    private void collect(int java) {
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
        if (java >= 25) {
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
        member(type("core/Registry"), "getKey", "(" + object + ")Lnet/minecraft/resources/ResourceLocation;");
        for (String field : List.of("BLOCK", "FLUID"))
            member(registry, field, "Lnet/minecraft/core/DefaultedRegistry;");
        for (String owner : List.of("block/Block", "material/Fluid"))
            member(type(world + owner), "getStateDefinition", "()" + ref(def));
        member(def, "getPossibleStates", "()Lcom/google/common/collect/ImmutableList;");
        member(def, "getProperties", "()Ljava/util/Collection;");
        member(bool, "create", "(Ljava/lang/String;)" + ref(bool));
        member(property, "getPossibleValues", "()Ljava/util/Collection;");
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
        Inputs.Request request = new Gson().fromJson(Files.readString(path), Inputs.Request.class);
        var probe = new Symbols(new Inputs(path.getParent(), request).names);
        probe.collect(request.java());
        probe.labels.forEach((key, value) -> System.out.println(key + "=" + value));
    }
}
