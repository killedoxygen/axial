package schema.play;

import java.util.function.BiFunction;

/** The game owns the cursor, chunk cache and context. Only construct translated shapes for possible hits. */
final class Traversal {
    private Cursor3D cursor;
    private MutableBlockPos pos;
    private CollisionGetter collisionGetter;
    private CollisionContext context;
    private AABB box;
    private VoxelShape entityShape;
    private boolean onlySuffocatingBlocks;
    private BiFunction<MutableBlockPos, VoxelShape, Object> resultProvider;
    private native BlockGetter getChunk(int x, int z);
    protected native Object endOfData();
    private native boolean axial$piston(BlockState state);
    private native VoxelShape axial$collision(BlockState state);
    private native VoxelShape axial$move(VoxelShape value, int x, int y, int z);

    protected Object computeNext() {
        while (cursor.advance()) {
            int x = cursor.nextX(), y = cursor.nextY(), z = cursor.nextZ(), type = cursor.getNextType();
            if (type == 3) continue;
            BlockGetter chunk = getChunk(x, z);
            if (chunk == null) continue;
            pos.set(x, y, z);
            BlockState state = chunk.getBlockState(pos);
            if (onlySuffocatingBlocks && !state.isSuffocating(chunk, pos)) continue;
            if (type == 1 && !state.hasLargeCollisionShape() || type == 2 && !axial$piston(state)) continue;
            VoxelShape local = axial$collision(state);
            if (local == Queries.block()) {
                if (box.intersects(x, y, z, x + 1d, y + 1d, z + 1d))
                    return resultProvider.apply(pos, axial$move(local, x, y, z));
                continue;
            }
            if (local == Queries.empty()) continue;
            if ((local.getClass() == CubeVoxelShape.class || local.getClass() == ArrayVoxelShape.class)
                    && (axial$apart(local, Axis.X, x) || axial$apart(local, Axis.Y, y) || axial$apart(local, Axis.Z, z)))
                continue;
            VoxelShape moved = axial$move(local, x, y, z);
            if (!moved.isEmpty() && Queries.joinIsNotEmpty(moved, entityShape, BooleanOp.AND))
                return resultProvider.apply(pos, moved);
        }
        return endOfData();
    }

    private boolean axial$apart(VoxelShape local, Axis axis, int offset) {
        return local.max(axis) + offset < entityShape.min(axis) - 1e-7
            || entityShape.max(axis) < local.min(axis) + offset - 1e-7;
    }

    private boolean context$axial$piston(BlockState state) { return state.is((Object) Blocks.MOVING_PISTON); }
    private VoxelShape context$axial$collision(BlockState state) {
        return context.getCollisionShape(state, collisionGetter, pos);
    }
    private VoxelShape context$axial$move(VoxelShape value, int x, int y, int z) { return value.move(pos); }

    private boolean state$axial$piston(BlockState state) { return state.is(Blocks.MOVING_PISTON); }
    private VoxelShape state$axial$collision(BlockState state) {
        return state.getCollisionShape(collisionGetter, pos, context);
    }
    private VoxelShape state$axial$move(VoxelShape value, int x, int y, int z) { return value.move(x, y, z); }
}

class MutableBlockPos extends BlockPos { native MutableBlockPos set(int x, int y, int z); }
class Cursor3D {
    native boolean advance();
    native int nextX();
    native int nextY();
    native int nextZ();
    native int getNextType();
}
class Block {}
class Blocks { static Block MOVING_PISTON; }
class BlockState {
    native boolean isSuffocating(BlockGetter level, BlockPos pos);
    native boolean hasLargeCollisionShape();
    native boolean is(Block block);
    native boolean is(Object block);
    native VoxelShape getCollisionShape(BlockGetter level, BlockPos pos, CollisionContext context);
}
interface BlockGetter { BlockState getBlockState(BlockPos pos); }
interface CollisionGetter extends BlockGetter {}
interface CollisionContext { VoxelShape getCollisionShape(BlockState state, CollisionGetter level, BlockPos pos); }
