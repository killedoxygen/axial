package axial;

import java.lang.invoke.*;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.Function;
import java.util.stream.Collectors;
import java.util.stream.Stream;

/** Reuse shape computations only on the registry bootstrap thread. */
public final class Support {
    private static final int CAPACITY = 2048;
    private static volatile Thread owner;
    private static Map<List<?>, Object> outlines, collisions;
    private static final Support[] sites = new Support[2];
    private static int count;
    private static long started;
    static volatile long elapsed;
    static int hits;

    public static void begin() {
        if (started != 0) return;
        started = System.nanoTime();
        owner = Thread.currentThread();
    }

    public static void finish() {
        if (Thread.currentThread() != owner) return;
        owner = null;
        outlines = collisions = null;
        elapsed = System.nanoTime() - started;
        // Restore the original direct calls and release every cached game object.
        while (count > 0) {
            Support cache = sites[--count];
            cache.site.setTarget(cache.original);
            MutableCallSite.syncAll(new MutableCallSite[]{cache.site});
            sites[count] = null;
        }
    }

    // Wall material does not participate in the pinned generator. Minecraft still
    // creates its own state lookup for each block and discards this function.
    public static <T> Function<T, Object> wall(Function<T, Object> build, Function<T, Stream<?>> properties,
                                                float post, float side) {
        if (Thread.currentThread() != owner) return build;
        boolean outline = post == 16 && side == 14;
        if (!outline && !(post == 24 && side == 24)) return build;
        if (outlines == null) {
            outlines = new HashMap<>();
            collisions = new HashMap<>();
        }
        return state -> {
            if (Thread.currentThread() != owner) return build.apply(state);
            Map<List<?>, Object> shapes = outline ? outlines : collisions;
            List<?> key = properties.apply(state).collect(Collectors.toList());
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
        if (Thread.currentThread() != owner || count == sites.length) {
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
        if (Thread.currentThread() != owner || face == null || shape == null || op == null) {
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
