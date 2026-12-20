package axial.runtime;

import java.util.*;
import java.util.function.*;
import java.lang.invoke.MethodHandle;

public final class Models {
    public static <T> void roots(Collection<T> values, Consumer<T> resolve, Class<?> simple, Class<?> multi) {
        var seen = new IdentityHashMap<T, Boolean>(Math.min(4096, values.size()));
        for (T value : values) {
            if (value == null || value.getClass() != simple && value.getClass() != multi || seen.put(value, true) == null)
                resolve.accept(value);
        }
    }

    /** Reuse one pure property test per selector and state definition. Custom
     * conditions, including composites with unknown children, always run. */
    public static final class Test {
        private Object definition;
        private Predicate<?> predicate;

        public synchronized Predicate<?> compile(Object condition, Object state, Class<?> simple,
                                                  MethodHandle original) throws Throwable {
            if (condition.getClass() != simple) return (Predicate<?>) original.invoke(condition, state);
            if (predicate == null || definition != state) {
                predicate = (Predicate<?>) original.invoke(condition, state);
                definition = state;
            }
            return predicate;
        }
    }

    /** Temporary buckets are private to one quad builder. */
    public static final class Faces {
        private final List<?>[] buckets = new List<?>[6];
        private boolean empty = true;
        public static Faces create() { return new Faces(); }
        public boolean isEmpty() { return empty; }
        public Collection<?> get(Object face) {
            List<?> bucket = buckets[((Enum<?>) face).ordinal()];
            return bucket == null ? List.of() : bucket;
        }
        @SuppressWarnings("unchecked")
        public boolean put(Object face, Object quad) {
            int index = ((Enum<?>) face).ordinal();
            List<Object> bucket = (List<Object>) buckets[index];
            if (bucket == null) buckets[index] = bucket = new ArrayList<>(1);
            empty = false;
            return bucket.add(quad);
        }
        public boolean putAll(Object face, Iterable<?> quads) {
            boolean changed = false;
            for (Object quad : quads) changed |= put(face, quad);
            return changed;
        }
    }
}
