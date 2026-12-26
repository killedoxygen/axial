package axial.runtime;

import java.io.*;
import java.util.Arrays;

/** A font with one character on each line: its number, a colon and the sixteen rows of its picture, all in hexadecimal digits. */
public final class Unicode {
    private static final byte[] DIGITS = new byte[256];
    static {
        Arrays.fill(DIGITS, (byte) -1);
        for (byte i = 0; i < 16; i++) DIGITS["0123456789ABCDEF".charAt(i)] = i;
    }

    public int count;
    public int[] characters = new int[1 << 16];
    /** The rows as bytes, shorts or numbers with the first pixel on the left. */
    public Object[] rows = new Object[1 << 16];
    public int[] widths = new int[1 << 16];
    private byte[] text = new byte[1 << 20];
    private int size;

    /** Reads to the end. The file stays open. */
    public Unicode(InputStream file) throws IOException {
        for (int read; (read = file.read(text, size, text.length - size)) >= 0;)
            if ((size += read) == text.length) text = Arrays.copyOf(text, size * 2);
    }

    /** The same file from its start. */
    public InputStream again() { return new ByteArrayInputStream(text, 0, size); }

    /** Whether every line has the usual form. The game reports any other. */
    public boolean read() {
        for (int at = 0; at < size; count++) {
            int colon = at, digits = 0;
            for (; colon < size && text[colon] != ':'; colon++) digits |= DIGITS[text[colon] & 255];
            int end = colon + 1;
            while (end < size && text[end] != '\n') digits |= DIGITS[text[end++] & 255];
            int width = end - colon - 1 >> 2;
            if (digits < 0 || colon - at < 4 || colon - at > 6 || width < 8 || width > 32 || (end - colon - 1 & 31) != 0) return false;
            if (count == characters.length) {
                characters = Arrays.copyOf(characters, count * 2);
                rows = Arrays.copyOf(rows, count * 2);
                widths = Arrays.copyOf(widths, count * 2);
            }
            characters[count] = number(at, colon);
            widths[count] = width;
            rows[count] = picture(colon + 1, width);
            at = end + 1;
        }
        return true;
    }

    private int number(int from, int to) {
        int number = 0;
        while (from < to) number = number << 4 | DIGITS[text[from++]];
        return number;
    }

    private Object picture(int at, int width) {
        int digits = width >> 2;
        if (width == 8) {
            byte[] rows = new byte[16];
            for (int i = 0; i < 16; i++, at += digits) rows[i] = (byte) number(at, at + digits);
            return rows;
        }
        if (width == 16) {
            short[] rows = new short[16];
            for (int i = 0; i < 16; i++, at += digits) rows[i] = (short) number(at, at + digits);
            return rows;
        }
        int[] rows = new int[16];
        for (int i = 0; i < 16; i++, at += digits) rows[i] = number(at, at + digits) << 32 - width;
        return rows;
    }
}
