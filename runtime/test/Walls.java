package axial.test;

import java.nio.ByteBuffer;
import java.security.MessageDigest;
import java.util.HexFormat;
import java.util.IdentityHashMap;
import net.minecraft.core.BlockPos;
import net.minecraft.core.Direction;
import net.minecraft.world.level.EmptyBlockGetter;
import net.minecraft.world.level.block.Block;
import net.minecraft.world.level.block.WallBlock;
import net.minecraft.world.phys.shapes.VoxelShape;

/** Compare every static collision cache and the ordered boxes of each wall shape. */
public final class Walls {
    private static final ByteBuffer coordinates = ByteBuffer.allocate(6 * Double.BYTES);

    public static void main(String[] args) throws Exception {
        var console = System.out;
        Registry.main(args);
        var digest = MessageDigest.getInstance("SHA-256");
        var world = EmptyBlockGetter.INSTANCE;
        var pos = BlockPos.ZERO;
        var unique = new IdentityHashMap<VoxelShape, Boolean>();
        var caches = new IdentityHashMap<Object, Boolean>();
        var field = net.minecraft.world.level.block.state.BlockBehaviour.BlockStateBase.class.getDeclaredField("cache");
        field.setAccessible(true);
        int cached = 0;
        int count = 0;
        for (var state : Block.BLOCK_STATE_REGISTRY) {
            var cache = field.get(state);
            if (cache != null) {
                cached++;
                caches.put(cache, true);
                boxes(state.getCollisionShape(world, pos), digest);
                digest.update((byte) (state.hasLargeCollisionShape() ? 1 : 0));
                digest.update((byte) (state.isCollisionShapeFullBlock(world, pos) ? 1 : 0));
            }
            if (!(state.getBlock() instanceof WallBlock)) continue;
            count++;
            for (var shape : new VoxelShape[]{state.getShape(world, pos), state.getCollisionShape(world, pos)}) {
                unique.put(shape, true);
                boxes(shape, digest);
                for (var dir : Direction.values()) boxes(shape.getFaceShape(dir), digest);
            }
        }
        if (count == 0) throw new AssertionError("Missing wall states");
        if (args.length > 1 && args[1].equals("enhanced")) {
            if (unique.size() > 2 * 162) throw new AssertionError("Wall shapes were rebuilt for each material");
            if (caches.size() >= cached) throw new AssertionError("No static collision caches reused");
        }
        console.println("Caches " + cached + " " + caches.size());
        console.println("Walls " + count + " " + HexFormat.of().formatHex(digest.digest()));
    }

    private static void boxes(VoxelShape shape, MessageDigest digest) {
        var boxes = shape.toAabbs();
        digest.update((byte) boxes.size());
        for (var box : boxes) {
            coordinates.clear();
            coordinates.putDouble(box.minX).putDouble(box.minY).putDouble(box.minZ);
            coordinates.putDouble(box.maxX).putDouble(box.maxY).putDouble(box.maxZ);
            digest.update(coordinates.array());
        }
    }
}
