package axial.load;

import java.io.*;
import java.net.MalformedURLException;
import java.nio.*;
import java.nio.channels.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;

/**
 * The files that archives hold for the game. It reads thousands of them, and each one takes the file system of Java two
 * reads under a lock and a decoder. The table has them as they are, one after the other. The game gets its own copy of
 * this class.
 */
public final class Contents {
    static final String QUESTION = "contents ", ROOT = "assets/", DETAILS = ".mcmeta", UNION = "cpw.mods.niofs.union.UnionFileSystem";
    static final String ITSELF = ".";
    /** In the address of a file of the game, the folder in which the game runs. A loader keeps its own copy of the client there. */
    private static final String HERE = "jar:./";
    private static final Contents NONE = new Contents(ByteBuffer.allocate(12));
    private static final Map<String, Contents> known = new ConcurrentHashMap<>();
    private static final Map<FileSystem, String> packs = Collections.synchronizedMap(new WeakHashMap<>());

    private final long size;
    private final LongBuffer names;
    private final IntBuffer ends;
    private final ByteBuffer files;

    private Contents(ByteBuffer answer) {
        size = answer.getLong();
        int count = answer.getInt();
        names = answer.asLongBuffer();
        ((Buffer) names).limit(count);
        ((Buffer) answer).position(answer.position() + count * 8);
        ends = answer.asIntBuffer();
        ((Buffer) ends).limit(count);
        ((Buffer) answer).position(answer.position() + count * 4);
        files = answer.slice();
    }

    /** What an archive on disk has under this name, or null when the table does not know. */
    public static ByteBuffer find(String archive, String name) {
        Contents own = known.get(archive);
        if (own == null) {
            File file = new File(archive);
            ByteBuffer answer = Found.about(QUESTION + file.getName());
            own = answer == null ? NONE : new Contents(answer);
            if (own != NONE && own.size != file.length()) own = NONE;
            known.put(archive, own);
        }
        int at = own == NONE ? -1 : search(own.names, 0, hash(name));
        if (at < 0) return null;
        ByteBuffer file = own.files.duplicate();
        ((Buffer) file).limit(own.ends.get(at));
        ((Buffer) file).position(at == 0 ? 0 : own.ends.get(at - 1));
        return file.slice();
    }

    private static ByteBuffer find(Path file) {
        FileSystem files = file.getFileSystem();
        String path = file.toString(), name = path.startsWith("/") ? path.substring(1) : path;
        if (!name.startsWith(ROOT)) return null;
        String archive = archived(files) ? files.toString() : packs.computeIfAbsent(files, Contents::archive);
        return archive.isEmpty() ? null : find(archive, name);
    }

    static boolean archived(FileSystem files) { return files.getClass().getName().endsWith(".zipfs.ZipFileSystem"); }

    /** The archive on disk with the files of a pack, or nothing when they are in several places. */
    private static String archive(FileSystem files) {
        ByteBuffer pack = pack(files);
        String archive = pack == null ? "" : Found.text(pack);
        try { return archive.equals(ITSELF) ? first(files).toString() : archive.isEmpty() ? archive : Paths.get("").toAbsolutePath().resolve(archive).toString(); }
        catch (ReflectiveOperationException unknown) { return ""; }
    }

    /** The path of an archive from the folder in which the game runs. */
    static String near(Path archive) {
        Path here = Paths.get("").toAbsolutePath();
        return (archive.startsWith(here) ? here.relativize(archive) : archive).toString();
    }

    /** What the table knows about a pack, or null. */
    static ByteBuffer pack(FileSystem files) {
        try {
            Path first = first(files);
            ByteBuffer pack = first == null ? null : Found.about(Found.PACK + first.getFileName());
            return pack != null && pack.getLong() == Files.size(first) ? pack : null;
        } catch (IOException | ReflectiveOperationException | RuntimeException unknown) {
            return null;
        }
    }

    /** The archive that a file system is named after. */
    static Path first(FileSystem files) throws ReflectiveOperationException {
        if (archived(files)) return Paths.get(files.toString());
        return files.getClass().getName().equals(UNION) ? (Path) files.getClass().getMethod("getPrimaryPath").invoke(files) : null;
    }

    public static InputStream stream(ByteBuffer file) {
        byte[] bytes = new byte[file.remaining()];
        file.get(bytes);
        return new ByteArrayInputStream(bytes);
    }

    public static InputStream newInputStream(Path file, OpenOption... options) throws IOException {
        ByteBuffer found = find(file);
        if (found != null) return stream(found);
        InputStream stream = Files.newInputStream(file, options);
        int left = stream.available();
        // The game reads its large fonts in steps of 512 bytes.
        return left > 8192 ? new BufferedInputStream(stream, Math.min(left, 1 << 16)) : stream;
    }

    public static SeekableByteChannel newByteChannel(Path file, OpenOption... options) throws IOException {
        ByteBuffer found = find(file);
        return found == null ? Files.newByteChannel(file, options) : new Channel(found);
    }

    private static String here() throws MalformedURLException { return "jar:" + Paths.get("").toAbsolutePath().toUri().toURL(); }

    static String here(String address) throws MalformedURLException { return address.startsWith(here()) ? HERE + address.substring(here().length()) : address; }
    static String there(String address) throws MalformedURLException { return address.startsWith(HERE) ? here() + address.substring(HERE.length()) : address; }

    static long hash(String name) {
        long hash = 0;
        for (int i = 0; i < name.length(); i++) hash = (hash + name.charAt(i)) * 0x9E3779B97F4A7C15L ^ hash >>> 29;
        return hash;
    }

    /** Where a number is in a sorted list, or less than zero. */
    static int search(LongBuffer sorted, int low, long number) {
        for (int high = sorted.limit() - 1; low <= high;) {
            int middle = low + high >>> 1, order = Long.compare(sorted.get(middle), number);
            if (order == 0) return middle;
            if (order < 0) low = middle + 1;
            else high = middle - 1;
        }
        return -1;
    }

    private static final class Channel implements SeekableByteChannel {
        private final ByteBuffer file;
        private volatile boolean closed;

        Channel(ByteBuffer file) { this.file = file; }

        private void open() throws IOException { if (closed) throw new ClosedChannelException(); }

        @Override public synchronized int read(ByteBuffer to) throws IOException {
            open();
            if (!file.hasRemaining()) return -1;
            ByteBuffer part = file.duplicate();
            ((Buffer) part).limit(part.position() + Math.min(part.remaining(), to.remaining()));
            int count = part.remaining();
            to.put(part);
            ((Buffer) file).position(part.position());
            return count;
        }

        @Override public synchronized long position() throws IOException {
            open();
            return file.position();
        }

        @Override public synchronized SeekableByteChannel position(long at) throws IOException {
            open();
            if (at < 0) throw new IllegalArgumentException();
            ((Buffer) file).position((int) Math.min(at, file.limit()));
            return this;
        }

        @Override public long size() throws IOException {
            open();
            return file.limit();
        }

        @Override public int write(ByteBuffer from) { throw new NonWritableChannelException(); }
        @Override public SeekableByteChannel truncate(long size) { throw new NonWritableChannelException(); }
        @Override public boolean isOpen() { return !closed; }
        @Override public void close() { closed = true; }
    }
}
