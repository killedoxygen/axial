package axial.load;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;

/**
 * Opens the archives of this launch on other threads, in the order in which the loader asked for them when it was
 * linked. The loader takes each one where it would open it, and opens it itself when nobody else has begun.
 */
public final class Archives {
    private static final String QUESTION = "archives";
    private static final Path game = Path.of("").toAbsolutePath();
    private static final Set<String> asked = Collections.synchronizedSet(new LinkedHashSet<>());
    private static final Map<Path, FutureTask<FileSystem>> ahead = ahead();

    private Archives() {}

    public static FileSystem open(Path archive) throws IOException {
        var files = take(archive);
        if (Table.linking()) Unions.learn(archive, files);
        return files;
    }

    /** The loader looks into this archive. */
    static void needed(Path archive) { if (!nested(archive)) asked.add((archive.startsWith(game) ? game.relativize(archive) : archive).toString()); }

    // The path of a nested archive says nothing without the archive around it.
    private static boolean nested(Path archive) { return archive.getFileSystem() != FileSystems.getDefault(); }

    private static FileSystem take(Path archive) throws IOException {
        var ready = nested(archive) ? null : ahead.remove(archive);
        if (ready == null) return FileSystems.newFileSystem(archive);
        try {
            ready.run();
            return ready.get();
        } catch (Exception failure) {
            if (failure.getCause() instanceof RuntimeException own) throw own;
            throw failure.getCause() instanceof IOException own ? own : new IOException(failure);
        }
    }

    static void record() throws IOException {
        for (var pack : Unions.packs) {
            needed(pack);
            Learned.contents(pack.toFile());
        }
        Signatures.record();
        Learned.fact(QUESTION, String.join("\n", asked).getBytes(StandardCharsets.UTF_8));
    }

    private static Map<Path, FutureTask<FileSystem>> ahead() {
        var tasks = new ConcurrentHashMap<Path, FutureTask<FileSystem>>();
        var known = Found.about(QUESTION);
        int workers = Math.min(3, Runtime.getRuntime().availableProcessors() - 1);
        if (known == null || workers < 1) return tasks;
        var order = new ConcurrentLinkedQueue<FutureTask<FileSystem>>();
        for (String line : StandardCharsets.UTF_8.decode(known).toString().split("\n")) {
            var archive = game.resolve(line);
            var task = new FutureTask<>(() -> FileSystems.newFileSystem(archive));
            if (tasks.putIfAbsent(archive, task) == null) order.add(task);
        }
        for (int i = 0; i < workers; i++) Threads.start("Prepare archives", () -> {
            for (FutureTask<FileSystem> next; (next = order.poll()) != null;) next.run();
            return null;
        });
        return tasks;
    }
}
