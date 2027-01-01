package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.function.BiPredicate;
import java.util.zip.*;

/**
 * Gives every class to the loader's own transformers and records what they return. Defines no class
 * of the game.
 */
public final class Link {
    interface Transform { byte[] apply(String name) throws Throwable; }

    /** What a loader finds out about the archive of a class. Classes of one archive get the same object. */
    interface Origin { Object of(String name) throws Throwable; }

    /** Whether the loader gives a class with these final bytes any signers. */
    static final BiPredicate<String, byte[]> UNSIGNED = (name, bytes) -> false;

    /** No transformer sees this class. */
    private static final int PLAIN = 1;
    /** Mixin made this class. A later launch can make another one with its name. */
    private static final int GENERATED = 4;
    /** Something changed this class of the game. What the archive has follows it, or nothing where the loader does not say. */
    private static final int CHANGED = 8;

    /** This class has a loader of its own. Only the compiler looks at it. */
    private static final int ASIDE = 16;

    /** Folders and archives that Axial binds to this record. Code from anywhere else could change without notice. */
    private static final List<Path> bound = new ArrayList<>();
    private final Set<String> names = new HashSet<>(), dropped = new HashSet<>(), absent = new HashSet<>();
    /** Classes that the loader refuses, such as mixins, and all that others name. */
    private final Set<String> refused = new HashSet<>(), used = new HashSet<>();
    private final Map<String, Long> known = new HashMap<>();
    private final Map<Object, Integer> origins = new IdentityHashMap<>();
    Origin origin = name -> null;
    /** What the archive has for the class that the loader transforms now. */
    byte[] original;
    private final Deque<String> pending = new ArrayDeque<>();
    private final Path target = Paths.get(Table.RECORD), part = target.resolveSibling(target.getFileName() + ".part");
    private final DataOutputStream out = new DataOutputStream(new BufferedOutputStream(Files.newOutputStream(part), 1 << 20));
    private int written;
    private final Set<String> opening = new TreeSet<>();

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
        for (Path root : bound) if (real.startsWith(root)) {
            Brought.learn(real);
            Learned.contents(real.toFile());
            return;
        }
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
        original = null;
        if (!plain) Table.get(name);
        try {
            bytes = transform.apply(name);
        } catch (Throwable failure) {
            if (failure instanceof OutOfMemoryError) throw (OutOfMemoryError) failure;
            Throwable cause = failure instanceof InvocationTargetException ? failure.getCause() : failure;
            if (!(cause instanceof ClassNotFoundException)) {
                refused.add(name);
                Table.refuse(name);
                return;
            }
        }
        if (!plain) {
            Table.put(bytes, name);
            byte[] before = Table.defined.remove(name);
            if (before != null) bytes = before;
        }
        if (bytes == null || bytes.length < 10) {
            absent.add(name);
            return;
        }
        record(name, bytes, (plain ? PLAIN : 0) | (signed.test(name, bytes) ? 2 : 0) | (name.startsWith("org.spongepowered.asm.synthetic.") ? GENERATED : 0)
            | (!plain && game(name) && !Arrays.equals(original, bytes) ? CHANGED : 0));
    }

    /** Code of a mod that decides about other classes. */
    void aside(String name, byte[] bytes) throws IOException { if (bytes != null) record(name, bytes, PLAIN | ASIDE); }

    /** Whether a class can belong to the game. Some libraries have such names too. */
    static boolean game(String name) { return name.startsWith("net.minecraft.") || name.startsWith("com.mojang."); }

    /** What the path of a loader has for a class. */
    static byte[] found(ClassLoader loader, String name) throws IOException {
        try (InputStream in = loader.getResourceAsStream(name.replace('.', '/') + ".class")) {
            return in == null ? null : all(in);
        }
    }

    static long mark(byte[] bytes) {
        CRC32 sum = new CRC32();
        sum.update(bytes);
        return sum.getValue() << 24 ^ bytes.length;
    }

    private void record(String name, byte[] bytes, int kind) throws IOException {
        long mark = mark(bytes);
        names.add(name);
        // A mod can replace an archive that is already in use. The classes from before are the ones that count.
        if ((kind & (PLAIN | ASIDE)) == PLAIN && Table.given.getOrDefault(name, mark) != mark) dropped.add(name);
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
        if ((kind & CHANGED) != 0) {
            out.writeInt(original == null ? 0 : original.length);
            if (original != null) out.write(original);
        }
        written++;
        if ((kind & ASIDE) == 0 && Arrays.equals(bytes, Table.early.get(name))) opening.add(name);
        for (String other : references(bytes)) if (used.add(other) && !names.contains(other)) pending.add(other);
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
        Set<String> found = new HashSet<>();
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
            found.add(name.replace('/', '.'));
        }
        return found;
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
        // What a transformer made for one class comes only with that class.
        while (!absent.isEmpty() && drops(game)) { /* The next one can name it. */ }
    }

    /** Whether it dropped a class that no archive has. */
    private boolean drops(ClassLoader game) throws IOException {
        boolean made = false;
        try (DataInputStream in = new DataInputStream(new BufferedInputStream(Files.newInputStream(part), 1 << 20))) {
            for (int i = 0; i < written; i++) {
                byte[] name = new byte[in.readUnsignedShort()];
                in.readFully(name);
                int kind = in.readByte();
                in.readUnsignedShort();
                byte[] bytes = new byte[in.readInt()];
                in.readFully(bytes);
                if ((kind & CHANGED) != 0) in.readFully(new byte[in.readInt()]);
                if ((kind & PLAIN) != 0) continue;
                Set<String> missing = references(bytes);
                missing.retainAll(absent);
                if (missing.isEmpty()) continue;
                String type = new String(name, StandardCharsets.ISO_8859_1);
                // Mods name the classes of others that this game may not have.
                byte[] original = found(game, type);
                if (original != null) missing.removeAll(references(original));
                if (missing.isEmpty() || !dropped.add(type)) continue;
                System.err.println("Axial: " + type + " keeps its own path for " + missing);
                if (original == null) made |= absent.add(type);
            }
        }
        return made;
    }

    private static byte[] all(InputStream in) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        byte[] part = new byte[1 << 14];
        for (int count; (count = in.read(part)) != -1;) bytes.write(part, 0, count);
        return bytes.toByteArray();
    }

    void finish(Transform transform, ClassLoader game) throws IOException {
        // Transformers generate classes that only their users name.
        for (String name; (name = pending.poll()) != null;) if (names.add(name)) add(name, transform, false, UNSIGNED);
        // Many plugins are beside their mixins, where no other code gets at them.
        used.addAll(Learned.plugins());
        for (boolean more = true; more;) {
            more = false;
            for (String name : new ArrayList<>(refused)) if (used.contains(name) && refused.remove(name)) {
                aside(name, found(game, name));
                more = true;
            }
        }
        generated(game);
        if (Table.decisions == null) throw new IOException("NO_TRANSFORMER", Table.unknown);
        // Quilt starts Mixin with a class of its own, which it hides afterwards.
        if (Table.opened != null && names.add(Table.first)) record(Table.first, Table.opened, 0);
        incomplete(game);
        dropped.addAll(Brought.classes());
        out.writeShort(0);
        out.writeInt(dropped.size());
        for (String name : dropped) out.writeUTF(name);
        out.writeInt(Table.decisions.length);
        out.write(Table.decisions);
        out.writeInt(Table.answers.length);
        out.write(Table.answers);
        Learned.files(game);
        Learned.fact(Learned.OPENING, String.join("\n", opening).getBytes(StandardCharsets.UTF_8));
        Set<String> passed = new TreeSet<>(Table.early.keySet());
        passed.removeAll(Table.late);
        Learned.fact(Learned.PASSED, String.join("\n", passed).getBytes(StandardCharsets.UTF_8));
        Learned.fact(Found.PROPERTIES, String.join("\n", new TreeSet<>(System.getProperties().stringPropertyNames())).getBytes(StandardCharsets.UTF_8));
        Learned.write(out);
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
