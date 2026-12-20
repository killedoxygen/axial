package axial.runtime;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.zip.*;

/** The game retains its stream ownership, iteration order and provider dispatch. */
public final class Resources {
    private static final byte[] DIGITS = new byte[256];
    static {
        Arrays.fill(DIGITS, (byte) -1);
        for (byte i = 0; i < 16; i++) DIGITS["0123456789ABCDEF".charAt(i)] = i;
    }

    public static int digit(byte value) { return DIGITS[value & 255]; }

    public static int bufferSize(InputStream input) {
        Class<?> type = input.getClass();
        if (input instanceof InflaterInputStream && type.getClassLoader() == ClassLoader.getPlatformClassLoader()
                && type.getName().startsWith("jdk.nio.zipfs.")) {
            try {
                int size = input.available();
                if (size > 0 && size < 8192) return Math.max(512, size + 1);
            } catch (IOException ignored) {
                // Leave read failures to the stream consumer.
            }
        }
        return 8192;
    }

    public static boolean eager(List<?> entries, MethodHandle unwrap, Class<?> missing, Class<?> bitmap,
                                Class<?> space, Class<?> unihex) throws Throwable {
        for (Object entry : entries) {
            Object provider = unwrap == null ? entry : unwrap.invoke(entry);
            Class<?> type = provider.getClass();
            if (type != missing && type != bitmap && type != space && type != unihex) return false;
        }
        return true;
    }

    // One listing per live, immutable ZipFile. Drop the whole cache at the budget
    // boundary. A reopened archive is a different object, even at the same path.
    private static final Map<ZipFile, List<ZipEntry>> listings = new WeakHashMap<>();
    private static final int LIMIT = 8 << 20;
    private static int used;

    public static synchronized Enumeration<? extends ZipEntry> entries(ZipFile file) {
        if (file.getClass() != ZipFile.class || file.size() > 32768) return file.entries();
        var known = listings.get(file);
        if (known != null) return Collections.enumeration(known);
        if (listings.size() >= 32 || used > LIMIT / 2) {
            listings.clear();
            used = 0;
        }
        int bytes = file.size() * 256;
        if (bytes > LIMIT - used) return file.entries();
        var list = new ArrayList<ZipEntry>(file.size());
        for (var it = file.entries(); it.hasMoreElements();) {
            var entry = it.nextElement();
            bytes += entry.getName().length() * 2;
            if (bytes > LIMIT - used || entry.getExtra() != null || entry.getComment() != null)
                return file.entries();
            list.add(entry);
        }
        used += bytes;
        listings.put(file, list);
        return Collections.enumeration(list);
    }

    // Column-major seeds and FIFO expansion reproduce the game's nearest-colour tie break.
    public static int propagate(int[] pixels, int width, int[] queue) {
        Preparation cache = Preparation.active;
        Preparation.Key key = null;
        if (cache != null && pixels.length >= 1024 && pixels.length <= 65536) {
            key = mask(width, pixels);
            byte[] order = cache.get(key);
            if (order != null && replay(order, pixels, queue)) {
                cache.sample(key.kind, true);
                return pixels.length - order.length / 2;
            }
        }
        int tail = 0;
        // The game's column-major seed order breaks ties between equidistant colors.
        for (int x = 0; x < width; x++) {
            for (int i = x; i < pixels.length; i += width) {
                if (pixels[i] >>> 24 != 0) queue[tail++] = i;
            }
        }
        if (tail == 0) return 0;
        // With unit distances and a FIFO, the first visit wins. Keep the source
        // alpha in this private copy as the visited bit until the final write.
        int seeds = tail;
        char[] source = key != null && seeds < pixels.length ? new char[pixels.length] : null;
        if (source != null) for (int k = 0; k < seeds; k++) source[queue[k]] = (char) queue[k];
        for (int head = 0; tail < pixels.length; head++) {
            int first = tail;
            int i = queue[head], x = i % width, color = pixels[i];
            if (x + 1 < width) tail = visit(i + 1, color, pixels, queue, tail);
            if (x > 0) tail = visit(i - 1, color, pixels, queue, tail);
            if (i < pixels.length - width) tail = visit(i + width, color, pixels, queue, tail);
            if (i >= width) tail = visit(i - width, color, pixels, queue, tail);
            if (source != null) for (int k = first; k < tail; k++) source[queue[k]] = source[i];
        }
        if (source != null) {
            byte[] order = new byte[(pixels.length - seeds) * 2];
            int pos = 0;
            for (int i = 0; i < pixels.length; i++) {
                if (source[i] == i) continue;
                order[pos++] = (byte) (source[i] >>> 8);
                order[pos++] = (byte) source[i];
            }
            cache.replace(key, order);
        }
        if (key != null) cache.sample(key.kind, false);
        return seeds;
    }

