package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.concurrent.FutureTask;

/** The game keeps its font readers, their errors and the order of its providers. */
public final class Glyphs {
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

    /** Fonts share their largest provider. It makes a new set for every question. */
    public static Object supported(Object provider, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null) return original.invoke(provider);
        Object known = reload.glyphs.get(provider);
        if (known == null) reload.glyphs.put(provider, known = original.invoke(provider));
        return known;
    }

    /**
     * Only scrambled text asks for a glyph of a certain width, so sorting them happens on the side. What has to be known at
     * once is which providers are the first to have some glyph. The sorting adds them to those in use again, which changes nothing.
     */
    public static FutureTask<?> sort(Object glyphs, Object step, List<?> providers, Set<Object> used, MethodHandle supported, MethodHandle glyph,
            Class<?>[] lookups, MethodHandle original) throws Throwable {
        if (Preparation.active != null && loaded(providers, null, lookups) && used(providers, used, supported, glyph)) return Threads.start("Sort glyphs", () -> {
            try {
                original.invoke(glyphs, step);
                return null;
            } catch (Throwable failure) {
                throw new IllegalStateException(failure);
            }
        });
        original.invoke(glyphs, step);
        return null;
    }

    /** Whether every provider is in use. */
    private static boolean used(List<?> providers, Set<Object> used, MethodHandle supported, MethodHandle glyph) throws Throwable {
        for (Object provider : providers) {
            PrimitiveIterator.OfInt own = (PrimitiveIterator.OfInt) ((Collection<?>) supported(provider, supported)).iterator();
            while (!used.contains(provider)) {
                if (!own.hasNext()) return false;
                int character = own.nextInt();
                for (Object first : providers) if (glyph.invoke(first, character) != null) {
                    used.add(first);
                    break;
                }
            }
        }
        return true;
    }
}
