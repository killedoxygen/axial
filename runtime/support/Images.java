package axial.runtime;

import java.awt.image.*;
import java.io.*;
import java.nio.ByteBuffer;
import java.util.Arrays;
import java.util.zip.*;
import javax.imageio.ImageIO;
import javax.imageio.stream.MemoryCacheImageInputStream;

/** Decode the common PNG layouts directly. ImageIO reads every other file, from the same bytes. */
public final class Images {
    private static final int LIMIT = 16 << 20;
    private static final long SIGNATURE = 0x89504e470d0a1a0aL;
    private static final int HEADER = 0x49484452, PALETTE = 0x504c5445, ALPHA = 0x74524e53, DATA = 0x49444154, END = 0x49454e44;
    // Eight bits per sample in the header's depth, colour, compression and filter fields.
    private static final int INDEXED = 0x08030000, RGB = 0x08020000, RGBA = 0x08060000;

    /** The source stays open and caller-owned. */
    public static BufferedImage read(InputStream source) throws IOException {
        if (source == null) return ImageIO.read(source);
        BufferedImage ready = Assets.image(source);
        if (ready != null) return ready;
        byte[] file = new byte[4096];
        int size = 0;
        for (int count; (count = source.read(file, size, file.length - size)) >= 0;) {
            size += count;
            if (size < file.length) continue;
            if (size == LIMIT) return original(new SequenceInputStream(new ByteArrayInputStream(file), source));
            file = Arrays.copyOf(file, size * 2);
        }
        BufferedImage image = decode(ByteBuffer.wrap(file, 0, size));
        return image != null ? image : original(new ByteArrayInputStream(file, 0, size));
    }

    // A cache in memory needs no temporary file.
    private static BufferedImage original(InputStream source) throws IOException {
        MemoryCacheImageInputStream input = new MemoryCacheImageInputStream(source);
        BufferedImage image = ImageIO.read(input);
        if (image == null) input.close();
        return image;
    }

    /** The image that ImageIO builds, or null for a damaged file and for any other layout. */
    static BufferedImage decode(ByteBuffer in) {
        if (in.remaining() < 33 || in.getLong() != SIGNATURE || in.getInt() != 13 || in.getInt() != HEADER) return null;
        int width = in.getInt(), height = in.getInt(), format = in.getInt(), interlaced = in.get();
        int samples = format == RGBA ? 4 : format == RGB ? 3 : format == INDEXED ? 1 : 0;
        if (samples == 0 || interlaced != 0 || width <= 0 || height <= 0 || (long) width * height > 1 << 24) return null;
        in.getInt();
        int stride = width * samples, line = 0, filled = 0;
        byte[] pixels = new byte[stride * height], row = new byte[stride + 1], above = new byte[stride + 1];
        byte[] palette = null, alpha = null;
        Inflater inflater = new Inflater();
        try {
            while (in.remaining() >= 12) {
                int length = in.getInt(), type = in.getInt(), start = in.position();
                if (type == END) break;
                if (length < 0 || length > in.remaining() - 4) return null;
                if (type == DATA) {
                    inflater.setInput(in.array(), start, length);
                    for (int count; line < height && (count = inflater.inflate(row, filled, row.length - filled)) > 0;) {
                        if ((filled += count) < row.length) continue;
                        if (!unfilter(row, above, samples)) return null;
                        System.arraycopy(row, 1, pixels, line++ * stride, stride);
                        byte[] next = above;
                        above = row;
                        row = next;
                        filled = 0;
                    }
                } else if (type == PALETTE) palette = Arrays.copyOfRange(in.array(), start, start + length);
                // One transparent colour outside a palette changes the layout of the whole image.
                else if (type == ALPHA && samples == 1) alpha = Arrays.copyOfRange(in.array(), start, start + length);
                else if (type == ALPHA || type >>> 24 < 'a') return null;
                in.position(start + length + 4);
            }
        } catch (DataFormatException damaged) {
            return null;
        } finally {
            inflater.end();
        }
        if (line < height) return null;
        BufferedImage image = samples > 1 ? new BufferedImage(width, height,
            samples == 4 ? BufferedImage.TYPE_4BYTE_ABGR : BufferedImage.TYPE_3BYTE_BGR) : indexed(width, height, pixels, palette, alpha);
        if (image != null) image.getRaster().setDataElements(0, 0, width, height, pixels);
        return image;
    }

    private static BufferedImage indexed(int width, int height, byte[] pixels, byte[] palette, byte[] alpha) {
        if (palette == null || palette.length > 768 || alpha != null && alpha.length > palette.length / 3) return null;
        for (byte sample : pixels) if ((sample & 255) >= palette.length / 3) return null;
        byte[][] colours = new byte[4][256];
        for (int i = 0; i < palette.length; i++) colours[i % 3][i / 3] = palette[i];
        if (alpha != null) {
            Arrays.fill(colours[3], (byte) -1);
            System.arraycopy(alpha, 0, colours[3], 0, alpha.length);
        }
        return new BufferedImage(width, height, BufferedImage.TYPE_BYTE_INDEXED, alpha == null
            ? new IndexColorModel(8, 256, colours[0], colours[1], colours[2])
            : new IndexColorModel(8, 256, colours[0], colours[1], colours[2], colours[3]));
    }

    /** Both rows begin with their filter type. Clearing it leaves a zero beside the first sample. */
    private static boolean unfilter(byte[] row, byte[] above, int bytes) {
        int filter = row[0];
        row[0] = 0;
        for (int i = 1; filter != 0 && i < row.length; i++) {
            int left = i > bytes ? row[i - bytes] & 255 : 0, up = above[i] & 255, corner = i > bytes ? above[i - bytes] & 255 : 0;
            switch (filter) {
                case 1: row[i] += left; break;
                case 2: row[i] += up; break;
                case 3: row[i] += left + up >> 1; break;
                case 4:
                    int a = Math.abs(up - corner), b = Math.abs(left - corner), c = Math.abs(left + up - 2 * corner);
                    row[i] += a <= b && a <= c ? left : b <= c ? up : corner;
                    break;
                default: return false;
            }
        }
        return true;
    }
}
