package axial.runtime;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.nio.charset.StandardCharsets;

/** Startup work that leaves the entry thread. Every window and graphics call stays on it. */
public final class Startup {
    private static final ThreadLocal<Worker> prepared = new ThreadLocal<>();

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
        load(shared, types, null, original);
    }

    /** The report has no result. It only follows initializers that succeeded, as it does in the game. */
    public static void load(String shared, String types, MethodHandle report, MethodHandle original) throws Throwable {
        if (!stock() || Runtime.getRuntime().availableProcessors() < 2) {
            original.invokeExact();
            return;
        }
        Worker worker = new Worker(types, report);
        try {
            initialize(shared);
            worker.start();
        } catch (ClassNotFoundException | LinkageError failed) {
            worker.failure = failed;
            prepared.set(worker);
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
        prepared.set(worker);
    }

    private static final class Worker extends Thread {
        private final String types;
        private final MethodHandle report;
        private boolean reported;
        private Throwable failure;

        Worker(String types, MethodHandle report) {
            super("Prepare data fixers");
            this.types = types;
            this.report = report;
        }

        @Override public void run() {
            try {
                initialize(types);
                if (report == null) return;
                reported = true;
                report.invokeExact();
            } catch (Throwable failed) {
                failure = failed;
            }
        }
    }

    private static void initialize(String types) throws ClassNotFoundException {
        if (!types.isEmpty()) for (String type : types.split(",")) Class.forName(type);
    }

    /** Report an initializer's error where the game would first have met it. */
    public static void check() throws Throwable {
        Worker worker = prepared.get();
        if (worker == null || worker.reported || worker.failure == null) return;
        prepared.remove();
        throw worker.failure;
    }

    /** The report that already ran, with its error, or the original call. */
    public static void report(MethodHandle original) throws Throwable {
        Worker worker = prepared.get();
        prepared.remove();
        if (worker == null || !worker.reported) original.invokeExact();
        else if (worker.failure != null) throw worker.failure;
    }
}
