package axial;

import java.io.*;
import java.lang.invoke.*;
import java.lang.reflect.*;
import java.util.concurrent.Semaphore;

/** Decode only complete, strictly valid Unihex entries. The original reader
 * gets every byte on unsupported input, including its original line numbers. */
public final class Glyphs {
    private static final Semaphore BUFFER = new Semaphore(1);
    private final MethodHandle narrow, normal, wide, accept;

    private Glyphs(Class<?> owner) throws ReflectiveOperationException {
        String prefix = owner.getName() + "$";
        narrow = constructor(prefix + "ByteContents", byte[].class);
        normal = constructor(prefix + "ShortContents", short[].class);
        wide = constructor(prefix + "IntContents", int[].class, int.class);
        Class<?> output = Class.forName(prefix + "ReaderOutput");
        Method method = output.getDeclaredMethod("accept", int.class, Class.forName(prefix + "LineData"));
        method.setAccessible(true);
        accept = MethodHandles.lookup().unreflect(method);
    }

    private static MethodHandle constructor(String name, Class<?>... args) throws ReflectiveOperationException {
        Constructor<?> c = Class.forName(name).getDeclaredConstructor(args);
        c.setAccessible(true);
        return MethodHandles.lookup().unreflectConstructor(c);
    }

    public static InputStream read(InputStream source, Object output, Class<?> owner) throws Throwable {
        Preparation cache = Preparation.active;
        if (cache == null || !BUFFER.tryAcquire()) return source;
        try {
            long start = Preparation.begin();
            Glyphs glyphs;
            try {
                glyphs = new Glyphs(owner);
            } catch (Exception | LinkageError incompatible) {
                return source;
            }
            byte[] data = new byte[8 << 20];
            int n = 0;
            while (n < data.length) {
                int count = source.read(data, n, data.length - n);
                if (count < 0) break;
                if (count == 0) return replay(data, n, source);
                n += count;
            }
            if (n == data.length) return replay(data, n, source);
            Preparation.Key key = new Preparation.Key(Preparation.Kind.FONT, data, n);
            byte[] records = cache.get(key);
            boolean hit = records != null && valid(records);
            if (!hit) {
                records = parse(data, n);
                if (records == null) return new ByteArrayInputStream(data, 0, n);
                cache.replace(key, records);
            }
            glyphs.publish(records, output);
            cache.sample(key.kind, start, hit);
            return new ByteArrayInputStream(new byte[0]);
        } finally {
            BUFFER.release();
        }
    }

    private static InputStream replay(byte[] data, int length, InputStream source) {
        return new SequenceInputStream(new ByteArrayInputStream(data, 0, length), new FilterInputStream(source) {
            @Override public void close() {}
        });
    }

    static byte[] parse(byte[] text, int length) {
        byte[] binary = new byte[length / 2 + length / 32];
        int pos = 0, end = 0;
        while (pos < length) {
            int code = 0, start = pos;
            while (pos < length && text[pos] != ':') {
                int digit = Fonts.digit(text[pos++]);
                if (digit < 0 || pos - start > 6) return null;
                code = (code << 4) | digit;
            }
            if (pos - start < 4 || code > 0x10ffff || end + 4 > binary.length) return null;
            pos++;
            int header = end;
            binary[end++] = (byte) (code >> 16);
            binary[end++] = (byte) (code >> 8);
            binary[end++] = (byte) code;
            end++;
            while (pos < length && text[pos] != '\n') {
                if (pos + 1 >= length || end == binary.length) return null;
                int a = Fonts.digit(text[pos++]), b = Fonts.digit(text[pos++]);
                if ((a | b) < 0) return null;
                binary[end++] = (byte) (a << 4 | b);
            }
            int size = end - header - 4;
            if (size == 0 || size > 64 || size % 16 != 0) return null;
            binary[header + 3] = (byte) size;
            pos++;
        }
        return java.util.Arrays.copyOf(binary, end);
    }

    static boolean valid(byte[] records) {
        for (int i = 0; i < records.length;) {
            if (records.length - i < 4 || (records[i] & 255) > 16) return false;
            int n = records[i+3];
            if (n <= 0 || n > 64 || n % 16 != 0 || records.length - i - 4 < n) return false;
            i += n + 4;
        }
        return true;
    }

    private void publish(byte[] records, Object output) throws Throwable {
        java.nio.ByteBuffer data = java.nio.ByteBuffer.wrap(records);
        while (data.hasRemaining()) {
            int header = data.getInt(), size = header & 255;
            Object lines;
            if (size == 16) {
                byte[] rows = new byte[16];
                data.get(rows);
                lines = narrow.invoke(rows);
            } else if (size == 32) {
                short[] rows = new short[16];
                for (int i = 0; i < 16; i++) rows[i] = data.getShort();
                lines = normal.invoke(rows);
            } else {
                int[] rows = new int[16];
                for (int i = 0; i < 16; i++) rows[i] = size == 64 ? data.getInt()
                    : data.getShort() << 16 | (data.get() & 255) << 8;
                lines = wide.invoke(rows, size / 2);
            }
            accept.invoke(output, header >>> 8, lines);
        }
    }
}
