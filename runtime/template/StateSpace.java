package schema;

import java.util.*;

/** A mixed-radix state number preserves sorted property order, last axis varying fastest. */
final class StateSpace {
    static Frozen axial$build(Object owner, Factory factory, Map<String, Property> sorted, Codec codec) {
        Property[] keys = sorted.values().toArray(new Property[0]);
        Comparable<?>[][] domains = new Comparable<?>[keys.length][];
        int[] stride = new int[keys.length];
        int size = 1;
        for (int d = 0; d < keys.length; d++) {
            Collection<Comparable<?>> values = keys[d].getPossibleValues();
            domains[d] = values.toArray(new Comparable<?>[0]);
        }
        for (int d = keys.length - 1; d >= 0; d--) {
            stride[d] = size;
            size = Math.multiplyExact(size, domains[d].length);
        }

        List<State> states = new ArrayList<>(size);
        Map<Map<Property, Comparable<?>>, State> index = new HashMap<>();
        for (int i = 0; i < size; i++) {
            Comparable<?>[] values = new Comparable<?>[keys.length];
            for (int d = 0; d < keys.length; d++)
                values[d] = domains[d][i / stride[d] % domains[d].length];
            states.add(Bindings.axial$create(owner, factory, keys, values, codec, index));
        }
        Bindings.axial$connect(states, index, stride, domains);
        return Frozen.copyOf(states);
    }
}
