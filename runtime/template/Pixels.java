package schema;

import axial.runtime.Resources;
import java.io.*;
import java.nio.ByteBuffer;
import java.nio.channels.*;

abstract class Image {
    abstract int getWidth();
    abstract int getHeight();
    abstract int getPixel(int x, int y);
    abstract int[] getPixels();
    abstract void setPixel(int x, int y, int color);
}

final class Pixels {
    private static native ByteBuffer readResource(ReadableByteChannel channel, int size);

    static ByteBuffer readResource(InputStream input) throws IOException {
        var channel = Channels.newChannel(input);
        int capacity = channel instanceof SeekableByteChannel file
            ? (int) file.size() + 1 : Resources.bufferSize(input);
        return readResource(channel, capacity);
    }

    static void solidify(Image image) {
        int width = image.getWidth();
        int[] pixels = image.getPixels();
        int[] queue = new int[pixels.length];
        int seeds = Resources.propagate(pixels, width, queue);
        if (seeds == 0) {
            for (int i = 0; i < pixels.length; i++)
                if (pixels[i] != 0) image.setPixel(i % width, i / width, 0);
        } else {
            for (int i = seeds; i < queue.length; i++) {
                int p = queue[i];
                image.setPixel(p % width, p / width, pixels[p] & 0x00ffffff);
            }
        }
    }

    static float alphaTestCoverage(Image image, float cutoff, float scale) {
        int width = image.getWidth() - 1, height = image.getHeight() - 1;
        float coverage = 0;
        for (int y = 0; y < height; y++) {
            for (int x = 0; x < width; x++) {
                coverage += Resources.coverage(image.getPixel(x, y), image.getPixel(x + 1, y),
                    image.getPixel(x, y + 1), image.getPixel(x + 1, y + 1), cutoff, scale);
            }
        }
        return coverage / (width * height);
    }
}
