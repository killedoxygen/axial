package axial;

import java.lang.invoke.*;
import java.util.HashMap;
import java.util.IdentityHashMap;
import java.util.Map;
import java.util.function.Function;
import java.util.stream.Collectors;
import java.util.stream.Stream;

/** Limit shared state and shape computations to the registry bootstrap thread. */
public final class Support {
    private static final int CAPACITY = 2048;
    private static volatile Thread owner;
    private static IdentityHashMap<Object, IdentityHashMap<Object, Object>> geometry;
    private static int stored;
    private static Map<Object, Object> outlines, collisions;
    private static Object[] wallParts;
    private static final Support[] sites = new Support[2];
    private static int count;
    private static long started;
    static volatile long elapsed;
    static int hits;
    static Neighbors neighbors;

    public static boolean building() {
        return Thread.currentThread() == owner;
    }

    public static void begin() {
        if (started != 0) return;
        started = System.nanoTime();
        owner = Thread.currentThread();
    }

    public static void finish() {
        if (!building()) return;
        owner = null;
        outlines = collisions = null;
        wallParts = null;
        geometry = null;
        neighbors = null;
        elapsed = System.nanoTime() - started;
        // Restore the original direct calls and release every cached game object.
        while (count > 0) {
            Support cache = sites[--count];
            cache.site.setTarget(cache.original);
            MutableCallSite.syncAll(new MutableCallSite[]{cache.site});
            sites[count] = null;
        }
    }

    // The pinned cache stores the collision shape, two properties of that shape
    // and 6 x 3 support flags. Both shape identities must match. Offset checks
    // and rebuilds always go through Minecraft's own constructor.
    public static Object geometry(Object state, Object existing, Object world, Object pos,
                                  MethodHandle build, MethodHandle offset, MethodHandle collision,
                                  MethodHandle support) throws Throwable {
        if (!building() || existing != null || (boolean) offset.invoke(state))
            return build.invoke(state);
        Object shape = collision.invoke(state, world, pos);
        Object surface = support.invoke(state, world, pos);
        if (geometry == null) geometry = new IdentityHashMap<>(1024);
        IdentityHashMap<Object, Object> surfaces = geometry.get(shape);
        if (surfaces != null) {
            Object shared = surfaces.get(surface);
            if (shared != null) {
                hits += 18;
                return shared;
            }
        }
        Object result = build.invoke(state);
        if (stored < CAPACITY) {
            if (surfaces == null) {
                surfaces = new IdentityHashMap<>(1);
                geometry.put(shape, surfaces);
            }
            surfaces.put(surface, result);
            stored++;
        }
        return result;
    }

    // The two pinned wall constructors use fixed sizes and differ by height.
    public static Object wallPart(float height, Boolean post, Enum<?> a, Enum<?> b, Enum<?> c, Enum<?> d,
                                  Object built) {
        if (!building() || (height != 16 && height != 24)) return null;
        if (wallParts == null) wallParts = new Object[2 * 2 * 3 * 3 * 3 * 3];
        int group = (height == 16 ? 0 : 2) + (post ? 1 : 0);
        int index = 81 * group + 27 * a.ordinal() + 9 * b.ordinal() + 3 * c.ordinal() + d.ordinal();
        if (built != null) wallParts[index] = built;
        return wallParts[index];
    }

    // Wall material does not participate in the pinned generator. Minecraft still
    // creates its own state lookup for each block and discards this function.
    public static <T> Function<T, Object> wall(Function<T, Object> build, Function<T, ?> properties,
                                                float post, float side) {
        if (!building()) return build;
        boolean outline = post == 16 && side == 14;
        if (!outline && !(post == 24 && side == 24)) return build;
        if (outlines == null) {
            outlines = new HashMap<>();
            collisions = new HashMap<>();
        }
        return state -> {
            if (!building()) return build.apply(state);
            Map<Object, Object> shapes = outline ? outlines : collisions;
            Object key = properties.apply(state);
            if (key instanceof Stream) key = ((Stream<?>) key).collect(Collectors.toList());
            Object shape = shapes.get(key);
            if (shape == null) {
                shape = build.apply(state);
                // One post flag and four sides with three heights each.
                if (shapes.size() < 2 * 3 * 3 * 3 * 3) shapes.put(key, shape);
            }
            return shape;
        };
    }

    public static CallSite link(MethodHandles.Lookup caller, String name, MethodType type,
                                MethodHandle original) {
        if (!building() || count == sites.length) {
            return new ConstantCallSite(original);
        }
        try {
            Support cache = new Support(original);
            MethodHandle test = MethodHandles.lookup().findVirtual(Support.class, "test",
                MethodType.methodType(boolean.class, Object.class, Object.class, Object.class));
            cache.site.setTarget(test.bindTo(cache).asType(type));
            sites[count++] = cache;
            return cache.site;
        } catch (ReflectiveOperationException | RuntimeException unavailable) {
            return new ConstantCallSite(original);
        }
    }

    private final MutableCallSite site;
    private final MethodHandle original;
    private final Object[] faces = new Object[CAPACITY];
    private final boolean[] results = new boolean[CAPACITY];
    private Object mask;
    private Object operation;

    private Support(MethodHandle original) {
        this.original = original;
        site = new MutableCallSite(original);
    }

    private boolean test(Object face, Object shape, Object op) throws Throwable {
        if (!building() || face == null || shape == null || op == null) {
            return (boolean) original.invoke(face, shape, op);
        }
        if (mask == null) {
            mask = shape;
            operation = op;
        }
        if (shape != mask || op != operation) return (boolean) original.invoke(face, shape, op);
        int slot = System.identityHashCode(face) & (CAPACITY - 1);
        if (faces[slot] == face) {
            hits++;
            return results[slot];
        }
        boolean result = (boolean) original.invoke(face, shape, op);
        faces[slot] = face;
        results[slot] = result;
        return result;
    }
}
