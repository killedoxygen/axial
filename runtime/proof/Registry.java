package proof;

import java.io.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.util.concurrent.*;

/** Runs only in the target JVM. Stream a length-delimited transcript to a digest. */
public final class Registry {
    private static final Properties names = new Properties();
    private static ClassLoader loader;
    private final MessageDigest hash = MessageDigest.getInstance("SHA-256");
    private final DataOutputStream out = new DataOutputStream(new DigestOutputStream(OutputStream.nullOutputStream(), hash));
    private final Class<?> key = type("Property");
    private final Method propertyName = method("Property.getName");
    private final Method valueName = method("Property.value", Comparable.class);
    private final Method domain = method("Property.getPossibleValues");
    private final Method value = method("StateHolder.getValue", key);
    private final Method cycle = method("StateHolder.cycle", key);
    private final Method set = method("StateHolder.setValue", key, Comparable.class);
    private final Method attempt = method("StateHolder.trySetValue", key, Comparable.class);
    private final Object absent = method("BooleanProperty.create", String.class).invoke(null, "axial_absent");
    private final Field cache = field("BlockBehaviour$BlockStateBase.cache");
    private final Field collision = field("BlockBehaviour$BlockStateBase$Cache.collisionShape");
    private final Field occlusion = names.containsKey("BlockBehaviour$BlockStateBase.occlusionShape")
        ? field("BlockBehaviour$BlockStateBase.occlusionShape") : null;
    private final Field faces = field(occlusion == null ? "BlockBehaviour$BlockStateBase$Cache.occlusionShapes"
        : "BlockBehaviour$BlockStateBase.occlusionShapesByFace");
    private final MessageDigest geometry = MessageDigest.getInstance("SHA-256");
    private final DataOutputStream details = new DataOutputStream(new DigestOutputStream(OutputStream.nullOutputStream(), geometry));
    private final Field support = field("BlockBehaviour$BlockStateBase$Cache.faceSturdy");
    private final Field full = field("BlockBehaviour$BlockStateBase$Cache.isCollisionShapeFullBlock");
    private final Field large = field("BlockBehaviour$BlockStateBase$Cache.largeCollisionShape");
    private final Class<?> wall = type("WallBlock");
    private final Method outline = type("BlockBehaviour").getDeclaredMethod(names.getProperty("BlockBehaviour.getShape"),
        type("BlockState"), type("BlockGetter"), type("BlockPos"), type("CollisionContext"));
    private final Object view = field("EmptyBlockGetter.INSTANCE").get(null);
    private final Object zero = field("BlockPos.ZERO").get(null);
    private final Object empty = method("CollisionContext.empty").invoke(null);
    private int walls, flags;
    private final Method boxes = method("VoxelShape.toAabbs");
    private final List<Field> coordinates = new ArrayList<>();
    private int transitions, refusals, shapes;

    private Registry() throws Exception {
        outline.setAccessible(true);
        for (String name : List.of("minX", "minY", "minZ", "maxX", "maxY", "maxZ"))
            coordinates.add(field("AABB." + name));
    }

    static Field field(String id) throws Exception {
        Field field = type(id.substring(0, id.indexOf('.'))).getDeclaredField(names.getProperty(id));
        field.setAccessible(true);
        return field;
    }

    private final Gameplay gameplay = new Gameplay(this);
    private void shape(Object owner, Object state) throws Exception {
        gameplay.state(state, view, zero);
        if (owner.getClass() == wall) {
            bounds(details, outline.invoke(owner, state, view, zero, empty));
            walls++;
        }
        Object cached = cache.get(state);
        if (occlusion != null) bounds(details, occlusion.get(state));
        Object[] sides = occlusion != null ? (Object[]) faces.get(state)
            : cached == null ? null : (Object[]) faces.get(cached);
        details.writeInt(sides == null ? -1 : sides.length);
        if (sides != null) for (Object side : sides) bounds(details, side);
        if (cached == null) {
            out.writeInt(-1);
            return;
        }
        for (boolean sturdy : (boolean[]) support.get(cached)) {
            details.writeBoolean(sturdy);
            flags++;
        }
        details.writeBoolean(full.getBoolean(cached));
        details.writeBoolean(large.getBoolean(cached));
        bounds(out, collision.get(cached));
        shapes++;
    }

