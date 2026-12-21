package axial.runtime;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;

/** Startup work that leaves the entry thread. Every window and graphics call stays on it. */
public final class Startup {
    private static final ThreadLocal<Worker[]> prepared = new ThreadLocal<>();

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

    /** The report shares nothing with either side, so it gets a thread of its own. Both end before the game goes on. */
    public static void load(String shared, String types, MethodHandle report, MethodHandle original) throws Throwable {
        if (!stock() || Runtime.getRuntime().availableProcessors() < 2) {
            original.invokeExact();
            return;
        }
        Worker fixers = new Worker("Prepare data fixers", types, null);
        Worker reports = report == null ? null : new Worker("Prepare crash reports", null, report);
        try {
            initialize(shared);
            fixers.start();
            if (reports != null) reports.start();
        } catch (ClassNotFoundException | LinkageError failed) {
            fixers.failure = failed;
        } catch (SecurityException | OutOfMemoryError unavailable) { /* The game runs the rest itself. */ }
        try {
            original.invokeExact();
        } finally {
            join(fixers);
            join(reports);
        }
        prepared.set(new Worker[]{fixers, reports});
    }

    private static final class Worker extends Thread {
        private final String types;
        private final MethodHandle report;
        private boolean ran;
        private Throwable failure;

        Worker(String name, String types, MethodHandle report) {
            super(name);
            this.types = types;
            this.report = report;
        }

        @Override public void run() {
            ran = true;
            try {
                if (report == null) initialize(types);
                else report.invokeExact();
            } catch (Throwable failed) {
                failure = failed;
            }
        }
    }

    private static Worker bridge;

    /** Load the library behind the window bridge while the game starts. The entry thread sends every message itself. */
    public static void bridge(String shared, String type) {
        if (!stock() || Runtime.getRuntime().availableProcessors() < 2) return;
        Worker worker = new Worker("Prepare window bridge", type, null);
        worker.setDaemon(true);
        try {
            initialize(shared);
            worker.start();
        } catch (ClassNotFoundException | LinkageError failed) {
            worker.failure = failed;
        } catch (SecurityException | OutOfMemoryError unavailable) {
            return;
        }
        bridge = worker;
    }

    /**
     * The game is about to use the bridge, so an error appears here. The window has replaced the native
     * exception handler that the bridge installs. Set it up again, as loading it here would have done.
     */
    public static void bridged() throws Throwable {
        Worker worker = bridge;
        if (worker == null) return;
        bridge = null;
        join(worker);
        if (worker.failure != null) throw worker.failure;
        Method setup = Class.forName(worker.types).getDeclaredMethod("init");
        setup.setAccessible(true);
        setup.invoke(null);
    }

    private static void join(Worker worker) {
        boolean interrupted = false;
        while (worker != null && worker.isAlive()) {
            try {
                worker.join();
            } catch (InterruptedException retry) {
                interrupted = true;
            }
        }
        if (interrupted) Thread.currentThread().interrupt();
    }

    private static void initialize(String types) throws ClassNotFoundException {
        if (!types.isEmpty()) for (String type : types.split(",")) Class.forName(type);
    }

    /** Report an initializer's error where the game would first have met it, before any error of the report. */
    public static void check() throws Throwable {
        Worker[] workers = prepared.get();
        if (workers == null || workers[0].failure == null) return;
        prepared.remove();
        throw workers[0].failure;
    }

    /** The report that already ran, with its error, or the original call. */
    public static void report(MethodHandle original) throws Throwable {
        Worker[] workers = prepared.get();
        prepared.remove();
        if (workers == null || workers[1] == null || !workers[1].ran) original.invokeExact();
        else if (workers[1].failure != null) throw workers[1].failure;
    }
}
