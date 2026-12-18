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
        for (int head = 0; tail < pixels.length; head++) {
            int i = queue[head], x = i % width, color = pixels[i];
            if (x + 1 < width) tail = visit(i + 1, color, pixels, queue, tail);
            if (x > 0) tail = visit(i - 1, color, pixels, queue, tail);
            if (i < pixels.length - width) tail = visit(i + width, color, pixels, queue, tail);
            if (i >= width) tail = visit(i - width, color, pixels, queue, tail);
        }
        for (int k = seeds; k < tail; k++) {
            int i = queue[k];
            write.invoke(image, i % width, i / width, pixels[i] & 0x00ffffff);
        }
    }

    private static int visit(int i, int color, int[] pixels, int[] queue, int tail) {
        if (pixels[i] >>> 24 == 0) {
            pixels[i] = color;
            queue[tail++] = i;
        }
        return tail;
    }
}
