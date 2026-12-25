package axial.runtime;

import java.awt.image.BufferedImage;
import java.io.*;
import java.lang.ref.SoftReference;
import java.net.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.stream.*;
import java.util.zip.*;

/**
 * The game's own files. A class loader walks every archive for each request, and a resource takes several. One index
 * answers them all. On a plain class path it covers every place where Java looks, or nothing at all. The loader of
 * mods answered for every file in the run that linked it.
 */
public final class Assets {
    private static final String ROOT = "assets/";
    private static final int END = 0x06054b50, ENTRY = 0x02014b50, TAIL = 22, HEADER = 46;
    /** In an answer, the folder in which the game runs. A loader keeps its own copy of the client there. */
    private static final String HERE = "jar:./";
    /** One of these is in the archive of every client. The older one has no other mark. */
    private static final String[] MARKS = {ROOT + ".mcassetsroot", ROOT + "minecraft/lang/en_US.lang"};
    private static final String DETAILS = ".mcmeta";
    private static final Map<String, String> parents = new HashMap<>();
    private static volatile Index index;

    /** Whether the game has its images decoded here. A native decoder needs no help. */
    static volatile boolean decodes;

    static final class Archive {
        /** Null where the loader shows several archives as one. */
        private final File file;
        /** The loader names every file relative to this. */
        final URL root;
        private ZipFile open;

        Archive(URL url) throws IOException, URISyntaxException { this(new File(url.toURI()), new URL("jar", "", -1, url + "!/")); }

        private Archive(File file, URL root) {
            this.file = file;
            this.root = root;
        }

        /** The archive behind the address that a loader puts before the names of its files. */
        static Archive at(String root) throws IOException, URISyntaxException {
            return root.startsWith("jar:file:") && root.indexOf("!/") == root.length() - 2 ? new Archive(new URL(root.substring(4, root.length() - 2))) : new Archive(null, new URL(root));
        }

        InputStream open(String name) throws IOException {
            if (file == null) return new URL(root, name).openStream();
            ByteBuffer known = Contents.find(file.getPath(), name);
            if (known != null) return Contents.stream(known);
            synchronized (this) { if (open == null) open = new ZipFile(file); }
            return open.getInputStream(open.getEntry(name));
        }
    }

    private static final class Index {
        final Map<String, Archive> files;
        /** Whether there is nothing else. */
        private final boolean whole;

        Index(Map<String, Archive> files, boolean whole) {
            this.files = files;
            this.whole = whole;
        }

        /** The game asks for the details of every image. Most have none. */
        boolean lacks(String name) { return whole || name.endsWith(DETAILS) && files.containsKey(name.substring(0, name.length() - DETAILS.length())); }
    }

    public static URL getResource(Class<?> type, String name) {
        Index known = plain(name) ? index(type) : null;
        Archive archive = known == null ? null : known.files.get(name.substring(1));
        if (archive != null) try { return new URL(archive.root, name.substring(1)); } catch (MalformedURLException impossible) { /* The loader answers. */ }
        else if (known != null && known.lacks(name.substring(1))) return null;
        return type.getResource(name);
    }

    public static InputStream getResourceAsStream(Class<?> type, String name) {
        Index known = plain(name) ? index(type) : null;
        Archive archive = known == null ? null : known.files.get(name.substring(1));
        if (archive != null) return new Content(archive, name.substring(1));
        return known != null && known.lacks(name.substring(1)) ? null : type.getResourceAsStream(name);
    }

    /**
     * Some clients compare the path inside a URL with the name they asked for. Nothing exists below the name of an
     * archive, so only the part before it takes the file system.
     */
    public static String getCanonicalPath(File file) throws IOException {
        String path = file.getPath();
        int inside = path.indexOf("!" + File.separatorChar) + 1;
        if (inside == 0 || !plain(path.substring(inside).replace(File.separatorChar, '/'))) return file.getCanonicalPath();
        String parent = path.substring(0, inside);
        synchronized (parents) {
            String canonical = parents.get(parent);
            if (canonical == null) {
                if (parents.size() >= 64 || new File(parent).exists()) return file.getCanonicalPath();
                parents.put(parent, canonical = new File(parent).getCanonicalPath());
            }
            return canonical + path.substring(inside);
        }
    }

