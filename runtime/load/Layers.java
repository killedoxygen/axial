package axial.load;

import java.io.*;
import java.lang.module.*;
import java.lang.reflect.*;
import java.nio.file.*;
import java.security.*;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;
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
        byte[] type = known(loader, name);
        if (type != null) Signatures.served.set(type);
        return type;
    }

    private static byte[] known(ClassLoader loader, String name) {
        if (plain(loader)) return Table.plain(name);
        if (Decisions.mixins != loader) {
            Decisions.mixins = loader;
            Table.enter(loader);
        }
        if (linking.get() && Decisions.ready() && linking.getAndSet(false)) link(loader);
        byte[] type = Table.get(name);
        if (type == null) Ahead.leaves(true);
        return type;
    }

    public static byte[] put(ClassLoader loader, byte[] bytes, String name) {
        if (!plain(loader)) return Table.put(bytes, name);
        if (Table.linking() && bytes != null) Table.given.putIfAbsent(name, Link.mark(bytes));
        return bytes;
    }

    private static String about(String question, Object archive, String... without) {
        try {
            return question + ((Path) archive.getClass().getMethod("getPrimaryPath").invoke(archive)).getFileName() + Arrays.toString(without);
        } catch (ReflectiveOperationException | RuntimeException unknown) {
            return null;
        }
    }

    /** The packages of an archive, or null. The loader walks through all of its files to learn them. */
    public static Set<String> packages(Object archive, String... without) {
        String question = about("packages ", archive, without);
        var answer = question == null ? null : Found.about(question);
        if (answer == null) {
            Unions.answered = question == null ? null : Thread.currentThread();
            return null;
        }
        var packages = new HashSet<String>();
        for (int i = answer.getInt(); i > 0; i--) packages.add(Found.text(answer));
        return packages;
    }

    public static void packages(Set<String> found, Object archive, String... without) throws IOException {
        Unions.answered = null;
        String question = Table.linking() ? about("packages ", archive, without) : null;
        if (question == null) return;
        var bytes = new ByteArrayOutputStream();
        var answer = new DataOutputStream(bytes);
        answer.writeInt(found.size());
        for (String name : new TreeSet<>(found)) Found.text(answer, name);
        Learned.fact(question, bytes.toByteArray());
    }

    /** The services that an archive offers, or null. The loader looks for their folder in each archive. */
    public static List<?> services(List<?> known, Object archive) {
        String question = known == null ? about("services ", archive) : null;
        var answer = question == null ? null : Found.about(question);
        if (answer == null) {
            Unions.answered = question == null ? null : Thread.currentThread();
            return known;
        }
        try {
            var type = Class.forName(SECURE_JAR + "$Provider", true, archive.getClass().getClassLoader()).getConstructor(String.class, List.class);
            var services = new ArrayList<Object>();
            for (int i = answer.getInt(); i > 0; i--) {
                String service = Found.text(answer);
                var names = new String[answer.getInt()];
                for (int name = 0; name < names.length; name++) names[name] = Found.text(answer);
                services.add(type.newInstance(service, List.of(names)));
            }
            return List.copyOf(services);
        } catch (ReflectiveOperationException newer) {
            return null;
        }
    }

    public static List<?> found(List<?> services, Object archive) throws IOException, ReflectiveOperationException {
        Unions.answered = null;
        String question = Table.linking() ? about("services ", archive) : null;
        if (question == null) return services;
        var bytes = new ByteArrayOutputStream();
        var answer = new DataOutputStream(bytes);
        answer.writeInt(services.size());
        for (var service : services) {
            Found.text(answer, (String) service.getClass().getMethod("serviceName").invoke(service));
            var names = (List<?>) service.getClass().getMethod("providers").invoke(service);
            answer.writeInt(names.size());
            for (var name : names) Found.text(answer, (String) name);
        }
        Learned.fact(question, bytes.toByteArray());
        return services;
    }

    @SuppressWarnings("unchecked")
    private static <T> T field(Class<?> type, Object owner, String name) throws ReflectiveOperationException {
        Field field = type.getDeclaredField(name);
        field.setAccessible(true);
        return (T) field.get(owner);
    }

    private static void link(ClassLoader game) {
        Unions.linked = true;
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
            // The loader checks the signers of a mod while it scans it, before the game asks for the first class.
            Learned.mods(game);
            for (var loader : layers) for (var own : Layers.<Map<String, ?>>field(type, loader, fields.get(1)).values()) {
                var module = own instanceof ModuleReference reference ? reference : Layers.<ModuleReference>field(own.getClass(), own, "moduleReference");
                var jar = jar(module);
                var signatures = signatures(jar);
                try (var reader = module.open()) {
                    for (var entry : entries(module, reader)) if (Link.code(entry)) link.add(Link.type(entry), name -> {
                        var bytes = own == module ? read.invoke(loader, reader, module, name) : read.invoke(null, own, name);
                        link.original = (byte[]) bytes;
                        return (byte[]) transform.invoke(loader, bytes, name, null);
                    }, loader != game, signatures == null ? Link.UNSIGNED : (name, bytes) -> keep(jar, name, signed(signatures, name, bytes)));
                }
            }
            for (var loader : layers) {
                Configuration modules = field(type, loader, "configuration");
                Learned.fact(Modules.question(modules), Modules.answer(modules));
            }
            names();
            Archives.record();
            link.finish(name -> ClassLoader.getPlatformClassLoader().getResource(name.replace('.', '/') + ".class") != null ? null : (byte[]) any.invoke(game, name, null), game);
            Link.end(null);
        } catch (Throwable failure) {
            Link.end(failure);
        }
    }

    /** The loader starts with the name of every archive on this path. */
    private static void names() throws ReflectiveOperationException, IOException {
        for (String path : System.getProperty("legacyClassPath", "").split(File.pathSeparator)) if (path.endsWith(".jar") && Files.isRegularFile(Path.of(path))) try {
            var archive = Path.of(path);
            var answer = new ByteArrayOutputStream();
            Found.text(new DataOutputStream(answer), (String) secure("name", Class.forName(SECURE_JAR).getMethod("from", Path[].class).invoke(null, (Object) new Path[]{archive})));
            Learned.fact(Names.question(archive), answer.toByteArray());
        } catch (InvocationTargetException unreadable) { /* The loader leaves this one out. */ }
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

    private static Manifest signatures(Object jar) throws ReflectiveOperationException {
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

    /** What the loader found while it scanned a mod stays its answer, whatever changes the class later. */
    private static boolean keep(Object jar, String name, boolean signed) {
        String file = name.replace('.', '/') + ".class";
        try {
            String found = Class.forName(SECURE_JAR).getMethod("getFileStatus", String.class).invoke(jar, file).toString();
            boolean asked = !found.equals("NONE");
            if (asked ? found.equals("VERIFIED") : signed) Signatures.kept.put(file, asked);
            return signed;
        } catch (ReflectiveOperationException changed) {
            throw new IllegalStateException(changed);
        }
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
