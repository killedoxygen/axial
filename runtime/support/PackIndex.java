package axial.runtime;

import java.io.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.*;
import java.util.function.BiPredicate;
import java.util.stream.Stream;
import java.util.zip.*;

/** Only the immutable client archive is indexed. Never cache a user pack or directory. */
public final class PackIndex {
    private volatile FileSystem archive;
    private final Map<Object, Path> models = Collections.synchronizedMap(new IdentityHashMap<>());

    // One listing per live, immutable ZipFile. Drop the whole cache at the budget
    // boundary. A reopened archive is a different object, even at the same path.
    private final Map<ZipFile, List<ZipEntry>> listings = new IdentityHashMap<>();
    private static final int LIMIT = 8 << 20;
    private int used;

    synchronized Enumeration<? extends ZipEntry> entries(ZipFile file) {
        if (file.getClass() != ZipFile.class || file.size() > 32768) return file.entries();
        List<ZipEntry> known = listings.get(file);
        if (known != null) return Collections.enumeration(known);
        if (listings.size() >= 32 || used > LIMIT / 2) {
            listings.clear();
            used = 0;
        }
        int bytes = file.size() * 256;
        if (bytes > LIMIT - used) return file.entries();
        List<ZipEntry> list = new ArrayList<>(file.size());
        for (Enumeration<? extends ZipEntry> it = file.entries(); it.hasMoreElements();) {
            ZipEntry entry = it.nextElement();
            bytes += entry.getName().length() * 2;
            if (bytes > LIMIT - used || entry.getExtra() != null || entry.getComment() != null)
                return file.entries();
            list.add(entry);
        }
        used += bytes;
        listings.put(file, list);
        return Collections.enumeration(list);
    }

    // Track the exact supplier created by the vanilla archive enumeration.
    // Resource overrides, debug wrappers and other packs have distinct identities.
    public static void track(Object supplier, Path path) {
        Preparation cache = Preparation.active;
        if (cache == null || path.getFileSystem() != cache.packs.archive) return;
        path = path.toAbsolutePath();
        if (!path.startsWith("/assets/minecraft/models")) return;
        Map<Object, Path> entries = cache.packs.models;
        synchronized (entries) {
            if (entries.size() < 8192) entries.put(supplier, path);
        }
    }

    private final Map<Reader, Preparation.Key> readers = Collections.synchronizedMap(new WeakHashMap<>());

    public static void opened(BufferedReader reader, Object supplier, Object resource, Class<?> base) {
        Preparation cache = Preparation.active;
        if (cache == null || resource.getClass() != base || reader.getClass() != BufferedReader.class) return;
        Preparation.Key key = cache.packs.model(supplier);
        if (key != null) cache.packs.readers.put(reader, key);
    }

    Preparation.Key take(Reader reader) {
        return reader.getClass() == BufferedReader.class ? readers.remove(reader) : null;
    }

    private Preparation.Key model(Object supplier) {
        Path path = models.remove(supplier);
        if (path == null) return null;
        return new Preparation.Key(Preparation.Kind.MODEL, path.toString().getBytes(StandardCharsets.UTF_8));
    }

    public static Stream<Path> find(Path root, int depth, BiPredicate<Path, BasicFileAttributes> test,
                                    FileVisitOption[] options, Class<?> owner) throws IOException {
        Preparation cache = Preparation.active;
        if (cache == null || depth != Integer.MAX_VALUE || options.length != 0 || !bundled(root, owner))
            return Files.find(root, depth, test, options);
        cache.packs.archive = root.getFileSystem();
        Preparation.Key key = new Preparation.Key(Preparation.Kind.PACK,
            root.toString().getBytes(StandardCharsets.UTF_8));
        byte[] bytes = cache.get(key);
        if (bytes != null) {
            try {
                DataInputStream in = new DataInputStream(new ByteArrayInputStream(bytes));
                List<Path> paths = new ArrayList<>();
                while (in.available() > 0) {
                    String name = in.readUTF();
                    if (paths.size() >= 24000 || !valid(name)) throw new IOException();
                    paths.add(root.resolve(name));
                }
                cache.sample(key.kind, true);
                return paths.stream();
            } catch (IOException | RuntimeException invalid) {
                // Rebuild this listing from the verified archive.
            }
        }
        try (Stream<Path> files = Files.find(root, depth, test, options)) {
            Iterator<Path> entries = files.iterator();
            List<Path> paths = new ArrayList<>();
            ByteArrayOutputStream data = new ByteArrayOutputStream();
            DataOutputStream out = new DataOutputStream(data);
            while (entries.hasNext()) {
                Path path = entries.next();
                String name = root.relativize(path).toString();
                if (paths.size() >= 24000 || data.size() > 1 << 20 || !valid(name))
                    return Files.find(root, depth, test, options);
                paths.add(path);
                out.writeUTF(name);
            }
            if (!paths.isEmpty()) cache.replace(key, data.toByteArray());
            cache.sample(key.kind, false);
            return paths.stream();
        }
    }

    private static boolean valid(String name) {
        return !name.isEmpty() && name.length() <= 512 && name.charAt(0) != '/'
            && !name.contains("..") && name.indexOf('\\') < 0 && name.indexOf(':') < 0;
    }

    private static boolean bundled(Path root, Class<?> owner) {
        if (!root.isAbsolute() || !root.startsWith("/assets/minecraft")) return false;
        try {
            java.net.URI source = owner.getProtectionDomain().getCodeSource().getLocation().toURI();
            FileSystem fs = root.getFileSystem();
            if (fs.getClass().getName().equals("cpw.mods.niofs.union.UnionFileSystem")) {
                // Both the game class and its built-in asset marker must belong
                // to this exact read-only mount. Other packs get their own FS.
                return fs.isReadOnly() && Paths.get(source).getFileSystem() == fs
                    && Paths.get(owner.getResource("/assets/.mcassetsroot").toURI()).getFileSystem() == fs;
            }
            if (!fs.getClass().getName().equals("jdk.nio.zipfs.ZipFileSystem")) return false;
            String jar = root.toUri().getRawSchemeSpecificPart();
            return Paths.get(java.net.URI.create(jar.substring(0, jar.indexOf("!/")))).equals(Paths.get(source));
        } catch (Exception unavailable) {
            return false;
        }
    }
}
