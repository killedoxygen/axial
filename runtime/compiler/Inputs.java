package axial;

import java.io.*;
import java.nio.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.util.function.Predicate;
import java.util.jar.JarFile;
import java.util.zip.*;

import org.objectweb.asm.ClassReader;

/** Class files that nobody defined yet. Resolution never uses a game class loader. */
final class Inputs {
    record FileSpec(String path, String sha256) {}
    record Request(int java, FileSpec client, List<FileSpec> libraries) {}
    /** Libraries are never game code, even where they share its packages. */
    record Definition(String archive, String sha256, byte[] bytes, boolean game) {}

    private static final int MIB = 1 << 20;
    private static final int CLASS_LIMIT = 8 * MIB;
    private long remaining = 768L * MIB;
    private int entries = 150_000;
    private final Map<String, Definition> classes = new TreeMap<>();
    private final Set<String> duplicates = new HashSet<>();
    /** What the archives have for the classes that something changed. */
    private final Map<String, byte[]> originals;
    /** Where the classes are that a loader leaves to Java. */
    private final Map<String, JarFile> archives = new HashMap<>();
    final int java;

    Inputs(Path root, Request request) throws IOException {
        java = request.java();
        originals = Map.of();
        if (java < 8 || java > 25) throw new IOException("JAVA_TARGET");
        if (request.libraries.size() > 512) throw new IOException("ARCHIVE_LIMIT");
        index(root, request.client, true);
        for (FileSpec lib : request.libraries) index(root, lib, false);
        Definition main = classes.get("net/minecraft/client/main/Main");
        if (main == null) main = classes.get("net/minecraft/client/Minecraft");
        if (main != null && new ClassReader(main.bytes).readUnsignedShort(6) > java + 44)
            throw new IOException("JAVA_TARGET");
    }

    /** Final definitions that a loader returned. */
    Inputs(int java, Map<String, byte[]> linked) { this(java, linked, Map.of(), name -> true); }

    /** No original means that the loader does not tell what a class was like. */
    Inputs(int java, Map<String, byte[]> linked, Map<String, byte[]> originals, Predicate<String> game) {
        this.java = java;
        this.originals = originals;
        linked.forEach((name, bytes) -> classes.put(name, new Definition("", "", bytes, game.test(name))));
    }

    /** The first archive with a class provides it, unless the loader has one. */
    Inputs behind(List<String> files) throws IOException {
        for (String file : files) {
            var jar = new JarFile(new File(file), false, ZipFile.OPEN_READ, Runtime.Version.parse(Integer.toString(Math.max(java, 8))));
            for (var all = jar.entries(); all.hasMoreElements();) {
                String name = all.nextElement().getName();
                if (axial.load.Link.code(name)) archives.putIfAbsent(name.substring(0, name.length() - 6), jar);
            }
        }
        return this;
    }

