package axial.runtime;

import java.lang.invoke.*;
import java.util.*;

/** One registry bootstrap. Never retain a block, a state or a world after it returns. */
public final class Geometry {
    public static <T> boolean any(T[] axes, java.util.function.Predicate<T> outside) {
        for (T axis : axes) if (outside.test(axis)) return true;
        return false;
    }

    private static volatile Geometry active;
    private final Thread owner = Thread.currentThread();
    private final Map<Box, Object> boxes = new HashMap<>();
    private final Map<Object, Object> rotations = new IdentityHashMap<>();
    private final Map<Object, IdentityHashMap<Object, Object>> unions = new IdentityHashMap<>();
    private final List<Face> faces = new ArrayList<>(2);
    private int count;

    private record Box(int arity, double x, double y, double z, double u, double v, double w) {}

    public static void bootstrap(MethodHandle original) throws Throwable {
        if (active != null) {
            original.invokeExact();
            return;
        }
        var geometry = new Geometry();
        active = geometry;
        try {
            original.invokeExact();
        } finally {
            active = null;
            for (Face face : geometry.faces) face.close();
        }
    }

    private static Geometry current() {
        var cache = active;
        return cache != null && cache.owner == Thread.currentThread() ? cache : null;
    }

    // Only wall constructors use these factories. Minecraft builds all distinct shapes.
    public static Object box(double x, double y, double z, double u, double v, double w,
                             MethodHandle original) throws Throwable {
        var cache = current();
        if (cache == null || cache.boxes.size() >= 64) return original.invoke(x, y, z, u, v, w);
        var key = new Box(6, x, y, z, u, v, w);
        Object result = cache.boxes.get(key);
        if (result == null) cache.boxes.put(key, result = original.invoke(x, y, z, u, v, w));
        return result;
    }

    public static Object post(double x, double y, double z, MethodHandle original) throws Throwable {
        var cache = current();
        if (cache == null || cache.boxes.size() >= 64) return original.invoke(x, y, z);
        var key = new Box(3, x, y, z, 0, 0, 0);
        Object result = cache.boxes.get(key);
        if (result == null) cache.boxes.put(key, result = original.invoke(x, y, z));
        return result;
    }

    public static Object side(double x, double y, double z, double u, double v, MethodHandle original) throws Throwable {
        var cache = current();
        if (cache == null || cache.boxes.size() >= 64) return original.invoke(x, y, z, u, v);
        var key = new Box(5, x, y, z, u, v, 0);
        Object result = cache.boxes.get(key);
        if (result == null) cache.boxes.put(key, result = original.invoke(x, y, z, u, v));
        return result;
    }

    public static Object rotate(Object shape, MethodHandle original) throws Throwable {
        var cache = current();
        if (cache == null || cache.rotations.size() >= 16) return original.invoke(shape);
        Object result = cache.rotations.get(shape);
        if (result == null) cache.rotations.put(shape, result = original.invoke(shape));
        return result;
    }

    public static Object union(Object left, Object right, MethodHandle original) throws Throwable {
        var cache = current();
        if (cache == null || cache.count >= 1024) return original.invoke(left, right);
        var byRight = cache.unions.computeIfAbsent(left, key -> new IdentityHashMap<>(4));
        Object result = byRight.get(right);
        if (result == null) {
            byRight.put(right, result = original.invoke(left, right));
            cache.count++;
        }
        return result;
    }

    public static CallSite support(MethodHandles.Lookup caller, String name, MethodType type,
                                   MethodHandle original) throws ReflectiveOperationException {
        var cache = current();
        if (cache == null || cache.faces.size() >= 2) return new ConstantCallSite(original);
        var face = new Face(original);
        var test = MethodHandles.lookup().findVirtual(Face.class, "test",
            MethodType.methodType(boolean.class, Object.class, Object.class, Object.class));
        face.site.setTarget(test.bindTo(face).asType(type));
        cache.faces.add(face);
        return face.site;
    }

    // Only the pure comparison is memoized. Custom shape lookup always executes.
    private static final class Face {
        final MutableCallSite site;
        final MethodHandle original;
        final IdentityHashMap<Object, Boolean> results = new IdentityHashMap<>();
        Object mask, operation;

        Face(MethodHandle original) {
            this.original = original;
            site = new MutableCallSite(original);
        }

        boolean test(Object face, Object shape, Object op) throws Throwable {
            if (current() == null || face == null || shape == null || op == null)
                return (boolean) original.invoke(face, shape, op);
            if (mask == null) {
                mask = shape;
                operation = op;
            }
            if (mask != shape || operation != op) return (boolean) original.invoke(face, shape, op);
            Boolean known = results.get(face);
            if (known != null) return known;
            boolean result = (boolean) original.invoke(face, shape, op);
            if (results.size() < 2048) results.put(face, result);
            return result;
        }

        void close() {
            site.setTarget(original);
            MutableCallSite.syncAll(new MutableCallSite[]{site});
        }
    }
}
