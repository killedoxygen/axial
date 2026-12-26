package axial.runtime;

import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.locks.ReentrantLock;
import java.util.function.*;

/**
 * A table of models that are made when somebody asks for one. The game fills such a table by running a block of code
 * for every name or state. That block stays as the game and its mods made it, and runs later, for one entry.
 */
public final class Baked extends AbstractMap<Object, Object> {
    /** A state asks for the model of its name, and a model asks for others. So one lock serves all tables, in the order in which threads come. */
    private static final ReentrantLock LOCK = new ReentrantLock(true);
    /** How often the lock was taken, and the time that somebody waited for in vain. */
    private static volatile int turn, passed = -1;
    private static volatile Thread holder = Thread.currentThread();
    /** The one that draws the game and starts its first reload. */
    private static volatile Thread game;
    /** What this thread makes now. */
    private static final ThreadLocal<Making> NOW = new ThreadLocal<>();
    /** The table that the game filled last. */
    private static Baked last;

    /** A model that is there. The final field shows all of it to a thread that finds it without the lock. */
    private static final class Made {
        final Object model;

        Made(Object model) { this.model = model; }
    }

    private static final class Making {
        final Baked table;
        final Object key;
        /** The one that asked for this one while it was made. */
        final Making outer;
        /** What the block put there so far. */
        Object model;

        Making(Baked table, Object key, Making outer) {
            this.table = table;
            this.key = key;
            this.outer = outer;
        }
    }

    /** The game's own table. Each value is a model or the block that makes it. A key stays where it is, so readers need no lock. */
    private final Map<Object, Object> own;
    /** What mods did to every model. */
    private final List<BiFunction<Object, Object, Object>> changes = new ArrayList<>();
    private Runnable report = () -> {};

    private Baked(Map<Object, Object> own) { this.own = own; }

    /**
     * The lock is held while code of a mod runs. If that code ever waits for a thread that needs the lock too, each would
     * wait for the other. So a thread gives up after five seconds with a holder that waits, or two minutes with one
     * that works, and goes on without the lock. Until that holder gives it back, nobody waits for it again.
     */
    private static <T> T alone(Supplier<T> task) {
        boolean mine = false, woken = false;
        for (int left = 240; left > 0 && !mine; ) try {
            boolean given = turn == passed;
            mine = LOCK.tryLock(given ? 0 : 500, TimeUnit.MILLISECONDS);
            left -= given ? left : holder.getState() == Thread.State.RUNNABLE ? 1 : 24;
        } catch (InterruptedException e) {
            woken = true;
        }
        if (woken) Thread.currentThread().interrupt();
        if (!mine) passed = turn;
        else if (LOCK.getHoldCount() == 1) {
            holder = Thread.currentThread();
            turn++;
        }
        try {
            return task.get();
        } finally {
            if (mine) LOCK.unlock();
        }
    }

    /**
     * The game makes its models before its own thread finishes a reload, and there mods empty the tables that their
     * models fill. In a world other threads ask for models at any time, so each step takes the lock. During the first
     * reload nobody else asks yet, and the data of a world has no models.
     */
    public static Executor steps(Executor threads) {
        if (Preparation.active != null) {
            game = Thread.currentThread();
            return threads;
        }
        return step -> threads.execute(() -> {
            if (Thread.currentThread() != game) step.run();
            else alone(() -> {
                step.run();
                return null;
            });
        });
    }

    /** In place of a table that the game is about to fill. */
    @SuppressWarnings("unchecked")
    public static Map<?, ?> table(Map<?, ?> own) { return new Baked((Map<Object, Object>) own); }

    /** In place of running the block for each key. */
    @SuppressWarnings("unchecked")
    public static void each(Collection<?> keys, Consumer<?> block, Map<?, ?> into) {
        Consumer<Object> make = (Consumer<Object>) block;
        if (!(into instanceof Baked)) {
            ((Collection<Object>) keys).forEach(make);
            return;
        }
        alone(() -> {
            last = (Baked) into;
            Object first = null;
            Consumer<Object> both = make;
            for (Object key : keys) {
                Object known = last.own.get(key);
                if (known == null) last.own.put(key, make);
                else if (known instanceof Consumer) {
                    // Both blocks run for this key, in their order. Most keys share the first one too.
                    if (known != first) both = ((Consumer<Object>) (first = known)).andThen(make);
                    last.own.put(key, both);
                } else make.accept(key);
            }
            return null;
        });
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
        alone(() -> {
            list.run();
            if (last == null) return null;
            Runnable before = last.report;
            return last.report = () -> {
                before.run();
                list.run();
            };
        });
    }

    @Override public Object get(Object key) {
        Object value = own.get(key);
        return value instanceof Made ? ((Made) value).model : value == null ? null : make(key);
    }

    @SuppressWarnings("unchecked")
    private Object make(Object key) {
        return alone(() -> {
            Making outer = NOW.get();
            // A model that asks for itself finds what is there so far, as in the game.
            for (Making now = outer; now != null; now = now.outer) if (now.table == this && now.key.equals(key)) return now.model;
            Object block = own.get(key);
            if (!(block instanceof Consumer)) return get(key);
            Making now = new Making(this, key, outer);
            NOW.set(now);
            try {
                // After a failure the block stays, and the next one who asks meets it again.
                ((Consumer<Object>) block).accept(key);
                Object model = now.model;
                for (BiFunction<Object, Object, Object> change : changes) if (model != null) model = change.apply(key, model);
                own.replace(key, block, new Made(model));
            } finally {
                NOW.set(outer);
            }
            report.run();
            return get(key);
        });
    }

    @Override public Object put(Object key, Object model) {
        return alone(() -> {
            Making now = NOW.get();
            boolean mine = now != null && now.table == this && now.key.equals(key);
            Object old = get(key);
            if (mine) now.model = model;
            else own.put(key, new Made(model));
            return old;
        });
    }

    /** One that nobody asked for yet gets the change when it is made. */
    @SuppressWarnings("unchecked")
    @Override public void replaceAll(BiFunction<? super Object, ? super Object, ?> change) {
        alone(() -> {
            Map<Object, Object> made = new IdentityHashMap<>();
            own.forEach((key, value) -> {
                if (value instanceof Made && ((Made) value).model != null) made.put(key, ((Made) value).model);
            });
            changes.add((BiFunction<Object, Object, Object>) change);
            made.forEach((key, model) -> own.put(key, new Made(change.apply(key, model))));
            return null;
        });
    }

    @Override public Object remove(Object key) {
        return alone(() -> {
            Object old = get(key);
            own.remove(key);
            return old;
        });
    }

    @Override public void clear() {
        alone(() -> {
            own.clear();
            changes.clear();
            return null;
        });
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
