package axial;

import axial.runtime.Gamma;
import java.io.*;
import java.net.URL;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.function.Predicate;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;

import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** Run edited game classes against stub libraries. Only the library names are real. */
final class TestPasses {
    public interface Voice {
        static Voice getNarrator() {
            Engine.opened++;
            return new Engine();
        }
        void say(String text, boolean interrupt);
        boolean active();
        void clear();
        void destroy();
    }

    public static class Engine implements Voice {
        public static int opened, spoken;
        public void say(String text, boolean interrupt) { spoken++; }
        public boolean active() { return true; }
        public void clear() {}
        public void destroy() {}
    }

    public enum Mode { ALL, OFF }

    public static class Speaker {
        public static Mode mode = Mode.OFF;
        private final Voice voice = Voice.getNarrator();
        private static Mode mode() { return mode; }
        public void say(String text) {
            Mode mode = mode();
            if (voice.active() && mode != Mode.OFF && !text.isEmpty()) voice.say(text, true);
        }
        public boolean available() { return voice.active(); }
    }

    /** The counter changes whenever the device is available, so the query stays observable. */
    public static class Counting {
        public static Mode mode = Mode.OFF;
        private final Voice voice = Voice.getNarrator();
        private int queries;
        private static Mode mode() { return mode; }
        public void say(String text) {
            Mode mode = mode();
            if (voice.active() && queries++ >= 0 && mode != Mode.OFF) voice.say(text, true);
        }
        public boolean available() { return voice.active(); }
    }

    public static class Screen {
        private final Speaker speaker;
        public Screen(Speaker speaker) { this.speaker = speaker; }
        private boolean narrates() { return speaker.available(); }
        public boolean tick() { return narrates(); }
    }

    public static class Fixer {}

    public static class Rules {
        public static int compiled;
        public Fixer build(Executor executor) {
            executor.execute(() -> compiled++);
            return new Fixer();
        }
    }

    public static class Data {
        public static Fixer create(Executor executor) { return new Rules().build(executor); }
    }

    public static class Device {
        public static final List<Thread> opened = Collections.synchronizedList(new ArrayList<>());
        public static final List<Object> requests = Collections.synchronizedList(new ArrayList<>());
        public static long alcOpenDevice(ByteBuffer name) {
            opened.add(Thread.currentThread());
            return opened.size();
        }
        public static long alcOpenDevice(CharSequence name) {
            requests.add(name);
            return alcOpenDevice((ByteBuffer) null);
        }
        public static boolean alcCloseDevice(long device) { return requests.add(device); }
        public static String alcGetString(long device, int name) { return "speakers"; }
    }

    public static class Sound {
        public long open() { return Device.alcOpenDevice((ByteBuffer) null); }
    }

    public static class NamedSound {
        public static String setting;
        public long open() {
            String name = Device.alcGetString(0, 0x1012);
            return Device.alcOpenDevice(setting != null ? setting : name);
        }
    }

    public static class Images {}

    public static class Windows {
        public static final List<Object> icons = new ArrayList<>();
        public static void glfwSetWindowIcon(long window, Images images) { icons.add(images); }
    }

    public static class Frame {
        public static void show(Object images) { Windows.glfwSetWindowIcon(7, (Images) images); }
    }

    public static class Resources {
        public static URL find(String name) { return Resources.class.getResource(name); }
        public static InputStream open(String name) { return Resources.class.getResourceAsStream("/assets/".concat(name)); }
        public static boolean matches(File file, String name) throws IOException { return file.getCanonicalPath().endsWith(name); }
    }

    public interface Condition { Predicate<Object> compile(Object state); }

    public static class Property implements Condition {
        public Predicate<Object> compile(Object state) {
            if (state == null) throw new IllegalArgumentException("Unknown property '");
            return state::equals;
        }
    }

    public static class Selector {
        private final Condition condition = new Property();
        public Predicate<Object> compile(Object state) { return condition.compile(state); }
        public boolean matches() { return compile("lit").test("lit"); }
    }

