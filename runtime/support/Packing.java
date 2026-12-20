package axial.runtime;

/** Translate padded words in encounter order. The last word may have unused lanes. */
public final class Packing {
    public static long[] encode(long[] input, int size, int bits, int[] translation, int width) {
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
