package axial.runtime;

import java.util.Arrays;

/**
 * The springs that lie nearest to a block. Land is made block by block, and for each one that isn't stone the game
 * looks at twelve springs that hundreds of blocks beside it share. The game finds them once and calculates all distances
 * for the first of these blocks. Here are the others. Only one thread at a time makes a piece of land.
 */
public final class Nearest {
    public static final long NOTHING = Long.MIN_VALUE;
    private static final int SPRINGS = 12;
    private static final Object MIXED = new Object();

    private static final class Group {
        private final int[] x = new int[SPRINGS], y = new int[SPRINGS], z = new int[SPRINGS], place = new int[SPRINGS];
        private final long[] name = new long[SPRINGS];
        private int right, up, back, known;
        /** The springs that can be near to a block of this cube, which is four blocks wide. */
        private final int[] candidates = new int[SPRINGS];
        private int cubeX, cubeY, cubeZ, count;
        /** What fills the surroundings of all these springs, when it is the same. */
        private Object calm;
    }

    // A part of the land touches the springs of at most four groups at one height.
    private final Group[] groups = {new Group(), new Group(), new Group(), new Group()};
    private final int ranks;
    private final int[] distances = new int[4], close = new int[SPRINGS];
    private final long[] names = new long[4];
    private Group group;

    public Nearest(int ranks) { this.ranks = ranks; }

    private Group known(int right, int up, int back) {
        Group group = groups[(right & 1) << 1 | back & 1];
        return group.known == SPRINGS && group.right == right && group.up == up && group.back == back ? group : null;
    }

    /**
     * A spring near this block that the game should ask about, or nothing. Filled holds what it knows about each spring
     * so far. Only where the others are like the world around them is it worth the question.
     */
    public static long unasked(Nearest nearest, int right, int up, int back, int x, int y, int z, Object world, Object[] filled) {
        Group group = nearest.known(right, up, back);
        if (group == null) return NOTHING;
        if (group.count == 0 || group.cubeX != (x & -4) || group.cubeY != (y & -4) || group.cubeZ != (z & -4)) nearest.choose(group, x & -4, y & -4, z & -4);
        if (group.calm != null) return NOTHING;
        int left = -1, same = 0;
        for (int i = 0; i < group.count; i++) {
            Object found = filled[group.place[group.candidates[i]]];
            if (found == world) same++;
            else if (found == null) left = group.candidates[i];
            else {
                group.calm = MIXED;
                return NOTHING;
            }
        }
        if (same > 0 && left >= 0) return group.name[left];
        if (same > 0) group.calm = world;
        return NOTHING;
    }

    /** Whether all springs that could matter to this block are like the world. Then no wall of stone stands between them, and where the world has air there is air. */
    public static boolean calm(Nearest nearest, int right, int up, int back, Object world) {
        Group group = nearest.known(right, up, back);
        return group != null && group.calm == world;
    }

    /** Where the game begins to count: at 2, where its search is over, when everything is known, or at 0. */
    public static int search(Nearest nearest, int right, int up, int back, int x, int y, int z) {
        Group group = nearest.known(right, up, back);
        if (group != null) {
            nearest.find(group, x, y, z);
            return 2;
        }
        group = nearest.groups[(right & 1) << 1 | back & 1];
        group.right = right;
        group.up = up;
        group.back = back;
        group.known = group.count = 0;
        nearest.group = group;
        Arrays.fill(nearest.distances, Integer.MAX_VALUE);
        Arrays.fill(nearest.names, 0);
        return 0;
    }

    /** One spring of the search that began last, in the order of the game. */
    public static void learn(int x, int y, int z, int place, long name, Nearest nearest) {
        Group group = nearest.group;
        int at = group.known++;
        group.x[at] = x;
        group.y[at] = y;
        group.z[at] = z;
        group.place[at] = place;
        group.name[at] = name;
    }

    private static int close(int from, int spring) {
        int away = Math.max(Math.max(from - spring, spring - from - 3), 0);
        return away * away;
    }

    private static int far(int from, int spring) {
        int away = Math.max(Math.abs(from - spring), Math.abs(from + 3 - spring));
        return away * away;
    }

    /** Leaves out a spring when enough others are nearer to every block of the cube. */
    private void choose(Group group, int x, int y, int z) {
        int first = Integer.MAX_VALUE, second = first, third = first, fourth = first;
        for (int i = 0; i < SPRINGS; i++) {
            close[i] = close(x, group.x[i]) + close(y, group.y[i]) + close(z, group.z[i]);
            int next = far(x, group.x[i]) + far(y, group.y[i]) + far(z, group.z[i]);
            int later = Math.max(first, next);
            first = Math.min(first, next);
            next = Math.max(second, later);
            second = Math.min(second, later);
            later = Math.max(third, next);
            third = Math.min(third, next);
            fourth = Math.min(fourth, later);
        }
        int most = ranks == 3 ? third : fourth;
        group.count = 0;
        for (int i = 0; i < SPRINGS; i++) if (close[i] <= most) group.candidates[group.count++] = i;
        group.cubeX = x;
        group.cubeY = y;
        group.cubeZ = z;
        group.calm = null;
    }

    /** Of two that are equally far, the later one comes first. */
    private void find(Group group, int x, int y, int z) {
        int first = Integer.MAX_VALUE, second = first, third = first, fourth = first;
        for (int i = 0; i < group.count; i++) {
            int spring = group.candidates[i], right = group.x[spring] - x, up = group.y[spring] - y, back = group.z[spring] - z;
            int next = (right * right + up * up + back * back) << 4 | SPRINGS - 1 - spring;
            int later = Math.max(first, next);
            first = Math.min(first, next);
            next = Math.max(second, later);
            second = Math.min(second, later);
            later = Math.max(third, next);
            third = Math.min(third, next);
            fourth = Math.min(fourth, later);
        }
        set(group, 0, first);
        set(group, 1, second);
        set(group, 2, third);
        if (ranks > 3) set(group, 3, fourth);
    }

    private void set(Group group, int rank, int found) {
        distances[rank] = found >> 4;
        names[rank] = group.name[SPRINGS - 1 - (found & 15)];
    }

    public static int distance(Nearest nearest, int rank) { return nearest.distances[rank]; }

    public static long name(Nearest nearest, int rank) { return nearest.names[rank]; }
}
