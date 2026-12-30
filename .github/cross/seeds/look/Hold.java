package look;


import java.lang.management.*;
import java.lang.reflect.*;
import java.security.MessageDigest;
import java.util.Arrays;

/** The entry point of Axial at commit 84c3a717, with another level at which the compiler waits. */
final class Hold extends Thread {
    private static final int QUICK = Integer.getInteger("look.hold", 2), THOROUGH = 4;
    /** Raise what a method has to reach instead of changing the levels, or do not go back to the quick level. */
    private static final boolean RAISE = "raise".equals(System.getProperty("look.how")), ONCE = "once".equals(System.getProperty("look.how"));
    private static final String[] LIMITS = {"Tier4InvocationThreshold", "Tier4MinInvocationThreshold", "Tier4CompileThreshold", "Tier4BackEdgeThreshold"};
    private static final long[] USUAL = {5000, 600, 15000, 40000};
    /** Milliseconds between two looks, and how many classes still make no news there. */
    private static final int LOOK = 100, FEW = 4;
    /** Milliseconds without news before the thorough compiler may work, and before the game counts as loaded. */
    private static final int BREAK = 700, LOADED = 2000;
    /** Classes of a large pack. It loads for so long that thorough code pays off meanwhile. A dozen mods need up to 28,000. */
    private static final int MANY = 40_000;

    private final Object vm;
    private final Method set, turn, compile;

    static void begin() {
        try {
            Hold main = new Hold();
            main.rest(false);
            main.level(QUICK);
            main.start();
        } catch (Throwable unsupported) { Look.say("hold failed " + unsupported); }
    }

    /** The VM changes its own settings only for this class, which its developers test it with. */
    private Hold() throws Exception {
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

    private void level(long highest) throws Exception {
        if (!RAISE) set.invoke(vm, "TieredStopAtLevel", highest);
        else for (int i = 0; i < LIMITS.length; i++) set.invoke(vm, LIMITS[i], highest == THOROUGH ? USUAL[i] : Integer.MAX_VALUE);
    }

    /** Whether Java may end the threads of a compiler without work. LWJGL cannot load while any thread ends, see Threads. */
    private void rest(boolean end) throws Exception { turn.invoke(vm, "ReduceNumberOfCompilerThreads", end); }

    @Override public void run() {
        try {
            try {
                if (compile != null) signatures();
                hold();
            } finally {
                level(THOROUGH);
                sleep(600_000);
                rest(true);
            }
        } catch (Exception stopped) { /* Nothing else can change it either. */ }
    }

    /**
     * Loaders check signed archives of many megabytes, and the signatures themselves. Only the thorough compiler knows how
     * a processor does that quickly, about 30 times as fast. It drops code for a class that never ran.
     */
    private void signatures() throws Exception {
        for (String name : new String[]{"SHA-1", "SHA-256", "SHA-384"}) MessageDigest.getInstance(name).digest(new byte[200]);
        level(THOROUGH);
        for (String owner : new String[]{"SHA", "SHA2", "SHA5"}) compile("sun.security.provider." + owner, "implCompress");
        compile("java.math.BigInteger", "montgomerySquare", "montgomeryMultiply", "squareToLen", "multiplyToLen", "mulAdd");
        level(QUICK);
    }

    private void compile(String owner, String... names) throws Exception {
        for (Method method : Class.forName(owner).getDeclaredMethods())
            if (Arrays.asList(names).contains(method.getName())) compile.invoke(vm, method, THOROUGH, -1);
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
            if (ONCE) next = loaded > MANY ? THOROUGH : highest;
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
