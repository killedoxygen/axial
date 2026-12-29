package axial.trial;

import com.sun.management.OperatingSystemMXBean;
import java.io.*;
import java.lang.instrument.*;
import java.lang.management.ManagementFactory;
import java.security.ProtectionDomain;
import java.util.*;

/**
 * Comes along when Axial starts a private copy of a game to see whether it works, never when somebody plays. It keeps
 * the window hidden, and it tells what the game shows, who ended it or what it waits for.
 */
public final class Trial implements ClassFileTransformer {
    /** Axial reads the lines behind it. */
    private static final String MARK = "Axial trial: ";
    private static final List<String> GAME = Arrays.asList("Render thread", "main", "Client thread", "Server thread");
    private static final int PAUSE = 1000, IDLE = 6, SAMPLE = 5;
    private static PrintStream out;

    public static void premain(String none, Instrumentation java) {
        // The game replaces the streams of the system with its log.
        out = new PrintStream(new FileOutputStream(FileDescriptor.err), true);
        java.addTransformer(new Trial());
        Runtime.getRuntime().addShutdownHook(new Thread(() -> {
            for (Map.Entry<Thread, StackTraceElement[]> thread : Thread.getAllStackTraces().entrySet())
                for (StackTraceElement call : thread.getValue()) if (call.getClassName().equals("java.lang.Runtime") && call.getMethodName().equals("exit")) {
                    tell("exits", Collections.singletonMap(thread.getKey(), thread.getValue()));
                    return;
                }
        }));
        Thread watch = new Thread(Trial::watch, "Axial trial");
        watch.setDaemon(true);
        watch.start();
    }

    /**
     * A game that loads uses the processor, reads files or opens its window. One that waits for an answer or for itself does nothing of that. Only the
     * loading screen draws on: that of NeoForge with 2 to 6 % of a core, that of Forge with 5 to 9 % if ModernFix is there. Alone it takes a whole core, so
     * nothing is noticed here. Starts that worked stayed below 10 % for at most 3 s, and once for 5 s, while Windows looked up the name of the computer.
     */
    private static void watch() {
        try {
            OperatingSystemMXBean system = (OperatingSystemMXBean) ManagementFactory.getOperatingSystemMXBean();
            long before = system.getProcessCpuTime();
            for (int idle = 0, i = 1;; i++) {
                Thread.sleep(PAUSE);
                long now = system.getProcessCpuTime();
                idle = now - before < PAUSE * 100_000L && !loads() ? idle + 1 : 0;
                before = now;
                if (idle == IDLE) tell("waits", Thread.getAllStackTraces());
                else if (i % SAMPLE == 0) {
                    Map<Thread, StackTraceElement[]> all = Thread.getAllStackTraces();
                    all.keySet().removeIf(thread -> !GAME.contains(thread.getName()));
                    tell("works", all);
                }
            }
        } catch (InterruptedException | RuntimeException | LinkageError over) { /* The game goes on without this. */ }
    }

    /**
     * On a slow disk, reading mods took up to 18 s and opening the window up to 8 s with hardly any computing. The window needs the driver of the
     * graphics card, and the system reads that itself.
     */
    private static boolean loads() {
        for (StackTraceElement[] calls : Thread.getAllStackTraces().values()) {
            if (calls.length > 0 && calls[0].isNativeMethod() && calls[0].getClassName().contains("File") && calls[0].getMethodName().contains("read")) return true;
            for (StackTraceElement call : calls) if (call.getMethodName().endsWith("CreateWindow")) return true;
        }
        return false;
    }

    /** In one piece, because the game prints as well. The threads of the game come first. */
    private static void tell(String what, Map<Thread, StackTraceElement[]> threads) {
        List<Thread> order = new ArrayList<>(threads.keySet());
        order.sort(Comparator.comparingInt(thread -> GAME.indexOf(thread.getName()) & Integer.MAX_VALUE));
        StringBuilder text = new StringBuilder(MARK).append(what).append('\n');
        for (Thread thread : order) {
            StackTraceElement[] calls = threads.get(thread);
            if (calls.length == 0) continue;
            text.append(MARK).append(thread.getName()).append('\n');
            for (StackTraceElement call : calls) text.append(MARK).append("\tat ").append(call).append('\n');
        }
        out.print(text.append(MARK).append("end\n"));
    }

    @Override public byte[] transform(ClassLoader loader, String name, Class<?> old, ProtectionDomain domain, byte[] bytes) {
        try {
            if ("org/lwjgl/glfw/GLFW".equals(name)) return new Windows(bytes).glfw();
            if ("org/lwjgl/sdl/SDLVideo".equals(name)) return new Windows(bytes).sdl();
        } catch (IOException | RuntimeException unknown) { /* The window shows. */ }
        return null;
    }
}
