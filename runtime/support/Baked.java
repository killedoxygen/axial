package axial.runtime;

import java.util.*;
import java.util.concurrent.*;
import java.util.function.*;

/**
 * A table of models that are made when somebody asks for one. The game fills such a table by running a block of code
 * for every name or state. That block stays as the game and its mods made it, and runs later, for one entry.
 */
public final class Baked extends AbstractMap<Object, Object> {
    /** A state asks for the model of its name, and a model asks for others. So one lock serves all tables. */
    private static final Object LOCK = new Object();
    private static final Object NOW = new Object(), NOTHING = new Object();
    /** The table that the game filled last. */
    private static Baked last;

    /** A model that is there. The final field shows all of it to a thread that finds it without the lock. */
    private static final class Made {
        final Object model;

        Made(Object model) { this.model = model; }
    }

    /** The game's own table. Each value is a model, the block that makes it or a mark while it runs. A key stays where it is, so readers need no lock. */
    private final Map<Object, Object> own;
    /** What mods did to every model. */
    private final List<BiFunction<Object, Object, Object>> changes = new ArrayList<>();
    private Runnable report = () -> {};
    /** What is made now, and what the block put there. */
    private Object key, result;

    private Baked(Map<Object, Object> own) { this.own = own; }

    /** In place of a table that the game is about to fill. */
    @SuppressWarnings("unchecked")
    public static Map<?, ?> table(Map<?, ?> own) { return new Baked((Map<Object, Object>) own); }

    /** In place of running the block for each key. */
    @SuppressWarnings("unchecked")
    public static void each(Collection<?> keys, Consumer<?> block, Map<?, ?> into) {
        Consumer<Object> make = (Consumer<Object>) block, both = make;
        if (!(into instanceof Baked)) {
            ((Collection<Object>) keys).forEach(make);
            return;
        }
        synchronized (LOCK) {
            last = (Baked) into;
            Object first = null;
            for (Object key : keys) {
                Object known = last.own.get(key);
                if (known == null) last.own.put(key, make);
                else if (known instanceof Consumer) {
                    // Both blocks run for this key, in their order. Most keys share the first one too.
                    if (known != first) both = ((Consumer<Object>) (first = known)).andThen(make);
                    last.own.put(key, both);
                } else make.accept(key);
            }
        }
    }

    @SuppressWarnings("unchecked")
    public static void each(Map<?, ?> sources, BiConsumer<?, ?> block, Map<?, ?> into) {
        each(sources.keySet(), key -> ((BiConsumer<Object, Object>) block).accept(key, sources.get(key)), into);
    }

    /** Newer games give the block to all threads and get the filled table back. */
    @SuppressWarnings("unchecked")
    public static CompletableFuture<?> each(Map<?, ?> sources, BiFunction<?, ?, ?> block, Executor threads) {
        Map<Object, Object> made = new Baked(new HashMap<>());
        each(sources, (key, source) -> {
            Object model = ((BiFunction<Object, Object, Object>) block).apply(key, source);
            if (model != null) made.put(key, model);
        }, made);
        return CompletableFuture.completedFuture(made);
    }

    /** In place of a copy of such a table. */
    @SuppressWarnings("unchecked")
    public static Map<?, ?> copy(Map<?, ?> from) {
        if (!(from instanceof Baked)) return new IdentityHashMap<>(from);
        Map<Object, Object> copy = new Baked(new IdentityHashMap<>());
        each(from.keySet(), key -> {
            Object model = from.get(key);
            if (model != null) copy.put(key, model);
        }, copy);
        return copy;
    }

    /** The game lists what its models miss once they are made. The rest follows whenever another model is made. */
    @SuppressWarnings({"unchecked", "rawtypes"})
    public static void missing(Map<?, ?> found, BiConsumer<?, ?> block) {
        Runnable list = () -> {
            if (found.isEmpty()) return;
            ((Map) found).forEach(block);
            found.clear();
        };
        synchronized (LOCK) {
            list.run();
            if (last == null) return;
            Runnable before = last.report;
            last.report = () -> {
                before.run();
                list.run();
            };
        }
    }

