package axial.runtime;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.lang.reflect.Method;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;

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

    private static final Map<String, FutureTask<Boolean>> checks = new ConcurrentHashMap<>();

    /** A loader compares the classes behind a proof with those it serves, while the game starts. */
    public static void expect(String proof, Callable<Boolean> unchanged) {
        FutureTask<Boolean> check = new FutureTask<>(unchanged);
        checks.put(proof, check);
        try {
            Thread worker = new Thread(check, "Check startup classes");
            worker.setDaemon(true);
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) { /* The entry thread compares them itself. */ }
    }

    /** Whether two threads can share this work. Nothing that a mod changed takes part in a proof. Linked classes proved it when Axial recorded them. */
    private static boolean proven(String proof) {
        if (Runtime.getRuntime().availableProcessors() < 2) return false;
        if (stock() || Arrays.asList(System.getProperty("axial.proofs", "").split(",")).contains(proof)) return true;
        FutureTask<Boolean> check = checks.remove(proof);
        if (check == null) return false;
        check.run();
        try {
            return check.get();
        } catch (ExecutionException unverified) {
            return false;
        } catch (InterruptedException stop) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    private static final class Worker extends Thread {
        private final Class<?> game;
        private final String types;
        private final MethodHandle report;
        private boolean ran;
        private Throwable failure;

        Worker(String name, Class<?> game, String types, MethodHandle report) {
            super(name);
            this.game = game;
            this.types = types;
            this.report = report;
        }

        @Override public void run() {
            ran = true;
            try {
                if (report == null) initialize(game, types);
                else report.invokeExact();
            } catch (Throwable failed) {
                failure = failed;
            }
        }
    }

    private static Worker natives;

    /** Start the first native library of the game now. It needs nothing that the entry thread does before it asks for it. */
    public static void natives(String type) {
        // The game first tests a folder that was set for this library.
        if (!stock() || Runtime.getRuntime().availableProcessors() < 2 || !System.getProperty("jna.tmpdir", "").isEmpty()) return;
        Worker worker = new Worker("Prepare native access", Startup.class, type, null);
        worker.setDaemon(true);
        try {
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) {
            return;
        }
        natives = worker;
    }

    /** The game asks for that library here, so an error appears here. */
    public static void loaded() throws Throwable {
        Worker worker = natives;
        natives = null;
        join(worker);
        if (worker != null && worker.failure != null) throw worker.failure;
    }

    /** Run some initializers beside the original call. Those that both sides need come first. */
    public static void load(Class<?> game, String proof, String shared, String types, MethodHandle original) throws Throwable {
        load(game, proof, shared, types, null, original);
    }

    /** The report shares nothing with either side, so it gets a thread of its own. Both end before the game goes on. */
    public static void load(Class<?> game, String proof, String shared, String types, MethodHandle report, MethodHandle original) throws Throwable {
        join(natives);
        if (!proven(proof)) {
            original.invokeExact();
            return;
        }
        Worker fixers = new Worker("Prepare data fixers", game, types, null);
        Worker reports = report == null ? null : new Worker("Prepare crash reports", game, null, report);
        try {
            initialize(game, shared);
            fixers.start();
            if (reports != null) reports.start();
        } catch (LinkageError failed) {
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

    /** Run the report beside the initializers that the game needs next. Their error still comes before any error of the report. */
    public static void fixers(Class<?> game, String proof, String shared, String types, MethodHandle report) throws Throwable {
        if (!proven(proof)) return;
        Worker reports = new Worker("Prepare crash reports", game, null, report);
        initialize(game, shared);
        try {
            reports.start();
        } catch (SecurityException | OutOfMemoryError unavailable) {
            return;
        }
        try {
            initialize(game, types);
        } finally {
            join(reports);
        }
        prepared.set(new Worker[]{null, reports});
    }

    private static Worker bridge;

    /** Load the library behind the window bridge while the game starts. The entry thread sends every message itself. */
    public static void bridge(Class<?> game, String proof, String shared, String type) {
        if (!proven(proof)) return;
        Worker worker = new Worker("Prepare window bridge", game, type, null);
        worker.setDaemon(true);
        try {
            initialize(game, shared);
            worker.start();
        } catch (LinkageError failed) {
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
        Method setup = Class.forName(worker.types, true, worker.game.getClassLoader()).getDeclaredMethod("init");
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

    private static void initialize(Class<?> game, String types) {
        if (types.isEmpty()) return;
        for (String type : types.split(",")) {
            try {
                Class.forName(type, true, game.getClassLoader());
            } catch (ClassNotFoundException missing) {
                throw (LinkageError) new NoClassDefFoundError(type.replace('.', '/')).initCause(missing);
            }
        }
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
