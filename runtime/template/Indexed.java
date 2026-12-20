package schema;

import java.util.*;
import java.util.function.Function;

final class Indexed {
    private final Object owner;
    private final Sorted propertiesByName;
    private final Frozen states;
    private final Codec propertiesCodec;

    protected Indexed(Function<Object, State> defaults, Object owner, Factory factory, Map<String, Property> keys) {
        this.owner = owner;
        propertiesByName = Sorted.copyOf(keys);
        propertiesCodec = Bindings.createCodec(owner, defaults, propertiesByName);
        states = StateSpace.axial$build(owner, factory, propertiesByName, propertiesCodec);
    }

    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values,
                              Codec codec, Map<Map<Property, Comparable<?>>, State> index) {
        return (State) factory.create(owner, keys, values);
    }

    // States differing only on one axis share that axis's entire transition row.
    static void axial$connect(List<State> states, Map<Map<Property, Comparable<?>>, State> index,
                               int[] stride, Comparable<?>[][] domains) {
        State[][][] rows = new State[states.size()][stride.length][];
        for (int i = 0; i < states.size(); i++) {
            for (int d = 0; d < stride.length; d++) {
                int width = domains[d].length;
                int first = i - i / stride[d] % width * stride[d];
                if (first == i) {
                    State[] row = new State[width];
                    for (int k = 0; k < width; k++) row[k] = states.get(i + k * stride[d]);
                    rows[i][d] = row;
                } else rows[i][d] = rows[first][d];
            }
            states.get(i).initializeNeighbors(rows[i]);
        }
    }
}
