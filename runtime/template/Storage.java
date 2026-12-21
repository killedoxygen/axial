package schema;

import axial.runtime.Packing;
import java.util.*;
import java.util.stream.LongStream;

/** Serialize a section from its own words. Every other section takes the original path. */
abstract class Storage {
    private volatile Data data;
    private Strategy strategy;
    native void acquire();
    native void release();
    static native int axial$width(Strategy layout, IdMap map, int size);
    static native Packed axial$result(List<Object> entries, Optional<LongStream> words, int width);

    // Only the built-in, locally indexed palettes give a stable ID to value mapping.
    // The global palette can consult an arbitrary IdMap on each access.
    private static boolean axial$local(Object storage, Object palette, int bits) {
        Class<?> words = storage.getClass(), values = palette.getClass();
        return words == ZeroStorage.class && values == SinglePalette.class ||
            words == SimpleStorage.class && (values == LinearPalette.class || values == HashPalette.class) && bits <= 8;
    }

    private Packed axial$pack(Strategy layout, IdMap map) {
        if (layout != strategy) return null;
        acquire();
        try {
            Data current = data;
            BitStorage storage = current.storage;
            Palette palette = current.palette;
            int bits = storage.getBits(), count = layout.size();
            if (!axial$local(storage, palette, bits)) return null;
            List<Object> entries = new ArrayList<>(1);
            if (bits == 0) {
                entries.add(palette.valueFor(0));
                int width = axial$width(layout, map, 1);
                if (width == 0) return axial$result(entries, Optional.empty(), width);
                int lanes = 64 / width;
                return axial$result(entries, Optional.of(Arrays.stream(new long[(count + lanes - 1) / lanes])), width);
            }
            // Discover the compact palette before choosing the serialization width.
            // Zero means unseen. IDs in the translation are therefore one-based.
            short[] ids = new short[1 << bits];
            short[] index = bits > 4 ? new short[2 * ids.length] : null;
            long[] words = storage.getRaw();
            int remaining = count;
            for (long word : words) {
                for (int i = 0; i < 64 / bits && remaining > 0; i++, remaining--) {
                    int local = (int) word & (ids.length - 1);
                    word >>>= bits;
                    if (ids[local] == 0) ids[local] = Packing.intern(entries, index, palette.valueFor(local));
                }
            }
            int width = axial$width(layout, map, entries.size());
            return axial$result(entries, width == 0 ? Optional.empty()
                : Optional.of(Arrays.stream(Packing.encode(words, count, bits, ids, width))), width);
        } finally {
            release();
        }
    }
}

/** The caller names the registry. */
abstract class RegistryStorage {
    private static int axial$width(Strategy layout, IdMap map, int size) { return layout.width(map, size); }
    private static Packed axial$result(List<Object> entries, Optional<LongStream> words, int width) { return new Packed(entries, words); }
}

/** The strategy knows its registry, and the result keeps its width. */
abstract class StrategyStorage {
    private static int axial$width(Strategy layout, IdMap map, int size) { return layout.configuration(size).width(); }
    private static Packed axial$result(List<Object> entries, Optional<LongStream> words, int width) { return new Packed(entries, words, width); }
}

interface IdMap {}
interface Palette { Object valueFor(int index); }
interface BitStorage {
    int getBits();
    long[] getRaw();
}
abstract class ZeroStorage {}
abstract class SimpleStorage {}
abstract class SinglePalette {}
abstract class LinearPalette {}
abstract class HashPalette {}
class Data {
    Palette palette;
    BitStorage storage;
}
abstract class Strategy {
    abstract int size();
    abstract int width(IdMap map, int size);
    abstract Configuration configuration(int size);
}
interface Configuration { int width(); }
class Packed {
    Packed(List<Object> entries, Optional<LongStream> words) {}
    Packed(List<Object> entries, Optional<LongStream> words, int width) {}
}
