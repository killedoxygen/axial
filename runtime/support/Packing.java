package axial.runtime;

import java.util.List;

public final class Packing {
    /**
     * IDs from 1 for at most 256 entries, by identity. Small palettes need no index.
     */
    public static short intern(List<Object> entries, short[] index, Object value) {
        if (index == null) {
            for (int i = 0; i < entries.size(); i++)
                if (entries.get(i) == value) return (short) (i + 1);
        } else {
            int mask = index.length - 1;
            int slot = System.identityHashCode(value) & mask;
            while (index[slot] != 0) {
                short id = index[slot];
                if (entries.get(id - 1) == value) return id;
                slot = (slot + 1) & mask;
            }
            index[slot] = (short) (entries.size() + 1);
        }
        entries.add(value);
        return (short) entries.size();
    }

    /**
     * Translates the packed values in their order. The last word can have unused places.
     */
    public static long[] encode(long[] input, int size, int bits, short[] translation, int width) {
        int from = 64 / bits, to = 64 / width, mask = translation.length - 1;
        long[] result = new long[(size + to - 1) / to];
        int dest = 0, lane = 0;
        long packed = 0;
        for (long word : input) {
            for (int i = 0; i < from && size > 0; i++, size--) {
                packed |= (long) (translation[(int) word & mask] - 1) << (lane * width);
                word >>>= bits;
                if (++lane == to) {
                    result[dest++] = packed;
                    packed = 0;
                    lane = 0;
                }
            }
        }
        if (lane != 0) result[dest] = packed;
        return result;
    }
}
