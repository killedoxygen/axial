package axial.watch;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.util.Map;
import java.util.concurrent.ConcurrentHashMap;

/**
 * Remembers every path that anything looked at while a loader was linked, found or not. The platform's own file classes
 * report here, so it is part of the platform for that one run.
 */
public final class Lookups {
    /** Looking at this path writes the others to the file that it names. */
    private static final String REPORT = "axial-lookups:";
    /** Whether it is there, what it holds, or the names in it. A later kind says more than an earlier one. */
    private static final String KINDS = "prn";
    private static final Map<String, Character> seen = new ConcurrentHashMap<>();

    static {
        new End().start();
    }

    private Lookups() {}

    public static void check(Object path) {
        String name = String.valueOf(path);
        if (name.startsWith(REPORT)) report(name.substring(REPORT.length()));
        else note(name, 'p');
    }

    public static void read(Object path) { note(String.valueOf(path), 'r'); }

    /** Who only writes to a file learns nothing from it. */
    public static void open(Object path, int flags) { note(String.valueOf(path), (flags & 3) == 1 ? 'p' : 'r'); }

    /** The same on Windows, where the two highest bits ask to read and to write. */
    public static void create(Object path, int access) { note(String.valueOf(path), access == 1 << 30 ? 'p' : 'r'); }

    /** The names in a folder count as well, whichever they are. */
    public static void list(Object path) { note(String.valueOf(path), 'n'); }

    private static void note(String name, char kind) {
        if (known(name, kind)) return;
        for (StackTraceElement frame : new Throwable().getStackTrace()) {
            // A watcher that polls looks at everything in its folder, but only to find later changes.
            if (frame.getClassName().startsWith("sun.nio.fs.PollingWatchService")) return;
            // Windows reads attributes or opens the file even if someone only asks whether it is there.
            if (frame.getClassName().equals("sun.nio.fs.WindowsFileSystemProvider") && frame.getMethodName().equals("checkAccess")) kind = 'p';
        }
        synchronized (seen) {
            if (!known(name, kind)) seen.put(name, kind);
        }
    }

    private static boolean known(String name, char kind) {
        Character known = seen.get(name);
        return known != null && KINDS.indexOf(known) >= KINDS.indexOf(kind);
    }

    private static void report(String target) {
        try (Writer out = new BufferedWriter(new OutputStreamWriter(new FileOutputStream(target), StandardCharsets.UTF_8))) {
            for (Map.Entry<String, Character> path : seen.entrySet()) {
                out.write(path.getValue());
                out.write(path.getKey());
                out.write(0);
            }
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
    }
}
