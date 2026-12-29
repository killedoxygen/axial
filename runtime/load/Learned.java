package axial.load;

import java.io.*;
import java.lang.invoke.*;
import java.lang.reflect.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.util.*;
import java.util.function.*;
import java.util.stream.*;
import java.util.zip.*;

/** What a linking run finds out about archives, mods and the game. {@link Found} answers with it during Play. */
final class Learned {
    static final String OPENING = "opening", PASSED = "passed";
    /** One of these is in the archive of every client. The older one has no other mark. */
    private static final String[] MARKS = {Contents.ROOT + ".mcassetsroot", Contents.ROOT + "minecraft/lang/en_US.lang"};
    private static final int LARGEST = 2 << 20;
    /** A question with two answers has none. */
    private static final Map<String, byte[]> facts = new TreeMap<>();
    private static int left = 128 << 20;

    private Learned() {}

    static synchronized void fact(String question, byte[] answer) {
        byte[] prior = facts.putIfAbsent(question, answer);
        if (prior != null && !Arrays.equals(prior, answer)) facts.put(question, new byte[0]);
    }

    /** The code of mods that Mixin runs with each class. */
    static synchronized Set<String> plugins() {
        Set<String> names = new HashSet<>();
        byte[] hooks = facts.get(Found.HOOKS);
        if (hooks != null) for (String line : new String(hooks, StandardCharsets.UTF_8).split("\n")) names.add(line.split(" ")[0]);
        return names;
    }

    /** Large packs have more than anyone reads at a start. What does not fit stays in its archive. */
    static synchronized void contents(File archive) throws IOException {
        if (!archive.getName().endsWith(".jar") || !archive.isFile()) return;
        TreeMap<Long, byte[]> files = new TreeMap<>();
        try (ZipFile zip = new ZipFile(archive)) {
            for (Enumeration<? extends ZipEntry> entries = zip.entries(); entries.hasMoreElements();) {
                ZipEntry entry = entries.nextElement();
                if (!entry.getName().startsWith(Contents.ROOT) || entry.isDirectory() || entry.getName().endsWith(".ogg") || entry.getSize() > Math.min(LARGEST, left)) continue;
                byte[] bytes = new byte[(int) entry.getSize()];
                try (DataInputStream in = new DataInputStream(zip.getInputStream(entry))) { in.readFully(bytes); }
                // Only the archive itself can tell which of two files with one name counts.
                if (files.put(Contents.hash(entry.getName()), bytes) != null) return;
                left -= bytes.length;
            }
        }
        if (files.isEmpty()) return;
        ByteArrayOutputStream answer = new ByteArrayOutputStream();
        DataOutputStream out = new DataOutputStream(answer);
        out.writeLong(archive.length());
        out.writeInt(files.size());
        for (long name : files.keySet()) out.writeLong(name);
        int end = 0;
        for (byte[] file : files.values()) out.writeInt(end += file.length);
        for (byte[] file : files.values()) out.write(file);
        fact(Contents.QUESTION + archive.getName(), answer.toByteArray());
    }

    /** What Forge and NeoForge ask each mod before the game starts. */
    static void mods(ClassLoader game) throws ReflectiveOperationException, IOException {
        for (String list : new String[]{"net.neoforged.fml.loading.LoadingModList", "net.minecraftforge.fml.loading.LoadingModList"}) try {
            Object mods = Class.forName(list, true, game).getMethod("get").invoke(null);
            for (Object info : (Collection<?>) mods.getClass().getMethod("getModFiles").invoke(mods)) scan(info.getClass().getMethod("getFile").invoke(info));
        } catch (ClassNotFoundException | NoSuchMethodException other) { /* Another loader, or one that scans in another way. */ }
        fact(Found.SAME, new byte[]{1});
        ByteArrayOutputStream answer = new ByteArrayOutputStream();
        try {
            Object provider = Class.forName("net.minecraftforge.fml.loading.FMLLoader", true, game).getMethod("getCoreModProvider").invoke(null);
            scripts(provider, new DataOutputStream(answer));
            fact(Scripts.QUESTION, answer.toByteArray());
        } catch (ReflectiveOperationException | RuntimeException other) { /* Another engine, or a script that failed. */ }
    }

    /** What the scanner of mods needs from one of them. */
    private static void scan(Object mod) throws ReflectiveOperationException, IOException {
        ByteArrayOutputStream bytes = new ByteArrayOutputStream(), answer = new ByteArrayOutputStream();
        DataOutputStream types = new DataOutputStream(bytes);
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
        Field security = Scans.security(mod);
        Object status = security == null ? null : security.get(mod);
        Found.text(new DataOutputStream(answer), status == null ? "" : status.toString());
        bytes.writeTo(answer);
        fact(Scans.QUESTION + ((Path) mod.getClass().getMethod("getFilePath").invoke(mod)).getFileName(), answer.toByteArray());
    }