    static String digest(byte[] bytes) {
        try {
            return HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes));
        } catch (NoSuchAlgorithmException e) {
            throw new AssertionError(e);
        }
    }

    private void charge(long size) throws IOException {
        if (size < 0 || size > remaining) throw new IOException("INPUT_LIMIT");
        remaining -= size;
    }

    private byte[] read(Path root, FileSpec item, int limit) throws IOException {
        Path path = root.resolve(item.path);
        long size = Files.size(path);
        if (size > limit) throw new IOException("INPUT_LIMIT");
        charge(size + 1);
        try (InputStream input = Files.newInputStream(path)) {
            byte[] data = input.readNBytes((int) size + 1);
            if (data.length != size || !digest(data).equals(item.sha256)) throw new IOException("DIGEST_MISMATCH");
            return data;
        }
    }

    // ZipInputStream validates each payload but accepts a truncated central directory.
    private static int entryCount(byte[] source) throws IOException {
        var bytes = ByteBuffer.wrap(source).order(ByteOrder.LITTLE_ENDIAN);
        int end = source.length - 22;
        for (int i = end; i >= Math.max(0, end-65535); i--) {
            if (bytes.getInt(i) == 0x06054b50 && bytes.getChar(i + 20) == end-i
                && bytes.getInt(i + 12) + (long) bytes.getInt(i + 16) == i)
                return bytes.getChar(i + 10);
        }
        throw new IOException("INVALID_ARCHIVE");
    }

    private void index(Path root, FileSpec item, boolean game) throws IOException {
        byte[] source = read(root, item, 192 * MIB);
        int count = entryCount(source);
        if ((entries -= count) < 0) throw new IOException("ENTRY_LIMIT");
        Map<String, byte[]> seen = new HashMap<>();
        Map<String, Integer> releases = new HashMap<>();
        Map<String, Definition> versions = new HashMap<>();
        boolean multi = false;
        Map<String, Definition> selected = new HashMap<>();
        try (var zip = new ZipInputStream(new ByteArrayInputStream(source))) {
            for (ZipEntry entry; (entry = zip.getNextEntry()) != null;) {
                if (--count < 0) throw new IOException("INVALID_ARCHIVE");
                String name = entry.getName();
                boolean isClass = name.endsWith(".class");
                int limit = isClass ? CLASS_LIMIT : 64 * MIB;
                int length = (int) Math.min(remaining, limit + 1L);
                if (length == 0) throw new IOException("INPUT_LIMIT");
                byte[] data = zip.readNBytes(length);
                if (data.length == length) throw new IOException("ENTRY_LIMIT");
                charge(data.length);
                if (name.equals("META-INF/MANIFEST.MF")) {
                    var manifest = new java.util.jar.Manifest(new ByteArrayInputStream(data));
                    multi = Boolean.parseBoolean(manifest.getMainAttributes().getValue("Multi-Release"));
                }
                if (!isClass || name.endsWith("module-info.class")) continue;
                byte[] prior = seen.putIfAbsent(name, data);
                if (prior != null) {
                    if (Arrays.equals(prior, data)) continue;
                    throw new IOException("DUPLICATE_DEFINITION");
                }
                int release = 0;
                if (name.startsWith("META-INF/versions/")) {
                    String[] parts = name.split("/", 4);
                    if (parts.length != 4) continue;
                    release = Integer.parseInt(parts[2]);
                    if (release > java || release < 9) continue;
                    name = parts[3];
                }
                String key = name.substring(0, name.length() - 6);
                if (key.isEmpty() || key.startsWith("/") || key.contains(":") || key.contains(".")
                    || key.contains("\\") || key.contains("//"))
                    throw new IOException("INVALID_CLASS_NAME");
                var reader = new ClassReader(data);
                if (!reader.getClassName().equals(key)) throw new IOException("CLASS_NAME_MISMATCH");
                var definition = new Definition(item.sha256, digest(data), data, game);
                if (release == 0) {
                    selected.put(key, definition);
                } else {
                    int previous = releases.getOrDefault(key, -1);
                    if (previous == release) throw new IOException("DUPLICATE_DEFINITION");
                    if (previous > release) continue;
                    releases.put(key, release);
                    versions.put(key, definition);
                }
            }
        }
        if (count != 0) throw new IOException("INVALID_ARCHIVE");
        if (multi) selected.putAll(versions);
        if (game && selected.isEmpty()) throw new IOException("EMPTY_ARCHIVE");
        selected.forEach((name, value) -> {
            Definition prior = classes.putIfAbsent(name, value);
            if (prior != null && !prior.sha256.equals(value.sha256)) duplicates.add(name);
        });
    }

    /** What the program itself consists of. */
    Set<String> types() { return classes.keySet(); }
    boolean ambiguous(String name) { return duplicates.contains(name); }

    Definition definition(String name) {
        var known = classes.get(name);
        byte[] bytes = known == null ? packed(name) : null;
        return bytes == null ? known : new Definition("", "", bytes, false);
    }

    private byte[] packed(String name) {
        var jar = archives.get(name);
        if (jar == null) return null;
        try (var source = jar.getInputStream(jar.getJarEntry(name + ".class"))) {
            return source.readAllBytes();
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
    }

    /** What the archive of the game has for a class, or null. */
    byte[] original(String name) { return originals.containsKey(name) ? originals.get(name) : definition(name).bytes(); }

    /** The digest of the archive that a class comes from as it is, or null when nothing defines it. */
    String archive(String name) {
        var definition = definition(name);
        if (definition == null || !definition.archive.isEmpty() || !Arrays.equals(definition.bytes, packed(name))) return definition == null ? null : definition.archive;
        try {
            return digest(Files.readAllBytes(Path.of(archives.get(name).getName())));
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
    }
}
