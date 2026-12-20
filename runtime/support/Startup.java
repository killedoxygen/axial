package axial.runtime;

import java.lang.invoke.MethodHandle;
import java.util.concurrent.Callable;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.FutureTask;

/** Initialize the data fixers while the main thread loads native libraries. */
public final class Startup {
    private static final ThreadLocal<Throwable> failure = new ThreadLocal<>();

    // Loading definitions is side-effect free only under the stock application
    // loader. Leave the report, memory reserve and all initializers on their owner.
    public static void preload(MethodHandle original, String names) throws Throwable {
        ClassLoader loader = Startup.class.getClassLoader();
        if (loader != ClassLoader.getSystemClassLoader() || Runtime.getRuntime().availableProcessors() < 2) {
            original.invokeExact();
            return;
        }
        overlap(original, () -> {
            for (String name : names.split(",")) {
                try { Class.forName(name, false, loader); }
                catch (ClassNotFoundException | LinkageError | SecurityException unavailable) { break; }
            }
            return null;
        });
        failure.remove();
    }

    public static void load(MethodHandle original) throws Throwable {
        if (Runtime.getRuntime().availableProcessors() < 2) {
            original.invokeExact();
            return;
        }
        overlap(original, () -> {
            Class.forName("net.minecraft.util.datafix.DataFixTypes");
            Class.forName("net.minecraft.util.datafix.DataFixers");
            return null;
        });
    }

    static void overlap(MethodHandle original, Callable<Void> prepare) throws Throwable {
        FutureTask<Void> job = new FutureTask<>(prepare);
        Thread worker;
        try {
            worker = new Thread(job, "Prepare startup classes");
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) {
            original.invokeExact();
            return;
        }
        try {
            original.invokeExact();
        } finally {
            boolean interrupted = false;
            while (worker.isAlive()) {
                try {
                    worker.join();
                } catch (InterruptedException retry) {
                    interrupted = true;
                }
            }
            if (interrupted) Thread.currentThread().interrupt();
        }
        try {
            job.get();
        } catch (ExecutionException failed) {
            failure.set(failed.getCause());
        }
    }

    // Report initialization errors in the game's original pre-bootstrap handler.
    public static void check() throws Throwable {
        Throwable error = failure.get();
        failure.remove();
        if (error != null) throw error;
    }
}