    @Override public Object get(Object key) {
        Object value = own.get(key);
        return value instanceof Made ? ((Made) value).model : value == null ? null : make(key);
    }

    @SuppressWarnings("unchecked")
    private Object make(Object key) {
        synchronized (LOCK) {
            Object block = own.get(key), outer = this.key, before = result;
            // A model that asks for itself finds what is there so far, as in the game.
            if (block == NOW) return result == NOTHING || !key.equals(outer) ? null : result;
            if (!(block instanceof Consumer)) return get(key);
            own.put(key, NOW);
            this.key = key;
            result = NOTHING;
            try {
                ((Consumer<Object>) block).accept(key);
                Object model = result == NOTHING ? null : result;
                for (BiFunction<Object, Object, Object> change : changes) if (model != null) model = change.apply(key, model);
                own.replace(key, NOW, new Made(model));
            } finally {
                this.key = outer;
                result = before;
                // After a failure the next one who asks meets it again.
                own.replace(key, NOW, block);
            }
            if (outer == null) report.run();
            return get(key);
        }
    }

    @Override public Object put(Object key, Object model) {
        synchronized (LOCK) {
            Object old = get(key);
            if (key.equals(this.key) && own.get(key) == NOW) result = model;
            else own.put(key, new Made(model));
            return old;
        }
    }

    /** One that nobody asked for yet gets the change when it is made. */
    @SuppressWarnings("unchecked")
    @Override public void replaceAll(BiFunction<? super Object, ? super Object, ?> change) {
        synchronized (LOCK) {
            Map<Object, Object> made = new IdentityHashMap<>();
            own.forEach((key, value) -> {
                if (value instanceof Made && ((Made) value).model != null) made.put(key, ((Made) value).model);
            });
            changes.add((BiFunction<Object, Object, Object>) change);
            made.forEach((key, model) -> own.put(key, new Made(change.apply(key, model))));
        }
    }

    @Override public Object remove(Object key) {
        synchronized (LOCK) {
            Object old = get(key);
            own.remove(key);
            return old;
        }
    }

    @Override public void clear() {
        synchronized (LOCK) {
            own.clear();
            changes.clear();
        }
    }

    @Override public int size() { return own.size(); }

    /** The game has no entry for a model that cannot be made. */
    @Override public boolean containsKey(Object key) { return get(key) != null; }

    @Override public Set<Object> keySet() { return own.keySet(); }

    @Override public Set<Entry<Object, Object>> entrySet() {
        return new AbstractSet<Entry<Object, Object>>() {
            @Override public int size() { return own.size(); }

            @Override public Iterator<Entry<Object, Object>> iterator() {
                Iterator<Object> keys = own.keySet().iterator();
                return new Iterator<Entry<Object, Object>>() {
                    @Override public boolean hasNext() { return keys.hasNext(); }

                    @Override public Entry<Object, Object> next() { return new Asked(keys.next()); }

                    @Override public void remove() { keys.remove(); }
                };
            }
        };
    }

    /** An entry makes its model only for somebody who wants more than the key. */
    private final class Asked implements Entry<Object, Object> {
        private final Object key;

        Asked(Object key) { this.key = key; }

        @Override public Object getKey() { return key; }

        @Override public Object getValue() { return get(key); }

        @Override public Object setValue(Object model) { return put(key, model); }

        @Override public int hashCode() { return key.hashCode() ^ Objects.hashCode(getValue()); }

        @Override public boolean equals(Object other) {
            return other instanceof Entry && key.equals(((Entry<?, ?>) other).getKey()) && Objects.equals(getValue(), ((Entry<?, ?>) other).getValue());
        }
    }
}
