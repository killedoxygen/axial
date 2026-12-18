package axial;

import java.lang.invoke.MethodHandle;
import java.util.Collection;
import java.util.IdentityHashMap;
import java.util.function.Consumer;
import java.util.function.Predicate;

public final class Models {
    // A block can have thousands of states pointing to the same unbaked root.
    // Keep the first encounter order and every individual state-to-model binding.
    public static <T> void resolve(Collection<T> roots, Consumer<T> resolve) {
        IdentityHashMap<T, Boolean> seen = new IdentityHashMap<>(Math.min(4096, roots.size()));
        roots.forEach(root -> {
            if (seen.put(root, Boolean.TRUE) == null) resolve.accept(root);
        });
    }

    /** Owned by one multipart selector. Only the predicate is shared, never the baked state. */
    public static final class Rule {
        private Object definition;
        private Predicate<?> predicate;

        public synchronized Predicate<?> compile(Object condition, Object state, MethodHandle original) throws Throwable {
            if (predicate == null || definition != state) {
                predicate = (Predicate<?>) original.invoke(condition, state);
                definition = state;
            }
            return predicate;
        }
    }

    /** Adjacent states frequently use the same list of multipart dependencies. */
    public static final class Dependencies {
        private Object last;
        private Collection<?> entries;

        public static Collection<?> of(Object model, Dependencies cache, MethodHandle original) throws Throwable {
            if (model != null && cache != null && cache.last == model) return cache.entries;
            Collection<?> entries = (Collection<?>) original.invoke(model);
            if (cache != null) {
                cache.entries = entries;
                cache.last = model;
            }
            return entries;
        }
    }
}
