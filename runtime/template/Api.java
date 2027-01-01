package schema;

import axial.runtime.Neighbours;
import java.util.*;
import java.util.function.*;

// Only for compiling: the compiler replaces or removes what the game doesn't
// have.
interface Domain extends Collection<Comparable<?>> {}
abstract class Property { abstract Domain getPossibleValues(); }
interface Values {}
class State {
    Neighbours axial$neighbours;
    native Values getValues();
    native void populateNeighbours(Map<?, State> states);
    native void initializeNeighbors(Object[][] transitions);
}
interface Block {}
interface Hidden {}
class Direct extends State {
    Direct(Block owner, Immutable values, Hidden marker) {}
}
interface Factory {
    State create(Object owner, Immutable values);
    Object create(Object owner, Property[] keys, Comparable<?>[] values);
    Object create(Object owner, Identity values, Codec codec);
    Object create(Object owner, Immutable values, Codec codec);
}
abstract class Sorted extends AbstractMap<String, Property> {
    static native Sorted copyOf(Map<String, Property> keys);
}
abstract class Frozen { static native Frozen copyOf(Collection<State> states); }
abstract class Immutable extends AbstractMap<Property, Comparable<?>> {
    static native Builder builder();
    static native Builder builderWithExpectedSize(int size);
}
abstract class Builder {
    abstract Builder put(Object key, Object value);
    abstract Immutable build();
}
interface Table {}
abstract class Grid implements Table {
    static native Grid create(Iterable<?> keys, Iterable<?> values);
    static native Grid create(Table original);
    abstract Object set(int row, int column, Object value);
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
                                    Codec codec);
    static native void axial$connect(List<State> states, Property[] keys,
                                     int[] stride, Comparable<?>[][] domains);
}