    public static class Reload {
        public void start() { create(Runnable::run, Runnable::run, new CompletableFuture<>()); }
        public Reload create(Executor prepare, Executor apply, CompletableFuture<?> ready) { return this; }
        public CompletableFuture<?> done() { return CompletableFuture.completedFuture(null); }
    }

    public static class Library { public static void initialize() {} }

    public static class Kinds { public static final Set<String> ALL = Set.of("level"); }

    public static class Access {
        public static final Thread started = Thread.currentThread();
        public static int getLastError() { return 0; }
    }

    public static class Natives {
        public static Thread loaded;
        public static void load() {
            Access.getLastError();
            Library.initialize();
            loaded = Thread.currentThread();
        }
    }

    public static class Schemas {
        public static final Thread started = Thread.currentThread();
        private static final Rules rules = new Rules();
        public static Object optimize(Set<String> kinds) { return kinds; }
    }

    public static class Reports {
        public static final List<Thread> written = new ArrayList<>();
        public static void preload() { if (!"Don't panic!".isEmpty()) written.add(Thread.currentThread()); }
    }

    public static class Registries {
        public static void start() { if ("Unable to load registries".isEmpty()) throw new IllegalStateException(); }
    }

    public static class Messages { public static final List<Thread> INSTANCE = new ArrayList<>(); }

    public static class Bridge {
        private static final List<Thread> messages = Messages.INSTANCE;
        static { init(); }
        private static void init() { messages.add(Thread.currentThread()); }
        public static void send() { messages.add(null); }
    }

    public static class Sender { public static Sender getInstance() { Bridge.send(); return new Sender(); } }

    public static class Icon { public static Object show(boolean mac) { return mac ? Sender.getInstance() : null; } }

    public static class Main {
        public static void main(String[] args) {
            Natives.load();
            Schemas.optimize(Kinds.ALL);
            Reports.preload();
            Registries.start();
        }
    }

    /** Older clients load no native library before the fixers. */
    public static class Early {
        public static void main(String[] args) {
            Schemas.optimize(Kinds.ALL);
            Reports.preload();
            Registries.start();
        }
    }

    private static final Map<Class<?>, String> LIBRARY = Map.ofEntries(Map.entry(Voice.class, "com/mojang/text2speech/Narrator"),
        Map.entry(Engine.class, "com/mojang/text2speech/Engine"), Map.entry(Rules.class, "com/mojang/datafixers/DataFixerBuilder"),
        Map.entry(Fixer.class, "com/mojang/datafixers/DataFixer"), Map.entry(Device.class, "org/lwjgl/openal/ALC10"),
        Map.entry(Access.class, "com/sun/jna/Native"), Map.entry(Library.class, "org/lwjgl/system/Library"), Map.entry(Windows.class, "org/lwjgl/glfw/GLFW"),
        Map.entry(Images.class, "org/lwjgl/glfw/GLFWImage$Buffer"), Map.entry(Messages.class, "ca/weblite/objc/Runtime"),
        Map.entry(Bridge.class, "ca/weblite/objc/RuntimeUtils"), Map.entry(Sender.class, "ca/weblite/objc/Client"));

    private static byte[] type(Class<?> source, String name) throws IOException {
        var out = new ClassWriter(0);
        var types = new HashMap<String, String>();
        for (var type : TestPasses.class.getDeclaredClasses()) types.put(Type.getInternalName(type), "game/" + type.getSimpleName());
        LIBRARY.forEach((type, library) -> types.put(Type.getInternalName(type), library));
        types.put(Type.getInternalName(source), name);
        try (var in = TestPasses.class.getResourceAsStream("/" + Type.getInternalName(source) + ".class")) {
            new ClassReader(in).accept(new ClassRemapper(new ClassVisitor(ASM9, out) {
                @Override public void visit(int version, int access, String type, String signature, String parent, String[] interfaces) {
                    super.visit(source == Resources.class ? V1_8 : version, access, type, signature, parent, interfaces);
                }
                @Override public void visitNestHost(String host) {}
                @Override public void visitInnerClass(String inner, String outer, String simple, int flags) {}
            }, new Remapper(ASM9) {
                @Override public String map(String type) { return types.getOrDefault(type, type); }
            }), 0);
        }
        return out.toByteArray();
    }

