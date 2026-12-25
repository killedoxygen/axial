package axial.runtime;

import java.io.*;
import java.lang.invoke.MethodHandle;
import java.lang.reflect.*;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.*;

/** Startup work that leaves the entry thread. Every window and graphics call stays on it. */
public final class Startup {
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
        private Throwable failure;

        Worker(String name, Class<?> game, String types) {
            super(name);
            this.game = game;
            this.types = types;
        }

        @Override public void run() {
            try {
                initialize(game, types);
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
        Worker worker = new Worker("Prepare native access", Startup.class, type);
        worker.setDaemon(true);
        try {
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) {
            return;
        }
        natives = worker;
    }

    /** Another library is about to load. */
    public static void settle() { join(natives); }

    /** The game asks for that library here, so an error appears here. */
    public static void loaded() throws Throwable {
        Worker worker = natives;
        natives = null;
        join(worker);
        if (worker != null && worker.failure != null) throw worker.failure;
    }

    private static Worker bridge;

    /** Load the library behind the window bridge while the game starts. The entry thread sends every message itself. */
    public static void bridge(Class<?> game, String proof, String shared, String type) {
        if (!proven(proof)) return;
        Worker worker = new Worker("Prepare window bridge", game, type);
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

    private static Thread processor;

    /** Ask the system for the name of its processor. The game drops an error here. */
    public static void processor(Class<?> game, String question) {
        Thread worker = new Thread(() -> {
            try {
                Method ask = game.getDeclaredMethod(question);
                ask.setAccessible(true);
                ask.invoke(null);
            } catch (Exception | LinkageError unknown) { /* Then it has no name. */ }
        }, "Ask for processor");
        worker.setDaemon(true);
        try {
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) {
            worker.run();
        }
        processor = worker;
    }

    /** Something is about to read that name. */
    public static void processor() { join(processor); }

    private static void join(Thread worker) {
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

    /** What the account may do. The answer comes from the network, and whoever asks first waits for it. */
    public static Object account(Object game, Object service, Object settings, Class<?> api, MethodHandle original) throws Throwable {
        FutureTask<Object> answer = new FutureTask<>(() -> {
            try { return original.invoke(game, service, settings); }
            catch (Exception | Error failed) { throw failed; }
            catch (Throwable failed) { throw new UndeclaredThrowableException(failed); }
        });
        Thread worker = new Thread(answer, "Ask for account settings");
        worker.setDaemon(true);
        try {
            worker.start();
        } catch (SecurityException | OutOfMemoryError unavailable) {
            answer.run();
        }
        return Proxy.newProxyInstance(api.getClassLoader(), new Class<?>[]{api}, (self, method, arguments) -> {
            try { return method.invoke(answer.get(), arguments); }
            catch (ExecutionException | InvocationTargetException failed) { throw failed.getCause(); }
        });
    }

    /** A crash before that writes its own report, which asks for everything again. */
    public static void report(MethodHandle original) {
        Fixers.idle(original::invokeExact);
    }
}
