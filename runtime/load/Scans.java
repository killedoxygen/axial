package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.util.function.Consumer;

/**
 * Forge and NeoForge read every class of every mod at each start to learn its name, its parents and its annotations.
 * The run that links did so already and kept those parts of each class. They go through the scanner of the loader as
 * small classes. This class joins the scanner's package.
 */
final class Scans {
    static final String QUESTION = "classes ";
    private static final ThreadLocal<byte[]> next = new ThreadLocal<>();

    private Scans() {}

    /** In place of the method that finds the classes of a mod and hands each to the scanner. */
    static void scan(Object mod, Consumer<Object> scanner) throws Throwable {
        Path archive = (Path) mod.getClass().getMethod("getFilePath").invoke(mod);
        ByteBuffer known = Found.about(QUESTION + archive.getFileName());
        if (known == null) {
            try {
                mod.getClass().getMethod("scanFile", Consumer.class).invoke(mod, scanner);
            } catch (InvocationTargetException failure) {
                throw failure.getCause();
            }
            return;
        }
        String status = Found.text(known);
        try {
            while (known.hasRemaining()) {
                byte[] type = new byte[known.getInt()];
                known.get(type);
                next.set(type);
                scanner.accept(archive);
            }
        } finally {
            next.remove();
        }
        Field security = status.isEmpty() ? null : security(mod);
        if (security != null) for (Object value : security.getType().getEnumConstants()) if (value.toString().equals(status)) security.set(mod, value);
    }

    /** In place of opening one class. */
    static InputStream open(Path type, OpenOption... options) throws IOException {
        byte[] known = next.get();
        return known == null ? Files.newInputStream(type, options) : new ByteArrayInputStream(known);
    }

    /** What the loader thinks of the signature of a mod once it has read all of it. Some versions keep no such thing. */
    static Field security(Object mod) {
        for (Class<?> type = mod.getClass(); type != null; type = type.getSuperclass()) try {
            Field field = type.getDeclaredField("securityStatus");
            field.setAccessible(true);
            return field;
        } catch (NoSuchFieldException other) { /* A parent may have it. */ }
        return null;
    }
}
