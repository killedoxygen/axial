package axial;

import axial.load.*;
import java.io.*;
import java.lang.module.*;
import java.net.*;
import java.nio.charset.StandardCharsets;
import java.nio.file.*;
import java.security.*;
import java.security.cert.*;
import java.util.*;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.LockSupport;
import java.util.function.*;
import java.util.jar.*;
import java.util.logging.Logger;
import java.util.zip.*;
import net.minecraft.launchwrapper.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;
import org.objectweb.asm.tree.analysis.*;

import static org.objectweb.asm.Opcodes.*;

/** Links a small game, serves what that recorded, and changes what the record depends on. */
final class TestLoading {
    private static final String WRAPPER = "net/minecraft/launchwrapper/", GAME = "game.";
    private final Path folder;

    private TestLoading(Path folder) { this.folder = folder; }

    static void verify(Path parent) throws Exception {
        var test = new TestLoading(Files.createDirectory(parent.resolve("loading").toAbsolutePath()).toRealPath());
        test.archives();
        test.records();
        test.signers();
        test.generated();
        test.accessors();
        test.sound();
        test.library();
        test.modules();
        test.image();
        test.origins();
        test.wrapper();
        test.newer();
    }

    // What follows runs inside the small game.

    /** A transformer that logs what it sees. */
    public static class Rename implements IClassTransformer {
        static final Logger log = Logger.getLogger("seen");

        String from() { return "original"; }
        String to() { return "modified"; }

        @Override public byte[] transform(String name, String transformed, byte[] bytes) {
            if (bytes == null || !name.startsWith(GAME)) return bytes;
            log.info(name);
            return new String(bytes, StandardCharsets.ISO_8859_1).replace(from(), to()).getBytes(StandardCharsets.ISO_8859_1);
        }
    }

    public static final class Later extends Rename {
        @Override String from() { return "modified"; }
        @Override String to() { return "repeated"; }
    }

    /** Starts the small game: its archive, a folder, transformers before the game and one after it began. */
    public static final class Start {
        public static void main(String[] args) throws Exception {
            var seen = new AtomicInteger();
            Rename.log.setFilter(record -> seen.incrementAndGet() < 0);
            var loader = new LaunchClassLoader(new URL[]{Path.of(args[0]).toUri().toURL()});
            loader.addClassLoaderExclusion("axial.");
            for (String name : args[2].split(",")) loader.registerTransformer(name);
            if (System.getProperty("axial.link") != null) look(Path.of(args[1]));
            Wrapper.enter(loader);
            if (args.length > 3) loader.registerTransformer(args[3]);
            for (String name : List.of("First", "Second", "Third"))
                System.out.print(loader.loadClass(GAME + name).getMethod("name").invoke(null) + " ");
            if (!Table.missed(true, GAME + "Unknown") || Table.missed(false, GAME + "Unknown")) throw new AssertionError();
            System.out.println(seen + (Table.missed(true, GAME + "First") ? " original" : " linked"));
        }

        private static void look(Path folder) throws Exception {
            new File(folder.toFile(), "absent").exists();
            Files.exists(folder.resolve("missing"));
            Files.write(folder.resolve("written"), new byte[0]);
            Files.write(folder.resolve("read"), new byte[0]);
            Files.readAllBytes(folder.resolve("read"));
            Files.exists(folder.resolve("read"));
            folder.resolve("listed").toFile().list();
            try (var files = Files.newDirectoryStream(folder.resolve("walked"))) {
                files.forEach(file -> {});
            }
            try (var watcher = FileSystems.getDefault().newWatchService()) {
                folder.resolve("watched").register(watcher, StandardWatchEventKinds.ENTRY_MODIFY);
            }
            System.out.println(UUID.randomUUID() + " " + UUID.randomUUID());
            System.out.flush();
        }
    }

