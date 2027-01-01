package axial.runtime;

/**
 * Where a corner of the grid of biomes lies. The game shifts each corner by a few blocks, so that the borders between
 * biomes look natural, and asks for the eight corners around a block whenever it wants the biome there: 25 times for
 * the colour of one block of water. An entry never changes, and one that is missing is only calculated again.
 */
public final class Corner {
    private static final Corner[] KNOWN = new Corner[1 << 12];
    private final long seed;
    private final int x, y, z;
    private final double right, up, back;

    private Corner(long seed, int x, int y, int z) {
        this.seed = seed;
        this.x = x;
        this.y = y;
        this.z = z;
        long mixed = mix(mix(mix(mix(mix(mix(seed, x), y), z), x), y), z);
        right = shift(mixed);
        up = shift(mixed = mix(mixed, seed));
        back = shift(mix(mixed, seed));
    }

    private static long mix(long value, long with) { return value * (value * 6364136223846793005L + 1442695040888963407L) + with; }

    private static double shift(long mixed) { return ((mixed >> 24 & 1023) / 1024.0 - 0.5) * 0.9; }

    /** The square of the distance between a corner and a place that is this far from where the corner would be without its shift. */
    public static double distance(long seed, int x, int y, int z, double right, double up, double back) {
        int at = (x & 15) << 8 | (z & 15) << 4 | y & 15;
        Corner corner = KNOWN[at];
        if (corner == null || corner.x != x || corner.z != z || corner.y != y || corner.seed != seed) KNOWN[at] = corner = new Corner(seed, x, y, z);
        right += corner.right;
        up += corner.up;
        back += corner.back;
        return back * back + up * up + right * right;
    }
}