    void bounds(DataOutputStream out, Object shape) throws Exception {
        if (shape == null) {
            out.writeInt(-1);
            return;
        }
        List<?> bounds = (List<?>) boxes.invoke(shape);
        out.writeInt(bounds.size());
        for (Object box : bounds)
            for (Field axis : coordinates) out.writeLong(Double.doubleToRawLongBits(axis.getDouble(box)));
    }

    static String symbol(String id) { return names.getProperty(id); }

    static Class<?> type(String id) throws Exception {
        return Class.forName(names.getProperty(id, id), false, loader);
    }

    static Method method(String id, Class<?>... args) throws Exception {
        return type(id.substring(0, id.indexOf('.'))).getMethod(names.getProperty(id), args);
    }

    private void rejected(Object owner, Method call, Object state, Object... args) throws Exception {
        try {
            call.invoke(state, args);
            throw new AssertionError("Unexpected success: " + call);
        } catch (InvocationTargetException failure) {
            Throwable error = failure.getCause();
            if (!(error instanceof IllegalArgumentException)) throw failure;
            out.writeUTF(error.getClass().getName());
            // Fluid inherits Object.toString. Its registry key is already in the transcript.
            String type = owner.getClass().getName();
            String identity = type + "@" + Integer.toHexString(System.identityHashCode(owner));
            out.writeUTF(error.getMessage().replace(identity, type));
            refusals++;
        }
    }

    private String registry(String kind) throws Exception {
        String field = names.getProperty("BuiltInRegistries." + kind.toUpperCase(Locale.ROOT));
        Object registry = type("BuiltInRegistries").getField(field).get(null);
        Method id = method("IdMap.getId", Object.class);
        Method identifier = method("Registry.getKey", Object.class);
        Method definition = method(kind + ".getStateDefinition");
        Method possible = method("StateDefinition.getPossibleStates");
        Method properties = method("StateDefinition.getProperties");
        Method actual = method("StateHolder.getProperties");
        int count = 0, owners = 0;
        for (Object owner : (Iterable<?>) registry) {
            out.writeInt((int) id.invoke(registry, owner));
            String name = identifier.invoke(registry, owner).toString();
            out.writeUTF(name);
            Object def = definition.invoke(owner);
            List<?> states = (List<?>) possible.invoke(def);
            if (kind.equals("Block")) gameplay.fixture(name, states);
            Collection<?> keys = (Collection<?>) properties.invoke(def);
            out.writeInt(keys.size());
            for (Object property : keys) out.writeUTF((String) propertyName.invoke(property));
            var index = new IdentityHashMap<Object, Integer>();
            for (int i = 0; i < states.size(); i++) index.put(states.get(i), i);
            if (index.size() != states.size() || states.isEmpty()) throw new AssertionError("state identity");
            out.writeInt(states.size());
            for (Object state : states) {
                if (kind.equals("Block")) shape(owner, state);
                Collection<?> present = (Collection<?>)actual.invoke(state);
                if (present.size() != keys.size()) throw new AssertionError("property cardinality");
                for (Object property : present) {
                    out.writeUTF((String) propertyName.invoke(property));
                    Object current = value.invoke(state, property);
                    out.writeUTF((String) valueName.invoke(property, current));
                    out.writeInt(index.get(cycle.invoke(state, property)));
                    Collection<?> values = (Collection<?>) domain.invoke(property);
                    out.writeInt(values.size());
                    for (Object choice : values) {
                        Object next = set.invoke(state, property, choice);
                        if (next != attempt.invoke(state, property, choice) || set.invoke(next, property, current) != state)
                            throw new AssertionError("transition identity");
                        out.writeUTF((String) valueName.invoke(property, choice));
                        out.writeInt(index.get(next));
                        transitions++;
                    }
                }
                if (attempt.invoke(state, absent, true) != state) throw new AssertionError("missing fallback");
            }
            rejected(owner, value, states.get(0), absent);
            rejected(owner, set, states.get(0), absent, true);
            owners++;
            count += states.size();
        }
        if (count == 0) throw new AssertionError("empty registry");
        return kind + "=" + owners + "/" + count;
    }

