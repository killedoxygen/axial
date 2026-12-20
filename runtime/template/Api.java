package schema;

import java.util.*;
import java.util.function.*;

// Compile-only signatures. The linker resolves every reference before emission.
interface Domain extends Collection<Comparable<?>> {}
abstract class Property { abstract Domain getPossibleValues(); }
abstract class State {
    abstract void populateNeighbours(Map<?, State> states);
    abstract void initializeNeighbors(Object[][] transitions);
}
interface Factory {
    Object create(Object owner, Property[] keys, Comparable<?>[] values);
    Object create(Object owner, Identity values, Codec codec);
    Object create(Object owner, Immutable values, Codec codec);
}
abstract class Sorted extends AbstractMap<String, Property> {
    static native Sorted copyOf(Map<String, Property> keys);
}
abstract class Frozen { static native Frozen copyOf(Collection<State> states); }
abstract class Immutable extends AbstractMap<Property, Comparable<?>> {
    static native Immutable copyOf(Map<Property, Comparable<?>> values);
}
class Identity extends HashMap<Property, Comparable<?>> {
    Identity(int size) { super(size); }
}
interface MapEncoder {}
interface MapDecoder {}
interface Encoder { static MapEncoder empty() { throw new AssertionError(); } }
interface Decoder { static MapDecoder unit(Supplier<State> s) { throw new AssertionError(); } }
abstract class Codec { static native Codec of(MapEncoder encoder, MapDecoder decoder); }
abstract class Bindings {
    static native Codec createCodec(Object owner, Function<Object, State> defaults, Map<String, Property> sorted);
    static native Codec appendPropertyCodec(Codec codec, Supplier<State> defaults, String name, Property key);
    static native State axial$create(Object owner, Factory factory, Property[] keys, Comparable<?>[] values,
                                    Codec codec, Map<Map<Property, Comparable<?>>, State> index);
    static native void axial$connect(List<State> states, Map<Map<Property, Comparable<?>>, State> index,
                                     int[] stride, Comparable<?>[][] domains);
}
