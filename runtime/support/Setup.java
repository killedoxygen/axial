package axial.runtime;

import java.lang.management.ManagementFactory;
import java.util.*;
import java.util.concurrent.*;

/**
 * Beside mods the first reload keeps the order of the game, because mods rely on it: Tinkers' Construct reads the
 * pictures of its modifiers at the start, long before the first model gets its faces. Only the models wait. One can
 * ask its mod for something that is set up in the same reload.
 */
public final class Setup {
    /** The listener in which the loader sets all mods up. */
    private Object loader;
    /** Ends with it. */
    private volatile CompletableFuture<Void> done = CompletableFuture.completedFuture(null);
    private boolean limited;
    private Steps steps;

    /** Finds classes like the thread that starts it. Those that Java makes itself only know the class path. */
    private static final class Worker extends ForkJoinWorkerThread {
        Worker(ForkJoinPool pool) { super(pool); }
    }

    /** Every mod's part of the setup in turn. Once the others wait too long for one of them, they go on without it. */
    private static final class Steps extends ForkJoinPool {
        private volatile ForkJoinPool others;

        Steps() { super(1, Worker::new, null, true); }

        @Override public void execute(Runnable step) {
            super.execute(step);
            if (others != null) share();
        }

        synchronized void share() {
            if (others == null) others = new ForkJoinPool(1, Worker::new, null, true);
            List<ForkJoinTask<?>> left = new ArrayList<>();
            drainTasksTo(left);
            for (ForkJoinTask<?> step : left) others.execute(step);
        }
    }

    /** The threads of the listener that loads the models. It reads their files at once, but makes nothing of them yet. */
    private static final class Models implements Executor {
        final Setup setup;
        final Executor threads;

        Models(Setup setup, Executor threads) {
            this.setup = setup;
            this.threads = threads;
        }

        @Override public void execute(Runnable task) {
            // A step that waited for others makes something of what they read. A plain request is one of many.
            if (setup.done.isDone() || task.getClass().getName().contains("$Async")) {
                threads.execute(task);
                return;
            }
            setup.limit();
            setup.done.thenRun(() -> threads.execute(task));
        }
    }

    /**
     * The threads that a listener gets. The one of Forge and NeoForge lets all mods set themselves up at once, and some
     * write to plain tables of the game. They share one thread here, as on a computer with two cores. Java still adds
     * another while one of them waits for the next.
     */
    public static Executor threads(Executor threads, Object listener, Class<?> models) {
        Preparation reload = Preparation.active;
        if (reload == null || threads == null) return threads;
        reload.quads.workers = threads;
        if (models.isInstance(listener)) return new Models(reload.setup, threads);
        if (!listener.getClass().getName().matches("net\\.(minecraftforge|neoforged)\\..*\\.ClientModLoader\\W.*")) return threads;
        reload.setup.loader = listener;
        reload.setup.done = new CompletableFuture<>();
        return reload.setup.steps = new Steps();
    }

    /** A listener has prepared all it needs and waits for the others now. */
    public static void prepared(Object listener) {
        Preparation reload = Preparation.active;
        if (reload != null && reload.setup.loader == listener) reload.setup.done.complete(null);
    }

    /** Images ask no mod. */
    static Executor images(Executor threads) { return threads instanceof Models ? ((Models) threads).threads : threads; }

    /**
     * The game never waits for the setup, so after a while the models go on where they would be without this. That is
     * the way out for a mod that waits for them in its setup, and no time that a setup may take. On a slow computer it
     * takes as much longer as the start did until here. A model can also wait for a mod that stands behind that one.
     */
    private synchronized void limit() {
        if (limited) return;
        limited = true;
        Threads.start("Wait for mods", () -> {
            try {
                return done.get(Math.max(10_000, ManagementFactory.getRuntimeMXBean().getUptime() / 2), TimeUnit.MILLISECONDS);
            } catch (TimeoutException late) {
                done.complete(null);
                steps.share();
                return null;
            }
        });
    }
}
