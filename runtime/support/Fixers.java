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

    /**
     * The library compiles each conversion on first use. It would also compile all of them ahead, for every kind of
     * data since the oldest version. That takes minutes of one core, and hardly anyone has a world that needs a part of it.
     */
    public static Object build(Object builder, Executor executor, MethodHandle original) throws Throwable {
        return original.invoke(builder, (Executor) task -> { });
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

    /** Something else that can wait. */
    static void idle(Task task) {
        synchronized (deferred) { deferred.add(task); }
        work();
    }

    /** The game is idle. */
    public static void resume() {
        synchronized (deferred) { started = true; }
        work();
    }

    /** A few short tasks, on one thread, before a world can open. */
    private static void work() {
        synchronized (deferred) {
            if (!started || working || deferred.isEmpty()) return;
            working = true;
        }
        Thread worker = new Thread(() -> {
            for (Task task; (task = next()) != null;) {
                try { task.run(); }
                catch (Throwable unavailable) { /* Whoever needs it asks again and meets the same error. */ }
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
