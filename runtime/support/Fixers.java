package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.*;
import java.util.concurrent.Executor;

/** The library compiles each data conversion on first use. Its bulk warmup waits until the title is up. */
public final class Fixers {
    private static final Queue<Runnable> deferred = new ArrayDeque<>();
    private static boolean started;

    public static Object build(Object builder, Executor executor, MethodHandle original) throws Throwable {
        return original.invoke(builder, (Executor) task -> {
            synchronized (deferred) {
                if (!started) {
                    deferred.add(task);
                    return;
                }
            }
            executor.execute(task);
        });
    }

    /**
     * The game is idle. One low-duty thread keeps cores free for the world that is likely to load next.
     * It never waits for the game: a world that needs a conversion reuses whatever this thread finished.
     */
    public static void resume() {
        synchronized (deferred) {
            if (started) return;
            started = true;
            if (deferred.isEmpty()) return;
        }
        Thread worker = new Thread(() -> {
            for (Runnable task; (task = next()) != null;) {
                long start = System.nanoTime();
                task.run();
                try {
                    Thread.sleep(Math.min(100, (System.nanoTime() - start) / 1_000_000 + 1));
                } catch (InterruptedException stopped) {
                    return;
                }
            }
        }, "Prepare data fixers");
        worker.setDaemon(true);
        worker.setPriority(Thread.MIN_PRIORITY);
        worker.start();
    }

    private static Runnable next() {
        synchronized (deferred) { return deferred.poll(); }
    }
}
