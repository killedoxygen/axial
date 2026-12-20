package axial;

import java.lang.invoke.*;
import java.util.concurrent.atomic.AtomicIntegerArray;

/** On a nondegenerate axis-aligned rectangle, corner order alone determines
 * both the normal direction and the permutation. Reuse these two bake results
 * across sizes, materials and atlas layouts, keeping the live UVs paired. */
public final class Winding {
    private static final Preparation.Key KEY = new Preparation.Key(Preparation.Kind.WINDING, new byte[0]);
    private final AtomicIntegerArray order = new AtomicIntegerArray(5 * 5 * 5);
    private volatile boolean dirty;
    private volatile Object[] faces;

    Winding(Preparation cache) {
        byte[] bytes = cache.get(KEY);
        if (bytes == null || bytes.length != 2 * order.length()) return;
        for (int i = 0; i < order.length(); i++) {
            int p = bytes[2*i] & 255, face = bytes[2*i+1] & 255;
            if (p == 0) continue;
            int bits = 0;
            for (int j = 0; j < 8; j += 2) bits |= 1 << (p >> j & 3);
            if (bits == 15 && face < 6) order.set(i, p | face << 8);
        }
    }

    void save(Preparation cache) {
        if (!dirty) return;
        byte[] bytes = new byte[2 * order.length()];
        for (int i = 0; i < order.length(); i++) {
            int entry = order.get(i);
            bytes[2*i] = (byte) entry;
            bytes[2*i+1] = (byte) (entry >>> 8);
        }
        cache.replace(KEY, bytes);
    }

    private static final class Coordinates {
        static final MethodHandle X = axis("x"), Y = axis("y"), Z = axis("z");

        static MethodHandle axis(String name) {
            try {
                return MethodHandles.publicLookup().findVirtual(Class.forName("org.joml.Vector3fc"),
                    name, MethodType.methodType(float.class)).asType(MethodType.methodType(float.class, Object.class));
            } catch (ReflectiveOperationException e) {
                throw new IllegalStateException(e);
            }
        }

        static int extent(MethodHandle axis, Object[] v) throws Throwable {
            return Winding.extent((float) axis.invokeExact(v[0]), (float) axis.invokeExact(v[1]),
                (float) axis.invokeExact(v[2]), (float) axis.invokeExact(v[3]));
        }

        static int key(Object[] v) throws Throwable {
            return rectangle(extent(X, v), extent(Y, v), extent(Z, v));
        }
    }

    // One constant coordinate and two perpendicular edges. The size bounds
    // keep the game's cross product and normalized components in normal range.
    static int extent(float a, float b, float c, float d) {
        if (!(Math.abs(a) <= 4 && Math.abs(c) <= 4)) return -1;
        if (a == c) return a == b && c == d ? 0 : -1;
        if (Math.abs(a - c) < 1f / 1024) return -1;
        if (a == b && c == d) return a < c ? 1 : 2;
        if (a == d && b == c) return a < c ? 3 : 4;
        return -1;
    }

    static int rectangle(int x, int y, int z) {
        if ((x | y | z) < 0) return -1;
        int kinds = 1 << ((x + 1) / 2) | 1 << ((y + 1) / 2) | 1 << ((z + 1) / 2);
        return kinds == 7 ? (x * 5 + y) * 5 + z : -1;
    }

    public static Object bake(Object[] v, long[] uv, Object rotation, MethodHandle normal,
                              MethodHandle reorder) throws Throwable {
        Preparation cache = Preparation.active;
        long start = Preparation.begin();
        int key = -1;
        if (cache != null && rotation == null) {
            try {
                key = Coordinates.key(v);
            } catch (Exception | LinkageError incompatible) {
                // Preserve both vanilla operations if a binding is unavailable.
            }
        }
        if (key < 0) {
            Object face = normal.invoke(v);
            if (rotation == null && face != null) reorder.invoke(v, uv, face);
            return face;
        }
        return cache.winding().resolve(cache, start, key, v, uv, normal, reorder);
    }

    Object resolve(Preparation cache, long start, int key, Object[] v, long[] uv,
                   MethodHandle normal, MethodHandle reorder) throws Throwable {
        int entry = order.get(key);
        if (entry == 0) {
            Enum<?> face = (Enum<?>) normal.invoke(v);
            if (face == null) return null;
            Object[] before = v.clone();
            reorder.invoke(v, uv, face);
            int p = 0, seen = 0;
            for (int i = 0; i < 4; i++) {
                int j = 0;
                while (j < 4 && v[i] != before[j]) j++;
                if (j == 4 || (seen & (1 << j)) != 0) return face;
                seen |= 1 << j;
                p |= j << (i * 2);
            }
            order.set(key, p | face.ordinal() << 8);
            dirty = true;
            cache.sample(Preparation.Kind.WINDING, start, false);
            return face;
        }
        if (faces == null) faces = normal.type().returnType().getEnumConstants();
        int p = entry & 255;
        if (p != 228) {
            int a = p & 3, b = p >> 2 & 3, c = p >> 4 & 3, d = p >> 6;
            Object x = v[a], y = v[b], z = v[c];
            v[3] = v[d]; v[2] = z; v[1] = y; v[0] = x;
            long s = uv[a], t = uv[b], u = uv[c];
            uv[3] = uv[d]; uv[2] = u; uv[1] = t; uv[0] = s;
        }
        cache.sample(Preparation.Kind.WINDING, start, true);
        return faces[entry >>> 8];
    }
}
