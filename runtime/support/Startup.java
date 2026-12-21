package axial.runtime;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.*;

/** Startup work that leaves the entry thread. Every window and graphics call stays on it. */
public final class Startup {
    private static final ThreadLocal<Throwable> failure = new ThreadLocal<>();

    /** The first call of the entry point. Everything it starts is optional and stays off the entry thread. */
    public static void begin() {
        define();
        Preparation.start();
    }

    /**
     * Define and link classes ahead of their first use. No initializer runs here, so the game keeps its
     * order. A class that cannot link reports its own error where the game needs it.
     */
    private static void define() {
        if (!stock() || Runtime.getRuntime().availableProcessors() < 4) return;
        ClassLoader loader = Startup.class.getClassLoader();
        InputStream order = Startup.class.getResourceAsStream("startup");
        if (order == null) return;
        try {
            Thread worker = new Thread(() -> {
                try (BufferedReader names = new BufferedReader(new InputStreamReader(order, StandardCharsets.UTF_8))) {
                    for (String name; (name = names.readLine()) != null;) {
                        try { Class.forName(name, false, loader).getDeclaredConstructors(); }
                        catch (ClassNotFoundException | LinkageError unavailable) { /* The game asks again. */ }
                    }
                } catch (IOException unavailable) { /* The rest loads on demand. */ }
            }, "Prepare startup classes");
            worker.setDaemon(true);
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) { /* Everything loads on demand. */ }
    }

    /** Only the application loader defines the classes that the compiler read, without running anyone else's code. */
    private static boolean stock() { return Startup.class.getClassLoader() == ClassLoader.getSystemClassLoader(); }

    /** Run some initializers beside the original call. Those that both sides need come first. */
    public static void load(String shared, String types, MethodHandle original) throws Throwable {
        if (!stock() || Runtime.getRuntime().availableProcessors() < 2) {
            original.invokeExact();
            return;
        }
        FutureTask<Void> job = new FutureTask<>(() -> initialize(types));
        Thread worker = new Thread(job, "Prepare data fixers");
        try {
            initialize(shared);
            worker.start();
        } catch (ClassNotFoundException | LinkageError failed) {
            failure.set(failed);
            original.invokeExact();
            return;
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

    private static Void initialize(String types) throws ClassNotFoundException {
        if (!types.isEmpty()) for (String type : types.split(",")) Class.forName(type);
        return null;
    }

    /** Report an initializer's error where the game would first have met it. */
    public static void check() throws Throwable {
        Throwable error = failure.get();
        failure.remove();
        if (error != null) throw error;
    }
}
