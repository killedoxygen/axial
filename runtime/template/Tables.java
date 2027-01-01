package schema;

import axial.runtime.Neighbours;
import java.util.*;
import java.util.function.*;

final class Tables {
    private final Object owner;
    private final Sorted propertiesByName;
    private final Frozen states;

    protected Tables(Function<Object, State> defaults, Object owner, Factory factory, Map<String, Property> keys) {
        this.owner = owner;
        propertiesByName = Sorted.copyOf(keys);
        Supplier<State> initial = () -> defaults.apply(owner);
        Codec codec = Codec.of(Encoder.empty(), Decoder.unit(initial));
        Map<String, Property> sorted = propertiesByName;
        for (var entry : sorted.entrySet())
            codec = Bindings.appendPropertyCodec(codec, initial, entry.getKey(), entry.getValue());
        states = StateSpace.axial$build(owner, factory, sorted.values(), codec);
    }
}

final class GridNeighbours {
    static void axial$connect(List<State> states, Property[] keys, int[] stride, Comparable<?>[][] domains) {
        // Each state has its own table. Lookups stay as Minecraft wrote them.
        var tables = keys.length == 0 ? null : Neighbours.tables(states.get(0), State.class, "State.neighbours", Table.class, "State.populateNeighbours");
        if (tables == null) {
            Map<Object, State> index = new LinkedHashMap<>();
            for (State state : states) index.put(state.getValues(), state);
            for (State state : states) state.populateNeighbours(index);
            return;
        }

        // Tables can share the key indices, which they copy. The cells belong to one
        // state.
        var columns = new LinkedHashMap<Comparable<?>, Integer>();
        int[][] column = new int[keys.length][];
        for (int d = 0; d < keys.length; d++) {
            column[d] = new int[domains[d].length];
            for (int k = 0; k < domains[d].length; k++) {
                var value = domains[d][k];
                columns.putIfAbsent(value, columns.size());
                column[d][k] = columns.get(value);
            }
        }
        Grid empty = Grid.create(Arrays.asList(keys), columns.keySet());
        for (int i = 0; i < states.size(); i++) {
            Grid table = Grid.create(empty);
            for (int d = 0; d < keys.length; d++) {
                int current = i / stride[d] % domains[d].length;
                for (int k = 0; k < domains[d].length; k++) {
                    if (k != current)
                        table.set(d, column[d][k], states.get(i + (k - current) * stride[d]));
                }
            }
            Neighbours.set(tables, states.get(i), table);
        }
    }
}

final class ByIdentity {
    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values,
                              Codec codec) {
        Identity storage = new Identity(keys.length);
        Map<Property, Comparable<?>> map = storage;
        for (int i = 0; i < keys.length; i++) map.put(keys[i], values[i]);
        return (State) factory.create(owner, storage, codec);
    }
}

final class ByValue {
    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values,
                              Codec codec) {
        var map = Immutable.builderWithExpectedSize(keys.length);
        for (int i = 0; i < keys.length; i++) map.put(keys[i], values[i]);
        Immutable storage = map.build();
        return (State) factory.create(owner, storage, codec);
    }
}