    private static Inputs.FileSpec jar(Path root, Map<String, byte[]> classes) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var entry : classes.entrySet()) {
                zip.putNextEntry(new ZipEntry(entry.getKey() + ".class"));
                zip.write(entry.getValue());
            }
        }
        String digest = Inputs.digest(bytes.toByteArray());
        Files.write(root.resolve(digest), bytes.toByteArray());
        return new Inputs.FileSpec(digest, digest);
    }

    private static final class Client extends ClassLoader {
        final Map<String, byte[]> classes = new HashMap<>();
        final Map<String, Contracts.Capability> plans = new HashMap<>();

        Client(Path root, Class<?> speaker, String... duplicates) throws Exception { this(root, Main.class, speaker, Sound.class, duplicates); }

        Client(Path root, Class<?> main, Class<?> speaker, Class<?> sound, String... duplicates) throws Exception {
            super(ClassLoader.getPlatformClassLoader());
            var game = new TreeMap<String, byte[]>();
            var library = new TreeMap<String, byte[]>();
            game.put(Startup.MAIN, type(main, Startup.MAIN));
            for (var type : List.of(Mode.class, Screen.class, Data.class, Kinds.class, Natives.class, Schemas.class,
                    Reports.class, Registries.class, Icon.class, Frame.class, Resources.class, Condition.class, Property.class, Selector.class, Reload.class))
                game.put("game/" + type.getSimpleName(), type(type, "game/" + type.getSimpleName()));
            game.put("game/Speaker", type(speaker, "game/Speaker"));
            game.put("game/Sound", type(sound, "game/Sound"));
            for (String name : duplicates) game.put("copy/" + name, type(Class.forName(TestPasses.class.getName() + "$" + name), "copy/" + name));
            for (var entry : LIBRARY.entrySet()) library.put(entry.getValue(), type(entry.getKey(), entry.getValue()));
            var libraries = jar(root, library);
            var inputs = new Inputs(root, new Inputs.Request(17, "named", jar(root, game), List.of(), List.of(libraries), null, null));
            assert Startup.BRIDGE.match(new Program(inputs)).isEmpty();
            // The fixture takes the place of the archive whose native code was read.
            var families = Families.ALL.stream().map(family -> new Families.Family(family.id(), family.requires(), family.passes().stream()
                .map(pass -> pass == Startup.BRIDGE ? Startup.bridge(libraries.sha256()) : pass).toList())).toList();
            var result = Compiler.run(inputs, families, true, Map.of());
            for (var plan : result.manifest().capabilities()) plans.put(plan.id(), plan);
            classes.putAll(library);
            classes.putAll(game);
            classes.putAll(result.classes());
        }

        @Override protected Class<?> findClass(String name) throws ClassNotFoundException {
            byte[] bytes = classes.get(name.replace('.', '/'));
            if (bytes == null) throw new ClassNotFoundException(name);
            return defineClass(name, bytes, 0, bytes.length);
        }

        int count(String type, String field) throws Exception { return loadClass(type).getField(field).getInt(null); }

        Reason refusal(String id) { return plans.get(id).refusalReason() == null ? null : plans.get(id).refusalReason().code(); }
    }

    private static void speech(Client client, boolean irrelevant) throws Exception {
        String engine = "com.mojang.text2speech.Engine";
        var type = client.loadClass("game.Speaker");
        var speaker = type.getConstructor().newInstance();
        var screen = client.loadClass("game.Screen").getConstructor(type).newInstance(speaker);
        assert !(boolean) screen.getClass().getMethod("tick").invoke(screen);
        assert client.count(engine, "opened") == 0;
        type.getMethod("say", String.class).invoke(speaker, "title");
        assert client.count(engine, "opened") == (irrelevant ? 0 : 1);
        assert (boolean) type.getMethod("available").invoke(speaker) && client.count(engine, "opened") == 1;
        type.getField("mode").set(null, client.loadClass("game.Mode").getEnumConstants()[0]);
        assert (boolean) screen.getClass().getMethod("tick").invoke(screen);
        type.getMethod("say", String.class).invoke(speaker, "title");
        assert client.count(engine, "spoken") == 1 && client.count(engine, "opened") == 1;
    }

    private static void fixers(Client client) throws Exception {
        String rules = "com.mojang.datafixers.DataFixerBuilder";
        client.loadClass("game.Data").getMethod("create", Executor.class).invoke(null, (Executor) Runnable::run);
        assert client.count(rules, "compiled") == 0;
        var transition = client.loadClass("axial.runtime.Presentation").getMethod("complete", boolean.class);
        assert !(boolean) transition.invoke(null, true) && client.count(rules, "compiled") == 0;
        assert (boolean) transition.invoke(null, false);
        for (int i = 0; i < 1000 && client.count(rules, "compiled") == 0; i++) Thread.sleep(5);
        assert client.count(rules, "compiled") == 1;
        client.loadClass("game.Data").getMethod("create", Executor.class).invoke(null, (Executor) Runnable::run);
        assert client.count(rules, "compiled") == 2;
    }

    private static void audio(Client client) throws Exception {
        var type = client.loadClass("game.Sound");
        var sound = type.getConstructor().newInstance();
        var open = type.getMethod("open");
        assert (long) open.invoke(sound) == 1 && (long) open.invoke(sound) == 2;
        var threads = (List<?>) client.loadClass("org.lwjgl.openal.ALC10").getField("opened").get(null);
        assert threads.get(1) == Thread.currentThread();
        assert (threads.get(0) == threads.get(1)) == Runtime.getRuntime().availableProcessors() < 2;
    }

    // The setting decides. A prepared device that it does not name closes before the other one opens.
    private static void devices(Path root, String setting) throws Exception {
        var client = new Client(root, Main.class, Speaker.class, NamedSound.class);
        assert client.refusal("audio_init") == null;
        var type = client.loadClass("game.Sound");
        type.getField("setting").set(null, setting);
        var sound = type.getConstructor().newInstance();
        long first = (long) type.getMethod("open").invoke(sound), second = (long) type.getMethod("open").invoke(sound);
        var device = client.loadClass("org.lwjgl.openal.ALC10");
        var requests = device.getField("requests").get(null);
        boolean ahead = Runtime.getRuntime().availableProcessors() > 1, unwanted = ahead && setting != null;
        String name = setting != null ? setting : "speakers";
        assert first == (unwanted ? 2 : 1) && second == first + 1;
        assert requests.equals(unwanted ? List.of("speakers", 1L, name, name) : List.of(name, name)) : requests;
        var threads = (List<?>) device.getField("opened").get(null);
        assert (threads.get(0) != Thread.currentThread()) == ahead && threads.get((int) second - 1) == Thread.currentThread();
    }

    private static void icons(Client client) throws Exception {
        var images = client.loadClass("org.lwjgl.glfw.GLFWImage$Buffer").getConstructor().newInstance();
        var icons = (List<?>) client.loadClass("org.lwjgl.glfw.GLFW").getField("icons").get(null);
        String system = System.getProperty("os.name");
        try {
            for (var name : Map.of("Mac OS X", 0, "Windows 11", 1, "Linux", 1).entrySet()) {
                icons.clear();
                System.setProperty("os.name", name.getKey());
                client.loadClass("game.Frame").getMethod("show", Object.class).invoke(null, images);
                assert icons.equals(Collections.nCopies(name.getValue(), images));
            }
        } finally {
            System.setProperty("os.name", system);
        }
    }

    // Only the class path of Java 8 has an index. The platform answers for every other loader.
    private static void files(Client client) throws Exception {
        var type = client.loadClass("game.Resources");
        assert client.refusal("asset_lookup") == null;
        for (String name : List.of("/assets/absent.json", "/java/lang/Object.class"))
            assert Objects.equals(type.getMethod("find", String.class).invoke(null, name), type.getResource(name));
        assert type.getMethod("open", String.class).invoke(null, "absent.json") == null;
        assert (boolean) type.getMethod("matches", File.class, String.class).invoke(null, new File("x/../name"), "name");
    }

    /** A loader that serves the classes of every proof, or changed ones. */
    private static Client loader(Client client, boolean unchanged) throws Exception {
        var expect = client.loadClass("axial.runtime.Startup").getMethod("expect", String.class, Callable.class);
        for (String proof : List.of("window_bridge", "libraries", "crash_report"))
            expect.invoke(null, proof, (Callable<Boolean>) () -> unchanged);
        return client;
    }

    // The game loads its library on the entry thread. Initializers only leave it when every class is the one that the proof read.
    private static void startup(Client client, boolean later, boolean proven) throws Exception {
        proven &= Runtime.getRuntime().availableProcessors() > 1;
        var entry = Thread.currentThread();
        client.loadClass(Startup.MAIN.replace('/', '.')).getMethod("main", String[].class).invoke(null, (Object) new String[0]);
        assert client.loadClass("game.Natives").getField("loaded").get(null) == (later ? entry : null);
        if (later) assert client.loadClass("com.sun.jna.Native").getField("started").get(null) == entry;
        assert (client.loadClass("game.Schemas").getField("started").get(null) == entry) == !(proven && later);
        var written = (List<?>) client.loadClass("game.Reports").getField("written").get(null);
        assert written.size() == 1 && (written.get(0) == entry) == !proven;
        assert client.plans.get("startup").ownedClasses().containsAll(Set.of(Startup.MAIN, "game/Icon"));
        var messages = (List<?>) client.loadClass("ca.weblite.objc.Runtime").getField("INSTANCE").get(null);
        var show = client.loadClass("game.Icon").getMethod("show", boolean.class);
        show.invoke(null, false);
        assert proven || messages.isEmpty();
        for (int i = 0; i < 2; i++) show.invoke(null, true);
        int early = proven ? 1 : 0;
        assert messages.subList(early, messages.size()).equals(Arrays.asList(entry, null, null)) && (early == 0 || messages.get(0) != entry);
    }

    static void verify(Path root) throws Exception {
        for (int i = 0; i < 256; i++) {
            double channel = i / 255f;
            for (double value : new double[]{channel, Math.nextUp(channel), Math.nextDown(channel)})
                for (double power : new double[]{2.2, 1 / 2.2})
                    assert Double.compare(Gamma.pow(value, power), Math.pow(value, power)) == 0;
        }
        var client = new Client(root, Speaker.class);
        assert client.refusal("multipart_predicates") == null;
        var selector = client.loadClass("game.Selector").getConstructor().newInstance();
        assert (boolean) selector.getClass().getMethod("matches").invoke(selector);
        speech(client, true);
        // Without the splash edit nothing resumes the warmup, so load its owner explicitly.
        client.classes.putIfAbsent("axial/runtime/Presentation", TestPasses.class.getResourceAsStream(
            "/axial/runtime/Presentation.class").readAllBytes());
        fixers(client);
        audio(client);
        startup(client, true, false);
        for (var main : List.of(Main.class, Early.class)) for (boolean unchanged : new boolean[]{false, true})
            startup(loader(new Client(root, main, Speaker.class, Sound.class), unchanged), main == Main.class, unchanged);
        icons(client);
        files(client);
        devices(root, null);
        devices(root, "headphones");
        assert client.refusal("archive_index") == Reason.MISSING;
        speech(new Client(root, Counting.class), false);
        var copies = new Client(root, Speaker.class, "Speaker", "Data", "Sound");
        for (String id : List.of("speech", "lazy_dfu", "audio_init")) assert copies.refusal(id) == Reason.AMBIGUOUS;
        assert copies.refusal("screen_narration") == Reason.MISSING_PREREQUISITE;
    }
}
