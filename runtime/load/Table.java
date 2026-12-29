package axial.load;

import java.io.IOException;
import java.nio.*;
import java.nio.channels.FileChannel;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.atomic.AtomicReferenceArray;

/**
 * Linked classes in one mapped file. They serve once the transformers of this launch prove unchanged. Where only
 * preparing them can tell, the first class takes the loader's own path, which does so in the usual order.
 */
public final class Table {
    /** Where to record linked classes. A launch that has this never enters the game. */
    static final String RECORD = System.getProperty("axial.link");
    public static final int MAGIC = 0x41584c54, HEADER = Found.HEADER, FACTS = Found.FACTS;
    private static final int WAITING = 0, OPENING = 1, SETTLING = 2, SERVING = 3, CLOSED = 4;

    private static final ByteBuffer data = map(System.getProperty("axial.table"));
    private static final int mask = data == null ? 0 : data.getInt(4) - 1;
    /** What a loader knows about each archive. It asks once, and the table tells which classes share the answer. */
    private static final AtomicReferenceArray<Object> origins = new AtomicReferenceArray<>(data == null ? 0 : data.getInt(24));
    private static volatile int state = data == null && RECORD == null ? CLOSED : WAITING;
    static String first;
    /** In place of the first class while linking: the loader gave nobody that one, so the next class takes its place. */
    private static final String REFUSED = "";
    /** What the transformers decided when they started with the first class, and what they made of it. */
    static byte[] decisions, answers, opened;
    static Throwable unknown;
    /** What the plugins of Mixin load before they answer, as the loader made it. Nothing else changes it afterwards. */
    static final Map<String, byte[]> early = new ConcurrentHashMap<>();
    /** Those of them that Mixin came too late for in the run that links. */
    static final Set<String> late = ConcurrentHashMap.newKeySet();
    /** What the loaders that change nothing gave out in the run that links, each by its mark. */
    static final Map<String, Long> given = new ConcurrentHashMap<>();
    /** What the loader defined while a link asked for another class. An edit happens once, so the first result counts. */
    static final Map<String, byte[]> defined = new ConcurrentHashMap<>();
    private static volatile Set<String> opening = Collections.emptySet(), passed = Collections.emptySet();
    /** Classes of the game that the loader defined before the table opened. */
    private static final Set<String> before = ConcurrentHashMap.newKeySet();

    private Table() {}

    private static ByteBuffer map(String file) {
        if (file == null) return null;
        try (FileChannel source = FileChannel.open(Paths.get(file), StandardOpenOption.READ)) {
            ByteBuffer mapped = source.map(FileChannel.MapMode.READ_ONLY, 0, source.size());
            return mapped.getInt(0) == MAGIC && Integer.bitCount(mapped.getInt(4)) == 1 ? mapped : null;
        } catch (IOException | RuntimeException unavailable) {
            return null;
        }
    }

    static void close() { state = CLOSED; }

    static boolean serves(String name) { return state == SERVING && !Configs.late(name) && locate(name) != 0; }

    /** The loader is about to enter the game. */
    static void enter(ClassLoader game) {
        Ahead.game = game;
        if (state == SERVING) Ahead.start();
    }

    static boolean linking() { return RECORD != null; }

    /** The final definition of a class, or null for the loader's own path. */
    public static byte[] get(String name) {
        // Only a class from here asks for a helper, and it can have come before the decision.
        boolean helper = !source(name).equals(name);
        return helper || (state == SERVING ? !Configs.late(name) : state != CLOSED && (opening.contains(name) || open(name))) ? find(name, false) : null;
    }

    /** A class that no transformer sees. It needs no decision. */
    public static byte[] plain(String name) { return data == null || Configs.left(name) ? null : find(name, true); }

    /**
     * Mixin refuses to start once a class that it changes is loaded. A linked one already has the change. Some plugins
     * load a class only after Mixin has read its own, which then lets it pass without a change. Here it reads them later.
     */
    public static boolean missed(boolean loaded, String name) {
        if (loaded && linking()) late.add(name);
        return loaded && !passed.contains(name) && (state != SERVING || find(name, false) == null);
    }

    /** Only a started Mixin can generate a class that no archive has. A lookup of an optional class must not start it. */
    public static boolean changes(boolean eligible, byte[] bytes) { return eligible && !Ahead.leaves(bytes != null) && (bytes != null || state != SERVING || Decisions.prepared()); }

    private static Set<String> names(String question) {
        ByteBuffer known = Found.about(question);
        return known == null ? Collections.emptySet() : new HashSet<>(Arrays.asList(StandardCharsets.UTF_8.decode(known).toString().split("\n")));
    }

