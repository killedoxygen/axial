package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.lang.reflect.*;
import java.util.*;
import java.util.concurrent.*;

/** The rules that convert old saves, and everything else that can wait until the title is up. */
public final class Fixers {
    interface Task { void run() throws Throwable; }

    private static final Deque<Task> deferred = new ArrayDeque<>();
    private static boolean started, working;

    /** The library compiles each data conversion on first use. Its bulk warmup waits. */
    public static Object build(Object builder, Executor executor, MethodHandle original) throws Throwable {
        return original.invoke(builder, (Executor) task -> {
            synchronized (deferred) { deferred.add(task::run); }
            work();
        });
    }

    /** The rules for the list of worlds. A world that needs one before they are ready compiles it itself. */
    public static CompletableFuture<?> optimize(Set<?> types, MethodHandle original) {
        idle(() -> original.invoke(types));
        return CompletableFuture.completedFuture(null);
    }

    /** The fixers of the client, which exist once it meets old data or has nothing else to do. They return data of the current version as it is. */
    public static Object later(Class<?> api, MethodHandle original) {
        idle(original::invoke);
        return Proxy.newProxyInstance(api.getClassLoader(), new Class<?>[]{api}, (self, method, arguments) -> {
            if (method.getName().equals("update") && (int) arguments[2] >= (int) arguments[3]) return arguments[1];
            try { return method.invoke(original.invoke(), arguments); }
            catch (InvocationTargetException failed) { throw failed.getCause(); }
        });
    }

    /** Something else that can wait. It comes before all conversions. */
    static void idle(Task task) {
        synchronized (deferred) { deferred.addFirst(task); }
        work();
    }

    /** The game is idle. */
    public static void resume() {
        synchronized (deferred) { started = true; }
        work();
    }

    /**
     * One low-duty thread keeps cores free for the world that is likely to load next. It never waits
     * for the game: a world that needs a conversion reuses whatever this thread finished.
     */
    private static void work() {
        synchronized (deferred) {
            if (!started || working || deferred.isEmpty()) return;
            working = true;
        }
        Thread worker = new Thread(() -> {
            for (Task task; (task = next()) != null;) {
                long start = System.nanoTime();
                try { task.run(); }
                catch (Throwable unavailable) { /* Whoever needs it asks again and meets the same error. */ }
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

    private static Task next() {
        synchronized (deferred) {
            working = !deferred.isEmpty();
            return deferred.poll();
        }
    }
}