    /** Makes two layers of modules and prints what each module reads. */
    public static final class Modular {
        public static void main(String[] args) throws Exception {
            var facts = new LinkedHashMap<String, byte[]>();
            var layers = new ArrayList<>(List.of(ModuleLayer.boot().configuration()));
            var text = new StringBuilder();
            for (int at = 0; at < 2; at++) {
                var passes = Set.of(ModuleDescriptor.Requires.Modifier.TRANSITIVE);
                var found = new HashMap<String, ModuleReference>();
                for (var module : List.of(ModuleDescriptor.newAutomaticModule("mod" + at), ModuleDescriptor.newAutomaticModule("other" + at),
                    ModuleDescriptor.newModule("reads" + at).requires("mod" + at), ModuleDescriptor.newModule("alone" + at).requires("java.logging"),
                    ModuleDescriptor.newModule("passes" + at).requires(passes, "java.sql").requires(passes, "alone" + Math.max(0, at - 1)), ModuleDescriptor.newModule("asks" + at).requires("passes" + at)))
                    found.put(module.build().name(), new ModuleReference(module.build(), null) {
                        @Override public ModuleReader open() { throw new UnsupportedOperationException(); }
                    });
                var finder = new ModuleFinder() {
                    @Override public Optional<ModuleReference> find(String name) { return Optional.ofNullable(found.get(name)); }
                    @Override public Set<ModuleReference> findAll() { return Set.copyOf(found.values()); }
                };
                var layer = Modules.resolveAndBind(finder, List.of(layers.get(at)), ModuleFinder.of(), found.keySet());
                layers.add(layer);
                for (var module : new TreeMap<>(layer.modules().stream().collect(java.util.stream.Collectors.toMap(ResolvedModule::name, module -> module))).values())
                    text.append(module.name()).append(new TreeSet<>(module.reads().stream().map(read -> layers.indexOf(read.configuration()) + read.name()).toList())).append(layer.findModule(module.name()).get() == module).append(' ');
                facts.put(Modules.question(layer), Modules.answer(layer));
            }
            var bytes = new ByteArrayOutputStream();
            var out = new DataOutputStream(bytes);
            for (var fact : facts.entrySet()) {
                Found.text(out, fact.getKey());
                out.writeInt(fact.getValue().length);
                out.write(fact.getValue());
            }
            if (args.length > 0) try (var table = new DataOutputStream(Files.newOutputStream(Path.of(args[0])))) {
                for (int value : new int[]{Table.MAGIC, 1, Table.HEADER, 0, 0, bytes.size(), 0}) table.writeInt(value);
                bytes.writeTo(table);
            }
            // Java makes a set for each module. The answer has every set once.
            var last = layers.get(2);
            System.out.println(text + (last.findModule("mod1").get().reads() == last.findModule("other1").get().reads() ? "kept" : "java"));
        }
    }

    /** A loader that fails and leaves a thread behind. */
    public static final class Fail {
        public static void main(String[] args) {
            new Thread(LockSupport::park).start();
            throw new IllegalStateException();
        }
    }

    /** Edits a loader in a Java that orders its maps in another way. */
    public static final class Edit {
        public static void main(String[] args) throws Exception {
            System.out.print(Arrays.hashCode(Loaders.patch(Files.readAllBytes(Path.of(args[0])))));
        }
    }

    // What follows runs in the test.

    private static byte[] game(String name) {
        var type = new ClassWriter(0);
        type.visit(V1_8, ACC_PUBLIC, (GAME + name).replace('.', '/'), null, "java/lang/Object", null);
        var method = type.visitMethod(ACC_PUBLIC | ACC_STATIC, "name", "()Ljava/lang/String;", null, null);
        method.visitCode();
        method.visitLdcInsn("original");
        method.visitInsn(ARETURN);
        method.visitMaxs(1, 0);
        method.visitEnd();
        return type.toByteArray();
    }

