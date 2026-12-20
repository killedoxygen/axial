package axial;

import java.io.IOException;
import java.io.InputStream;
import java.lang.invoke.MethodHandle;
import java.util.zip.InflaterInputStream;

public final class Textures {
    // The JDK ZIP filesystem reports the uncompressed bytes left in the entry.
    // Leave room for the EOF probe. Minecraft still grows the buffer as needed.
    public static int initialSize(InputStream input) {
        if (input instanceof InflaterInputStream
            && input.getClass().getClassLoader() == ClassLoader.getSystemClassLoader().getParent()
            && input.getClass().getName().startsWith("jdk.nio.zipfs.")) {
            try {
                int size = input.available();
                if (size > 1 && size < 8192) return Math.max(512, Integer.highestOneBit(size) * 2);
            } catch (IOException ignored) {
                // Leave read failures to the original loader.
            }
        }
        return 8192;
    }

    /** Extend the nearest visible color under transparent texels before mipmapping. */
    public static void fillTransparentPixels(Object image, int width, int[] pixels, MethodHandle write) throws Throwable {
        Preparation cache = Preparation.active;
        long start = Preparation.begin();
        Preparation.Key key = null;
        if (cache != null && pixels.length >= 1024 && pixels.length <= 65536) {
            key = mask(width, pixels);
            byte[] order = cache.get(key);
            if (order != null && replay(order, pixels, width, image, write)) {
                cache.sample(key.kind, start, true);
                return;
            }
        }
        int[] queue = new int[pixels.length];
        int tail = 0;
        // The game's column-major seed order breaks ties between equidistant colors.
        for (int x = 0; x < width; x++) {
            for (int i = x; i < pixels.length; i += width) {
                if (pixels[i] >>> 24 != 0) queue[tail++] = i;
            }
        }
        if (tail == 0) {
            for (int i = 0; i < pixels.length; i++) {
                if (pixels[i] != 0) write.invoke(image, i % width, i / width, 0);
            }
            return;
        }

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
        for (int k = seeds; k < tail; k++) {
            int i = queue[k];
            write.invoke(image, i % width, i / width, pixels[i] & 0x00ffffff);
        }
        if (key != null) cache.sample(key.kind, start, false);
    }

    private static Preparation.Key mask(int width, int[] pixels) {
        byte[] mask = new byte[8 + (pixels.length + 7) / 8];
        java.nio.ByteBuffer.wrap(mask).putInt(width).putInt(pixels.length);
        for (int i = 0; i < pixels.length; i++) {
            if (pixels[i] >>> 24 != 0) mask[8 + (i >> 3)] |= 1 << (i & 7);
        }
        return new Preparation.Key(Preparation.Kind.PIXELS, mask);
    }

    // One original, visible source per transparent texel in scan order.
    // Validate the entire mask before writing anything to the native image.
    private static boolean replay(byte[] order, int[] pixels, int width, Object image, MethodHandle write)
            throws Throwable {
        if (order.length == 0 || order.length > pixels.length * 2) return false;
        int count = 0;
        for (int pixel : pixels) if (pixel >>> 24 == 0) count++;
        if (order.length != count * 2) return false;
        for (int k = 0; k < order.length; k += 2) {
            int from = source(order, k);
            if (from >= pixels.length || pixels[from] >>> 24 == 0) return false;
        }
        int k = 0;
        for (int i = 0; i < pixels.length; i++) {
            if (pixels[i] >>> 24 != 0) continue;
            write.invoke(image, i % width, i / width, pixels[source(order, k)] & 0x00ffffff);
            k += 2;
        }
        return true;
    }

    private static int source(byte[] order, int k) {
        return (order[k] & 255) << 8 | (order[k + 1] & 255);
    }

    private static int visit(int i, int color, int[] pixels, int[] queue, int tail) {
        if (pixels[i] >>> 24 == 0) {
            pixels[i] = color;
            queue[tail++] = i;
        }
        return tail;
    }
}
