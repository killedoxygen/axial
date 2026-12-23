package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.file.*;
import java.util.*;
import java.util.function.*;

/** ModLauncher before it used modules, where one loader finds the classes of every archive. */
public final class Jars {
    private static boolean started;

    private Jars() {}

    public static byte[] get(String name) {
        start();
        return Table.get(name);
    }

    public static byte[] put(byte[] bytes, String name) { return Table.put(bytes, name); }

    private static synchronized void start() {
        if (started) return;
        started = true;
        try {
            Object launcher = Class.forName("cpw.mods.modlauncher.Launcher").getField("INSTANCE").get(null), environment = call(launcher, "environment");
            // Mods can bring Mixin themselves where the loader does not.
            Decisions.mixins = ((Optional<?>) environment.getClass().getMethod("findLaunchPlugin", String.class).invoke(environment, "mixin"))
                .map(plugin -> plugin.getClass().getClassLoader()).orElse(null);
            if (Table.linking()) link(field(launcher, "classLoader"));
        } catch (ReflectiveOperationException unknown) {
            if (Table.linking()) Link.end(unknown);
            Table.close();
        }
    }

    private static byte[] read(URL source) throws IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream();
        try (InputStream in = source.openStream()) {
            byte[] buffer = new byte[8192];
            for (int n; (n = in.read(buffer)) >= 0;) bytes.write(buffer, 0, n);
        }
        return bytes.toByteArray();
    }

    @SuppressWarnings("unchecked")
    private static void link(Object loader) {
        try {
            Link.bind();
            // This loader checks what the archive holds, not what its transformers return.
            Set<String> names = new LinkedHashSet<>(), signed = new HashSet<>();
            for (URL jar : (URL[]) field(loader, "specialJars")) {
                File file = new File(jar.toURI());
                Link.requireBound(file.toPath());
                Link.archive(file, names);
                if (Link.signed(file)) Link.archive(file, signed);
            }
            for (Object mod : (Collection<?>) call(Class.forName("net.minecraftforge.fml.loading.FMLLoader").getMethod("getLoadingModList").invoke(null), "getModFiles")) {
                Object file = call(mod, "getFile"), locator = call(file, "getLocator");
                Path archive = (Path) call(file, "getFilePath");
                Link.requireBound(archive);
                if (Files.isRegularFile(archive) && Link.signed(archive.toFile())) Link.archive(archive.toFile(), signed);
                Consumer<Path> found = path -> {
                    String entry = path.toString().replace('\\', '/').replaceFirst("^/", "");
                    if (Link.code(entry)) names.add(Link.type(entry));
                };
                method(locator.getClass(), "scanFile", 2).invoke(locator, file, found);
            }
            Function<String, ?> finder = null;
            for (Field field : loader.getClass().getDeclaredFields()) if (field.getType() == Function.class && !field.getName().equals("manifestFinder")) {
                field.setAccessible(true);
                finder = (Function<String, ?>) field.get(loader);
            }
            Object transformer = field(loader, "classTransformer");
            Method transform = null;
            for (Method method : transformer.getClass().getDeclaredMethods()) if (method.getName().equals("transform")) transform = method;
            transform.setAccessible(true);
            Function<String, ?> source = finder;
            Method last = transform;
            // The loader checks the signers of a class once. Transformers can still define this one, so its bytes come without that check.
            Link.Transform bytes = name -> {
                Object found = source.apply(name.replace('.', '/') + ".class");
                if (found instanceof Enumeration) found = ((Enumeration<?>) found).hasMoreElements() ? ((Enumeration<?>) found).nextElement() : null;
                byte[] original = found == null ? new byte[0] : read((URL) found);
                return (byte[]) (last.getParameterTypes().length == 2 ? last.invoke(transformer, original, name) : last.invoke(transformer, original, name, "classloading"));
            };
            Link link = new Link();
            for (String name : names) link.add(name, bytes, false, (type, made) -> signed.contains(type));
            link.finish(bytes, (ClassLoader) loader);
            Link.end(null);
        } catch (Throwable failure) {
            Link.end(failure);
        }
    }

    private static Object call(Object owner, String name) throws ReflectiveOperationException { return method(owner.getClass(), name, 0).invoke(owner); }

    private static Method method(Class<?> type, String name, int parameters) throws NoSuchMethodException {
        for (Class<?> at = type; at != null; at = at.getSuperclass())
            for (Method method : at.getDeclaredMethods()) if (method.getName().equals(name) && method.getParameterTypes().length == parameters && !method.isBridge()) {
                method.setAccessible(true);
                return method;
            }
        throw new NoSuchMethodException(name);
    }

    private static Object field(Object owner, String name) throws ReflectiveOperationException {
        Field field = owner.getClass().getDeclaredField(name);
        field.setAccessible(true);
        return field.get(owner);
    }
}
