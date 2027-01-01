package axial.runtime;

/**
 * Samples the area between four texels on a four by four grid. If all corners are opaque or empty,
 * the result is known.
 */
public final class Coverage {
    private static final float[] LOW = masks(.3f), HIGH = masks(.5f);

    private static float[] masks(float cutoff) {
        float[] results = new float[16];
        for (int i = 0; i < results.length; i++)
            results[i] = sample(i & 1, i >> 1 & 1, i >> 2 & 1, i >> 3, cutoff);
        return results;
    }

    public static float quad(int nw, int ne, int sw, int se, float cutoff, float scale) {
        float a = alpha(nw, scale), b = alpha(ne, scale), c = alpha(sw, scale), d = alpha(se, scale);
        if (binary(a) && binary(b) && binary(c) && binary(d)) {
            int mask = (int) a | (int) b << 1 | (int) c << 2 | (int) d << 3;
            if (cutoff == .3f) return LOW[mask];
            if (cutoff == .5f) return HIGH[mask];
        }
        return sample(a, b, c, d, cutoff);
    }

    private static boolean binary(float v) { return v == 0 || v == 1; }

    private static float alpha(int color, float scale) {
        return Math.max(0, Math.min(1, (color >>> 24) / 255f * scale));
    }

    private static float sample(float a, float b, float c, float d, float cutoff) {
        int n = 0;
        for (float y = .125f; y < 1; y += .25f)
            for (float x = .125f; x < 1; x += .25f)
                if (a * (1-x) * (1-y) + b * x * (1-y) + c * (1-x) * y + d * x * y > cutoff) n++;
        return n / 16f;
    }
}
