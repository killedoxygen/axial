package axial.load;

import java.io.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.util.concurrent.ConcurrentHashMap;
import java.util.function.*;

/** ModLauncher before it used modules, where one loader finds the classes of every archive. */
public final class Jars {
    /** Classes of the loader that {@code Library} edits. */
    private static final String[] PARTS = {"net.minecraftforge.coremod.CoreModEngine", "net.minecraftforge.fml.loading.moddiscovery.Scanner",
        "net.minecraftforge.accesstransformer.parser.AccessTransformerList"};
    /** Packages that the loader described to Java with the first class of each. */
    private static final Set<String> packages = Collections.newSetFromMap(new ConcurrentHashMap<>());
    private static final Object NOWHERE = new Object();
    /** Java tells who signed a class only once. One that a helper could not finish keeps the answer here for the game. */
    private static final Map<String, CodeSource> signed = new ConcurrentHashMap<>();
    private static boolean started;

    private Jars() {}

    /** Nobody else serves the edited classes of the loader itself, so they join their packages before it needs them. */
    public static void enter() {
        ByteBuffer edited = Found.about("edited");
        if (edited == null) return;
        try {
            Method define = ClassLoader.class.getDeclaredMethod("defineClass", String.class, byte[].class, int.class, int.class, ProtectionDomain.class);
            define.setAccessible(true);
            ClassLoader loader = Jars.class.getClassLoader();
            for (String part : Found.text(edited).split("\n")) {
                String name = part.substring(0, part.indexOf(' '));
                byte[] type = Table.plain(name);
                define.invoke(loader, name, type, 0, type.length, Class.forName(part.substring(name.length() + 1), false, loader).getProtectionDomain());
            }
        } catch (ReflectiveOperationException | RuntimeException newer) { /* The loader takes its own. */ }
    }

    public static byte[] get(String name) {
        start();
        return Table.get(name);
    }

    public static byte[] put(byte[] bytes, String name) { return Table.put(bytes, name); }

    /** This loader also asks its transformers about a class that it does not have. */
    public static boolean leaves(byte[] found) { return Ahead.leaves(found.length > 0); }

    /** A class whose package is known, with what the loader found out about its archive. */
    public static Map.Entry<byte[], CodeSource> entry(String name, String reason) {
        byte[] type = bytes(name, reason);
        Object archive = type == null ? null : Table.origin(name);
        if (archive == null) return null;
        try {
            // Every class names its own file.
            return new AbstractMap.SimpleImmutableEntry<>(type, archive == NOWHERE ? null
                : new CodeSource(new URL((URL) archive, archive + path(name)), (CodeSigner[]) null));
        } catch (MalformedURLException unknown) {
            return null;
        }
    }

    public static byte[] bytes(String name, String reason) {
        return reason.equals("classloading") && packages.contains(group(name)) ? get(name) : null;
    }

    public static Map.Entry<byte[], CodeSource> found(Map.Entry<byte[], CodeSource> found, String name, String reason) {
        found(found.getKey(), name, reason);
        CodeSource source = found.getValue();
        if (source != null && source.getCodeSigners() != null) {
            if (Ahead.here()) signed.put(name, source);
            return found;
        }
        if (source != null && signed.containsKey(name)) return new AbstractMap.SimpleImmutableEntry<>(found.getKey(), signed.get(name));
        String file = source == null ? "" : source.getLocation().toString(), path = path(name);
        if (source == null) Table.origin(NOWHERE, name);
        else if (file.endsWith("/" + path)) try {
            Table.origin(new URL(source.getLocation(), file.substring(0, file.length() - path.length())), name);
        } catch (MalformedURLException unknown) { /* The loader describes each class. */ }
        return found;
    }

    public static byte[] found(byte[] found, String name, String reason) {
        if (reason.equals("classloading")) packages.add(group(name));
        return found;
    }

    private static String group(String name) { return name.substring(0, name.lastIndexOf('.') + 1); }

    private static String path(String name) { return name.replace('.', '/') + ".class"; }

    private static synchronized void start() {
        if (started) return;
        started = true;
        try {
            Object launcher = Class.forName("cpw.mods.modlauncher.Launcher").getField("INSTANCE").get(null), environment = call(launcher, "environment");
            // Mods can bring Mixin themselves where the loader does not.
            Decisions.mixins = ((Optional<?>) environment.getClass().getMethod("findLaunchPlugin", String.class).invoke(environment, "mixin"))
                .map(plugin -> plugin.getClass().getClassLoader()).orElse(null);
            Object loader = Decisions.field(launcher, "classLoader");
            Table.enter((ClassLoader) loader);
            if (Table.linking()) link(loader);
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
            for (URL jar : (URL[]) Decisions.field(loader, "specialJars")) {
                File file = Link.file(jar);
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
            Object transformer = Decisions.field(loader, "classTransformer");
            Method transform = null;
            for (Method method : transformer.getClass().getDeclaredMethods()) if (method.getName().equals("transform")) transform = method;
            transform.setAccessible(true);
            Function<String, ?> source = finder;
            Method last = transform;
            Link link = new Link();
            // The loader checks the signers of a class once. Transformers can still define this one, so its bytes come without that check.
            Link.Transform bytes = name -> {
                Object found = first(source.apply(path(name)));
                byte[] original = found == null ? new byte[0] : read((URL) found);
                link.original = original;
                return (byte[]) (last.getParameterTypes().length == 2 ? last.invoke(transformer, original, name) : last.invoke(transformer, original, name, "classloading"));
            };
            Map<String, String> archives = new HashMap<>();
            link.origin = name -> {
                Object found = signed.contains(name) ? null : first(source.apply(path(name)));
                return found == null ? null : archives.computeIfAbsent(found.toString().replace(path(name), ""), archive -> archive);
            };
            for (String name : names) link.add(name, bytes, false, (type, made) -> signed.contains(type));
            ClassLoader own = Jars.class.getClassLoader();
            for (String part : PARTS) {
                URL type = own.getResource(part.replace('.', '/') + ".class");
                if (type == null) continue;
                Link.requireBound(Link.file(type).toPath());
                link.add(part, name -> read(type), true, Link.UNSIGNED);
            }
            Learned.mods(own);
            link.finish(bytes, (ClassLoader) loader);
            Link.end(null);
        } catch (Throwable failure) {
            Link.end(failure);
        }
    }

    private static Object first(Object found) {
        return !(found instanceof Enumeration) ? found : ((Enumeration<?>) found).hasMoreElements() ? ((Enumeration<?>) found).nextElement() : null;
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
}
