package schema.play;

/** Dyadic grids align exactly on their finer grid. Other coordinates need the game's fuzzy merger. */
final class Queries {
    static native VoxelShape block();
    static native VoxelShape empty();
    private static native VoxelShape axial$original$create(double x, double y, double z, double u, double v, double w);
    private static native boolean axial$original$joinIsNotEmpty(VoxelShape a, VoxelShape b, BooleanOp op);
    private static native VoxelShape axial$original$joinUnoptimized(VoxelShape a, VoxelShape b, BooleanOp op);
    private static native boolean axial$original$mergedFaceOccludes(VoxelShape a, VoxelShape b, Direction face);
    private static native boolean axial$original$faceShapeOccludes(VoxelShape a, VoxelShape b);
    private static native boolean axial$original$blockOccludes(VoxelShape a, VoxelShape b, Direction face);
    private static native boolean axial$original$blockOccudes(VoxelShape a, VoxelShape b, Direction face);

    public static VoxelShape create(double x, double y, double z, double u, double v, double w) {
        if (x == 0 && y == 0 && z == 0 && u == 1 && v == 1 && w == 1) return block();
        if (u - x < 1e-7 || v - y < 1e-7 || w - z < 1e-7) return empty();
        return axial$original$create(x, y, z, u, v, w);
    }

    public static double collide(Axis axis, AABB box, Iterable<VoxelShape> shapes, double distance) {
        for (VoxelShape shape : shapes) {
            if (Math.abs(distance) < 1e-7) return 0;
            distance = shape.collide(axis, box, distance);
        }
        return distance;
    }

    private static boolean axial$dyadic(int n) { return n > 0 && n <= 8 && (n & (n - 1)) == 0; }

    private static boolean axial$grid(VoxelShape value) {
        if (value.getClass() != CubeVoxelShape.class || value.shape.getClass() != BitSetDiscreteVoxelShape.class)
            return false;
        DiscreteVoxelShape s = value.shape;
        return axial$dyadic(s.getSize(Axis.X)) && axial$dyadic(s.getSize(Axis.Y)) && axial$dyadic(s.getSize(Axis.Z));
    }

    private static boolean axial$known(BooleanOp op) {
        return op == BooleanOp.AND || op == BooleanOp.OR || op == BooleanOp.ONLY_FIRST || op == BooleanOp.ONLY_SECOND;
    }

    // Scan a volume or opposing boundary planes. If output is supplied, materialize all occupied cells.
    private static boolean axial$scan(DiscreteVoxelShape a, DiscreteVoxelShape b, Axis face, boolean positive,
                                      BooleanOp op, boolean match, BitSetDiscreteVoxelShape output) {
        int ax = a.getSize(Axis.X), ay = a.getSize(Axis.Y), az = a.getSize(Axis.Z);
        int bx = b.getSize(Axis.X), by = b.getSize(Axis.Y), bz = b.getSize(Axis.Z);
        int nx = face == Axis.X ? 1 : Math.max(ax, bx);
        int ny = face == Axis.Y ? 1 : Math.max(ay, by);
        int nz = face == Axis.Z ? 1 : Math.max(az, bz);
        boolean found = false;
        for (int x = 0; x < nx; x++) {
            int x1 = face == Axis.X ? (positive ? ax - 1 : 0) : x * ax / nx;
            int x2 = face == Axis.X ? (positive ? 0 : bx - 1) : x * bx / nx;
            for (int y = 0; y < ny; y++) {
                int y1 = face == Axis.Y ? (positive ? ay - 1 : 0) : y * ay / ny;
                int y2 = face == Axis.Y ? (positive ? 0 : by - 1) : y * by / ny;
                for (int z = 0; z < nz; z++) {
                    int z1 = face == Axis.Z ? (positive ? az - 1 : 0) : z * az / nz;
                    int z2 = face == Axis.Z ? (positive ? 0 : bz - 1) : z * bz / nz;
                    if (op.apply(a.isFull(x1, y1, z1), b.isFull(x2, y2, z2)) != match) continue;
                    if (output == null) return true;
                    found = true;
                    output.fill(x, y, z);
                }
            }
        }
        return found;
    }