    private static boolean replay(byte[] order, int[] pixels, int[] queue) {
        if ((order.length & 1) != 0 || order.length / 2 >= pixels.length) return false;
        int offset = pixels.length - order.length / 2, next = offset;
        for (int i = 0; i < pixels.length; i++) {
            if (pixels[i] >>> 24 != 0) continue;
            if (next == pixels.length) return false;
            int from = source(order, next - offset);
            if (from >= pixels.length || pixels[from] >>> 24 == 0) return false;
            queue[next++] = i;
        }
        if (next != pixels.length) return false;
        for (int i = offset; i < next; i++) pixels[queue[i]] = pixels[source(order, i - offset)];
        return true;
    }

    private static int source(byte[] order, int i) {
        return (order[i * 2] & 255) << 8 | (order[i * 2 + 1] & 255);
    }

    private static Preparation.Key mask(int width, int[] pixels) {
        byte[] mask = new byte[8 + (pixels.length + 7) / 8];
        java.nio.ByteBuffer.wrap(mask).putInt(width).putInt(pixels.length);
        for (int i = 0; i < pixels.length; i++) {
            if (pixels[i] >>> 24 != 0) mask[8 + (i >> 3)] |= 1 << (i & 7);
        }
        return new Preparation.Key(Preparation.Kind.PIXELS, mask);
    }

    private static int visit(int p, int color, int[] pixels, int[] queue, int tail) {
        if (pixels[p] >>> 24 == 0) {
            pixels[p] = color;
            queue[tail++] = p;
        }
        return tail;
    }

    private static final float[] LOW = masks(.3f), HIGH = masks(.5f);

    private static float[] masks(float cutoff) {
        float[] results = new float[16];
        for (int i = 0; i < results.length; i++)
            results[i] = sample(i & 1, i >> 1 & 1, i >> 2 & 1, i >> 3, cutoff);
        return results;
    }

    public static float coverage(int nw, int ne, int sw, int se, float cutoff, float scale) {
        float a = alpha(nw, scale), b = alpha(ne, scale), c = alpha(sw, scale), d = alpha(se, scale);
        if (binary(a) && binary(b) && binary(c) && binary(d)) {
            int mask = (int) a | (int) b << 1 | (int) c << 2 | (int) d << 3;
            if (cutoff == .3f) return LOW[mask];
            if (cutoff == .5f) return HIGH[mask];
        }
        return sample(a, b, c, d, cutoff);
    }

    private static boolean binary(float v) { return v == 0 || v == 1; }

    private static float alpha(int color, float scale) {
        return Math.max(0, Math.min(1, (color >>> 24) / 255f * scale));
    }

    private static float sample(float a, float b, float c, float d, float cutoff) {
        int n = 0;
        for (float y = .125f; y < 1; y += .25f)
            for (float x = .125f; x < 1; x += .25f)
                if (a * (1-x) * (1-y) + b * x * (1-y) + c * (1-x) * y + d * x * y > cutoff) n++;
        return n / 16f;
    }
}
