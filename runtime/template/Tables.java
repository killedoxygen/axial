package schema;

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
        states = StateSpace.axial$build(owner, factory, sorted, codec);
    }

    static void axial$connect(List<State> states, Map<Map<Property, Comparable<?>>, State> index,
                               int[] stride, Comparable<?>[][] domains) {
        for (State state : states) state.populateNeighbours(index);
    }
}

final class ByIdentity {
    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values,
                              Codec codec, Map<Map<Property, Comparable<?>>, State> index) {
        Identity storage = new Identity(keys.length);
        Map<Property, Comparable<?>> map = storage;
        for (int i = 0; i < keys.length; i++) map.put(keys[i], values[i]);
        State state = (State) factory.create(owner, storage, codec);
        index.put(map, state);
        return state;
    }
}

final class ByValue {
    static State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values,
                              Codec codec, Map<Map<Property, Comparable<?>>, State> index) {
        var map = new LinkedHashMap<Property, Comparable<?>>();
        for (int i = 0; i < keys.length; i++) map.put(keys[i], values[i]);
        Immutable storage = Immutable.copyOf(map);
        State state = (State) factory.create(owner, storage, codec);
        index.put(storage, state);
        return state;
    }
}
