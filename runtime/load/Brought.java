package axial.load;

import java.io.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

/**
 * Archives that a mod puts into the folder of the game while it starts. Axial looks at that folder before, so such a mod
 * can have another version of itself by the time the game loads. The table therefore has nothing of these archives, and it
 * serves the classes that their mixins change only while they are the same.
 */
final class Brought {
    private static final String QUESTION = "brought";
    private static final Path game = Paths.get("").toAbsolutePath();
    private static final Map<String, Path> known = new TreeMap<>();

    private Brought() {}

    /** The path in the folder of the game, or null for an archive that Axial or the loader looks after. */
    private static String own(Path archive) {
        try {
            Path real = archive.toRealPath(), folder = game.toRealPath();
            if (!real.startsWith(folder) || !Files.isRegularFile(real)) return null;
            String own = folder.relativize(real).toString().replace('\\', '/');
            return own.startsWith("mods/") || own.startsWith(".") ? null : own;
        } catch (IOException gone) {
            return null;
        }
    }

    static boolean is(Path archive) { return own(archive) != null; }

    static synchronized void learn(Path archive) {
        String own = own(archive);
        if (own != null) known.put(own, archive);
    }

    /** Every class in them. */
    static synchronized Set<String> classes() throws IOException {
        Set<String> all = new HashSet<>();
        for (Path archive : known.values()) Link.archive(archive.toFile(), all);
        return all;
    }

    /** Leaves out what a linking run found out about these archives, and keeps how to tell them from others. */
    static synchronized void settle(Map<String, byte[]> facts) throws IOException {
        StringBuilder all = new StringBuilder();
        for (Map.Entry<String, Path> archive : known.entrySet()) {
            all.append(mark(archive.getValue())).append(' ').append(archive.getKey()).append('\n');
            facts.keySet().removeIf(question -> question.contains(" " + archive.getValue().getFileName()));
            try (ZipFile zip = new ZipFile(archive.getValue().toFile())) {
                facts.keySet().removeIf(question -> question.startsWith(Knot.RESOURCE)
                    && zip.getEntry(question.substring(Math.max(Knot.RESOURCE.length(), question.lastIndexOf(':') + 1))) != null);
            }
        }
        if (all.length() > 0) facts.put(QUESTION, all.toString().getBytes(StandardCharsets.UTF_8));
    }

    /** Whether none of them is another one now. Some mods add themselves later, and then their mixins count as late ones. */
    static boolean same() {
        ByteBuffer all = Found.about(QUESTION);
        if (all != null) for (String line : StandardCharsets.UTF_8.decode(all).toString().split("\n")) try {
            int end = line.indexOf(' ');
            Path archive = game.resolve(line.substring(end + 1));
            if (Files.exists(archive) && !mark(archive).equals(line.substring(0, end))) return false;
        } catch (IOException unknown) {
            return false;
        }
        return true;
    }

    /** An archive ends with a list of its files and their checksums. */
    private static String mark(Path archive) throws IOException {
        try (RandomAccessFile in = new RandomAccessFile(archive.toFile(), "r")) {
            byte[] end = new byte[(int) Math.min(in.length(), 1 << 16)];
            in.seek(in.length() - end.length);
            in.readFully(end);
            CRC32 sum = new CRC32();
            sum.update(end);
            return in.length() + "-" + sum.getValue();
        }
    }
}
