package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.function.*;

public final class Models {
    /** Many states share one root. The game's own roots resolve the same way each time. */
    public static <T> void roots(Collection<T> values, Consumer<T> resolve, Class<?>... shared) {
        Set<T> seen = Collections.newSetFromMap(new IdentityHashMap<>(Math.min(4096, values.size())));
        for (T value : values)
            if (value == null || seen.add(value) || !Arrays.asList(shared).contains(value.getClass())) resolve.accept(value);
    }

    /** One pure property test per selector and state definition. Any other condition always runs. */
    static final class Predicates {
        private static final class Test {
            final Object definition;
            final Predicate<?> predicate;
            Test(Object definition, Predicate<?> predicate) {
                this.definition = definition;
                this.predicate = predicate;
            }
        }
        private final Map<Object, Test> tests = new IdentityHashMap<>();
        private int hits;

        synchronized int hits() { return hits; }

        private synchronized Predicate<?> find(Object condition, Object state) {
            Test known = tests.get(condition);
            if (known == null || known.definition != state) return null;
            hits++;
            return known.predicate;
        }

        private synchronized void keep(Object condition, Test test) {
            if (tests.size() < 4096) tests.put(condition, test);
        }

        Predicate<?> compile(Object condition, Object state, MethodHandle original) throws Throwable {
            Predicate<?> predicate = find(condition, state);
            if (predicate != null) return predicate;
            predicate = (Predicate<?>) original.invoke(condition, state);
            keep(condition, new Test(state, predicate));
            return predicate;
        }
    }

    public static Predicate<?> compile(Object condition, Object state, Class<?> simple, MethodHandle original) throws Throwable {
        Preparation reload = Preparation.active;
        if (reload == null || condition.getClass() != simple) return (Predicate<?>) original.invoke(condition, state);
        return reload.predicates.compile(condition, state, original);
    }
}
