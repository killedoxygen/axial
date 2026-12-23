package axial;

import java.io.*;
import java.net.URL;
import java.security.AccessControlContext;
import java.util.*;

/**
 * The app loader of a run that writes an image. Java 17 takes a class from the class path only if the address of its
 * archive is also the path of that file, and a space becomes %20 there. This gives the platform's own app loader the same
 * archives under plain addresses. No game runs with it, and the image does not name it.
 */
public final class Origins extends ClassLoader {
    @SuppressWarnings("removal")
    public Origins(ClassLoader app) throws ReflectiveOperationException, IOException {
        super(app);
        // The last archive only brings this class. A game has no such entry on its class path.
        String[] path = System.getProperty("java.class.path").split(File.pathSeparator);
        var archives = new URL[path.length - 1];
        for (int i = 0; i < archives.length; i++) archives[i] = plain(new File(path[i]).getCanonicalFile());
        var ucp = Class.forName("jdk.internal.loader.BuiltinClassLoader").getDeclaredField("ucp");
        ucp.setAccessible(true);
        ucp.set(app, ucp.getType().getConstructor(URL[].class, AccessControlContext.class).newInstance(archives, null));
    }

    /** Some characters have a meaning in an address and keep their encoding. */
    private static URL plain(File archive) throws IOException {
        var address = archive.toURI();
        String path = address.getPath();
        return path.matches(".*[%#?].*") ? address.toURL() : new URL("file", "", path);
    }
}