    /** What each script changes. One that failed has to report it at each start, so nobody keeps an answer then. */
    private static void scripts(Object provider, DataOutputStream answer) throws ReflectiveOperationException, IOException {
        List<?> scripts = (List<?>) own(own(provider, "engine"), "coreMods");
        answer.writeInt(scripts.size());
        for (Object script : scripts) {
            if ((boolean) script.getClass().getMethod("hasError").invoke(script)) throw new IllegalStateException();
            List<?> changes = (List<?>) call(trusted().unreflect(script.getClass().getDeclaredMethod("buildTransformers")), script);
            Found.text(answer, Scripts.name(script));
            answer.writeInt(changes.size());
            for (Object change : changes) {
                // The engine keeps this package to itself.
                Class<?> type = change.getClass(), api = Class.forName("cpw.mods.modlauncher.api.ITransformer", true, type.getClassLoader());
                if (type.getConstructors()[0].getParameterTypes()[3] != Function.class) throw new IllegalStateException();
                Found.text(answer, type.getName());
                Found.text(answer, ((String[]) api.getMethod("labels").invoke(change))[1]);
                Collection<?> targets = (Collection<?>) api.getMethod("targets").invoke(change);
                answer.writeInt(targets.size());
                for (Object target : targets) for (String part : new String[]{"TargetType", "ClassName", "ElementName", "ElementDescriptor"})
                    Found.text(answer, target.getClass().getMethod("get" + part).invoke(target).toString());
            }
        }
    }

    /** Some modules of a loader open nothing. */
    private static MethodHandles.Lookup trusted() throws ReflectiveOperationException {
        Field all = MethodHandles.Lookup.class.getDeclaredField("IMPL_LOOKUP");
        all.setAccessible(true);
        return (MethodHandles.Lookup) all.get(null);
    }

    private static Object own(Object owner, String name) throws ReflectiveOperationException {
        return call(trusted().unreflectGetter(owner.getClass().getDeclaredField(name)), owner);
    }

    private static Object call(MethodHandle handle, Object owner) {
        try {
            return handle.invoke(owner);
        } catch (Throwable failure) {
            throw new IllegalStateException(failure);
        }
    }

    /**
     * The files of the game that this loader takes from the game's own archive. What it answers in another way, it has to
     * answer again during Play.
     */
    static void files(ClassLoader game) {
        try {
            Class<?> type = Class.forName("net.minecraft.client.main.Main", false, game);
            for (String mark : MARKS) {
                URL first = type.getResource("/" + mark);
                if (first == null || !first.toString().endsWith("/" + mark)) continue;
                URL root = new URL(first.toString().substring(0, first.toString().length() - mark.length()));
                List<String> files;
                FileSystem opened = null;
                try {
                    Path place;
                    try { place = Paths.get(first.toURI()); }
                    catch (FileSystemNotFoundException closed) { place = (opened = FileSystems.newFileSystem(first.toURI(), Collections.emptyMap())).getPath("/" + mark); }
                    // A loader's own file system can name them without the first slash.
                    try (Stream<Path> all = Files.walk(place.getFileSystem().getPath("/" + Contents.ROOT))) {
                        files = all.filter(Files::isRegularFile).map(file -> file.toString().replaceFirst("^/", "")).collect(Collectors.toList());
                    }
                } finally {
                    if (opened != null) opened.close();
                }
                files = files.parallelStream().filter(name -> same(root, type, name) && (type.getResource("/" + name + Contents.DETAILS) == null || same(root, type, name + Contents.DETAILS))).sorted().collect(Collectors.toList());
                ByteArrayOutputStream answer = new ByteArrayOutputStream();
                Found.text(new DataOutputStream(answer), Contents.here(root.toString()));
                Found.text(new DataOutputStream(answer), String.join("\n", files));
                fact(Found.FILES, answer.toByteArray());
                return;
            }
        } catch (ReflectiveOperationException | IOException | URISyntaxException | RuntimeException | LinkageError unknown) { /* The loader answers during Play. */ }
    }

    private static boolean same(URL root, Class<?> type, String name) {
        URL found = type.getResource("/" + name);
        try { return found != null && found.toString().equals(new URL(root, name).toString()); }
        catch (MalformedURLException unknown) { return false; }
    }

    static synchronized void write(DataOutputStream out) throws IOException {
        Brought.settle(facts);
        facts.values().removeIf(answer -> answer.length == 0);
        out.writeInt(facts.entrySet().stream().mapToInt(fact -> fact.getKey().getBytes(StandardCharsets.UTF_8).length + fact.getValue().length + 8).sum());
        for (Map.Entry<String, byte[]> fact : facts.entrySet()) {
            Found.text(out, fact.getKey());
            out.writeInt(fact.getValue().length);
            out.write(fact.getValue());
        }
    }
}
