package axial.runtime;

import java.lang.ref.WeakReference;
import java.util.concurrent.atomic.AtomicInteger;

/**
 * The colour that a biome gives to one block, before the game blends it with its neighbours. The game asks for 25 of
 * them for every block of water, and 20 of those were already asked for the block beside it. Each thread keeps its own.
 */
public final class Tint {
    private static final int SIZE = 1 << 12;
    /** Goes up whenever the game forgets the colours that it blended. */
    private static final AtomicInteger TIME = new AtomicInteger(1);
    private static final ThreadLocal<Tint[]> KNOWN = new ThreadLocal<Tint[]>() {
        @Override protected Tint[] initialValue() { return new Tint[4]; }
    };

    private final WeakReference<Object> level;
    private final Object kind;
    /** Where a block is, and beside it the time and the colour. */
    private final long[] blocks = new long[2 * SIZE];
    private int colour;

    private Tint(Object level, Object kind) {
        this.level = new WeakReference<Object>(level);
        this.kind = kind;
    }

    public static Tint of(Object level, Object kind) {
        Tint[] known = KNOWN.get();
        Tint tint = null;
        int at = 0;
        while (at < known.length && ((tint = known[at]) == null || tint.kind != kind || tint.level.get() != level)) at++;
        if (at == known.length) tint = new Tint(level, kind);
        if (at > 0) {
            System.arraycopy(known, 0, known, 1, Math.min(at, known.length - 1));
            known[0] = tint;
        }
        return tint;
    }

    public static int time() { return TIME.get(); }
    public static void forget() { TIME.incrementAndGet(); }

    private static int at(int x, int y, int z) { return 2 * ((y & 3) << 10 | (z & 31) << 5 | x & 31); }
    private static long block(int x, int y, int z) { return (x & 0x3FFFFFFL) << 38 | (z & 0x3FFFFFFL) << 12 | y & 0xFFF; }

    public boolean knows(int time, int x, int y, int z) {
        int at = at(x, y, z);
        long said = blocks[at + 1];
        colour = (int) said;
        return blocks[at] == block(x, y, z) && said >>> 32 == (time & 0xFFFFFFFFL);
    }

    public int colour() { return colour; }

    public void learn(int time, int x, int y, int z, int colour) {
        int at = at(x, y, z);
        blocks[at] = block(x, y, z);
        blocks[at + 1] = (long) time << 32 | colour & 0xFFFFFFFFL;
    }
}
