package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;

/** The game keeps its font readers, their errors and the order of its providers. */
public final class Glyphs {
    private static final byte[] DIGITS = new byte[256];
    static {
        Arrays.fill(DIGITS, (byte) -1);
        for (byte i = 0; i < 16; i++) DIGITS["0123456789ABCDEF".charAt(i)] = i;
    }

    /** The value of an upper-case hexadecimal digit, or a negative number. */
    public static int digit(byte value) { return DIGITS[value & 255]; }

    /** The name of the page that holds a character, or null as long as nobody asked for it. */
    public static Object page(Object[] pages, int character) { return pages == null || character < 0 || character >> 8 >= pages.length ? null : pages[character >> 8]; }

    public static Object[] keep(Object name, Object[] pages, int character) {
        if (pages == null) pages = new Object[256];
        if (character >= 0 && character >> 8 < pages.length) pages[character >> 8] = name;
        return pages;
    }

    /** Whether each provider already holds its glyphs, so that asking for all of them prepares nothing. */
    public static boolean loaded(List<?> entries, MethodHandle unwrap, Class<?>... lookups) throws Throwable {
        for (Object entry : entries) {
            Object provider = unwrap == null ? entry : unwrap.invoke(entry);
            if (!Arrays.asList(lookups).contains(provider.getClass())) return false;
        }
        return true;
    }
}