    private static double axial$overlap(VoxelShape a, VoxelShape b, Axis axis) {
        return Math.min(a.max(axis), b.max(axis)) - Math.max(a.min(axis), b.min(axis));
    }

    public static boolean joinIsNotEmpty(VoxelShape a, VoxelShape b, BooleanOp op) {
        // A moved full block and an entity box share the one-cell occupancy grid.
        // Leave nearly coincident coordinates to the original epsilon merger.
        if (op == BooleanOp.AND && a.getClass() == ArrayVoxelShape.class && b.getClass() == ArrayVoxelShape.class
                && a.shape == block().shape && b.shape == a.shape) {
            double overlap = Math.min(axial$overlap(a, b, Axis.X),
                Math.min(axial$overlap(a, b, Axis.Y), axial$overlap(a, b, Axis.Z)));
            if (overlap > 1e-6 && Double.isFinite(overlap)) return true;
            if (overlap < -1e-6) return false;
        }
        if (axial$known(op) && axial$grid(a) && axial$grid(b))
            return axial$scan(a.shape, b.shape, null, false, op, true, null);
        return axial$original$joinIsNotEmpty(a, b, op);
    }

    public static VoxelShape joinUnoptimized(VoxelShape a, VoxelShape b, BooleanOp op) {
        if (a != b && axial$known(op) && axial$grid(a) && axial$grid(b) && !a.isEmpty() && !b.isEmpty()) {
            int x = Math.max(a.shape.getSize(Axis.X), b.shape.getSize(Axis.X));
            int y = Math.max(a.shape.getSize(Axis.Y), b.shape.getSize(Axis.Y));
            int z = Math.max(a.shape.getSize(Axis.Z), b.shape.getSize(Axis.Z));
            // Larger products may select a non-cube merger. Empty results have special sentinel bounds.
            if (x * y * z <= 256) {
                BitSetDiscreteVoxelShape bits = new BitSetDiscreteVoxelShape(x, y, z);
                if (axial$scan(a.shape, b.shape, null, false, op, true, bits)) return new CubeVoxelShape(bits);
            }
        }
        return axial$original$joinUnoptimized(a, b, op);
    }

    public static boolean faceShapeOccludes(VoxelShape a, VoxelShape b) {
        if (a == block() || b == block()) return true;
        if (axial$grid(a) && axial$grid(b))
            return !a.isEmpty() && !b.isEmpty() && !axial$scan(a.shape, b.shape, null, false, BooleanOp.OR, false, null);
        return axial$original$faceShapeOccludes(a, b);
    }

    public static boolean mergedFaceOccludes(VoxelShape a, VoxelShape b, Direction face) {
        if (a == block() || b == block()) return true;
        if (axial$grid(a) && axial$grid(b))
            return !axial$scan(a.shape, b.shape, face.getAxis(), face.getAxisDirection() == AxisDirection.POSITIVE,
                BooleanOp.OR, false, null);
        return axial$original$mergedFaceOccludes(a, b, face);
    }

    private static boolean axial$covers(VoxelShape a, VoxelShape b, Direction face) {
        Axis axis = face.getAxis();
        boolean positive = face.getAxisDirection() == AxisDirection.POSITIVE;
        if (positive ? a.max(axis) != 1 || b.min(axis) != 0 : a.min(axis) != 0 || b.max(axis) != 1) return false;
        return !axial$scan(a.shape, b.shape, axis, positive, BooleanOp.ONLY_FIRST, true, null);
    }

    public static boolean standard$blockOccludes(VoxelShape a, VoxelShape b, Direction face) {
        return axial$grid(a) && axial$grid(b) ? axial$covers(a, b, face) : axial$original$blockOccludes(a, b, face);
    }
    public static boolean alternate$blockOccudes(VoxelShape a, VoxelShape b, Direction face) {
        return axial$grid(a) && axial$grid(b) ? axial$covers(a, b, face) : axial$original$blockOccudes(a, b, face);
    }
}

interface BooleanOp {
    BooleanOp AND = null, OR = null, ONLY_FIRST = null, ONLY_SECOND = null;
    boolean apply(boolean a, boolean b);
}
