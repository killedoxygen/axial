package axial;

/** Exact counts on the 4x4 bilinear grid for the sixteen binary corner masks. */
public final class Coverage {
    private static final byte[] CUTOFF_30 = {0, 6, 6, 12, 6, 12, 14, 15, 6, 14, 12, 15, 12, 15, 15, 16};
    private static final byte[] CUTOFF_50 = {0, 3, 3, 8, 3, 8, 8, 13, 3, 8, 8, 13, 8, 13, 13, 16};

    public static int samples(float a, float b, float c, float d, float cutoff) {
        if ((a == 0 || a == 1) && a == b && a == c && a == d) return a > cutoff ? 16 : 0;
        if ((a != 0 && a != 1) || (b != 0 && b != 1) || (c != 0 && c != 1) || (d != 0 && d != 1)) return -1;
        int mask = (int) a | (int) b << 1 | (int) c << 2 | (int) d << 3;
        if (cutoff == .3f) return CUTOFF_30[mask];
        if (cutoff == .5f) return CUTOFF_50[mask];
        return -1;
    }

    // A miss starts the original loop at row zero with no credited samples.
    public static int firstRow(int samples) {
        return samples < 0 ? 0 : 4;
    }

    public static float covered(int samples) {
        return samples < 0 ? 0 : samples;
    }
}
