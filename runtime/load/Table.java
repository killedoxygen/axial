package axial.load;

import java.io.IOException;
import java.nio.*;
import java.nio.channels.FileChannel;
import java.nio.file.*;
import java.util.Arrays;

/**
 * Linked classes in one mapped file. They serve once the transformers of this launch prove unchanged. Where only
 * preparing them can tell, the first class takes the loader's own path, which does so in the usual order.
 */
public final class Table {
    /** Where to record linked classes. A launch that has this never enters the game. */
    static final String RECORD = System.getProperty("axial.link");
    public static final int MAGIC = 0x41584c54, HEADER = 24;
    private static final int WAITING = 0, OPENING = 1, SETTLING = 2, SERVING = 3, CLOSED = 4;

    private static final ByteBuffer data = map(System.getProperty("axial.table"));
    private static final int mask = data == null ? 0 : data.getInt(4) - 1;
    private static volatile int state = data == null && RECORD == null ? CLOSED : WAITING;
    static String first;
    /** What the transformers decided when they started with the first class, and what they made of it. */
    static byte[] decisions, answers, opened;
    static Throwable unknown;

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

    static boolean linking() { return RECORD != null; }

    /** The final definition of a class, or null for the loader's own path. */
    public static byte[] get(String name) {
        return (state == SERVING ? !Configs.late(name) : state != CLOSED && open(name)) ? find(name, false) : null;
    }

    /** A class that no transformer sees. It needs no decision. */
    public static byte[] plain(String name) { return data == null ? null : find(name, true); }

    /** Mixin refuses to start once a class that it changes is loaded. A linked one already has the change. */
    public static boolean missed(boolean loaded, String name) { return loaded && (state != SERVING || find(name, false) == null); }

    /** Only a started Mixin can generate a class that no archive has. A lookup of an optional class must not start it. */
    public static boolean changes(boolean eligible, byte[] bytes) { return eligible && (bytes != null || state != SERVING || Decisions.prepared()); }

    private static boolean open(String name) {
        if (!Decisions.ready()) return false;
        boolean mine;
        synchronized (Table.class) {
            mine = state == WAITING;
            if (mine) {
                first = name;
                state = OPENING;
            }
        }
        try {
            if (!mine) Decisions.await();
            else if (linking()) Decisions.listen();
            else Decisions.repeat(part(2));
        } catch (ReflectiveOperationException unsupported) { /* The first class tells. */ }
        return state == SERVING;
    }

    /** Reports what the loader's own path returned. */
    public static byte[] put(byte[] bytes, String name) {
        if (state == OPENING) settle(bytes, name);
        return bytes;
    }

    private static void settle(byte[] bytes, String name) {
        synchronized (Table.class) {
            if (state != OPENING || !name.equals(first)) return;
            state = SETTLING;
        }
        // A thread that holds the locks of Mixin can come here for its next class, so nothing asks Mixin while holding this one.
        try {
            byte[] seen = Decisions.digest();
            // This class started no transformer. The next one takes the same path.
            if (seen == null) state = WAITING;
            else if (!linking() && Arrays.equals(seen, part(0))) serve();
            else {
                if (linking()) {
                    answers = Decisions.plugins.answers();
                    decisions = seen;
                    opened = bytes;
                } else System.err.println("Axial: the transformers changed since this launch was linked");
                state = CLOSED;
            }
        } catch (ReflectiveOperationException | RuntimeException | LinkageError failure) {
            unknown = failure;
            state = CLOSED;
        }
    }

    static void serve() {
        System.setProperty("axial.proofs", new String(part(1), java.nio.charset.StandardCharsets.US_ASCII));
        state = SERVING;
        if (Boolean.getBoolean("axial.diagnostics")) System.err.println("Axial: linked classes in use");
    }

    /** What follows the classes: the decisions of the transformers, the proofs that hold and the answers of plugins. */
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

    /** Slots hold an offset and a hash. An entry is a name, a flag for a plain class and the definition. */
    private static byte[] find(String name, boolean plain) {
        int hash = name.hashCode(), length = name.length();
        for (int slot = hash ^ hash >>> 16; ; slot++) {
            int at = HEADER + (slot & mask) * 8, entry = data.getInt(at);
            if (entry == 0) return null;
            if (data.getInt(at + 4) != hash || data.getChar(entry) != length) continue;
            int i = 0;
            while (i < length && (data.get(entry + 2 + i) & 255) == name.charAt(i)) i++;
            if (i < length) continue;
            entry += 2 + length;
            if (plain && data.get(entry) == 0) return null;
            byte[] bytes = new byte[data.getInt(entry + 1)];
            copy(entry + 5, bytes);
            return bytes;
        }
    }

    /** The class whose archive describes this one. A generated class comes from no archive. */
    public static String source(String name) {
        int generated = name.indexOf("$axial$");
        return generated < 0 ? name : name.substring(0, generated);
    }
}
