package schema;

import axial.runtime.Neighbours;
import java.util.*;

/** Owners with their own neighbour representation still populate it in game order. */
final class Lookup {
    static void axial$connect(List<State> states, Property[] keys, int[] stride, Comparable<?>[][] domains) {
        Map<Object, State> index = new LinkedHashMap<>();
        for (State state : states) index.put(state.getValues(), state);
        for (State state : states) state.populateNeighbours(index);
    }
}

/** A state that reads its own rows needs no index of every state. */
final class Rows {
    static void axial$connect(List<State> states, Property[] keys, int[] stride, Comparable<?>[][] domains) {
        Neighbours[] all = Neighbours.of(keys, domains, stride, states.toArray());
        for (int i = 0; i < all.length; i++) states.get(i).axial$neighbours = all[i];
    }
}

final class ImmutableValues {
    static Immutable axial$values(Property[] keys, Comparable<?>[] values) {
        Builder map = Immutable.builder();
        for (int i = 0; i < keys.length; i++) map.put(keys[i], values[i]);
        return map.build();
    }
}

final class ByMap {
    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values, Codec codec) {
        return (State) factory.create(owner, ImmutableValues.axial$values(keys, values), codec);
    }
}

final class Plain {
    private final Object owner;
    private final Sorted propertiesByName;
    private final Frozen states;

    protected Plain(Object owner, Factory factory, Map<String, Property> keys) {
        this.owner = owner;
        propertiesByName = Sorted.copyOf(keys);
        states = StateSpace.axial$build(owner, factory, propertiesByName.values(), null);
    }

    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values, Codec codec) {
        return factory.create(owner, ImmutableValues.axial$values(keys, values));
    }
}

final class Classic {
    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values, Codec codec) {
        return new Direct((Block) owner, ImmutableValues.axial$values(keys, values), null);
    }
}
