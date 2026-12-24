package axial.load;

import java.io.*;
import java.lang.module.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Consumer;
import java.util.jar.Manifest;

/** ModLauncher, where one loader serves each layer of modules and only the last one transforms. */
public final class Layers {
    /** Every loader of modules, with its field for the loaders it reads from and the one for its own modules. */
    private static final Map<String, List<String>> LOADERS = Map.of(
        "cpw.mods.cl.ModuleClassLoader", List.of("parentLoaders", "resolvedRoots"),
        "net.minecraftforge.securemodules.SecureModuleClassLoader", List.of("packageToParentLoader", "ourModules"),
        "net.neoforged.fml.classloading.ModuleClassLoader", List.of("parentLoaders", "moduleInfoCache"));
    private static final String SECURE_JAR = "cpw.mods.jarhandling.SecureJar";
    private static final AtomicBoolean linking = new AtomicBoolean(Table.linking());

    private Layers() {}

    private static boolean plain(ClassLoader loader) { return LOADERS.containsKey(loader.getClass().getName()); }

    public static byte[] get(ClassLoader loader, String name) {
        if (plain(loader)) return Table.plain(name);
        Decisions.mixins = loader;
        if (linking.get() && Decisions.ready() && linking.getAndSet(false)) link(loader);
        return Table.get(name);
    }

    public static byte[] put(ClassLoader loader, byte[] bytes, String name) { return plain(loader) ? bytes : Table.put(bytes, name); }

    private static String packagesOf(Object archive, String... without) {
        try {
            return "packages " + ((Path) archive.getClass().getMethod("getPrimaryPath").invoke(archive)).getFileName() + Arrays.toString(without);
        } catch (ReflectiveOperationException | RuntimeException unknown) {
            return null;
        }
    }

    /** The packages of an archive, or null. The loader walks through all of its files to learn them. */
    public static Set<String> packages(Object archive, String... without) {
        String question = packagesOf(archive, without);
        var answer = question == null ? null : Found.about(question);
        if (answer == null) return null;
        var packages = new HashSet<String>();
        for (int i = answer.getInt(); i > 0; i--) packages.add(Found.text(answer));
        return packages;
    }

    public static void packages(Set<String> found, Object archive, String... without) throws IOException {
        String question = Table.linking() ? packagesOf(archive, without) : null;
        if (question == null) return;
        var bytes = new ByteArrayOutputStream();
        var answer = new DataOutputStream(bytes);
        answer.writeInt(found.size());
        for (String name : new TreeSet<>(found)) Found.text(answer, name);
        Link.fact(question, bytes.toByteArray());
    }

    /** What the scanner of mods needs from each of them. */
    private static void scans(ClassLoader game) throws ReflectiveOperationException, IOException {
        for (String list : List.of("net.neoforged.fml.loading.LoadingModList", "net.minecraftforge.fml.loading.LoadingModList")) try {
            Object mods = Class.forName(list, true, game).getMethod("get").invoke(null);
            for (Object info : (Collection<?>) mods.getClass().getMethod("getModFiles").invoke(mods)) {
                Object mod = info.getClass().getMethod("getFile").invoke(info);
                var bytes = new ByteArrayOutputStream();
                var types = new DataOutputStream(bytes);
                Consumer<Path> scanner = path -> {
                    try {
                        byte[] type = Outline.of(Files.readAllBytes(path));
                        types.writeInt(type.length);
                        types.write(type);
                    } catch (IOException failure) {
                        throw new UncheckedIOException(failure);
                    }
                };
                mod.getClass().getMethod("scanFile", Consumer.class).invoke(mod, scanner);
                var security = Scans.security(mod);
                Object status = security == null ? null : security.get(mod);
                var answer = new ByteArrayOutputStream();
                Found.text(new DataOutputStream(answer), status == null ? "" : status.toString());
                bytes.writeTo(answer);
                Link.fact(Scans.QUESTION + ((Path) mod.getClass().getMethod("getFilePath").invoke(mod)).getFileName(), answer.toByteArray());
            }
        } catch (ClassNotFoundException | NoSuchMethodException other) { /* Another loader, or one that scans in another way. */ }
    }

    @SuppressWarnings("unchecked")
    private static <T> T field(Class<?> type, Object owner, String name) throws ReflectiveOperationException {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return (T) field.get(owner);
    }

