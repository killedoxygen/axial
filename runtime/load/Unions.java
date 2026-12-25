package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.nio.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;

/**
 * A loader makes a file system of every archive and mostly asks it for files that it does not have. The names of all
 * files answer that, so an archive opens when the loader first needs something that is in it.
 */
public final class Unions {
    private static final String QUESTION = "names ";
    private static final Map<Path, Optional<LongBuffer>> known = new ConcurrentHashMap<>();
    /** Archives with files for the game itself, which reads them after it was linked. */
    static final Set<Path> packs = Collections.synchronizedSet(new LinkedHashSet<>());
    /** During Play the table answers instead of this thread, or of any once the game is linked. */
    static volatile Thread answered;
    static volatile boolean linked;

    private Unions() {}

    /** Whether the loader has to open this archive right away. */
    public static boolean now(boolean archive, Path path) { return archive && (Table.linking() || names(path) == null); }

    public static <V> Map<Path, V> open(Map<Path, V> open, List<Path> bases) {
        var closed = new HashSet<Path>();
        for (Path base : bases) if (!open.containsKey(base) && names(base) != null) closed.add(base);
        return closed.isEmpty() ? open : new Opened<>(open, closed);
    }

    /** The archives and folders that can have this file. */
    public static List<Path> having(List<Path> bases, Path file) {
        String name = file.normalize().toString();
        if (name.startsWith("/")) name = name.substring(1);
        if (name.isEmpty() || name.contains("..")) return bases;
        // Equal numbers only send the loader to the archive itself.
        long hash = Contents.hash(name);
        var having = bases.size() != 1 ? bases.stream().filter(base -> !lacks(base, hash)).toList() : lacks(bases.get(0), hash) ? List.<Path>of() : bases;
        // The table also has every class.
        if (Table.linking() && !linked && answered != Thread.currentThread() && (name.equals("module-info.class") || !name.endsWith(".class"))) having.forEach(Archives::needed);
        return having;
    }

    private static boolean lacks(Path base, long hash) {
        var names = names(base);
        if (names == null) return false;
        return Contents.search(names, 1, hash) < 0;
    }

    /** The size of the archive and the sorted names in it, or null when it is not one that was linked. */
    private static LongBuffer names(Path archive) {
        return known.computeIfAbsent(archive, path -> {
            if (path.getFileSystem() != FileSystems.getDefault()) return Optional.empty();
            var answer = Found.about(QUESTION + path.getFileName());
            var names = answer == null ? null : answer.asLongBuffer();
            return names != null && names.get(0) == path.toFile().length() ? Optional.of(names) : Optional.empty();
        }).orElse(null);
    }

    static void learn(Path archive, FileSystem files) throws IOException {
        if (archive.getFileSystem() != FileSystems.getDefault()) return;
        long[] names;
        try (var all = Files.walk(files.getPath("/"))) {
            names = all.map(path -> path.toString().replaceAll("^/|/$", "")).filter(name -> !name.isEmpty()).mapToLong(Contents::hash).sorted().toArray();
        }
        if (Arrays.binarySearch(names, Contents.hash("assets")) >= 0 || Arrays.binarySearch(names, Contents.hash("data")) >= 0) packs.add(archive);
        var answer = ByteBuffer.allocate((names.length + 1) * 8);
        answer.asLongBuffer().put(Files.size(archive)).put(names);
        Learned.fact(QUESTION + archive.getFileName(), answer.array());
        known.put(archive, Optional.of(answer.asLongBuffer()));
    }

    private static final class Opened<V> extends ConcurrentHashMap<Path, V> {
        private final Set<Path> closed;

        Opened(Map<Path, V> open, Set<Path> closed) {
            super(open);
            this.closed = closed;
        }

        @Override public boolean containsKey(Object base) { return super.containsKey(base) || closed.contains(base); }

        @Override public V get(Object base) {
            V files = super.get(base);
            return files == null && closed.contains(base) ? computeIfAbsent((Path) base, Opened::files) : files;
        }

        @SuppressWarnings("unchecked")
        private static <V> V files(Path archive) {
            try {
                var open = Class.forName("cpw.mods.niofs.union.UnionFileSystem").getDeclaredMethod("openFileSystem", Path.class);
                open.setAccessible(true);
                return ((Optional<V>) open.invoke(null, archive)).orElseThrow();
            } catch (InvocationTargetException failure) {
                if (failure.getCause() instanceof RuntimeException own) throw own;
                throw new IllegalStateException(failure.getCause());
            } catch (ReflectiveOperationException absent) {
                throw new IllegalStateException(absent);
            }
        }
    }
}