    private static byte[] zip(Map<String, byte[]> entries) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var entry : entries.entrySet()) {
                zip.putNextEntry(new ZipEntry(entry.getKey()));
                zip.write(entry.getValue());
            }
        }
        return bytes.toByteArray();
    }

    private static Map<String, byte[]> entries(byte[] archive) throws IOException {
        var entries = new LinkedHashMap<String, byte[]>();
        try (var zip = new ZipInputStream(new ByteArrayInputStream(archive))) {
            for (ZipEntry entry; (entry = zip.getNextEntry()) != null;) entries.put(entry.getName(), zip.readAllBytes());
        }
        return entries;
    }

    private static byte[] archive(Class<?> member) throws Exception {
        return Files.readAllBytes(Path.of(member.getProtectionDomain().getCodeSource().getLocation().toURI()));
    }

    private interface Action { void run() throws Exception; }

    private static void refused(String code, Action action) throws Exception {
        try {
            action.run();
        } catch (IOException refusal) {
            assert code.equals(refusal.getMessage()) : refusal;
            return;
        }
        throw new AssertionError("accepted " + code);
    }

    private static byte[] type(int version, String name, Consumer<ClassNode> body) {
        var node = new ClassNode();
        node.visit(version, ACC_PUBLIC, name, null, "java/lang/Object", null);
        body.accept(node);
        var writer = new ClassWriter(ClassWriter.COMPUTE_MAXS);
        node.accept(writer);
        return writer.toByteArray();
    }

    /** Every edited loader stays valid, gets its helpers and loses its signature. */
    private void archives() throws Exception {
        for (var loader : List.of(LaunchClassLoader.class, cpw.mods.modlauncher.ClassTransformer.class, net.neoforged.fml.classloading.ModuleClassLoader.class,
            net.fabricmc.loader.impl.launch.knot.Knot.class)) {
            var original = entries(archive(loader));
            var manifest = new Manifest(new ByteArrayInputStream(original.getOrDefault(JarFile.MANIFEST_NAME, new byte[0])));
            manifest.getMainAttributes().put(Attributes.Name.MANIFEST_VERSION, "1.0");
            var digest = new Attributes();
            digest.putValue("SHA-256-Digest", "AAAA");
            manifest.getEntries().put("some.class", digest);
            var bytes = new ByteArrayOutputStream();
            manifest.write(bytes);
            original.put(JarFile.MANIFEST_NAME, bytes.toByteArray());
            original.put("META-INF/OWNER.SF", new byte[1]);
            original.put("META-INF/OWNER.RSA", new byte[1]);
            var patched = entries(Loaders.patch(zip(original)));
            assert patched.keySet().stream().noneMatch(name -> name.matches("META-INF/OWNER.*"));
            assert !new String(patched.get(JarFile.MANIFEST_NAME), StandardCharsets.UTF_8).contains("Digest");
            int edited = 0;
            for (var entry : patched.entrySet()) {
                String name = entry.getKey();
                if (name.startsWith("axial/load/") || name.equals(JarFile.MANIFEST_NAME) || Arrays.equals(entry.getValue(), original.get(name))) continue;
                edited++;
                var node = new ClassNode();
                new ClassReader(entry.getValue()).accept(node, 0);
                for (var method : node.methods) {
                    new Analyzer<>(new BasicVerifier()).analyze(node.name, method);
                    // Two threads could wait for each other in it.
                    assert !method.name.equals("isClassLoaded") || Arrays.stream(method.instructions.toArray()).noneMatch(code -> code.getOpcode() == MONITORENTER) : node.name;
                }
            }
            assert edited == Map.of("LaunchClassLoader", 2, "ClassTransformer", 2, "ModuleClassLoader", 2, "Knot", 7).get(loader.getSimpleName()) : loader + " " + edited;
            assert patched.containsKey("axial/load/Table.class") && patched.containsKey("axial/load/Decisions.class");
            // Forge reads every class next to LaunchWrapper with a library from the time of Java 7.
            if (loader == LaunchClassLoader.class) for (var entry : patched.entrySet())
                assert !entry.getKey().endsWith(".class") || entry.getValue()[7] <= V1_7 : entry.getKey();
            refused("UNSUPPORTED_LOADER", () -> Loaders.patch(zip(patched)));
        }
        refused("UNSUPPORTED_LOADER", () -> Loaders.patch(zip(Map.of("game/First.class", game("First")))));
    }

    /** One record as the loader's side writes it. */
    private Path record(String file, List<Integer> kinds, byte[]... classes) throws IOException {
        Path record = folder.resolve(file);
        try (var out = new DataOutputStream(Files.newOutputStream(record))) {
            for (int i = 0; i < classes.length; i++) {
                byte[] bytes = classes[i];
                String name = new ClassReader(bytes).getClassName().replace('/', '.');
                out.writeShort(name.length());
                out.writeBytes(name);
                out.writeByte(kinds.get(i));
                out.writeShort(0);
                out.writeInt(bytes.length);
                out.write(bytes);
            }
            out.writeShort(0);
            out.writeInt(0);
            out.writeInt(4);
            out.writeInt(0);
            out.writeInt(0);
            out.writeInt(0);
        }
        return record;
    }

    private void table(Path record, Path table) throws IOException {
        System.setProperty("axial.java", String.valueOf(Runtime.version().feature()));
        try {
            Linked.table(record, table, List.of());
        } finally {
            System.clearProperty("axial.java");
        }
    }

    private void records() throws Exception {
        byte[] own;
        try (var in = TestLoading.class.getResourceAsStream("TestLoading.class")) {
            own = in.readAllBytes();
        }
        for (int kind : new int[]{0, 2}) {
            Path table = folder.resolve("lambda" + kind);
            table(record("record" + kind, List.of(kind), own), table);
            var classes = Linked.read(table);
            // The loader checks the bytes of a signed class again.
            assert classes.size() > 1 == (kind == 0) && Arrays.equals(classes.get("axial/TestLoading"), own) == (kind == 2) : classes.keySet();
        }
        var promised = new Attributes();
        promised.putValue("SHA-256-Digest", Base64.getEncoder().encodeToString(MessageDigest.getInstance("SHA-256").digest(own)));
        var signatures = new Manifest();
        signatures.getEntries().put("axial/TestLoading.class", promised);
        var signed = Layers.class.getDeclaredMethod("signed", Manifest.class, String.class, byte[].class);
        signed.setAccessible(true);
        assert (boolean) signed.invoke(null, signatures, "axial.TestLoading", own);
        assert !(boolean) signed.invoke(null, signatures, "axial.TestLoading", new byte[1]) && !(boolean) signed.invoke(null, signatures, "axial.Other", own);
    }

    /** A helper asks first who signed a class and then cannot define it. Java does not tell the game again. */
    private void signers() throws Exception {
        var path = new CertPath("X.509") {
            @Override public Iterator<String> getEncodings() { return Collections.emptyIterator(); }
            @Override public byte[] getEncoded() { return new byte[0]; }
            @Override public byte[] getEncoded(String encoding) { return getEncoded(); }
            @Override public List<java.security.cert.Certificate> getCertificates() { return List.of(); }
        };
        var place = folder.toUri().toURL();
        var first = Map.entry(new byte[0], new CodeSource(place, new CodeSigner[]{new CodeSigner(path, null)}));
        var second = Map.entry(new byte[1], new CodeSource(place, (CodeSigner[]) null));
        var here = Class.forName("axial.load.Ahead").getDeclaredField("here");
        here.setAccessible(true);
        @SuppressWarnings("unchecked") var helper = (ThreadLocal<Boolean>) here.get(null);
        assert Jars.found(second, "game.Signed", "classloading") == second;
        helper.set(true);
        assert Jars.found(first, "game.Signed", "classloading") == first;
        helper.remove();
        var found = Jars.found(second, "game.Signed", "classloading");
        assert found.getKey() == second.getKey() && found.getValue() == first.getValue();
        assert Jars.found(second, "game.Other", "classloading") == second;
    }

    /** Mixin numbers its own classes anew in every launch, so a linked one must not take such a name. */
    private void generated() throws Exception {
        String made = "org/spongepowered/asm/synthetic/args/Args$1", kept = made + "$axial$linked";
        Path table = folder.resolve("generated-table");
        table(record("generated", List.of(4, 2, 0), type(V1_8, made, node -> {}), type(V1_8, "game/User", node -> {
            var code = node.visitMethod(ACC_STATIC, "make", "()L" + made + ";", null, null);
            code.visitTypeInsn(NEW, made);
            code.visitInsn(ARETURN);
        }), type(V1_8, "game/Other", node -> {})), table);
        var classes = Linked.read(table);
        assert classes.keySet().equals(Set.of(kept, "game/User", "game/Other")) : classes.keySet();
        var user = new ClassNode();
        new ClassReader(classes.get("game/User")).accept(user, 0);
        assert user.methods.get(0).desc.equals("()L" + kept + ";") && ((TypeInsnNode) user.methods.get(0).instructions.getFirst()).desc.equals(kept);
        assert new ClassReader(classes.get(kept)).getClassName().equals(kept);
    }

    /** Mixin also names some methods anew in every launch. The class that calls one stays with the class that has it. */
    private void accessors() throws Exception {
        String method = "getMap$mod_$md$1690ce$1";
        byte[] accessor = type(V17, "mod/Accessor", node -> {
            node.access |= ACC_INTERFACE | ACC_ABSTRACT;
            var code = node.visitMethod(ACC_PUBLIC | ACC_STATIC, "getMap", "()V", null, null);
            code.visitMethodInsn(INVOKESTATIC, "game/Target", method, "()V", false);
            code.visitInsn(RETURN);
        }), target = type(V17, "game/Target", node -> node.visitMethod(ACC_PUBLIC | ACC_STATIC, method, "()V", null, null).visitInsn(RETURN)), other = type(V17, "game/Other", node -> {});
        Path both = folder.resolve("accessor-table"), one = folder.resolve("accessor-alone-table");
        table(record("accessor", List.of(0, 0, 0), accessor, target, other), both);
        assert Linked.read(both).size() == 3 && new String(Files.readAllBytes(both), StandardCharsets.ISO_8859_1).contains("game.Target mod.Accessor");
        table(record("accessor-alone", List.of(0, 0), accessor, other), one);
        assert Linked.read(one).keySet().equals(Set.of("game/Other"));
    }

    /** The device of the game's old sound library, which opens once. */
    public static final class Device {
        public static int opened;
        private static final AtomicBoolean created = new AtomicBoolean();

        public static boolean isCreated() { return created.get(); }

        public static void create() throws InterruptedException {
            if (!created.compareAndSet(false, true)) throw new IllegalStateException();
            opened++;
            Thread.sleep(50);
        }
    }

    /** A second sound system that starts while the first one opens the device shares it. */
    private void sound() throws Exception {
        String device = "org/lwjgl/openal/AL";
        IntFunction<byte[]> library = version -> type(version, Sound.LIBRARY, node -> {
            var code = node.visitMethod(ACC_PUBLIC | ACC_STATIC, "init", "()V", null, null);
            code.visitMethodInsn(INVOKESTATIC, device, "create", "()V", false);
            code.visitInsn(RETURN);
        });
        byte[] original = library.apply(V1_5), other = type(V1_5, Sound.LIBRARY, node -> {
            var code = node.visitMethod(ACC_STATIC, "init", "()V", null, null);
            for (int i = 0; i < 2; i++) code.visitMethodInsn(INVOKESTATIC, device, "create", "()V", false);
            code.visitInsn(RETURN);
        });
        assert Sound.share(other) == other;
        Path table = folder.resolve("sound-table");
        table(record("sound", List.of(0), original), table);
        for (byte[] bytes : List.of(original, Linked.read(table).get(Sound.LIBRARY), Sound.share(library.apply(V1_8)))) {
            var game = new ClassLoader(null) {
                Class<?> define(byte[] type) { return defineClass(null, type, 0, type.length); }
            };
            byte[] own;
            try (var in = TestLoading.class.getResourceAsStream("TestLoading$Device.class")) { own = in.readAllBytes(); }
            var writer = new ClassWriter(0);
            new ClassReader(own).accept(new ClassRemapper(writer, new SimpleRemapper(ASM9, "axial/TestLoading$Device", device)), 0);
            var opened = game.define(writer.toByteArray()).getField("opened");
            var init = game.define(bytes).getMethod("init");
            var failed = new AtomicInteger();
            Runnable load = () -> {
                try { init.invoke(null); }
                catch (ReflectiveOperationException failure) { failed.incrementAndGet(); }
            };
            var systems = List.of(new Thread(load), new Thread(load));
            systems.forEach(Thread::start);
            for (var system : systems) system.join();
            assert opened.getInt(null) == 1 && failed.get() == (bytes == original ? 1 : 0) : failed;
        }
    }

    /** A library as large as fastutil adds only what the game reaches. A small one stays whole. */
    private void library() throws Exception {
        var game = Map.of("net/minecraft/client/main/Main.class", type(V17, "net/minecraft/client/main/Main", node -> {}), "Uses.class", type(V17, "Uses", node -> node.superName = "large/Used"));
        var large = new LinkedHashMap<String, byte[]>();
        for (int i = 0; i < 5000; i++) large.put("large/Type" + i + ".class", type(V17, "large/Type" + i, node -> {}));
        large.put("large/Used.class", type(V17, "large/Used", node -> node.interfaces = List.of("large/Type7")));
        var small = Map.of("small/Type.class", type(V17, "small/Type", node -> node.superName = "large/Type9"), "META-INF/versions/9/small/Type.class", new byte[0]);
        String[] path = {"small-library", "large-library", "whole-game"};
        for (int i = 0; i < 3; i++) Files.write(folder.resolve(path[i]), zip(List.of(small, large, game).get(i)));
        var archives = Arrays.stream(path).map(name -> folder.resolve(name).toString()).toList();
        var used = Linked.used(archives, archives, Map.of());
        assert used.keySet().equals(Set.of("net/minecraft/client/main/Main", "Uses", "large/Used", "large/Type7", "large/Type9", "small/Type")) : used;
        // A loader that serves the game leaves the original alone. Its copy of the library follows the same rule.
        var served = new HashMap<>(Map.of("net/minecraft/client/main/Main", game.get("net/minecraft/client/main/Main.class")));
        for (var link : List.of(List.of("mod/Type", "large/Type3"), List.of("large/Type3", "large/Type4$axial$1"),
                List.of("large/Type4", "large/Type5"), List.of("large/Type4$axial$1", "java/lang/Object"),
                List.of("large/Type5", "java/lang/Object"), List.of("large/Type5$axial$1", "java/lang/Object")))
            served.put(link.get(0), type(V17, link.get(0), node -> node.superName = link.get(1)));
        used = Linked.used(archives.subList(0, 1), archives, served);
        assert used.keySet().equals(Set.of("net/minecraft/client/main/Main", "mod/Type", "large/Type3", "large/Type4$axial$1", "small/Type")) : used;
    }

    /** A layer of modules starts with the answer that Java gave while it was linked. */
    private void modules() throws Exception {
        Path table = folder.resolve("modules");
        String linked = java(List.of(), folder, "Modular", table.toString());
        assert status == 0 && linked.endsWith(" java") : linked + log;
        String play = java(List.of("-Daxial.table=" + table), folder, "Modular");
        assert play.equals(linked.replace(" java", " kept")) : linked + "\n" + play + "\n" + log;
    }

    /** The platform takes the classes of a table into its image, wherever the library is, but none that build on what it can't load. */
    private void image() throws Exception {
        Path table = folder.resolve("image-table"), library = folder.resolve("library.jar"), image = Files.createDirectory(folder.resolve("image"));
        var types = new ArrayList<>(List.of(type(V17, "linked/Parent", node -> {}), type(V17, "linked/Child", node -> node.superName = "linked/Parent"),
            type(V17 | V_PREVIEW, "linked/Preview", node -> {}), type(V17, "linked/Changed", node -> node.interfaces = List.of("library/Type"))));
        for (String refused : List.of("linked/Preview", "linked/Changed", "library/Newer", "library/Orphan", "library/Served"))
            types.add(type(V17, "child/" + refused, node -> node.superName = refused));
        table(record("image-record", Collections.nCopies(types.size(), 0), types.toArray(byte[][]::new)), table);
        Files.write(library, zip(Map.of("library/Type.class", type(V17, "library/Type", node -> {}),
            "library/Newer.class", type(Runtime.version().feature() + 45, "library/Newer", node -> {}),
            "library/Orphan.class", type(V17, "library/Orphan", node -> node.superName = "absent/Parent"),
            "library/Served.class", type(V17, "library/Served", node -> node.superName = "linked/Parent"))));
        System.setProperty("axial.home", System.getProperty("java.home"));
        var path = List.of(library.toString());
        Linked.image(table, image, path, path, true);
        assert run(image, "-Xshare:dump", "-Xlog:cds", "-XX:SharedClassListFile=classes.lst", "-XX:SharedArchiveFile=image", "-cp", library.toString())
            .matches("(?s).*unregistered +(classes +)?= +2\\b.*") : log;

        Path other = Files.createDirectory(folder.resolve("two-runs"));
        Linked.image(table, other, path, path, false);
        assert Files.readAllLines(other.resolve("second.lst")).contains("library.Type") && !Files.readString(other.resolve("classes.lst")).contains("library/");
        Files.write(other.resolve("start.jar"), zip(Map.of("start/Type.class", type(V17, "start/Type", node -> {}))));
        Files.write(other.resolve("loader.jar"), archive(Image.class));
        run(other, "-Xshare:dump", "-XX:SharedClassListFile=classes.lst", "-XX:SharedArchiveFile=image", "-cp", "loader.jar");
        run(other, "-Xbootclasspath/a:start.jar", "-XX:SharedArchiveFile=image", "-XX:ArchiveClassesAtExit=second", "-cp", "loader.jar", "axial.load.Image", "linked.jar", "second.lst");
        assert Files.size(other.resolve("second")) > 0 : log;

        // Without a loader one run takes everything.
        Path plain = Files.createDirectory(folder.resolve("no-loader"));
        Linked.image(folder.resolve("absent"), plain, path, path, false);
        assert Files.readString(plain.resolve("classes.lst")).contains("library/Type ") && !Files.exists(plain.resolve("second.lst"));
    }

    private String run(Path folder, String... options) throws Exception {
        var command = new ArrayList<>(List.of(Path.of(System.getProperty("java.home"), "bin", "java").toString()));
        command.addAll(List.of(options));
        var process = new ProcessBuilder(command).directory(folder.toFile()).redirectErrorStream(true).start();
        log = new String(process.getInputStream().readAllBytes(), StandardCharsets.ISO_8859_1);
        assert process.waitFor() == 0 : log;
        return log;
    }

    /** Java 17 finds the class path of an image in a folder with a space only under plain addresses. */
    private void origins() throws Exception {
        if (Runtime.version().feature() > 21) return;
        Path own = Files.createDirectory(folder.getParent().resolveSibling("Application Support")),
            library = own.resolve("library.jar"), compiler = own.resolve("compiler.jar"), image = own.resolve("image");
        Files.write(library, zip(Map.of("library/Type.class", type(V17, "library/Type", node -> {}))));
        Files.write(compiler, archive(Origins.class));
        System.setProperty("axial.home", System.getProperty("java.home"));
        Linked.image(own.resolve("no-table"), own, List.of(library.toString()), List.of(library.toString()), true);
        String java = Path.of(System.getProperty("java.home"), "bin", "java").toString();
        for (var command : List.of(
                List.of(java, "-Xshare:dump", "--add-opens=java.base/jdk.internal.loader=ALL-UNNAMED", "-Djava.system.class.loader=axial.Origins",
                    "-XX:SharedClassListFile=" + own.resolve("classes.lst"), "-XX:SharedArchiveFile=" + image, "-cp", library + File.pathSeparator + compiler),
                List.of(java, "-XX:SharedArchiveFile=" + image, "-Xlog:class+load", "-cp", library.toString(), "library.Type"))) {
            var process = new ProcessBuilder(command).redirectErrorStream(true).start();
            log = new String(process.getInputStream().readAllBytes(), StandardCharsets.ISO_8859_1);
            status = process.waitFor();
        }
        assert log.contains("library.Type source: shared objects file") : log;
    }

    /** Runs one class of this test with a changed loader before the original one, and returns what it printed. */
    private String java(List<String> options, Path loader, String main, String... arguments) throws Exception {
        var command = new ArrayList<>(List.of(Path.of(System.getProperty("java.home"), "bin", "java").toString(), "-Xverify:all", "-Xmx256m"));
        command.addAll(options);
        command.addAll(List.of("-cp", loader + File.pathSeparator + System.getProperty("java.class.path"), "axial.TestLoading$" + main));
        command.addAll(List.of(arguments));
        Path output = folder.resolve("output"), errors = folder.resolve("errors");
        var process = new ProcessBuilder(command).redirectOutput(output.toFile()).redirectError(errors.toFile()).start();
        if (!process.waitFor(60, TimeUnit.SECONDS)) {
            process.destroyForcibly().waitFor();
            throw new AssertionError("no exit");
        }
        status = process.exitValue();
        log = Files.readString(errors);
        return Files.readString(output).strip();
    }

    private int status;
    private String log;

    private void wrapper() throws Exception {
        Path game = folder.resolve("game.jar"), loader = folder.resolve("loader.jar"), watch = folder.resolve("watch.jar"),
            files = Files.createDirectory(folder.resolve("files")), record = folder.resolve("record"), table = folder.resolve("table");
        for (String name : List.of("listed", "walked", "watched")) Files.createDirectory(files.resolve(name));
        var classes = new LinkedHashMap<String, byte[]>();
        for (String name : List.of("First", "Second", "Third")) classes.put("game/" + name + ".class", game(name));
        // No archive has what these name. For one of them, only the transformer named it.
        for (String name : List.of("original", "optional")) classes.put("game/Uses" + name + ".class", type(V1_8, "game/Uses" + name, node ->
            node.visitMethod(ACC_STATIC, "use", "()V", null, null).visitTypeInsn(NEW, "game/" + name)));
        Files.write(game, zip(classes));
        Files.write(loader, Loaders.patch(archive(LaunchClassLoader.class)));
        Path knot = Files.write(folder.resolve("knot.jar"), archive(net.fabricmc.loader.impl.launch.knot.Knot.class));
        String same = String.valueOf(Arrays.hashCode(Loaders.patch(Files.readAllBytes(knot))));
        for (int i = 0; i < 4; i++) assert java(List.of(), knot, "Edit", knot.toString()).equals(same) : log;
        Watch.write(Path.of(System.getProperty("java.home")), watch);
        String rename = "axial.TestLoading$Rename", later = "axial.TestLoading$Later";
        Path mods = Files.createDirectory(folder.resolve("mods"));
        try (var in = Rename.class.getResourceAsStream("TestLoading$Rename.class")) {
            Files.write(mods.resolve("rename.jar"), zip(Map.of("axial/TestLoading$Rename.class", in.readAllBytes())));
        }
        var start = List.of(game.toString(), files.toString(), rename);
        var link = List.of("-Xshare:off", "-Daxial.link=" + record, "--patch-module=java.base=" + watch, "-Daxial.mods=" + mods, "-Daxial.sources=" + game + File.pathSeparator + mods);

        // Code from a place that nobody watches could change without notice.
        java(link.subList(0, 3), loader, "Start", start.toArray(String[]::new));
        assert status == 1 && !Files.exists(record);
        assert Files.readString(Path.of(record + ".log")).contains("UNBOUND_SOURCE game.jar");

        java(link, loader, "Fail");
        assert status == 1 && log.contains("IllegalStateException") : log;

        String random = java(link, loader, "Start", start.toArray(String[]::new));
        assert status == 0 : log;
        var names = random.split(" ");
        assert names.length == 2 && !names[0].equals(names[1]) && UUID.fromString(names[0]).version() == 4;
        byte[] first = Files.readAllBytes(record);
        var seen = new HashSet<>(List.of(Files.readString(Path.of(record + ".lookups")).split("\0")));
        for (var look : Map.of("absent", "p", "missing", "p", "written", "p", "read", "r", "listed", "n", "walked", "n").entrySet())
            assert seen.contains(look.getValue() + files.resolve(look.getKey())) : look;
        assert !seen.contains("n" + files.resolve("watched"));
        assert random.equals(java(link, loader, "Start", start.toArray(String[]::new))) && Arrays.equals(first, Files.readAllBytes(record));

        table(record, table);
        assert Linked.read(table).keySet().equals(Set.of("game/First", "game/Second", "game/Third", "game/Usesoptional"));
        var serve = List.of("-Daxial.table=" + table);
        String modified = "modified modified modified ";
        assert java(List.of(), loader, "Start", start.toArray(String[]::new)).equals(modified + "3 original");
        // The first class starts the transformers. The others need none.
        assert java(serve, loader, "Start", start.toArray(String[]::new)).equals(modified + "1 linked") : log;
        var changed = new ArrayList<>(start);
        changed.set(2, rename + "," + later);
        assert java(serve, loader, "Start", changed.toArray(String[]::new)).equals("repeated repeated repeated 6 original");
        assert log.contains("transformers changed") : log;
        changed = new ArrayList<>(start);
        changed.add(later);
        // One that comes late sees what the linked ones returned.
        assert java(serve, loader, "Start", changed.toArray(String[]::new)).equals("repeated repeated repeated 4 linked") : log;
        var damaged = List.of("-Daxial.table=" + Files.write(folder.resolve("damaged-table"), new byte[64]));
        assert java(damaged, loader, "Start", start.toArray(String[]::new)).equals(modified + "3 original");
    }

    private Path home(String name, String... members) throws IOException {
        Path home = folder.resolve(name);
        Files.createDirectories(home.resolve("lib/ext"));
        var classes = new LinkedHashMap<String, byte[]>();
        classes.put("java/lang/Object.class", type(V1_8, "java/lang/Object", node -> node.superName = null));
        classes.put("platform/Kept.class", type(V1_8, "platform/Kept", node -> {
            for (String member : members) node.visitMethod(ACC_PUBLIC | ACC_STATIC | ACC_NATIVE, member, "()V", null, null);
        }));
        if (members.length > 1) classes.put("platform/Gone.class", type(V1_8, "platform/Gone", node -> {}));
        Files.write(home.resolve("lib/rt.jar"), zip(classes));
        return home;
    }

    private void newer() throws Exception {
        Path old = home("old", "kept", "gone"), current = home("current", "kept"), mods = Files.createDirectory(folder.resolve("newer"));
        Newer.check(old, current, folder.resolve("nothing"));
        var mod = mods.resolve("mod.jar");
        Files.write(mod, zip(uses("platform/Kept", "kept", null)));
        Newer.check(old, current, mods);
        var refused = List.of(uses("platform/Kept", "gone", null), uses("platform/Gone", "any", null), uses("platform/Kept", "kept", "platform.Gone"),
            Map.of("META-INF/nested.jar", zip(uses("platform/Kept", "gone", null))));
        for (var contents : refused) {
            Files.write(mod, zip(contents));
            refused("NEEDS_OLD_JAVA", () -> Newer.check(old, current, mods));
        }
    }

    private static Map<String, byte[]> uses(String owner, String name, String text) {
        return Map.of("mod/User.class", type(V1_8, "mod/User", node -> {
            var code = node.visitMethod(ACC_STATIC, "use", "()V", null, null);
            if (text != null) {
                code.visitLdcInsn(text);
                code.visitInsn(POP);
            }
            code.visitMethodInsn(INVOKESTATIC, owner, name, "()V", false);
            code.visitInsn(RETURN);
        }));
    }
}
