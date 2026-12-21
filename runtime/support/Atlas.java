package axial.runtime;

import java.nio.*;
import java.util.Arrays;

/**
 * An atlas drawn on the processor. The game copies each still sprite to a texture of its own and then draws it, once
 * per mip level. Its uniform block says where. At matching scale a nearest sample is the texel itself, so one
 * finished image per level holds the same texels.
 */
public final class Atlas {
    public static final int BLOCK = 256;
    private static final int LIMIT = 1 << 26;
    // Offsets into the block, in floats: two matrices by column, the padding along both axes and the mip level.
    private static final int SPRITE = 16, PADDING = 32, LEVEL = 34;

    /** Room for the block of each mip level, or null for an atlas that is better left to the graphics device. */
    public static ByteBuffer blocks(int levels, int width, int height) {
        return (long) width * height > LIMIT ? null : ByteBuffer.allocateDirect(levels * BLOCK).order(ByteOrder.nativeOrder());
    }

    /** Draw one mip level of a sprite. False means that the block describes something else. */
    public static boolean place(ByteBuffer blocks, int level, IntBuffer source, int width, int height, IntBuffer target, int columns, int rows) {
        float[] block = new float[LEVEL];
        for (int i = 0; i < LEVEL; i++) block[i] = blocks.getFloat(level * BLOCK + i * 4);
        int x = (int) block[SPRITE + 12], y = (int) block[SPRITE + 13], w = (int) block[SPRITE], h = (int) block[SPRITE + 5];
        int left = (w - width) / 2, top = (h - height) / 2;
        if (blocks.getInt(level * BLOCK + LEVEL * 4) != level || !Arrays.equals(block, block(columns, rows, x, y, w, h, block[PADDING], block[PADDING + 1]))
                || left < 0 || top < 0 || w != width + 2 * left || h != height + 2 * top
                || Math.abs(block[PADDING] * width - left) > 1e-3f || Math.abs(block[PADDING + 1] * height - top) > 1e-3f
                || x < 0 || y < 0 || x + w > columns || y + h > rows) return false;
        int[] row = new int[w];
        for (int line = 0, last = -1; line < h; line++) {
            int from = Math.max(0, Math.min(height - 1, line - top));
            if (from != last) {
                source.position(from * width);
                source.get(row, left, width);
                Arrays.fill(row, 0, left, row[left]);
                Arrays.fill(row, left + width, w, row[left + width - 1]);
                last = from;
            }
            target.position((y + line) * columns + x);
            target.put(row, 0, w);
        }
        return true;
    }

    /** The block that draws one rectangle in texels: a flat projection and a scaled unit square. */
    private static float[] block(int columns, int rows, int x, int y, int w, int h, float u, float v) {
        return new float[] {2f / columns, 0, 0, 0, 0, 2f / rows, 0, 0, 0, 0, -1, 0, -1, -1, 0, 1,
            w, 0, 0, 0, 0, h, 0, 0, 0, 0, 1, 0, x, y, 0, 1, u, v};
    }
}
