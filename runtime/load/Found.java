package axial.load;

import java.io.*;
import java.nio.*;
import java.nio.channels.FileChannel;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;

/**
 * What a loader found out about archives in the run that linked them. Play has the same archives, so it gets the same
 * answers. This class stands alone: other modules of a loader get their own copy.
 */
public final class Found {
    static final int HEADER = 28, FACTS = 20;
    /** Whether every archive is one that was linked. Only Forge and NeoForge ask. */
    public static final String SAME = "same";
    /** The address before the names of the game's own files, and those names. */
    public static final String FILES = "files";
    /** The names of all files in a pack of the game or a mod, and the archive with those files. */
    static final String PACK = "pack ";
    /** The code of mods that Mixin runs with each class, and those classes. Only the compiler asks. */
    public static final String HOOKS = "hooks";
    /** The name of every property that is set. Only the compiler asks. */
    public static final String PROPERTIES = "properties";
    private static final Map<String, ByteBuffer> facts = read(System.getProperty("axial.table"));

    private Found() {}

    /** The answer to a question about an archive, or null. Everyone gets their own position. */
    public static ByteBuffer about(String question) {
        ByteBuffer fact = facts.get(question);
        return fact == null ? null : fact.duplicate();
    }

    public static String text(ByteBuffer from) {
        byte[] text = new byte[from.getInt()];
        from.get(text);
        return new String(text, StandardCharsets.UTF_8);
    }

    public static void text(DataOutputStream to, String text) throws IOException {
        byte[] bytes = text.getBytes(StandardCharsets.UTF_8);
        to.writeInt(bytes.length);
        to.write(bytes);
    }

    private static Map<String, ByteBuffer> read(String file) {
        if (file == null) return Collections.emptyMap();
        Map<String, ByteBuffer> facts = new HashMap<>();
        try (FileChannel source = FileChannel.open(Paths.get(file), StandardOpenOption.READ)) {
            ByteBuffer header = source.map(FileChannel.MapMode.READ_ONLY, 0, HEADER);
            long at = header.getInt(8);
            for (int part = 12; part < FACTS; part += 4) at += header.getInt(part);
            ByteBuffer all = source.map(FileChannel.MapMode.READ_ONLY, at, header.getInt(FACTS));
            while (all.hasRemaining()) {
                String question = text(all);
                int length = all.getInt();
                ByteBuffer fact = all.slice();
                ((Buffer) fact).limit(length);
                facts.put(question, fact);
                ((Buffer) all).position(all.position() + length);
            }
            // Of the archives that this game has in another version, nobody knows anything.
            String others = System.getProperty("axial.others");
            if (others != null) {
                facts.keySet().removeAll(Arrays.asList(SAME, FILES, "scripts"));
                facts.keySet().removeIf(question -> question.startsWith("resource ") || question.startsWith("modules "));
                for (String other : Files.readAllLines(Paths.get(others))) if (other.endsWith(".jar")) facts.keySet().removeIf(question -> question.contains(" " + other));
            }
        } catch (IOException | RuntimeException unavailable) {
            return Collections.emptyMap();
        }
        return facts;
    }
}