    /** Names that no archive, no URL and no path has to change. */
    private static boolean plain(String name) {
        if (!name.startsWith(ROOT, 1) || name.charAt(0) != '/' || name.endsWith("/") || name.endsWith(".") || name.contains("//") || name.contains("/.") || name.contains("./")) return false;
        for (int i = 1; i < name.length(); i++) {
            char c = name.charAt(i);
            if (!(c >= 'a' && c <= 'z' || c >= '-' && c <= '9' || c == '_')) return false;
        }
        return true;
    }

    /** Many callers only ask whether a file exists, so nothing is read before its first byte. */
    private static final class Content extends InputStream {
        private final Archive archive;
        private final String name;
        private InputStream source;
        private boolean closed;

        Content(Archive archive, String name) {
            this.archive = archive;
            this.name = name;
        }

        private InputStream source() throws IOException {
            if (closed) throw new IOException("Stream closed");
            if (source == null) {
                if (decodes && name.endsWith(".png")) Decoding.expect(this);
                source = archive.open(name);
            }
            return source;
        }

        @Override public int read() throws IOException { return source().read(); }
        @Override public int read(byte[] bytes, int from, int count) throws IOException { return source().read(bytes, from, count); }
        @Override public long skip(long count) throws IOException { return source().skip(count); }
        @Override public int available() throws IOException { return source().available(); }

        @Override public void close() throws IOException {
            closed = true;
            if (source != null) source.close();
        }
    }

    /** The decoded image of a file that nobody has read from, or null. Each image has one owner. */
    static BufferedImage image(InputStream stream) {
        decodes = true;
        if (!(stream instanceof Content)) return null;
        Content content = (Content) stream;
        return content.closed || content.source != null ? null : Decoding.take(content.name);
    }

    /**
     * An atlas reads every header in a folder before it decodes the first image. By then other threads can have
     * them all. An image that is not ready is decoded where the game asked for it.
     */
    private static final class Decoding {
        private static final int FEW = 8, MANY = 128, LARGEST = 1 << 16;
        private static final Map<String, Integer> folders = new HashMap<>();
        private static SoftReference<Map<String, FutureTask<BufferedImage>>> images = new SoftReference<>(null);

        static synchronized void expect(Content content) {
            int length = content.name.lastIndexOf('/') + 1, threads = Math.min(3, Runtime.getRuntime().availableProcessors() - 1);
            String folder = content.name.substring(0, length);
            if (threads < 1 || folders.merge(folder, 1, Integer::sum) != FEW) return;
            Map<String, FutureTask<BufferedImage>> known = new ConcurrentHashMap<>();
            Archive archive = content.archive;
            for (Map.Entry<String, Archive> file : index.files.entrySet()) {
                String name = file.getKey();
                if (file.getValue() == archive && name.startsWith(folder) && name.indexOf('/', length) < 0 && name.endsWith(".png"))
                    known.put(name, new FutureTask<>(() -> decode(archive, name)));
            }
            if (known.size() < MANY) return;
            // The first image loads native code. That stays on the thread that needs it.
            new BufferedImage(1, 1, BufferedImage.TYPE_INT_ARGB);
            Map<String, FutureTask<BufferedImage>> waiting = images.get();
            if (waiting != null) known.putAll(waiting);
            images = new SoftReference<>(known);
            Queue<FutureTask<BufferedImage>> tasks = new ConcurrentLinkedQueue<>(known.values());
            try {
                while (threads-- > 0) Threads.start("Decode textures", () -> {
                    for (Runnable task; (task = tasks.poll()) != null;) task.run();
                    return null;
                });
            } catch (OutOfMemoryError unavailable) { /* The game decodes the rest. */ }
        }

