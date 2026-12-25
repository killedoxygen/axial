package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.nio.file.attribute.BasicFileAttributes;
import java.util.*;
import java.util.concurrent.FutureTask;

/** Fabric and Quilt, where the loader is about to enter the game. */
public final class Knot {
    /** Kept only while every archive is one that was linked. */
    static final String RESOURCE = "resource ";
    private static final String PATCHED = "patched", NAMES = "names", FABRIC = "net.fabricmc.loader.api.", QUILT = "org.quiltmc.loader.api.";

    private static Runnable log;
    private static ByteBuffer tweaks;
    /** The patches of the game that nothing needed yet, and the classes that they change. */
    private static volatile Runnable patches;
    private static Set<String> patched;

    private Knot() {}

    /**
     * The log of the game takes long to begin, and nothing needs it while the loader finds the mods. Until then the
     * loader keeps its lines, and they come first in the log.
     */
    public static void log(Object provider, Object launcher, boolean own) {
        FutureTask<?> worker = Found.about(NAMES) == null && Found.about(Learned.OPENING) == null ? null : begin(launcher);
        Runnable start = () -> {
            try {
                for (Method setup : provider.getClass().getDeclaredMethods()) if (setup.getName().equals("setupLogHandler")) {
                    setup.setAccessible(true);
                    setup.invoke(provider, launcher, own);
                }
            } catch (InvocationTargetException failure) {
                Knot.<RuntimeException>fail(failure.getCause());
            } catch (IllegalAccessException impossible) {
                throw new IllegalStateException(impossible);
            }
        };
        if (worker == null) start.run();
        else log = () -> {
            Threads.join(worker);
            start.run();
        };
    }

    @SuppressWarnings("unchecked") private static <E extends Throwable> void fail(Throwable cause) throws E { throw (E) cause; }

    /** The loader is done, and transformers and mods follow. */
    public static void logged() {
        Runnable waiting = log;
        log = null;
        if (waiting != null) waiting.run();
    }

    private static FutureTask<?> begin(Object launcher) {
        String type = launcher.getClass().getName();
        try {
            ClassLoader game = (ClassLoader) launcher.getClass().getMethod("getTargetClassLoader").invoke(launcher);
            Method keep = Class.forName(type.substring(0, type.indexOf(".launch.")) + ".util.log.Log").getMethod("configureBuiltin", boolean.class, boolean.class);
            System.setProperty("log4j2.formatMsgNoLookups", "true");
            // The loader asks for it again and gets any error.
            FutureTask<?> worker = Threads.start("Prepare log", () -> {
                Thread.currentThread().setContextClassLoader(game);
                return Class.forName("org.apache.logging.log4j.LogManager", true, game).getMethod("getLogger", String.class).invoke(null, "FabricLoader");
            });
            keep.invoke(null, true, false);
            return worker;
        } catch (ReflectiveOperationException | RuntimeException older) {
            return null;
        }
    }

    /** Fabric reads the names of all classes and members only to learn that there are any. */
    public static boolean named() { return Found.about(NAMES) != null; }

    public static boolean named(boolean any) {
        if (any && Table.linking()) Learned.fact(NAMES, new byte[]{1});
        return any;
    }

    /** A file that Mixin reads, or null. */
    public static InputStream resource(String name) {
        ByteBuffer known = Found.about(RESOURCE + name);
        return known == null ? null : new ByteArrayInputStream(bytes(known));
    }

    public static InputStream resource(InputStream found, String name) {
        if (found == null || !Table.linking()) return found;
        try (InputStream in = found) {
            byte[] bytes = read(in);
            Learned.fact(RESOURCE + name, bytes);
            return new ByteArrayInputStream(bytes);
        } catch (IOException failure) {
            throw new UncheckedIOException(failure);
        }
    }

