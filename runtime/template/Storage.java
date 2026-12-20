package schema.play;

import axial.runtime.Packing;
import java.util.*;
import java.util.function.Consumer;
import java.util.stream.LongStream;

/** Compact section serialization and uniform enumeration. Minecraft owns all live access. */
abstract class Storage {
    private volatile Data data;
    private Strategy strategy;
    private PaletteResize dummyPaletteResize;

    public native void acquire();
    public native void release();
    private native int axial$size(Strategy layout);
    private native int axial$width(Strategy layout, IdMap map, int size);
    private native Packed axial$result(List<Object> entries, Optional<LongStream> words, int width);

    private native void axial$original$getAll(Consumer<Object> consumer);
    public void getAll(Consumer<Object> consumer) {
        Data current = data;
        if (current.storage.getClass() == ZeroBitStorage.class && current.storage.getSize() > 0)
            consumer.accept(current.palette.valueFor(0));
        else axial$original$getAll(consumer);
    }

    private native void axial$original$count(CountConsumer consumer);
    public void count(CountConsumer consumer) {
        Data current = data;
        if (current.storage.getClass() == ZeroBitStorage.class && current.palette.getSize() == 1)
            consumer.accept(current.palette.valueFor(0), current.storage.getSize());
        else axial$original$count(consumer);
    }

    // Only the built-in, locally indexed palettes give a stable ID to value mapping.
    // The global palette can consult an arbitrary IdMap on each access.
    private boolean axial$local(Strategy layout, Data current) {
        if (layout != strategy) return false;
        Class<?> bits = current.storage.getClass(), values = current.palette.getClass();
        return bits == ZeroBitStorage.class && values == SingleValuePalette.class ||
            bits == SimpleBitStorage.class && (values == LinearPalette.class || values == HashMapPalette.class)
                && current.storage.getBits() <= 8;
    }

    private Packed axial$pack(Strategy layout, IdMap map) {
        acquire();
        try {
            Data current = data;
            if (!axial$local(layout, current)) return axial$generic(layout, map, current);
            BitStorage storage = current.storage;
            int bits = storage.getBits(), count = axial$size(layout);
            List<Object> entries = new ArrayList<>(1);
            if (bits == 0) {
                entries.add(current.palette.valueFor(0));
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
                    if (ids[local] != 0) continue;
                    ids[local] = Packing.intern(entries, index, current.palette.valueFor(local));
                }
            }
            int width = axial$width(layout, map, entries.size());
            Optional<LongStream> packed = width == 0 ? Optional.empty()
                : Optional.of(Arrays.stream(Packing.encode(words, count, bits, ids, width)));
            return axial$result(entries, packed, width);
        } finally {
            release();
        }
    }

    private native Packed axial$generic(Strategy layout, IdMap map, Data current);
    private static native int[] reencodeContents(BitStorage storage, Palette values, Palette output);

    private Packed axial$finish(List<Object> entries, int[] ids, int count, int width) {
        Optional<LongStream> words = Optional.empty();
        if (width != 0) words = Optional.of(Arrays.stream(new SimpleBitStorage(width, count, ids).getRaw()));
        return axial$result(entries, words, width);
    }

    private Packed strategy$axial$generic(Strategy layout, IdMap map, Data current) {
        var values = new HashMapPalette(current.storage.getBits());
        int count = layout.entryCount();
        int[] ids = reencodeContents(current.storage, current.palette, values);
        int width = axial$width(layout, map, values.getSize());
        return axial$finish(values.getEntries(), ids, count, width);
    }

    private Packed registry$axial$generic(Strategy layout, IdMap map, Data current) {
        var values = new HashMapPalette(map, current.storage.getBits(), dummyPaletteResize);
        int[] ids = new int[layout.size()];
        current.storage.unpack(ids);
        int previous = -1, id = -1;
        for (int i = 0; i < ids.length; i++) {
            if (previous != ids[i]) {
                previous = ids[i];
                id = values.idFor(data.palette.valueFor(previous));
            }
            ids[i] = id;
        }
        int width = axial$width(layout, map, values.getSize());
        return axial$finish(values.getEntries(), ids, ids.length, width);
    }

    // The registry can belong to the container or to the strategy.
    public Packed registry$pack(IdMap map, Strategy layout) {
        return axial$pack(layout, map);
    }
    private int registry$axial$size(Strategy layout) { return layout.size(); }
    private int registry$axial$width(Strategy layout, IdMap map, int size) {
        return layout.calculateBitsForSerialization(map, size);
    }
    private Packed registry$axial$result(List<Object> values, Optional<LongStream> storage, int bits) {
        return new Packed(values, storage);
    }

    public Packed strategy$pack(Strategy layout) {
        return axial$pack(layout, null);
    }
    private int strategy$axial$size(Strategy layout) { return layout.entryCount(); }
    private int strategy$axial$width(Strategy layout, IdMap map, int size) {
        return layout.getConfigurationForPaletteSize(size).bitsInStorage();
    }
    private Packed strategy$axial$result(List<Object> values, Optional<LongStream> storage, int bits) {
        return new Packed(values, storage, bits);
    }
}

interface PaletteResize {}
interface Palette {
    Object valueFor(int index);
    int getSize();
}
interface CountConsumer { void accept(Object value, int count); }
interface BitStorage {
    int getSize();
    int getBits();
    long[] getRaw();
    void unpack(int[] output);
}
interface IdMap {}
class SimpleBitStorage {
    SimpleBitStorage(int width, int count, int[] ids) {}
    native long[] getRaw();
}
abstract class ZeroBitStorage implements BitStorage {}
abstract class SingleValuePalette implements Palette {}
abstract class LinearPalette implements Palette {}
class HashMapPalette implements Palette {
    HashMapPalette(int width) {}
    HashMapPalette(IdMap map, int width, PaletteResize resize) {}
    public native Object valueFor(int index);
    public native int idFor(Object value);
    public native int getSize();
    native List<Object> getEntries();
}
class Data {
    Palette palette;
    BitStorage storage;
}
class Strategy {
    native int entryCount();
    native int size();
    native int calculateBitsForSerialization(IdMap map, int size);
    native Configuration getConfigurationForPaletteSize(int size);
}
interface Configuration { int bitsInStorage(); }
class Packed {
    Packed(List<Object> entries, Optional<LongStream> words) {}
    Packed(List<Object> entries, Optional<LongStream> words, int bits) {}
}