        static BufferedImage take(String name) {
            Map<String, FutureTask<BufferedImage>> known;
            synchronized (Decoding.class) { known = images.get(); }
            FutureTask<BufferedImage> task = known == null ? null : known.remove(name);
            if (task == null) return null;
            task.run();
            boolean interrupted = false;
            try {
                while (true) {
                    try { return task.get(); }
                    catch (InterruptedException retry) { interrupted = true; }
                    catch (ExecutionException failed) { return null; }
                }
            } finally {
                if (interrupted) Thread.currentThread().interrupt();
            }
        }

        private static BufferedImage decode(Archive archive, String name) throws IOException {
            byte[] file = new byte[LARGEST];
            int size = 0;
            try (InputStream in = archive.open(name)) {
                for (int count; size < file.length && (count = in.read(file, size, file.length - size)) >= 0;) size += count;
            }
            return size == file.length ? null : Images.decode(ByteBuffer.wrap(file, 0, size));
        }
    }

    private static Index index(Class<?> type) {
        Index known = index;
        if (known == null) synchronized (Assets.class) {
            if ((known = index) == null) {
                Map<String, Archive> files = null;
                ByteBuffer found = Found.about("files");
                try { files = found == null ? read(type.getClassLoader()) : answered(found); }
                catch (IOException | URISyntaxException | RuntimeException unavailable) { /* The loader answers instead. */ }
                index = known = new Index(files, found == null);
            }
        }
        return known.files != null && (!known.whole || type.getClassLoader() == ClassLoader.getSystemClassLoader()) ? known : null;
    }

    private static Map<String, Archive> answered(ByteBuffer found) throws IOException, URISyntaxException {
        Map<String, Archive> files = new HashMap<>(1 << 14);
        String root = Found.text(found);
        Archive archive = Archive.at(root.startsWith(HERE) ? here() + root.substring(HERE.length()) : root);
        if (archive.file != null && !archive.file.isFile()) throw new FileNotFoundException();
        for (String name : Found.text(found).split("\n")) files.put(name, archive);
        return files;
    }

    private static String here() throws MalformedURLException { return "jar:" + Paths.get("").toAbsolutePath().toUri().toURL(); }

    /** What the loader answers for every game file. Whatever it answers differently, it has to answer again during Play. */
    static byte[] survey(Class<?> type) throws IOException, URISyntaxException {
        for (String mark : MARKS) {
            URL first = type.getResource("/" + mark);
            if (first == null || !first.toString().endsWith("/" + mark)) continue;
            String root = first.toString().substring(0, first.toString().length() - mark.length());
            Archive archive = Archive.at(root);
            FileSystem opened = null;
            List<String> files;
            try {
                Path place;
                try { place = Paths.get(first.toURI()); }
                catch (FileSystemNotFoundException closed) { place = (opened = FileSystems.newFileSystem(first.toURI(), Collections.emptyMap())).getPath("/" + mark); }
                try (Stream<Path> all = Files.walk(place.getFileSystem().getPath("/" + ROOT))) {
                    // A loader's own file system can name them without the first slash.
                    files = all.filter(Files::isRegularFile).map(file -> "/" + file.toString().replaceFirst("^/", "")).filter(Assets::plain).collect(Collectors.toList());
                }
            } finally {
                if (opened != null) opened.close();
            }
            files = files.parallelStream().filter(name -> same(archive, type, name) && (type.getResource(name + DETAILS) == null || same(archive, type, name + DETAILS)))
                .map(name -> name.substring(1)).sorted().collect(Collectors.toList());
            ByteArrayOutputStream answer = new ByteArrayOutputStream();
            Found.text(new DataOutputStream(answer), root.startsWith(here()) ? HERE + root.substring(here().length()) : root);
            Found.text(new DataOutputStream(answer), String.join("\n", files));
            return answer.toByteArray();
        }
        return new byte[0];
    }

    private static boolean same(Archive archive, Class<?> type, String name) {
        URL found = type.getResource(name);
        try { return found != null && found.toString().equals(new URL(archive.root, name.substring(1)).toString()); }
        catch (MalformedURLException unknown) { return false; }
    }