    /** What a mod changes about the access to the game. The loader opens the path right afterwards. */
    public static Optional<Path> tweaker(Object mod, String file) throws ReflectiveOperationException, IOException {
        Class<?> container = Class.forName(FABRIC + "ModContainer");
        Object about = container.getMethod("getMetadata").invoke(mod);
        String question = RESOURCE + "of " + Class.forName(FABRIC + "metadata.ModMetadata").getMethod("getId").invoke(about) + ":" + file;
        tweaks = Found.about(question);
        if (tweaks != null) return Optional.of(Paths.get(""));
        @SuppressWarnings("unchecked") Optional<Path> found = (Optional<Path>) container.getMethod("findPath", String.class).invoke(mod, file);
        if (found.isPresent() && Table.linking()) Learned.fact(question, Files.readAllBytes(found.get()));
        return found;
    }

    public static BufferedReader tweaker(Path file) throws IOException {
        return tweaks == null ? Files.newBufferedReader(file) : new BufferedReader(new StringReader(StandardCharsets.UTF_8.decode(tweaks).toString()));
    }

    private static byte[] bytes(ByteBuffer from) {
        byte[] bytes = new byte[from.remaining()];
        from.get(bytes);
        return bytes;
    }

    private static byte[] read(InputStream in) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        byte[] buffer = new byte[8192];
        for (int count; (count = in.read(buffer)) > 0;) bytes.write(buffer, 0, count);
        return bytes.toByteArray();
    }

    /** Whether the loader can leave the patches of the game until something asks for one of the classes. */
    public static synchronized boolean later(Object transformer, Object launcher, Object archives) {
        ByteBuffer known = Found.about(PATCHED);
        if (known == null || patched != null) return false;
        patched = new HashSet<>(Arrays.asList(StandardCharsets.UTF_8.decode(known).toString().split("\n")));
        patches = () -> {
            try {
                for (Method locate : transformer.getClass().getMethods()) if (locate.getName().equals("locateEntrypoints")) locate.invoke(transformer, launcher, archives);
            } catch (InvocationTargetException failure) {
                Knot.<RuntimeException>fail(failure.getCause());
            } catch (IllegalAccessException impossible) {
                throw new IllegalStateException(impossible);
            }
        };
        return true;
    }

    public static void patched(Map<String, byte[]> classes) {
        if (Table.linking()) Learned.fact(PATCHED, String.join("\n", new TreeSet<>(classes.keySet())).getBytes(StandardCharsets.UTF_8));
    }

    /** Whether no patch changes this class. */
    public static boolean unpatched(String name) {
        if (patches == null) return false;
        if (!patched.contains(name)) return true;
        synchronized (Knot.class) {
            if (patches != null) patches.run();
            patches = null;
        }
        return false;
    }

    public static void enter(ClassLoader game) {
        Table.enter(game);
        if (!Table.linking()) {
            open();
            return;
        }
        try {
            Link.bind();
            Object delegate = delegate(game);
            Method post = null;
            for (Method method : delegate.getClass().getDeclaredMethods())
                if (method.getName().equals("getPostMixinClassByteArray") && method.getParameterTypes()[0] == String.class) post = method;
            post.setAccessible(true);
            Method transform = post;
            boolean alone = post.getParameterTypes().length == 1;
            Set<String> names = new LinkedHashSet<>();
            mods(names);
            for (String path : System.getProperty("java.class.path").split(File.pathSeparator)) Link.archive(new File(path), names);
            Link link = new Link();
            link.origin = origin(delegate, game);
            Link.Transform bytes = name -> {
                link.original = Link.found(game, name);
                try {
                    return (byte[]) (alone ? transform.invoke(delegate, name) : transform.invoke(delegate, name, false));
                } catch (InvocationTargetException failure) {
                    throw failure.getCause();
                }
            };
            for (String name : names) link.add(name, bytes, false, Link.UNSIGNED);
            link.finish(bytes, game);
            Link.end(null);
        } catch (Throwable failure) {
            Link.end(failure);
        }
    }

    /** Fabric opens the archive of each mod when something first asks for its files, which the game is about to do for all of them. */
    private static void open() {
        if (Runtime.getRuntime().availableProcessors() < 4 || quilt()) return;
        try {
            Threads.start("Prepare archives", () -> {
                for (Object mod : loaded(FABRIC)) Class.forName(FABRIC + "ModContainer").getMethod("getRootPaths").invoke(mod);
                return null;
            });
        } catch (OutOfMemoryError unavailable) { /* Each one opens on demand. */ }
    }

    private static boolean quilt() { return Knot.class.getClassLoader().getResource("org/quiltmc/loader/api/QuiltLoader.class") != null; }

    private static Collection<?> loaded(String api) throws ReflectiveOperationException {
        Class<?> loader = Class.forName(api + (api.equals(QUILT) ? "QuiltLoader" : "FabricLoader"));
        return (Collection<?>) loader.getMethod("getAllMods").invoke(api.equals(QUILT) ? null : loader.getMethod("getInstance").invoke(null));
    }

    /** Quilt has the address of a class already when it asks. */
    private static Link.Origin origin(Object delegate, ClassLoader game) throws ReflectiveOperationException {
        for (Method method : delegate.getClass().getDeclaredMethods()) if (method.getName().equals("getMetadata") && method.getParameterTypes()[0] == String.class) {
            method.setAccessible(true);
            if (method.getParameterTypes().length == 1) return name -> method.invoke(delegate, name);
            return name -> method.invoke(delegate, name, game.getResource(name.replace('.', '/') + ".class"));
        }
        throw new NoSuchMethodException("getMetadata");
    }

    private static Object delegate(ClassLoader game) throws ReflectiveOperationException {
        for (Class<?> type = game.getClass(); type != null; type = type.getSuperclass())
            for (Field field : type.getDeclaredFields()) if (field.getType().getSimpleName().equals("KnotClassDelegate")) {
                field.setAccessible(true);
                return field.get(game);
            }
        throw new NoSuchFieldException("delegate");
    }

    private static void mods(Set<String> names) throws Exception {
        boolean quilt = quilt();
        String api = quilt ? QUILT : FABRIC;
        Class<?> container = Class.forName(api + "ModContainer");
        boolean several = Arrays.stream(container.getMethods()).anyMatch(method -> method.getName().equals("getRootPaths"));
        for (Object mod : loaded(api)) {
            Collection<?> roots = several ? (Collection<?>) container.getMethod("getRootPaths").invoke(mod)
                : Collections.singleton(container.getMethod(quilt ? "rootPath" : "getRootPath").invoke(mod));
            // Quilt keeps mods in memory and names the archive that each one came from.
            if (quilt) for (Object chain : (Collection<?>) container.getMethod("getSourcePaths").invoke(mod)) Link.requireBound((Path) ((List<?>) chain).get(0));
            for (Object root : roots) if (!root.toString().equals(System.getProperty("java.home"))) {
                if (!quilt) Link.requireBound((Path) root);
                walk((Path) root, names);
            }
        }
    }

    private static void walk(Path root, Set<String> names) throws IOException {
        if (Files.isDirectory(root)) Files.walkFileTree(root, new SimpleFileVisitor<Path>() {
            private boolean inside;

            // Quilt gives the archive of the game an entry for its root. Java 8 lists that root inside of itself.
            @Override public FileVisitResult preVisitDirectory(Path folder, BasicFileAttributes unused) {
                if (inside && folder.equals(root)) return FileVisitResult.SKIP_SUBTREE;
                inside = true;
                return FileVisitResult.CONTINUE;
            }

            @Override public FileVisitResult visitFile(Path file, BasicFileAttributes unused) {
                String name = root.relativize(file).toString().replace('\\', '/');
                if (Link.code(name)) names.add(Link.type(name));
                return FileVisitResult.CONTINUE;
            }
        });
    }
}
