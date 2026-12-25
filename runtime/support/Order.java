package axial.runtime;

import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.locks.LockSupport;
import java.util.function.BiFunction;

/**
 * The first reload hands thousands of tasks to a few threads and ends when the models are ready. Their tasks go first
 * here, then the images that the models need. The others run beside them wherever a thread is free, as the game
 * already allows any order.
 */
public final class Order {
    private static final int MODELS = 0, IMAGES = 1, OTHERS = 2;
    private final List<Deque<Runnable>> queues = Arrays.asList(new ArrayDeque<>(), new ArrayDeque<>(), new ArrayDeque<>());
    private final Map<Object, Listener> listeners = Collections.synchronizedMap(new IdentityHashMap<>());
    private Listener last;
    private long frame;

    private static final class Turn implements Executor {
        final Order order;
        final int rank;
        final Executor threads;

        Turn(Order order, int rank, Executor threads) {
            this.order = order;
            this.rank = rank;
            this.threads = threads;
        }

        @Override public void execute(Runnable task) { order.add(task, rank, threads); }
    }

    /** One listener of the reload, in the order in which they finish. */
    private static final class Listener {
        final Listener before;
        final boolean added;
        final CompletableFuture<Void> prepared = new CompletableFuture<>();
        /** Only for one that does not wait. */
        CompletionStage<?> previous;

        Listener(Listener before, boolean added) {
            this.before = before;
            this.added = added;
        }

        /** What mods put before this one. */
        CompletableFuture<Void> mods() {
            List<CompletableFuture<Void>> mods = new ArrayList<>();
            for (Listener at = before; at != null; at = at.before) if (at.added) mods.add(at.prepared);
            return CompletableFuture.allOf(mods.toArray(new CompletableFuture<?>[0]));
        }

        /** Ends with all of them. The game only knows the last one, which can be one that did not wait for the others. */
        CompletableFuture<Void> after(CompletionStage<?> previous) {
            CompletableFuture<Void> done = CompletableFuture.allOf(previous.toCompletableFuture());
            return before == null ? done : before.prepared.thenCompose(known -> before.previous == null ? done : CompletableFuture.allOf(done, before.after(before.previous)));
        }
    }

    /** Finds classes like the thread that starts it. Those that Java makes itself only know the class path. */
    private static final class Setup extends ForkJoinWorkerThread {
        Setup(ForkJoinPool pool) { super(pool); }
    }

    /**
     * The threads that a listener gets. The one of Forge and NeoForge lets all mods set themselves up at once, and some
     * write to plain tables of the game. They share one thread here, as on a computer with two cores. Java still adds
     * another while one of them waits for the next.
     */
    public static Executor threads(Executor threads, Object listener, Class<?> models) {
        Preparation reload = Preparation.active;
        if (reload == null || threads == null) return threads;
        String name = listener.getClass().getName();
        reload.quads.workers = threads;
        reload.order.last = new Listener(reload.order.last, name.indexOf('.') >= 0 && !name.startsWith("net.minecraft."));
        reload.order.listeners.putIfAbsent(listener, reload.order.last);
        if (name.matches("net\\.(minecraftforge|neoforged)\\..*\\.ClientModLoader\\W.*")) return new ForkJoinPool(1, Setup::new, null, true);
        return new Turn(reload.order, models.isInstance(listener) ? MODELS : OTHERS, threads);
    }

    /**
     * A prepared listener waits here until all others are prepared and those before it are done. Some need nothing from
     * the others. They only wait for what mods prepare before them, and the thread of the game finishes them while it
     * has nothing else to do.
     */
    public static <T, U, R> CompletableFuture<R> hold(CompletableFuture<T> all, CompletionStage<U> previous, BiFunction<T, U, R> prepared, Object listener, Class<?>[] alone) {
        Preparation reload = Preparation.active;
        Listener own = reload == null ? null : reload.order.listeners.get(listener);
        if (own == null) return all.thenCombine(previous, prepared);
        String name = listener.getClass().getName();
        for (Class<?> type : alone) if (name.equals(type.getName()) || name.startsWith(type.getName() + "$")) own.previous = previous;
        own.prepared.complete(null);
        return (own.previous != null ? own.mods() : all.thenCompose(others -> own.after(previous))).thenApply(done -> prepared.apply(null, null));
    }

    /** The loader of the models starts the images with this. */
    public static Executor images(Executor threads) {
        return threads instanceof Turn ? new Turn(((Turn) threads).order, IMAGES, ((Turn) threads).threads) : threads;
    }

    /** The thread of the game waits here for the next frame of the loading screen. A step for this thread ends the wait. */
    public static boolean pause(int frames) {
        Preparation reload = Preparation.active;
        if (reload == null) return false;
        Order order = reload.order;
        LockSupport.parkNanos(order.frame + 1_000_000_000L / frames - System.nanoTime());
        order.frame = System.nanoTime();
        return true;
    }

    private void add(Runnable task, int rank, Executor threads) {
        // A step that waited for others leads on to the next one. A plain request is one of many.
        boolean step = rank != OTHERS && !task.getClass().getName().contains("$Async");
        synchronized (this) {
            if (step) queues.get(rank).addFirst(task);
            else queues.get(rank).addLast(task);
        }
        threads.execute(this::next);
    }

    /** One of these runs for every task. */
    private void next() {
        Runnable task = null;
        synchronized (this) {
            for (Deque<Runnable> queue : queues) if (task == null) task = queue.pollFirst();
        }
        task.run();
    }
}
