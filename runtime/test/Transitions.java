package axial.test;

import java.nio.ByteBuffer;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.IdentityHashMap;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.world.level.block.state.StateHolder;
import net.minecraft.world.level.block.state.properties.Property;

/** Hash each legal transition in registry order, including self transitions. */
public final class Transitions {
    public static void main(String[] args) throws Exception {
        var console = System.out;
        Walls.main(args);
        var states = new ArrayList<StateHolder<?, ?>>();
        for (var block : BuiltInRegistries.BLOCK) states.addAll(block.getStateDefinition().getPossibleStates());
        for (var fluid : BuiltInRegistries.FLUID) states.addAll(fluid.getStateDefinition().getPossibleStates());
        var ids = new IdentityHashMap<Object, Integer>();
        for (var state : states) ids.put(state, ids.size());
        var digest = MessageDigest.getInstance("SHA-256");
        var pair = ByteBuffer.allocate(2 * Integer.BYTES);
        int edges = 0;
        for (var state : states) {
            for (var key : state.getProperties()) {
                edges += check(state, key, ids, pair, digest);
            }
        }
        if (edges == 0 || ids.size() != states.size()) throw new AssertionError();
        console.println("Transitions " + states.size() + " " + edges + " " + HexFormat.of().formatHex(digest.digest()));
    }

    private static <T extends Comparable<T>> int check(StateHolder<?, ?> state, Property<T> key,
            IdentityHashMap<Object, Integer> ids, ByteBuffer pair, MessageDigest digest) {
        T original = state.getValue(key);
        for (T value : key.getPossibleValues()) {
            var next = (StateHolder<?, ?>) state.setValue(key, value);
            if (!next.getValue(key).equals(value) || next.trySetValue(key, original) != state)
                throw new AssertionError("Invalid transition for " + key);
            pair.clear().putInt(ids.get(state)).putInt(ids.get(next));
            digest.update(pair.array());
        }
        return key.getPossibleValues().size();
    }
}