    private static void link(ClassLoader game) {
        try {
            Link.bind();
            Class<?> type = null;
            // Newer versions of a loader extend the class that they replace.
            for (Class<?> at = game.getClass(); at != null; at = at.getSuperclass()) if (LOADERS.containsKey(at.getName())) type = at;
            var fields = LOADERS.get(type.getName());
            var layers = new LinkedHashSet<ClassLoader>();
            var pending = new ArrayDeque<>(List.of(game));
            while (!pending.isEmpty()) {
                var loader = pending.poll();
                if (type.isInstance(loader) && layers.add(loader)) pending.addAll(new LinkedHashSet<>(Layers.<Map<String, ClassLoader>>field(type, loader, fields.get(0)).values()));
            }
            var read = Arrays.stream(type.getDeclaredMethods()).filter(method -> method.getName().equals("getClassBytes")).findFirst().orElseThrow();
            read.setAccessible(true);
            var transform = method(type, "maybeTransformClassBytes", byte[].class, String.class, String.class);
            var any = method(type, "getMaybeTransformedClassBytes", String.class, String.class);
            var link = new Link();
            for (var loader : layers) for (var own : Layers.<Map<String, ?>>field(type, loader, fields.get(1)).values()) {
                var module = own instanceof ModuleReference reference ? reference : Layers.<ModuleReference>field(own.getClass(), own, "moduleReference");
                var signatures = signatures(module);
                try (var reader = module.open()) {
                    for (var entry : entries(module, reader)) if (Link.code(entry)) link.add(Link.type(entry), name -> {
                        var bytes = own == module ? read.invoke(loader, reader, module, name) : read.invoke(null, own, name);
                        return (byte[]) transform.invoke(loader, bytes, name, null);
                    }, loader != game, (name, bytes) -> signed(signatures, name, bytes));
                }
            }
            scans(game);
            link.finish(name -> ClassLoader.getPlatformClassLoader().getResource(name.replace('.', '/') + ".class") != null ? null : (byte[]) any.invoke(game, name, null), game);
            Link.end(null);
        } catch (Throwable failure) {
            Link.end(failure);
        }
    }

    /** Nothing for a module without an archive of its own, such as one of the platform. */
    private static List<String> entries(ModuleReference module, ModuleReader reader) throws Exception {
        Object jar = jar(module);
        if (jar == null) {
            if (!module.getClass().getName().equals("net.neoforged.fml.classloading.JarContentsModuleReference")) return List.of();
            Object contents = field(module.getClass(), module, "contents");
            for (var root : (Collection<?>) Class.forName("net.neoforged.fml.jarcontents.JarContents").getMethod("getContentRoots").invoke(contents)) {
                // The folder of the game starts without this cache here, so this run took it out of another archive.
                if (!Path.of(root.toString()).getParent().getParent().endsWith(Path.of(".cache", "jij"))) Link.requireBound((Path) root);
            }
            try (var names = reader.list()) {
                return names.toList();
            }
        }
        var root = (Path) secure("getRootPath", jar);
        // A nested archive names the path that holds it, inside the file system of the outer one.
        var source = root;
        for (var files = source.getFileSystem(); files != FileSystems.getDefault(); files = source.getFileSystem()) source = switch (files.provider().getScheme()) {
            case "union" -> (Path) method(files.getClass(), "getPrimaryPath").invoke(files);
            // The platform's own names its archive. One inside another archive would not be bound under that name.
            case "jar" -> Path.of(files.toString());
            default -> (Path) method(files.getClass(), "getTarget").invoke(files);
        };
        Link.requireBound(source);
        try (var files = Files.walk(root)) {
            return files.map(file -> root.relativize(file).toString()).toList();
        }
    }

    private static Manifest signatures(ModuleReference module) throws ReflectiveOperationException {
        Object jar = jar(module);
        if (jar == null || !(boolean) secure("hasSecurityData", jar)) return null;
        try {
            return (Manifest) secure("getManifest", jar);
        } catch (NoSuchMethodException newer) {
            return (Manifest) Class.forName(SECURE_JAR + "$ModuleDataProvider").getMethod("getManifest").invoke(secure("moduleDataProvider", jar));
        }
    }

    /** This loader checks what its transformers return. A changed class has no signers, and neither has any of an archive that was remapped. */
    private static boolean signed(Manifest signatures, String name, byte[] bytes) {
        var promised = signatures == null ? null : signatures.getAttributes(name.replace('.', '/') + ".class");
        if (promised != null) try {
            for (var digest : promised.entrySet()) {
                String key = digest.getKey().toString();
                if (key.toLowerCase(Locale.ROOT).endsWith("-digest") && !Arrays.equals(Base64.getDecoder().decode((String) digest.getValue()),
                    MessageDigest.getInstance(key.substring(0, key.length() - 7)).digest(bytes))) return false;
            }
        } catch (NoSuchAlgorithmException | IllegalArgumentException unknown) { /* It can still hold. */ }
        return promised != null;
    }

    private static Object jar(ModuleReference module) throws ReflectiveOperationException {
        try {
            Object jar = field(module.getClass(), module, "jar");
            // Newer references hold only the archive's view for class loading.
            return Class.forName(SECURE_JAR).isInstance(jar) ? jar : method(jar.getClass(), "jar").invoke(jar);
        } catch (NoSuchFieldException | NoSuchMethodException other) {
            return null;
        }
    }

    private static Object secure(String name, Object jar) throws ReflectiveOperationException {
        return Class.forName(SECURE_JAR).getMethod(name).invoke(jar);
    }

    private static Method method(Class<?> type, String name, Class<?>... parameters) throws NoSuchMethodException {
        var method = type.getDeclaredMethod(name, parameters);
        method.setAccessible(true);
        return method;
    }
}
