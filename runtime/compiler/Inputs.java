package axial;

import java.io.*;
import java.nio.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.nio.charset.StandardCharsets;
import java.util.zip.*;

import net.fabricmc.tinyremapper.TinyRemapper;
import net.fabricmc.tinyremapper.TinyUtils;
import org.objectweb.asm.ClassReader;
import org.objectweb.asm.tree.ClassNode;

/** Immutable, digest-checked input bytes. Resolution never uses a game class loader. */
final class Inputs {
    record FileSpec(String path, String sha256) {}
    record Request(int java, String namespace, FileSpec client, List<FileSpec> patches,
                   List<FileSpec> libraries, FileSpec official, FileSpec mappings) {}
    record Digests(String client, List<String> patches, List<String> libraries,
                   String official, String mappings) {}
    /** Libraries are never game code, even where they share its packages. */
    record Definition(String archive, String sha256, byte[] bytes, boolean game) {}

    private static final String GAME = "net/minecraft/client/Minecraft";
    private static final int MIB = 1 << 20;
    private static final int CLASS_LIMIT = 8 * MIB;
    private long remaining = 768L * MIB;
    private int entries = 150_000;
    private final Map<String, Definition> classes = new TreeMap<>();
    private final Set<String> duplicates = new HashSet<>();
    final Digests digests;
    final Names names;
    /** Whether Minecraft's own names identify the classes in this client. */
    final boolean labelled;
    final int java;
    final String namespace;

    Inputs(Path root, Request request) throws IOException {
        java = request.java();
        if (java < 8 || java > 25) throw new IOException("JAVA_TARGET");
        namespace = Objects.requireNonNull(request.namespace());
        if (request.patches.size() + request.libraries.size() > 512) throw new IOException("ARCHIVE_LIMIT");
        List<String> dependencies = new ArrayList<>(), overlays = new ArrayList<>();
        String client = index(root, request.client, Layer.CLIENT);
        String pg = mapping(root, request.official);
        String secondary = mapping(root, request.mappings);
        names = Names.read(namespace, pg, secondary, classes.keySet());
        labelled = classes.containsKey(names.type(GAME)) && !classes.containsKey(GAME + "Applet")
            || names.needsIntermediary(classes.keySet());
        if (namespace.equals("intermediary") && names.needsIntermediary(classes.keySet()))
            intermediary(root, request.client, secondary);
        for (FileSpec patch : request.patches) overlays.add(index(root, patch, Layer.PATCH));
        for (FileSpec lib : request.libraries) dependencies.add(index(root, lib, Layer.LIBRARY));
        digests = new Digests(client, overlays, dependencies, digestOf(request.official), digestOf(request.mappings));
        Definition main = classes.get(names.type("net/minecraft/client/main/Main"));
        if (main == null) main = classes.get(GAME);
        if (main != null && new ClassReader(main.bytes).readUnsignedShort(6) > java + 44)
            throw new IOException("JAVA_TARGET");
    }

    /** Final definitions that a loader returned. They have no archives, digests or other names. */
    Inputs(int java, Map<String, byte[]> linked) {
        this.java = java;
        linked.forEach((name, bytes) -> classes.put(name, new Definition("", "", bytes, true)));
        digests = null;
        names = null;
        labelled = false;
        namespace = "linked";
    }

    // Derive Knot's definitions from the verified client. The game's writable
    // remap cache is never a compiler input. Guard still compares live bytes.
    private void intermediary(Path root, FileSpec client, String tiny) throws IOException {
        var mapping = TinyUtils.createTinyMappingProvider(new BufferedReader(new StringReader(tiny)),
            "official", "intermediary");
        var remap = TinyRemapper.newRemapper().withMappings(mapping).rebuildSourceFilenames(true)
            .threads(Math.min(2, Runtime.getRuntime().availableProcessors())).build();
        var output = new TreeMap<String, Definition>();
        try {
            remap.readInputs(root.resolve(client.path));
            remap.apply((key, data) -> {
                synchronized (output) {
                    if (data.length > CLASS_LIMIT || output.size() >= classes.size() || output.containsKey(key)
                            || !new ClassReader(data).getClassName().equals(key))
                        throw new IllegalArgumentException("INVALID_INTERMEDIARY");
                    output.put(key, new Definition(client.sha256, digest(data), data, true));
                }
            });
        } finally {
            remap.finish();
        }
        if (output.size() != classes.size()) throw new IOException("INCOMPLETE_INTERMEDIARY");
        for (var definition : output.values()) charge(definition.bytes.length);
        classes.clear();
        classes.putAll(output);
    }

    private static String digestOf(FileSpec file) { return file == null ? null : file.sha256; }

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

    private String mapping(Path root, FileSpec item) throws IOException {
        if (item == null) return null;
        byte[] source = read(root, item, 48 * MIB);
        if (source.length < 2 || source[0] != 'P' || source[1] != 'K')
            return new String(source, StandardCharsets.UTF_8);
        String member = namespace.equals("srg") ? "config/joined.tsrg" : "mappings/mappings.tiny";
        String result = null;
        int count = entryCount(source);
        if ((entries -= count) < 0) throw new IOException("ENTRY_LIMIT");
        try (var zip = new ZipInputStream(new ByteArrayInputStream(source))) {
            for (ZipEntry entry; (entry = zip.getNextEntry()) != null;) {
                if (--count < 0) throw new IOException("INVALID_ARCHIVE");
                int limit = (int) Math.min(remaining, 48 * MIB + 1);
                byte[] data = zip.readNBytes(limit);
                if (data.length == limit) throw new IOException("INPUT_LIMIT");
                charge(data.length);
                if (member.equals(entry.getName())) {
                    if (result != null) throw new IOException("DUPLICATE_MAPPING");
                    result = new String(data, StandardCharsets.UTF_8);
                }
            }
        }
        if (count != 0 || result == null) throw new IOException("INVALID_MAPPING_ARCHIVE");
        return result;
    }

    private enum Layer { CLIENT, PATCH, LIBRARY }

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

    private String index(Path root, FileSpec item, Layer layer) throws IOException {
        byte[] source = read(root, item, 192 * MIB);
        int count = entryCount(source);
        if ((entries -= count) < 0) throw new IOException("ENTRY_LIMIT");
        Set<String> entriesSeen = new HashSet<>();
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
                if (!entriesSeen.add(name)) throw new IOException("DUPLICATE_DEFINITION");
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
                var definition = new Definition(item.sha256, digest(data), data, layer != Layer.LIBRARY);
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
        if (layer != Layer.LIBRARY && selected.isEmpty()) throw new IOException("EMPTY_ARCHIVE");
        selected.forEach((name, value) -> {
            if (layer == Layer.PATCH) classes.put(name, value);
            else {
                Definition prior = classes.putIfAbsent(name, value);
                if (prior != null && !prior.sha256.equals(value.sha256)) duplicates.add(name);
            }
        });
        return item.sha256;
    }

    Set<String> types() { return classes.keySet(); }
    Definition definition(String name) { return classes.get(name); }
    boolean ambiguous(String name) { return duplicates.contains(name); }
}
