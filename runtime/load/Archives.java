package axial.load;

import java.io.*;
import java.lang.reflect.InvocationTargetException;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.jar.JarInputStream;

/**
 * Opens the archives of this launch on other threads, in the order in which the loader asked for them when it was
 * linked. The loader takes each one where it would open it, and opens it itself when nobody else has begun.
 */
public final class Archives {
    private static final String QUESTION = "archives", FILES = "files ", SIGNATURES = "signatures ";
    private static final Path game = Path.of("").toAbsolutePath();
    private static final Set<String> asked = Collections.synchronizedSet(new LinkedHashSet<>());
    private static final Map<String, FutureTask<?>> ahead = ahead();

    private Archives() {}

    public static FileSystem open(Path archive) throws IOException {
        var files = take(FILES, archive, () -> FileSystems.newFileSystem(archive));
        if (Table.linking()) Unions.learn(archive, files);
        return files;
    }

    /** The loader looks into this archive. */
    static void needed(Path archive) { ask(FILES, archive); }

    // The path of a nested archive says nothing without the archive around it.
    private static boolean nested(Path archive) { return archive.getFileSystem() != FileSystems.getDefault(); }

    private static void ask(String kind, Path archive) { if (!nested(archive)) asked.add(kind + (archive.startsWith(game) ? game.relativize(archive) : archive)); }

    /** The archive after its signature, so the loader finds that part read. */
    public static JarInputStream read(Path archive, OpenOption... options) throws IOException {
        if (Table.linking()) ask(SIGNATURES, archive);
        return take(SIGNATURES, archive, () -> signed(archive));
    }

    private static JarInputStream signed(Path archive) throws IOException {
        var stream = new JarInputStream(new BufferedInputStream(Files.newInputStream(archive), 1 << 16));
        try {
            var verifier = Class.forName("cpw.mods.jarhandling.impl.SecureJarVerifier");
            var find = verifier.getDeclaredMethod("getJarVerifier", Object.class);
            var parsing = verifier.getDeclaredMethod("isParsingMeta", Object.class);
            find.setAccessible(true);
            parsing.setAccessible(true);
            Object own = find.invoke(null, stream);
            while (own != null && (boolean) parsing.invoke(null, own) && stream.getNextJarEntry() != null) {}
            return stream;
        } catch (ReflectiveOperationException failure) {
            stream.close();
            throw new IOException(failure instanceof InvocationTargetException ? failure.getCause() : failure);
        } catch (IOException | RuntimeException failure) {
            stream.close();
            throw failure;
        }
    }

    @SuppressWarnings("unchecked")
    private static <T> T take(String kind, Path archive, Callable<T> open) throws IOException {
        var ready = nested(archive) ? null : (FutureTask<T>) ahead.remove(kind + archive);
        try {
            if (ready == null) return open.call();
            ready.run();
            return ready.get();
        } catch (IOException | RuntimeException failure) {
            throw failure;
        } catch (Exception failure) {
            throw new IOException(failure.getCause());
        }
    }

    static void record() throws IOException {
        for (var pack : Unions.packs) {
            needed(pack);
            Learned.contents(pack.toFile());
        }
        Learned.fact(QUESTION, String.join("\n", asked).getBytes(StandardCharsets.UTF_8));
    }

    private static Map<String, FutureTask<?>> ahead() {
        var tasks = new ConcurrentHashMap<String, FutureTask<?>>();
        var known = Found.about(QUESTION);
        int workers = Math.min(3, Runtime.getRuntime().availableProcessors() - 1);
        if (known == null || workers < 1) return tasks;
        var order = new ConcurrentLinkedQueue<FutureTask<?>>();
        for (String line : StandardCharsets.UTF_8.decode(known).toString().split("\n")) {
            String kind = line.startsWith(FILES) ? FILES : SIGNATURES;
            var archive = game.resolve(line.substring(kind.length()));
            Callable<Closeable> open = kind.equals(FILES) ? () -> FileSystems.newFileSystem(archive) : () -> signed(archive);
            var task = new FutureTask<>(open);
            if (tasks.putIfAbsent(kind + archive, task) == null) order.add(task);
        }
        for (int i = 0; i < workers; i++) {
            var worker = new Thread(() -> { for (FutureTask<?> next; (next = order.poll()) != null;) next.run(); }, "Prepare archives");
            worker.setDaemon(true);
            worker.start();
        }
        return tasks;
    }
}
