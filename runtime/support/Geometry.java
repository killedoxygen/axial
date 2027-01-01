package axial.runtime;

import java.lang.invoke.*;
import java.util.*;

/**
 * Lives as long as one start of the registries. Don't keep a block, a state or a world
 * after that.
 */
public final class Geometry {
    private static volatile Geometry active;
    private final Thread owner = Thread.currentThread();
    private final Map<Box, Object> boxes = new HashMap<>();
    private final Map<Object, Map<?, ?>> rotations = new IdentityHashMap<>();
    private final Map<Object, IdentityHashMap<Object, Object>> unions = new IdentityHashMap<>();
    private int count;

    private static final class Box {
        final double[] coordinates;
        Box(double... coordinates) { this.coordinates = coordinates; }
        @Override public int hashCode() { return Arrays.hashCode(coordinates); }
        @Override public boolean equals(Object other) {
            return other instanceof Box && Arrays.equals(coordinates, ((Box) other).coordinates);
        }
    }

    public static void bootstrap(MethodHandle original) throws Throwable {
        if (active != null) {
            original.invokeExact();
            return;
        }
        Geometry geometry = new Geometry();
        active = geometry;
        try {
            original.invokeExact();
        } finally {
            active = null;
        }
    }

    private static Geometry current() {
        Geometry cache = active;
        return cache != null && cache.owner == Thread.currentThread() ? cache : null;
    }

    // Only walls use these. Minecraft still builds each distinct shape.
    public static Object box(double x, double y, double z, double u, double v, double w,
                             MethodHandle original) throws Throwable {
        Geometry cache = current();
        if (cache == null || cache.boxes.size() >= 64) return original.invoke(x, y, z, u, v, w);
        Box key = new Box(x, y, z, u, v, w);
        Object result = cache.boxes.get(key);
        if (result == null) cache.boxes.put(key, result = original.invoke(x, y, z, u, v, w));
        return result;
    }

    public static Object post(double x, double y, double z, MethodHandle original) throws Throwable {
        Geometry cache = current();
        if (cache == null || cache.boxes.size() >= 64) return original.invoke(x, y, z);
        Box key = new Box(x, y, z);
        Object result = cache.boxes.get(key);
        if (result == null) cache.boxes.put(key, result = original.invoke(x, y, z));
        return result;
    }

    public static Object side(double x, double y, double z, double u, double v, MethodHandle original) throws Throwable {
        Geometry cache = current();
        if (cache == null || cache.boxes.size() >= 64) return original.invoke(x, y, z, u, v);
        Box key = new Box(x, y, z, u, v);
        Object result = cache.boxes.get(key);
        if (result == null) cache.boxes.put(key, result = original.invoke(x, y, z, u, v));
        return result;
    }

    public static Map<?, ?> rotate(Object shape, MethodHandle original) throws Throwable {
        Geometry cache = current();
        if (cache == null || cache.rotations.size() >= 16) return (Map<?, ?>) original.invoke(shape);
        Map<?, ?> result = cache.rotations.get(shape);
        if (result == null) cache.rotations.put(shape, result = (Map<?, ?>) original.invoke(shape));
        return result;
    }

    public static Object union(Object left, Object right, MethodHandle original) throws Throwable {
        Geometry cache = current();
        if (cache == null || cache.count >= 1024) return original.invoke(left, right);
        IdentityHashMap<Object, Object> byRight = cache.unions.computeIfAbsent(left, key -> new IdentityHashMap<>(4));
        Object result = byRight.get(right);
        if (result == null) {
            byRight.put(right, result = original.invoke(left, right));
            cache.count++;
        }
        return result;
    }
}
