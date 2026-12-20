package schema.play;

/** The motion axis is cycled to X. Scan in travel order and stop at the first occupied plane. */
abstract class VoxelShape {
    DiscreteVoxelShape shape;
    native boolean isEmpty();
    native double min(Axis axis);
    native double max(Axis axis);
    native VoxelShape move(double x, double y, double z);
    native VoxelShape move(Vec3i pos);
    native double collide(Axis axis, AABB box, double distance);

    private native double axial$original$get(Axis axis, int index);
    protected double get(Axis axis, int index) {
        if (getClass() == CubeVoxelShape.class) {
            int size = shape.getSize(axis);
            if (size > 0) return (double) index / size;
        }
        return axial$original$get(axis, index);
    }

    private native int axial$original$findIndex(Axis axis, double coordinate);
    protected int findIndex(Axis axis, double coordinate) {
        if (getClass() != ArrayVoxelShape.class && getClass() != SliceShape.class)
            return axial$original$findIndex(axis, coordinate);
        int start = 0, end = shape.getSize(axis) + 1;
        while (start < end) {
            int mid = (start + end) >>> 1;
            if (coordinate < get(axis, mid)) end = mid;
            else start = mid + 1;
        }
        return start - 1;
    }

    private native double axial$original$collideX(AxisCycle cycle, AABB box, double distance);
    protected double collideX(AxisCycle cycle, AABB box, double distance) {
        if (getClass() != CubeVoxelShape.class && getClass() != ArrayVoxelShape.class && getClass() != SliceShape.class)
            return axial$original$collideX(cycle, box, distance);
        final double epsilon = 1e-7;
        if (isEmpty()) return distance;
        if (Math.abs(distance) < epsilon) return 0;
        AxisCycle inverse = cycle.inverse();
        Axis x = inverse.cycle(Axis.X), y = inverse.cycle(Axis.Y), z = inverse.cycle(Axis.Z);
        double max = box.max(x), min = box.min(x);
        int left = findIndex(x, min + epsilon), right = findIndex(x, max - epsilon);
        int bottom = Math.max(0, findIndex(y, box.min(y) + epsilon));
        int top = Math.min(shape.getSize(y), findIndex(y, box.max(y) - epsilon) + 1);
        int near = Math.max(0, findIndex(z, box.min(z) + epsilon));
        int far = Math.min(shape.getSize(z), findIndex(z, box.max(z) - epsilon) + 1);
        int size = shape.getSize(x);
        if (Double.isNaN(distance)) return distance;
        boolean forward = distance > 0;
        for (int i = forward ? right + 1 : left - 1; forward ? i < size : i >= 0; i += forward ? 1 : -1) {
            for (int j = bottom; j < top; j++) {
                for (int k = near; k < far; k++) {
                    if (!shape.isFullWide(inverse, i, j, k)) continue;
                    if (forward) {
                        double gap = get(x, i) - max;
                        return gap >= -epsilon ? Math.min(distance, gap) : distance;
                    }
                    double gap = get(x, i + 1) - min;
                    return gap <= epsilon ? Math.max(distance, gap) : distance;
                }
            }
        }
        return distance;
    }
}

class Axis { static Axis X, Y, Z; }
class AxisDirection { static AxisDirection POSITIVE; }
class Direction {
    native Axis getAxis();
    native AxisDirection getAxisDirection();
}
class AxisCycle {
    native AxisCycle inverse();
    native Axis cycle(Axis a);
}
class AABB {
    native double min(Axis a);
    native double max(Axis a);
    native boolean intersects(double x, double y, double z, double u, double v, double w);
}
class DiscreteVoxelShape {
    native int getSize(Axis a);
    native boolean isFull(int x, int y, int z);
    native boolean isFullWide(AxisCycle cycle, int x, int y, int z);
}
class BitSetDiscreteVoxelShape extends DiscreteVoxelShape {
    BitSetDiscreteVoxelShape(int x, int y, int z) {}
    native void fill(int x, int y, int z);
}
class CubeVoxelShape extends VoxelShape {
    CubeVoxelShape(DiscreteVoxelShape bits) {}
}
class ArrayVoxelShape extends VoxelShape {}
class SliceShape extends VoxelShape {}
class Vec3i {}
class BlockPos extends Vec3i {}