    private static boolean open(String name) {
        if (!Decisions.ready()) return false;
        boolean mine;
        synchronized (Table.class) {
            mine = state == WAITING;
            if (state == OPENING && REFUSED.equals(first)) {
                first = name;
                return false;
            }
            if (mine) {
                first = null;
                state = OPENING;
            }
        }
        try {
            if (!mine) Decisions.await();
            else if (linking()) Decisions.listen();
            else if (!Configs.others()) {
                opening = names(Learned.OPENING);
                passed = names(Learned.PASSED);
                Decisions.repeat(part(1));
            }
        } catch (ReflectiveOperationException unsupported) { /* The first class tells. */ }
        // A plugin can load this class as well, before Mixin is ready to decide about any.
        if (mine) first = name;
        return state == SERVING;
    }

    /** The loader gives nobody this class, such as a mixin. If it asked first, the next one tells what the transformers do. */
    static synchronized void refuse(String name) { if (state == OPENING && name.equals(first)) first = REFUSED; }

    /** Reports what the loader's own path returned. */
    public static byte[] put(byte[] bytes, String name) {
        if (data != null && state < SERVING && Link.game(name)) before.add(name);
        if (state == OPENING) {
            if (linking() && bytes != null && !name.equals(first)) early.put(name, bytes);
            settle(bytes, name);
        } else if (linking() && state == CLOSED && bytes != null) defined.putIfAbsent(name, bytes);
        return bytes;
    }

    private static void settle(byte[] bytes, String name) {
        synchronized (Table.class) {
            if (state != OPENING || !name.equals(first)) return;
            state = SETTLING;
        }
        // A thread that holds the locks of Mixin can come here for its next class, so nothing asks Mixin while holding this one.
        try {
            byte[] seen = Decisions.choices();
            // This class started no transformer. The next one takes the same path.
            if (seen == null) state = WAITING;
            else if (!linking() && Brought.same() && (Arrays.equals(seen, part(0)) || Configs.leave(seen, part(0)))) serve();
            else {
                if (linking()) {
                    answers = Decisions.plugins.answers();
                    decisions = seen;
                    opened = bytes;
                } else System.err.println("Axial: the mods or their transformers changed since this launch was linked");
                state = CLOSED;
            }
        } catch (ReflectiveOperationException | RuntimeException | LinkageError failure) {
            unknown = failure;
            state = CLOSED;
        }
    }

    static void serve() {
        // What another class here expects of one of them is missing there.
        if (!before.isEmpty()) Configs.leave(before);
        state = SERVING;
        Ahead.start();
        if (Boolean.getBoolean("axial.diagnostics")) System.err.println("Axial: linked classes in use");
    }

    /** What follows the classes: the decisions of the transformers and the answers of plugins. */
    private static byte[] part(int index) {
        int offset = data.getInt(8);
        for (int i = 0; i < index; i++) offset += data.getInt(12 + i * 4);
        byte[] part = new byte[data.getInt(12 + index * 4)];
        copy(offset, part);
        return part;
    }

    private static void copy(int offset, byte[] into) {
        ByteBuffer view = data.duplicate();
        ((Buffer) view).position(offset);
        view.get(into);
    }

    /** Slots hold an offset and a hash. An entry is a name, a flag for a plain class, its origin and the definition. */
    private static int locate(String name) {
        int hash = name.hashCode(), length = name.length();
        for (int slot = hash ^ hash >>> 16; ; slot++) {
            int at = HEADER + (slot & mask) * 8, entry = data.getInt(at);
            if (entry == 0) return 0;
            if (data.getInt(at + 4) != hash || data.getChar(entry) != length) continue;
            int i = 0;
            while (i < length && (data.get(entry + 2 + i) & 255) == name.charAt(i)) i++;
            if (i == length) return entry + 2 + length;
        }
    }

    private static byte[] find(String name, boolean plain) {
        int entry = locate(name);
        // A loader that transforms classes gets the others from the one that does not.
        if (entry == 0 || plain == (data.get(entry) == 0)) return null;
        byte[] bytes = new byte[data.getInt(entry + 3)];
        copy(entry + 7, bytes);
        return bytes;
    }

    /** What the loader already found out about the archive of this class, or null. */
    public static Object origin(String name) {
        int archive = archive(name);
        return archive == 0 ? null : origins.get(archive - 1);
    }

    /** Keeps what the loader found out for a class, for all classes of the same archive. */
    public static void origin(Object found, String name) {
        int archive = archive(name);
        if (archive != 0) origins.set(archive - 1, found);
    }

    /** The number of its archive, or zero for a class that has to ask. */
    private static int archive(String name) {
        int entry = state == SERVING && !(Configs.others() && Configs.late(name)) ? locate(name) : 0;
        return entry == 0 ? 0 : data.getChar(entry + 1);
    }

    /** The class whose archive describes this one. A generated class comes from no archive. */
    public static String source(String name) {
        int generated = name.indexOf("$axial$");
        return generated < 0 ? name : name.substring(0, generated);
    }
}
