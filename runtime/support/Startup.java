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
            Threads.start("Prepare startup classes", () -> {
                try (BufferedReader names = new BufferedReader(new InputStreamReader(order, StandardCharsets.UTF_8))) {
                    for (String name; (name = names.readLine()) != null;) {
                        try { Class.forName(name, false, loader).getDeclaredConstructors(); }
                        catch (ClassNotFoundException | LinkageError unavailable) { /* The game asks again. */ }
                    }
                }
                return null;
            });
        } catch (OutOfMemoryError unavailable) { /* Everything loads on demand. */ }
    }

    /** Only the application loader defines the classes that the compiler read, without running anyone else's code. */
    private static boolean stock() { return Startup.class.getClassLoader() == ClassLoader.getSystemClassLoader(); }

    private static final Map<String, FutureTask<Boolean>> checks = new ConcurrentHashMap<>();

    /** A loader compares the classes behind a proof with those it serves, while the game starts. */
    public static void expect(String proof, Callable<Boolean> unchanged) {
        try {
            checks.put(proof, Threads.start("Check startup classes", unchanged));
        } catch (OutOfMemoryError unavailable) { /* Then the game does this work alone. */ }
    }

    /** Whether two threads can share this work. Nothing that a mod changed takes part in a proof. Linked classes proved it when Axial recorded them. */
    private static boolean proven(String proof) {
        if (Runtime.getRuntime().availableProcessors() < 2) return false;
        if (stock() || Arrays.asList(System.getProperty("axial.proofs", "").split(",")).contains(proof)) return true;
        FutureTask<Boolean> check = checks.remove(proof);
        if (check == null) return false;
        try {
            return check.get();
        } catch (ExecutionException unverified) {
            return false;
        } catch (InterruptedException stop) {
            Thread.currentThread().interrupt();
            return false;
        }
    }

    private static FutureTask<?> natives;

    /** Start the first native library of the game now. It needs nothing that the entry thread does before it asks for it. */
    public static void natives(String type) {
        // The game first tests a folder that was set for this library.
        if (!stock() || Runtime.getRuntime().availableProcessors() < 2 || !System.getProperty("jna.tmpdir", "").isEmpty()) return;
        try {
            natives = Threads.start("Prepare native access", () -> initialize(Startup.class, type));
        } catch (OutOfMemoryError unavailable) { /* The game loads it itself. */ }
    }

    /** Another library is about to load. */
    public static void settle() { Threads.join(natives); }

    /** The game asks for that library here, so an error appears here. */
    public static void loaded() throws Throwable {
        FutureTask<?> work = natives;
        natives = null;
        finish(work);
    }

    /** An error of this work appears here. */
    private static <T> T finish(FutureTask<T> work) throws Throwable {
        Threads.join(work);
        try {
            return work == null ? null : work.get();
        } catch (ExecutionException failed) {
            throw failed.getCause();
        }
    }

    private static FutureTask<Class<?>> bridge;

    /** Load the library behind the window bridge while the game starts. The entry thread sends every message itself. */
    public static void bridge(Class<?> game, String proof, String shared, String type) {
        if (!proven(proof)) return;
        try {
            initialize(game, shared);
            bridge = Threads.start("Prepare window bridge", () -> initialize(game, type));
        } catch (LinkageError failed) {
            bridge = new FutureTask<>(() -> { throw failed; });
            bridge.run();
        } catch (OutOfMemoryError unavailable) { /* The game loads it itself. */ }
    }

    /**
     * The game is about to use the bridge, so an error appears here. The window has replaced the native
     * exception handler that the bridge installs. Set it up again, as loading it here would have done.
     */
    public static void bridged() throws Throwable {
        FutureTask<Class<?>> work = bridge;
        bridge = null;
        Class<?> loaded = finish(work);
        if (loaded == null) return;
        Method setup = loaded.getDeclaredMethod("init");
        setup.setAccessible(true);
        setup.invoke(null);
    }

    private static FutureTask<?> processor;

    /** Ask the system for the name of its processor. The game drops an error here. */
    public static void processor(Class<?> game, String question) {
        processor = ask("Ask for processor", () -> {
            Method ask = game.getDeclaredMethod(question);
            ask.setAccessible(true);
            return ask.invoke(null);
        });
    }

    /** Something is about to read that name. */
    public static void processor() { Threads.join(processor); }

    /** The game needs this answer, so without another thread it asks itself. */
    private static <T> FutureTask<T> ask(String name, Callable<T> question) {
        try {
            return Threads.start(name, question);
        } catch (OutOfMemoryError unavailable) {
            FutureTask<T> here = new FutureTask<>(question);
            here.run();
            return here;
        }
    }

    /** The last one of these types. */
    private static Class<?> initialize(Class<?> game, String types) {
        Class<?> last = null;
        for (String type : types.isEmpty() ? new String[0] : types.split(",")) {
            try {
                last = Class.forName(type, true, game.getClassLoader());
            } catch (ClassNotFoundException missing) {
                throw (LinkageError) new NoClassDefFoundError(type.replace('.', '/')).initCause(missing);
            }
        }
        return last;
    }

    /** What the account may do. The answer comes from the network, and whoever asks first waits for it. */
    public static Object account(Object game, Object service, Object settings, Class<?> api, MethodHandle original) throws Throwable {
        FutureTask<Object> answer = ask("Ask for account settings", () -> {
            try { return original.invoke(game, service, settings); }
            catch (Exception | Error failed) { throw failed; }
            catch (Throwable failed) { throw new UndeclaredThrowableException(failed); }
        });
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