    private void record() throws Exception {
        if (Runtime.version().feature() != Integer.getInteger("target")) throw new AssertionError("wrong JVM");
        boolean linked = Arrays.stream(type("StateDefinition").getDeclaredMethods())
            .anyMatch(m -> m.getName().equals("axial$build"));
        if (linked != Boolean.getBoolean("linked")) throw new AssertionError("wrong class selected");
        String result = registry("Block") + " " + registry("Fluid") + " transitions=" + transitions
            + " refusals=" + refusals + " shapes=" + shapes;
        gameplay.verify();
        if (walls == 0 || flags == 0) throw new AssertionError("missing geometry");
        Files.writeString(Path.of("geometry.txt"), "walls=" + walls + " flags=" + flags
            + " sha256=" + HexFormat.of().formatHex(geometry.digest()) + "\n", StandardOpenOption.CREATE_NEW);
        Files.writeString(Path.of("registry.txt"), result + " sha256=" + HexFormat.of().formatHex(hash.digest()) + "\n",
            StandardOpenOption.CREATE_NEW);
    }

    private static void observe(Thread owner, Object client) throws Exception {
        Executor game = (Executor) client;
        try {
            Class<?> title = type("TitleScreen");
            Field screen = type("Minecraft").getField(names.getProperty("Minecraft.screen"));
            Method overlay = method("Minecraft.getOverlay");
            long deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(90);
            while (owner.isAlive() && System.nanoTime() < deadline) {
                var ready = new FutureTask<>(() -> {
                    if (overlay.invoke(client) != null) return false;
                    if (Boolean.getBoolean("world")) {
                        if (screen.get(client) != null || field("Minecraft.player").get(client) == null) return false;
                    } else if (!title.isInstance(screen.get(client))) return false;
                    new Registry().record();
                    return true;
                });
                game.execute(ready);
                if (ready.get(30, TimeUnit.SECONDS)) return;
                Thread.sleep(50);
            }
            throw new IllegalStateException("Title screen timeout");
        } finally {
            game.execute(() -> {
                try { method("Minecraft.stop").invoke(client); }
                catch (Exception failure) { failure.printStackTrace(); }
            });
        }
    }

    public static void main(String[] args) throws Exception {
        try (Reader reader = Files.newBufferedReader(Path.of("names.properties"))) { names.load(reader); }
        Thread owner = Thread.currentThread();
        loader = owner.getContextClassLoader();
        if (System.getProperty("game.main") == null) {
            method("SharedConstants.tryDetectVersion").invoke(null);
            method("Bootstrap.bootStrap").invoke(null);
            new Registry().record();
            return;
        }

        // FML installs its registries during bootstrap. Observe only on the game's own thread.
        Thread probe = new Thread(() -> {
            try {
                while (owner.isAlive()) {
                    for (var frame : owner.getStackTrace()) {
                        if (frame.getClassName().equals(names.getProperty("Minecraft"))
                                && frame.getMethodName().equals(names.getProperty("Minecraft.run"))) {
                            loader = owner.getContextClassLoader();
                            Object client = method("Minecraft.getInstance").invoke(null);
                            observe(owner, client);
                            return;
                        }
                    }
                    Thread.sleep(20);
                }
            } catch (Throwable failure) { failure.printStackTrace(); }
        });
        probe.setDaemon(true);
        probe.start();
        Class.forName(System.getProperty("game.main")).getMethod("main", String[].class).invoke(null, (Object)args);
    }
}
