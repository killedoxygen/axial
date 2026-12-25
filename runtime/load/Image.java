package axial.load;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.zip.*;

/**
 * Loads classes without running any, for a VM that then writes them into an image. Java 17 on Windows takes the classes
 * of other loaders only this way, and only on top of an image with nothing but the classes of its own loader.
 */
public final class Image extends ClassLoader {
    private final ZipFile archive;

    private Image(ZipFile archive) {
        super(Image.class.getClassLoader());
        this.archive = archive;
    }

    public static void main(String[] args) throws IOException {
        // Both stay open, because the VM writes the image after this.
        ZipFile linked = new ZipFile(args[0]);
        ClassLoader own = Image.class.getClassLoader();
        for (String name : Files.readAllLines(Paths.get(args[1]))) load(name, own);
        load(linked, new Image(linked));
        for (String module : System.getProperty("jdk.module.path", "").split(File.pathSeparator))
            if (module.endsWith(".jar")) load(new ZipFile(module), own);
    }

    private static void load(ZipFile archive, ClassLoader loader) {
        for (ZipEntry entry : Collections.list(archive.entries())) {
            String name = entry.getName();
            if (Link.code(name)) load(Link.type(name), loader);
        }
    }

    private static void load(String name, ClassLoader loader) {
        try {
            // Asking for a member also verifies the class.
            Class.forName(name, false, loader).getDeclaredConstructors();
        } catch (ClassNotFoundException | LinkageError | SecurityException unusable) { /* The loader finds it as it always does. */ }
    }

    @Override protected Class<?> loadClass(String name, boolean resolve) throws ClassNotFoundException {
        Class<?> known = findLoadedClass(name);
        if (known != null) return known;
        ZipEntry entry = archive.getEntry(name.replace('.', '/') + ".class");
        if (entry == null) return super.loadClass(name, resolve);
        byte[] bytes = new byte[(int) entry.getSize()];
        try (DataInputStream in = new DataInputStream(archive.getInputStream(entry))) {
            in.readFully(bytes);
        } catch (IOException damaged) {
            throw new ClassNotFoundException(name, damaged);
        }
        return defineClass(name, bytes, 0, bytes.length);
    }
}
