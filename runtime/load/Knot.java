package axial.load;

import java.io.File;
import java.lang.reflect.*;
import java.nio.file.*;
import java.util.*;

/** Fabric and Quilt, where the loader is about to enter the game. */
public final class Knot {
    private Knot() {}

    public static void enter(ClassLoader game) {
        if (!Table.linking()) return;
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
        boolean quilt = Knot.class.getClassLoader().getResource("org/quiltmc/loader/api/QuiltLoader.class") != null;
        String api = quilt ? "org.quiltmc.loader.api." : "net.fabricmc.loader.api.";
        Class<?> loader = Class.forName(api + (quilt ? "QuiltLoader" : "FabricLoader")), container = Class.forName(api + "ModContainer");
        boolean several = Arrays.stream(container.getMethods()).anyMatch(method -> method.getName().equals("getRootPaths"));
        Object instance = quilt ? null : loader.getMethod("getInstance").invoke(null);
        for (Object mod : (Collection<?>) loader.getMethod("getAllMods").invoke(instance)) {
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

    private static void walk(Path root, Set<String> names) throws Exception {
        if (!Files.isDirectory(root)) return;
        try (java.util.stream.Stream<Path> files = Files.walk(root)) {
            for (Path file : (Iterable<Path>) files::iterator) {
                String name = root.relativize(file).toString().replace('\\', '/');
                if (Link.code(name)) names.add(Link.type(name));
            }
        }
    }
}
