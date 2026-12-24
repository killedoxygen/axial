package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.Future;
import java.util.function.BiPredicate;
import java.util.zip.*;

/** Gives every class to the loader's own transformers and records what they return. It defines no game class. */
public final class Link {
    interface Transform { byte[] apply(String name) throws Throwable; }

    /** What a loader finds out about the archive of a class. Classes of one archive get the same object. */
    interface Origin { Object of(String name) throws Throwable; }

    /** Whether the loader gives a class with these final bytes any signers. */
    static final BiPredicate<String, byte[]> UNSIGNED = (name, bytes) -> false;

    /** Mixin made this class. A later launch can make another one with its name. */
    private static final int GENERATED = 4;

    /** Folders and archives that Axial binds to this record. Code from anywhere else could change without notice. */
    private static final List<Path> bound = new ArrayList<>();
    private final Set<String> names = new HashSet<>(), dropped = new HashSet<>(), absent = new HashSet<>();
    private final Map<String, Long> known = new HashMap<>();
    private final Map<Object, Integer> origins = new IdentityHashMap<>();
    Origin origin = name -> null;
    private final Deque<String> pending = new ArrayDeque<>();
    private final Path target = Paths.get(Table.RECORD), part = target.resolveSibling(target.getFileName() + ".part");
    private final DataOutputStream out = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(part), 1 << 20));
    private int written;
    /** Answers to questions about archives. A question with two answers has none. */
    private static final Map<String, byte[]> facts = new TreeMap<>();

    static synchronized void fact(String question, byte[] answer) {
        byte[] prior = facts.putIfAbsent(question, answer);
        if (prior != null && !Arrays.equals(prior, answer)) facts.put(question, new byte[0]);
    }

    Link() throws IOException {}

    static void bind() throws IOException {
        // Axial verified this Java itself. Loaders list it as one of their mods.
        bound.add(Paths.get(System.getProperty("java.home")).toRealPath());
        for (String root : System.getProperty("axial.sources", "").split(File.pathSeparator))
            if (!root.isEmpty()) bound.add(Paths.get(root).toRealPath());
    }

    static void requireBound(Path source) throws IOException {
        URI address = source.toUri();
        String text = address.toString();
        // An archive's file system is named after the archive. Every Java writes its address in another way.
        if (text.startsWith("jar:file:")) source = Paths.get(source.getFileSystem().toString());
        else if (text.startsWith("jar:jar:")) source = outermost(address);
        // Loaders keep what they unpack from a bound archive in memory.
        else if (!text.startsWith("file:")) return;
        Path real = source.toRealPath();
        for (Path root : bound) if (real.startsWith(root)) return;
        throw new IOException("UNBOUND_SOURCE " + real.getFileName());
    }

    /** The archive on disk around an archive that was opened inside it. Only its address names both. */
    private static Path outermost(URI address) throws IOException {
        String inner = address.getSchemeSpecificPart();
        int start = inner.indexOf("file://") + 7;
        try {
            return Paths.get(new URI("file", null, inner.substring(start, inner.indexOf("!/", start)), null));
        } catch (URISyntaxException failure) {
            throw new IOException("UNBOUND_SOURCE", failure);
        }
    }

    /** The archive or folder behind an address, or null for one that a loader made up. */
    static File file(URL source) throws MalformedURLException {
        if (source.getProtocol().equals("jar")) source = new URL(source.getFile().substring(0, source.getFile().lastIndexOf("!/")));
        if (!source.getProtocol().equals("file")) return null;
        try {
            return new File(source.toURI());
        } catch (URISyntaxException | IllegalArgumentException plain) {
            // Tweakers also add files without encoding their names.
            return new File(source.getPath());
        }
    }

    public static boolean code(String entry) {
        return entry.endsWith(".class") && !entry.startsWith("META-INF/") && !entry.endsWith("-info.class");
    }

    static String type(String entry) { return entry.substring(0, entry.length() - 6).replace('/', '.'); }

    static boolean signed(File file) throws IOException {
        try (ZipFile zip = new ZipFile(file)) {
            return zip.stream().anyMatch(entry -> entry.getName().matches("(?i)META-INF/[^/]+\\.SF"));
        }
    }

    static void archive(File file, Collection<String> into) throws IOException {
        try (ZipFile zip = new ZipFile(file)) {
            for (Enumeration<? extends ZipEntry> entries = zip.entries(); entries.hasMoreElements();) {
                String name = entries.nextElement().getName();
                if (code(name)) into.add(type(name));
            }
        }
    }

    /**
     * A class that fails here fails in the game as well, where its own error appears. No transformer sees a plain one.
     */
    void add(String name, Transform transform, boolean plain, BiPredicate<String, byte[]> signed) throws IOException {
        byte[] bytes = null;
        if (!plain) Table.get(name);
        try {
            bytes = transform.apply(name);
        } catch (Throwable failure) {
            if (failure instanceof OutOfMemoryError) throw (OutOfMemoryError) failure;
            Throwable cause = failure instanceof InvocationTargetException ? failure.getCause() : failure;
            if (!(cause instanceof ClassNotFoundException)) return;
        }
        if (!plain) Table.put(bytes, name);
        if (bytes == null || bytes.length < 10) {
            absent.add(name);
            return;
        }
        record(name, bytes, (plain ? 1 : 0) | (signed.test(name, bytes) ? 2 : 0) | (name.startsWith("org.spongepowered.asm.synthetic.") ? GENERATED : 0));
    }

    private void record(String name, byte[] bytes, int kind) throws IOException {
        CRC32 sum = new CRC32();
        sum.update(bytes);
        long mark = sum.getValue() << 24 ^ bytes.length;
        names.add(name);
        Long prior = known.putIfAbsent(name, mark);
        if (prior != null) {
            // Two layers define this name differently. The loader keeps the choice.
            if (prior != mark) dropped.add(name);
            return;
        }
        for (int i = 0; i < name.length(); i++) if (name.charAt(i) == 0 || name.charAt(i) > 255) return;
        out.writeShort(name.length());
        for (int i = 0; i < name.length(); i++) out.writeByte(name.charAt(i));
        out.writeByte(kind);
        out.writeShort(origin(name));
        out.writeInt(bytes.length);
        out.write(bytes);
        written++;
        for (String used : references(bytes)) if (!names.contains(used)) pending.add(used);
    }

    /** A number for each archive, or zero for a class that has to ask during Play. */
    private int origin(String name) {
        try {
            Object found = origin.of(name);
            if (found == null || origins.size() == Character.MAX_VALUE) return 0;
            Integer first = origins.putIfAbsent(found, origins.size() + 1);
            return first == null ? origins.size() : first;
        } catch (Throwable unknown) {
            if (unknown instanceof OutOfMemoryError) throw (OutOfMemoryError) unknown;
            return 0;
        }
    }

    private static Set<String> references(byte[] bytes) {
        Set<String> used = new HashSet<>();
        int count = unsigned(bytes, 8);
        int[] at = new int[count];
        BitSet types = new BitSet();
        int offset = 10;
        for (int i = 1; i < count; i++) {
            at[i] = offset;
            int tag = bytes[offset], size;
            switch (tag) {
                case 1: size = 3 + unsigned(bytes, offset + 1); break;
                case 7: types.set(unsigned(bytes, offset + 1)); size = 3; break;
                case 8: case 16: case 19: case 20: size = 3; break;
                case 15: size = 4; break;
                case 5: case 6: size = 9; i++; break;
                default: size = 5;
            }
            offset += size;
        }
        for (int i = types.nextSetBit(0); i >= 0; i = types.nextSetBit(i + 1)) {
            String name = new String(bytes, at[i] + 3, unsigned(bytes, at[i] + 1), StandardCharsets.UTF_8);
            if (name.isEmpty() || name.charAt(0) == '[' || name.startsWith("java/") || name.startsWith("jdk/") || name.startsWith("sun/")) continue;
            used.add(name.replace('/', '.'));
        }
        return used;
    }

    private static int unsigned(byte[] bytes, int at) { return (bytes[at] & 255) << 8 | bytes[at + 1] & 255; }

    /** MixinExtras defines some of its classes itself. A mod can bring its own copy in another package. */
    private void generated(ClassLoader game) throws IOException {
        Set<String> roots = new TreeSet<>(Collections.singleton("com.llamalad7.mixinextras"));
        for (String name : absent) if (name.contains(".sugar.impl.")) roots.add(name.substring(0, name.indexOf(".sugar.impl.")));
        for (String root : roots) try {
            Object definitions = Class.forName(root + ".utils.ClassGenUtils", true, game).getMethod("getDefinitions").invoke(null);
            for (Map.Entry<?, ?> entry : ((Map<?, ?>) definitions).entrySet())
                record(((String) entry.getKey()).replace('/', '.'), (byte[]) entry.getValue(), GENERATED);
        } catch (ReflectiveOperationException | LinkageError unused) { /* Nothing generated any. */ }
    }

    /** A transformer can name a class that only it knows how to make. The path of the loader lets it do that. */
    private void incomplete(ClassLoader game) throws IOException {
        absent.removeAll(known.keySet());
        for (Iterator<String> names = absent.iterator(); names.hasNext();) if (game.getResource(names.next().replace('.', '/') + ".class") != null) names.remove();
        out.flush();
        if (!absent.isEmpty()) try (DataInputStream in = new DataInputStream(new BufferedInputStream(Files.newInputStream(part), 1 << 20))) {
            for (int i = 0; i < written; i++) {
                byte[] name = new byte[in.readUnsignedShort()];
                in.readFully(name);
                in.skipBytes(3);
                byte[] bytes = new byte[in.readInt()];
                in.readFully(bytes);
                Set<String> missing = references(bytes);
                missing.retainAll(absent);
                if (missing.isEmpty()) continue;
                String type = new String(name, StandardCharsets.ISO_8859_1);
                // Mods name the classes of others that this game may not have.
                try (InputStream original = game.getResourceAsStream(type.replace('.', '/') + ".class")) {
                    if (original != null) missing.removeAll(references(all(original)));
                }
                if (!missing.isEmpty() && dropped.add(type)) System.err.println("Axial: " + type + " keeps its own path for " + missing);
            }
        }
    }

    private static byte[] all(InputStream in) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        byte[] part = new byte[1 << 14];
        for (int count; (count = in.read(part)) != -1;) bytes.write(part, 0, count);
        return bytes.toByteArray();
    }

    /** Which of Axial's own proofs hold for the classes in this record. */
    private static String proofs(ClassLoader game) {
        StringBuilder held = new StringBuilder();
        try {
            Field checks = Class.forName("axial.runtime.Startup", true, game).getDeclaredField("checks");
            checks.setAccessible(true);
            for (Map.Entry<?, ?> check : new TreeMap<Object, Object>((Map<?, ?>) checks.get(null)).entrySet())
                if (Boolean.TRUE.equals(((Future<?>) check.getValue()).get())) held.append(held.length() == 0 ? "" : ",").append(check.getKey());
        } catch (Exception | LinkageError absent) { /* Nothing was edited, or a proof failed. */ }
        return held.toString();
    }

    void finish(Transform transform, ClassLoader game) throws IOException {
        // Transformers generate classes that only their users name.
        for (String name; (name = pending.poll()) != null;) if (names.add(name)) add(name, transform, false, UNSIGNED);
        generated(game);
        if (Table.decisions == null) throw new IOException("NO_TRANSFORMER", Table.unknown);
        // Quilt starts Mixin with a class of its own, which it hides afterwards.
        if (Table.opened != null && names.add(Table.first)) record(Table.first, Table.opened, 0);
        incomplete(game);
        out.writeShort(0);
        out.writeInt(dropped.size());
        for (String name : dropped) out.writeUTF(name);
        out.writeInt(Table.decisions.length);
        out.write(Table.decisions);
        out.writeUTF(proofs(game));
        out.writeInt(Table.answers.length);
        out.write(Table.answers);
        facts.values().removeIf(answer -> answer.length == 0);
        out.writeInt(facts.entrySet().stream().mapToInt(fact -> fact.getKey().getBytes(StandardCharsets.UTF_8).length + fact.getValue().length + 8).sum());
        for (Map.Entry<String, byte[]> fact : facts.entrySet()) {
            Found.text(out, fact.getKey());
            out.writeInt(fact.getValue().length);
            out.write(fact.getValue());
        }
        out.close();
        new File("axial-lookups:" + target + ".lookups").exists();
        Files.move(part, target, StandardCopyOption.ATOMIC_MOVE);
    }

    /** The game never starts here. A loader can forbid an ordinary exit, and nothing may run after this. */
    static void end(Throwable failure) {
        // The game's own output can already belong to a logger.
        if (failure != null) try (PrintWriter log = new PrintWriter(Files.newBufferedWriter(Paths.get(Table.RECORD + ".log")))) {
            failure.printStackTrace(log);
        } catch (IOException | RuntimeException unavailable) { /* The exit status still tells. */ }
        int status = failure == null ? 0 : 1;
        try {
            Runtime.getRuntime().halt(status);
        } catch (SecurityException guarded) {
            try {
                Method halt = Class.forName("java.lang.Shutdown").getDeclaredMethod("halt0", int.class);
                halt.setAccessible(true);
                halt.invoke(null, status);
            } catch (ReflectiveOperationException impossible) {
                throw new IllegalStateException(impossible);
            }
        }
    }
}
