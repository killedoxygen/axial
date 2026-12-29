package look;

import java.lang.reflect.*;
import java.util.*;

/** Watches the one lock that guards models on demand: how often somebody took it, and who went on without it. */
final class Baking extends Thread {
    private final Field turn, passed, holder;
    private volatile boolean over;

    private Baking(Class<?> type) throws Exception {
        super("Look lock");
        setDaemon(true);
        turn = field(type, "turn");
        passed = field(type, "passed");
        holder = field(type, "holder");
    }

    private static Field field(Class<?> type, String name) throws Exception {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return field;
    }

    /** Nothing for a launcher that makes all models at the start. */
    static Baking begin() throws Exception {
        try {
            // Beside the game, the helper classes carry the name of its entry point.
            Class<?> type;
            try { type = Class.forName("net.minecraft.client.main.Main$axial$Baked", false, G.loader); } catch (ClassNotFoundException older) { type = Class.forName("axial.runtime.Baked", false, G.loader); }
            Baking baking = new Baking(type);
            baking.start();
            Look.say("lock there");
            return baking;
        } catch (ClassNotFoundException none) {
            Look.say("lock none");
            return null;
        }
    }

    @Override public void run() {
        try {
            for (int last = -1; !over; Thread.sleep(20)) {
                int now = passed.getInt(null);
                if (now == last) continue;
                last = now;
                Thread by = (Thread) holder.get(null);
                StringJoiner stack = new StringJoiner(" < ");
                for (StackTraceElement frame : by.getStackTrace()) if (stack.length() < 3000) stack.add(frame.getClassName() + "." + frame.getMethodName());
                Look.say("passed " + now + " holder " + by.getName() + " " + by.getState() + " " + stack);
            }
        } catch (Exception e) { Look.say("lock failed " + e); }
    }

    void end() throws Exception {
        over = true;
        join();
        Look.say("lock turns " + turn.getInt(null) + " passed " + passed.getInt(null));
    }

    /** Java's own recorder, for every wait of any thread from now on. This code still compiles for Java 8. */
    static Object record() throws Exception {
        Class<?> type = Class.forName("jdk.jfr.Recording"), settings = Class.forName("jdk.jfr.EventSettings");
        Object recording = type.getConstructor().newInstance();
        for (String event : new String[]{"jdk.ThreadPark", "jdk.JavaMonitorEnter"}) {
            Object one = type.getMethod("enable", String.class).invoke(recording, event);
            settings.getMethod("withStackTrace").invoke(one);
            settings.getMethod("withThreshold", java.time.Duration.class).invoke(one, java.time.Duration.ofNanos(50000));
        }
        type.getMethod("start").invoke(recording);
        return recording;
    }

    static void write(Object recording, String file) throws Exception {
        recording.getClass().getMethod("stop").invoke(recording);
        recording.getClass().getMethod("dump", java.nio.file.Path.class).invoke(recording, java.nio.file.Paths.get(file));
        recording.getClass().getMethod("close").invoke(recording);
    }
}