    private static Map<String, Archive> read(ClassLoader loader) throws IOException, URISyntaxException {
        if (loader != ClassLoader.getSystemClassLoader()) return null;
        Map<String, Archive> found = new HashMap<>(1 << 14);
        String platform = System.getProperty("sun.boot.class.path");
        if (platform == null) {
            if (!loader.getClass().getName().equals("jdk.internal.loader.ClassLoaders$AppClassLoader")) return null;
            for (String path : System.getProperty("java.class.path").split(File.pathSeparator)) if (!list(new File(path).toURI().toURL(), found)) return null;
            return found;
        }
        if (!loader.getClass().getName().equals("sun.misc.Launcher$AppClassLoader") || !(loader.getParent() instanceof URLClassLoader)) return null;
        for (String path : platform.split(File.pathSeparator)) if (!list(new File(path).toURI().toURL(), found)) return null;
        for (URL url : ((URLClassLoader) loader.getParent()).getURLs()) if (!list(url, found)) return null;
        // The platform holds no game files. An archive that did would answer before the class path.
        if (!found.isEmpty()) return null;
        for (URL url : ((URLClassLoader) loader).getURLs()) if (!list(url, found)) return null;
        return found;
    }

    /** Add the game files of one archive. The first archive that has a file wins. False means that it can hide others. */
    static boolean list(URL url, Map<String, Archive> found) throws IOException, URISyntaxException {
        Archive archive = new Archive(url);
        File file = archive.file;
        if (!file.exists()) return true;
        if (!file.isFile()) return false;
        byte[] directory;
        int count;
        try (RandomAccessFile in = new RandomAccessFile(file, "r")) {
            byte[] tail = new byte[(int) Math.min(in.length(), TAIL + 0xffff)];
            long start = in.length() - tail.length;
            in.seek(start);
            in.readFully(tail);
            int end = tail.length - TAIL;
            while (end >= 0 && number(tail, end, 4) != END) end--;
            if (end < 0 || end + TAIL + number(tail, end + 20, 2) != tail.length) return false;
            count = number(tail, end + 10, 2);
            int size = number(tail, end + 12, 4);
            if (count == 0xffff || size < 0 || size > start + end) return false;
            in.seek(start + end - size);
            in.readFully(directory = new byte[size]);
        }
        int at = 0;
        for (int i = 0; i < count; i++) {
            if (at + HEADER > directory.length || number(directory, at, 4) != ENTRY) return false;
            int length = number(directory, at + 28, 2), name = at + HEADER;
            if (name + length > directory.length) return false;
            if (length > ROOT.length() && directory[name] == 'a') {
                String path = new String(directory, name, length, StandardCharsets.ISO_8859_1);
                if (path.startsWith(ROOT)) found.putIfAbsent(path.endsWith("/") ? path.substring(0, length - 1) : path, archive);
            } else if (length == 20 && new String(directory, name, length, StandardCharsets.ISO_8859_1).equalsIgnoreCase("META-INF/MANIFEST.MF")
                    && linked(file)) return false;
            at = name + length + number(directory, at + 30, 2) + number(directory, at + 32, 2);
        }
        return at == directory.length;
    }

    /** An archive can add others to the class path. */
    private static boolean linked(File file) throws IOException {
        try (java.util.jar.JarFile archive = new java.util.jar.JarFile(file, false)) {
            java.util.jar.Manifest manifest = archive.getManifest();
            String path = manifest == null ? null : manifest.getMainAttributes().getValue("Class-Path");
            if (path != null) for (String name : path.trim().split("\\s+"))
                if (!name.isEmpty() && new File(file.getParentFile(), name).exists()) return true;
            return false;
        }
    }

    private static int number(byte[] bytes, int at, int size) {
        int value = 0;
        for (int i = size; i-- > 0;) value = value << 8 | bytes[at + i] & 0xff;
        return value;
    }
}
