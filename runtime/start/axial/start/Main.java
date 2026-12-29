package axial.start;

import java.lang.management.*;
import java.lang.reflect.*;
import java.security.MessageDigest;
import java.util.Arrays;

/**
 * Starts the real entry point and decides what Java compiles meanwhile. Java compiles code twice: quickly at first and
 * thoroughly once it keeps running. A game that loads runs most of its code for a moment only. The thorough compiler
 * then takes half of all processor time and little of its work is ever used, so it waits for a break between new
 * classes. Once the game has loaded, Java decides alone as it always does.
 *
 * It belongs to the classes of Java itself. The class path stays the one of the game, and no archive there opens for this.
 */
public final class Main extends Thread {
    private static final int QUICK = 2, RECORDS = 3, THOROUGH = 4;
    /** Milliseconds between two looks, and how many classes still make no news there. */
    private static final int LOOK = 100, FEW = 4;
    /** Milliseconds without news before the thorough compiler may work, and before the game counts as loaded. */
    private static final int BREAK = 700, LOADED = 2000;
    /** Milliseconds until this thread ends, as in Threads. A window library that loads slowly looks like a loaded game. */
    private static final int STAY = 600_000;
    /** Classes of a large pack. It loads for so long that thorough code pays off meanwhile. A dozen mods need up to 28,000. */
    private static final int MANY = 40_000;

    private final Object vm;
    private final Method set, turn, compile;

    public static void main(String[] args) throws Throwable {
        try {
            Main main = new Main();
            main.rest(false);
            main.level(QUICK);
            main.start();
        } catch (Throwable unsupported) { /* This Java compiles as it always does. */ }
        try {
            Class.forName(args[0], true, ClassLoader.getSystemClassLoader()).getMethod("main", String[].class)
                .invoke(null, (Object) Arrays.copyOfRange(args, 1, args.length));
        } catch (InvocationTargetException failure) {
            throw failure.getCause();
        }
    }

    /** The VM changes its own settings only for this class, which its developers test it with. */
    private Main() throws Exception {
        super("Hold back compiler");
        setDaemon(true);
        int java = Integer.parseInt(System.getProperty("java.specification.version").replace("1.8", "8"));
        Class<?> box = Class.forName(java < 17 ? "sun.hotspot.WhiteBox" : "jdk.test.whitebox.WhiteBox");
        vm = box.getConstructor().newInstance();
        // Registering the class reports every other thing that it could do and this copy lacks.
        turn = box.getMethod("setBooleanVMFlag", String.class, boolean.class);
        turn.invoke(vm, "DisplayVMOutput", true);
        set = box.getMethod("setIntxVMFlag", String.class, long.class);
        compile = java < 17 ? null : box.getMethod("enqueueMethodForCompilation0", Executable.class, int.class, int.class);
    }

    private void level(long highest) throws Exception { set.invoke(vm, "TieredStopAtLevel", highest); }

    /** Whether Java may end the threads of a compiler without work. */
    private void rest(boolean end) throws Exception { turn.invoke(vm, "ReduceNumberOfCompilerThreads", end); }

    @Override public void run() {
        try {
            try {
                if (compile != null) first();
                hold();
            } finally {
                level(THOROUGH);
                sleep(STAY);
                rest(true);
            }
        } catch (Exception stopped) { /* Nothing else can change it either. */ }
    }

    /**
     * Loaders check signed archives of many megabytes, and the signatures themselves. Only the thorough compiler knows how
     * a processor does that quickly, about 30 times as fast. It drops code for a class that never ran.
     *
     * A list hands its entries to whoever asks. Java records who that is before it compiles this thoroughly. Held back, it
     * would only begin while the models load, take those for the only callers and write all their code into the routine. That
     * would then be too large to be built into any other caller, and the innermost loop of new land is one.
     */
    private void first() throws Exception {
        for (String name : new String[]{"SHA-1", "SHA-256", "SHA-384"}) MessageDigest.getInstance(name).digest(new byte[200]);
        level(THOROUGH);
        for (String owner : new String[]{"SHA", "SHA2", "SHA5"}) compile(THOROUGH, "sun.security.provider." + owner, "implCompress");
        compile(THOROUGH, "java.math.BigInteger", "montgomerySquare", "montgomeryMultiply", "squareToLen", "multiplyToLen", "mulAdd");
        compile(RECORDS, "java.util.ArrayList", "forEach");
        level(QUICK);
    }

    private void compile(int level, String owner, String... names) throws Exception {
        for (Method method : Class.forName(owner).getDeclaredMethods())
            if (Arrays.asList(names).contains(method.getName())) compile.invoke(vm, method, level, -1);
    }

    private void hold() throws Exception {
        // The game needs the processor itself this early.
        Thread.sleep(1000);
        ClassLoadingMXBean classes = ManagementFactory.getClassLoadingMXBean();
        long began = System.nanoTime(), news = began, known = 0;
        for (int highest = QUICK; !playing(); Thread.sleep(LOOK)) {
            long now = System.nanoTime(), loaded = classes.getTotalLoadedClassCount();
            if (loaded - known > FEW) news = now;
            known = loaded;
            long quiet = (now - news) / 1_000_000;
            // A step of a large pack can run for long without any new class.
            if (quiet > Math.max(LOADED, (news - began) / 1_000_000 * 2 / 5)) return;
            int next = loaded > MANY || quiet > BREAK ? THOROUGH : QUICK;
            if (next != highest) level(highest = next);
        }
    }

    /** A world runs, here or on a server. Every release since 1.3 names these threads like this. */
    private static boolean playing() {
        ThreadGroup all = Thread.currentThread().getThreadGroup();
        while (all.getParent() != null) all = all.getParent();
        Thread[] threads = new Thread[all.activeCount() + 16];
        for (int i = all.enumerate(threads) - 1; i >= 0; i--) {
            String name = threads[i].getName();
            if (name.equals("Server thread") || name.startsWith("Netty ") && name.contains("Client")) return true;
        }
        return false;
    }
}
