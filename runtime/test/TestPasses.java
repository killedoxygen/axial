package axial;

import axial.runtime.Gamma;
import java.io.*;
import java.net.URL;
import java.nio.ByteBuffer;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.locks.ReentrantReadWriteLock;
import java.util.function.Predicate;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;

import static axial.Contracts.*;
import static org.objectweb.asm.Opcodes.*;

/** Runs edited game classes against stub libraries with the real names. */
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

    public interface Fixer {
        Object update(String type, Object data, int version, int newer);
        Schema getSchema(int version);
    }

    public static class Schema {
        public static int asked;
        public Object getChoiceType(String type, String name) { return asked++; }
    }

    public static class Updater implements Fixer {
        public Object update(String type, Object data, int version, int newer) { return version < newer ? "updated" : data; }
        public Schema getSchema(int version) { return new Schema(); }
    }

    public static class Rules {
        public static int started, compiled;
        public Rules() { started++; }
        public Fixer build(Executor executor) {
            executor.execute(() -> compiled++);
            return new Updater();
        }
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

    public interface Spot { int x(); }

    public interface Formula { double at(Spot spot); }

    /** Two of these share the noise below. */
    public static class Sum implements Formula {
        final Formula first, second;
        public Sum(Formula first, Formula second) {
            this.first = first;
            this.second = second;
        }
        public double at(Spot spot) { return first.at(spot) + second.at(spot); }
    }

    public static class Noise implements Formula {
        public static int asked;
        public double at(Spot spot) { return value(spot.x(), 0, 0.5); }
        private double value(double x, double y, double z) {
            asked++;
            return x < 0 ? Double.NaN : x + y + z;
        }
    }

    public static class Place implements Spot {
        final int x;
        public Place(int x, int y, int z) { this.x = x + y + z; }
        public int x() { return x; }
    }

    public static class Weather {
        final Formula noise = new Noise(), sum = new Sum(noise, new Sum(noise, new Noise()));
        public String at(int x, int y, int z) {
            var place = new Place(x, y, z);
            return noise.at(place) + " " + sum.at(place) + " " + noise.at(place) + " " + sum.at(place) + " " + noise.at(place) + " " + sum.at(place);
        }
        public double elsewhere(int x) { return sum.at(() -> x); }
    }

    public static class Zoom {
        public static double at(long seed, int x, int y, int z, double right, double up, double back) {
            long mixed = next(next(next(next(next(next(seed, x), y), z), x), y), z);
            double first = shift(mixed);
            mixed = next(mixed, seed);
            double second = shift(mixed);
            return square(back + shift(next(mixed, seed))) + square(up + second) + square(right + first);
        }
        private static long next(long seed, long with) { return seed * (seed * 6364136223846793005L + 1442695040888963407L) + with; }
        private static double shift(long mixed) { return (Math.floorMod(mixed >> 24, 1024L) / 1024.0 - 0.5) * 0.9; }
        private static double square(double value) { return value * value; }
    }

    public static class Block {
        private int x, y, z;
        public Block set(int x, int y, int z) {
            this.x = x;
            this.y = y;
            this.z = z;
            return this;
        }
        public int x() { return x; }
        public int y() { return y; }
        public int z() { return z; }
    }

    public interface Paint { int colour(String biome, double x, double z); }

    public static class Blends {
        private final ThreadLocal<Object> last = new ThreadLocal<>();
        private final ReentrantReadWriteLock lock = new ReentrantReadWriteLock();
        public void forget(int x, int z) {
            lock.writeLock().lock();
            lock.writeLock().unlock();
        }
        public void forget() {
            lock.writeLock().lock();
            last.remove();
            lock.writeLock().unlock();
        }
    }

    public static class Land {
        public int asked, season;
        private String biome(Block block) {
            asked++;
            return "biome " + (block.x() / 3 + block.y() * 5 + block.z() / 2 + season);
        }
        public int blend(Block middle, Paint paint) {
            int red = 0, blue = 0;
            var here = new Block();
            for (int at = 0; at < 25; at++) {
                here.set(middle.x() + at % 5 - 2, middle.y(), middle.z() + at / 5 - 2);
                int colour = paint.colour(biome(here), here.x(), here.z());
                red += colour >> 16 & 255;
                blue += colour & 255;
            }
            return red / 25 << 16 | blue / 25;
        }
        /** The colours along a way through the world, and how often a biome was asked for. */
        public static String walk(boolean later) {
            Paint grass = (biome, x, z) -> biome.hashCode() * 31 + (int) x, water = (biome, x, z) -> ~biome.hashCode() + (int) z;
            var said = new StringBuilder();
            Land near = new Land(), far = new Land();
            var blends = new Blends();
            far.season = 9;
            for (int i = 0; i < 200; i++) {
                if (later && i % 50 == 49) {
                    near.season++;
                    if (i % 100 == 49) blends.forget();
                    else blends.forget(i, 0);
                }
                var block = new Block().set(i % 40 - 20, i / 40 * 64 - 64, i / 40 - 30_000_000);
                for (var land : List.of(near, far)) for (var paint : List.of(grass, water)) said.append(land.blend(block, paint)).append(' ');
            }
            return said + "/" + near.asked;
        }
    }

    public static class Level {
        final int top;
        final String below;
        public Level(int top, String below) {
            this.top = top;
            this.below = below;
        }
        public String at(int y) { return y < top ? below : "air"; }
    }

    public static class Spring {
        public static int asked;
        public static long place(int x, int y, int z) { return (long) x << 38 | (long) (z & 0x3FFFFFF) << 12 | y & 0xFFF; }
        public static int x(long place) { return (int) (place >> 38); }
        public static int y(long place) { return (int) (place << 52 >> 52); }
        public static int z(long place) { return (int) (place << 26 >> 38); }
    }

    public interface Sea { Level at(int x, int y, int z); }

    public static class Ground {
        final Sea sea;
        final long[] springs = new long[2000];
        final Level[] levels = new Level[2000];
        boolean flows;
        public Ground(Sea sea) {
            this.sea = sea;
            Arrays.fill(springs, Long.MAX_VALUE);
        }
        private static int index(int x, int y, int z) { return ((y + 4) * 10 + z + 2) * 10 + x + 2; }
        private Level level(long spring) {
            int x = Math.floorDiv(Spring.x(spring), 16), y = Math.floorDiv(Spring.y(spring), 12), z = Math.floorDiv(Spring.z(spring), 16), at = index(x, y, z);
            if (levels[at] != null) return levels[at];
            Spring.asked++;
            return levels[at] = y > 4 || (x + y + z) % 3 != 0 ? sea.at(0, Spring.y(spring), 0) : new Level(y * 12 + 3, "water");
        }
        public String at(int x, int y, int z, double stone) {
            if (stone > 0) {
                flows = false;
                return null;
            }
            Level world = sea.at(x, y, z);
            if (world.at(y).equals("lava")) {
                flows = false;
                return "lava";
            }
            int right = Math.floorDiv(x - 5, 16), up = Math.floorDiv(y + 1, 12), back = Math.floorDiv(z - 5, 16);
            int first = Integer.MAX_VALUE, second = Integer.MAX_VALUE, third = Integer.MAX_VALUE;
            long nearest = 0, next = 0, last = 0;
            for (int i = 0; i <= 1; i++)
                for (int j = -1; j <= 1; j++)
                    for (int k = 0; k <= 1; k++) {
                        int a = right + i, b = up + j, c = back + k, at = index(a, b, c);
                        long known = springs[at], spring;
                        if (known != Long.MAX_VALUE) spring = known;
                        else {
                            var random = new Random(a * 31L + b * 17L + c);
                            springs[at] = spring = Spring.place(a * 16 + random.nextInt(10), b * 12 + random.nextInt(9), c * 16 + random.nextInt(10));
                        }
                        int u = Spring.x(spring) - x, v = Spring.y(spring) - y, w = Spring.z(spring) - z;
                        int away = u * u + v * v + w * w;
                        if (first >= away) {
                            last = next;
                            next = nearest;
                            nearest = spring;
                            third = second;
                            second = first;
                            first = away;
                        } else if (second >= away) {
                            last = next;
                            next = spring;
                            third = second;
                            second = away;
                        } else if (third >= away) {
                            last = spring;
                            third = away;
                        }
                    }
            var level = level(nearest);
            flows = level != level(next) && second - first < 9;
            return level.at(y) + (level.at(y).equals("air") && level == level(next) && level == level(last) ? "" : flows + " " + first + " " + second + " " + third + " " + nearest + " " + next + " " + last);
        }
        public String all(int corner) {
            var found = new StringBuilder();
            for (int x = corner; x < corner + 16; x++)
                for (int z = 0; z < 16; z++)
                    for (int y = 110; y >= -30; y--) found.append(at(x, y, z, (x * 7 + y * 3 + z) % 5 - 2)).append(',');
            return found.toString();
        }
        public static String land(int corner) {
            Level sea = new Level(20, "water"), deep = new Level(-20, "lava");
            return new Ground((x, y, z) -> y < -20 ? deep : sea).all(corner);
        }
    }

    public static class Ring {
        public static CompletableFuture<List<Integer>> search(int count, Executor threads) {
            var found = new ArrayList<CompletableFuture<Integer>>();
            for (int i = 0; i < count; i++) {
                int turn = i;
                double side = Math.cos(Math.PI * i);
                found.add(CompletableFuture.supplyAsync(() -> (int) side * (1000 / (turn - 700)), threads));
            }
            return CompletableFuture.allOf(found.toArray(CompletableFuture[]::new)).thenApply(done -> found.stream().map(CompletableFuture::join).toList());
        }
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
        public static Thread optimized;
        private static final Fixer rules = create(Runnable::run);
        public static Fixer create(Executor executor) { return new Rules().build(executor); }
        public static Fixer get() { return rules; }
        public static CompletableFuture<?> optimize(Set<String> kinds) {
            optimized = Thread.currentThread();
            return CompletableFuture.completedFuture(kinds);
        }
    }

    public static class Reports {
        public static final List<Thread> written = new ArrayList<>();
        public static void preload() {
            Reserve.allocate();
            if (!"Don't panic!".isEmpty()) written.add(Thread.currentThread());
        }
    }

    public static class Reserve {
        public static byte[] bytes;
        public static void allocate() { bytes = new byte[1]; }
    }

    public static class Registries {
        public static Object type;
        public static void start() {
            if ("Unable to load registries".isEmpty()) throw new IllegalStateException();
            type = Schemas.get().getSchema(1).getChoiceType("entity", "pig");
        }
    }

    public static class Game {
        public static Fixer fixers;
        public Game() { if (!"Stopping!".isEmpty()) fixers = Schemas.get(); }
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
            var rules = Schemas.optimize(Kinds.ALL);
            Reports.preload();
            Registries.start();
            rules.join();
            new Game();
        }
    }

    /** Older clients load no native library here. */
    public static class Early {
        public static void main(String[] args) {
            Reports.preload();
            Registries.start();
            new Game();
        }
    }

    private static final Map<Class<?>, String> LIBRARY = Map.ofEntries(Map.entry(Voice.class, "com/mojang/text2speech/Narrator"),
        Map.entry(Engine.class, "com/mojang/text2speech/Engine"), Map.entry(Rules.class, "com/mojang/datafixers/DataFixerBuilder"),
        Map.entry(Fixer.class, "com/mojang/datafixers/DataFixer"),
        Map.entry(Updater.class, "com/mojang/datafixers/DataFixerUpper"), Map.entry(Schema.class, "com/mojang/datafixers/schemas/Schema"), Map.entry(Device.class, "org/lwjgl/openal/ALC10"),
        Map.entry(Access.class, "com/sun/jna/Native"), Map.entry(Library.class, "org/lwjgl/system/Library"), Map.entry(Messages.class, "ca/weblite/objc/Runtime"),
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
            for (var type : List.of(Mode.class, Screen.class, Kinds.class, Natives.class, Schemas.class,
                    Reports.class, Reserve.class, Registries.class, Game.class, Icon.class, Resources.class, Condition.class, Property.class, Selector.class, Reload.class,
                    Spot.class, Formula.class, Sum.class, Noise.class, Place.class, Weather.class, Zoom.class, Block.class, Paint.class, Blends.class, Land.class, Level.class, Spring.class, Sea.class, Ground.class, Ring.class))
                game.put("game/" + type.getSimpleName(), type(type, "game/" + type.getSimpleName()));
            game.put("game/Speaker", type(speaker, "game/Speaker"));
            game.put("game/Sound", type(sound, "game/Sound"));
            for (String name : duplicates) game.put("copy/" + name, type(Class.forName(TestPasses.class.getName() + "$" + name), "copy/" + name));
            for (var entry : LIBRARY.entrySet()) library.put(entry.getValue(), type(entry.getKey(), entry.getValue()));
            var libraries = jar(root, library);
            var inputs = new Inputs(root, new Inputs.Request(17, jar(root, game), List.of(libraries)));
            assert Startup.BRIDGE.match(new Program(inputs)).isEmpty();
            // The fixture takes the place of the archive whose native code was read.
            var families = Families.ALL.stream().map(family -> new Families.Family(family.id(), family.requires(), family.passes().stream()
                .map(pass -> pass == Startup.BRIDGE ? Startup.bridge(libraries.sha256()) : pass).toList())).toList();
            var result = Compiler.run(inputs, families);
            for (var plan : result.capabilities()) plans.put(plan.id(), plan);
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

    /** Each rule compiles on first use, and nothing compiles them all, not even later. */
    private static void fixers(Client client) throws Exception {
        String rules = "com.mojang.datafixers.DataFixerBuilder";
        client.loadClass("game.Schemas").getMethod("create", Executor.class).invoke(null, (Executor) Runnable::run);
        var transition = client.loadClass("axial.runtime.Presentation").getMethod("complete", boolean.class);
        assert !(boolean) transition.invoke(null, true) && (boolean) transition.invoke(null, false);
        assert client.count(rules, "started") > 0 && client.count(rules, "compiled") == 0;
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

    // Only the class path of Java 8 has an index. The platform answers for every other loader.
    private static void files(Client client) throws Exception {
        var type = client.loadClass("game.Resources");
        assert client.refusal("asset_lookup") == null;
        for (String name : List.of("/assets/absent.json", "/java/lang/Object.class"))
            assert Objects.equals(type.getMethod("find", String.class).invoke(null, name), type.getResource(name));
        assert type.getMethod("open", String.class).invoke(null, "absent.json") == null;
        assert (boolean) type.getMethod("matches", File.class, String.class).invoke(null, new File("x/../name"), "name");
    }

    // The game loads its library on the entry thread.
    private static void startup(Client client, boolean later) throws Exception {
        boolean beside = Runtime.getRuntime().availableProcessors() > 1;
        var entry = Thread.currentThread();
        client.loadClass(Startup.MAIN.replace('/', '.')).getMethod("main", String[].class).invoke(null, (Object) new String[0]);
        assert client.loadClass("game.Natives").getField("loaded").get(null) == (later ? entry : null);
        if (later) assert client.loadClass("com.sun.jna.Native").getField("started").get(null) == entry;
        // Nothing builds the fixers before old data arrives or the title is up.
        String rules = "com.mojang.datafixers.DataFixerBuilder";
        assert client.count("com.mojang.datafixers.schemas.Schema", "asked") == 0 && client.loadClass("game.Registries").getField("type").get(null) == null;
        var fixers = client.loadClass("game.Game").getField("fixers").get(null);
        var update = client.loadClass("com.mojang.datafixers.DataFixer").getMethod("update", String.class, Object.class, int.class, int.class);
        assert update.invoke(fixers, "level", entry, 2, 2) == entry && client.count(rules, "started") == 0;
        if (beside) assert update.invoke(fixers, "level", entry, 1, 2).equals("updated") && client.count(rules, "started") == 1;
        // The game has a loader of its own here, as with mods: the memory is set aside in time, and nobody writes the report.
        assert client.loadClass("game.Reserve").getField("bytes").get(null) != null;
        client.loadClass("axial.runtime.Fixers").getMethod("resume").invoke(null);
        for (var worker : Thread.getAllStackTraces().keySet()) if (worker.getName().equals("Prepare data fixers")) worker.join();
        assert ((List<?>) client.loadClass("game.Reports").getField("written").get(null)).isEmpty();
        assert client.count(rules, "started") == 1 && client.count(rules, "compiled") == 0;
        var optimized = client.loadClass("game.Schemas").getField("optimized").get(null);
        assert optimized != entry && (optimized != null) == later;
        assert client.plans.get("startup").ownedClasses().containsAll(Set.of(Startup.MAIN, "game/Icon"));
        var messages = (List<?>) client.loadClass("ca.weblite.objc.Runtime").getField("INSTANCE").get(null);
        var show = client.loadClass("game.Icon").getMethod("show", boolean.class);
        show.invoke(null, false);
        assert beside || messages.isEmpty();
        for (int i = 0; i < 2; i++) show.invoke(null, true);
        int early = beside ? 1 : 0;
        assert messages.subList(early, messages.size()).equals(Arrays.asList(entry, null, null)) && (early == 0 || messages.get(0) != entry);
    }

    /** Every sum asks both noises. One place asks each of them once and forgets nothing but a value that is no number. */
    private static void climate(Client client) throws Exception {
        assert client.refusal("climate_noises") == null;
        var type = client.loadClass("game.Weather");
        Object weather = type.getConstructor().newInstance();
        var at = type.getMethod("at", int.class, int.class, int.class);
        assert at.invoke(weather, 1, 2, 3).equals("6.5 19.5 6.5 19.5 6.5 19.5") && client.count("game.Noise", "asked") == 2;
        assert at.invoke(weather, 1, 2, 4).equals("7.5 22.5 7.5 22.5 7.5 22.5") && client.count("game.Noise", "asked") == 4;
        assert at.invoke(weather, -9, 0, 0).equals("NaN NaN NaN NaN NaN NaN") && client.count("game.Noise", "asked") == 16;
        assert (double) type.getMethod("elsewhere", int.class).invoke(weather, 1) == 4.5 && client.count("game.Noise", "asked") == 19;
    }

    /** Near and far corners of several worlds, each more than once, so that they also meet in one place of the table. */
    private static void corners(Client client) throws Exception {
        assert client.refusal("biome_corners") == null;
        var at = client.loadClass("game.Zoom").getMethod("at", long.class, int.class, int.class, int.class, double.class, double.class, double.class);
        for (long seed : new long[] {0, 22, -7})
            for (int i = 0; i < 4000; i++) {
                int x = i % 40 * 16 - 300, y = i % 7 - 3, z = i % 3 * 7_500_000 - 7_500_000;
                assert (double) at.invoke(null, seed, x, y, z, 0.25, -0.5, -1.0) == Zoom.at(seed, x, y, z, 0.25, -0.5, -1.0);
            }
    }

    /** Two worlds and two kinds of colours side by side, and the biomes change whenever the game forgets its colours. */
    private static void colours(Client client) throws Exception {
        assert client.refusal("colour_blend") == null;
        var walk = client.loadClass("game.Land").getMethod("walk", boolean.class);
        for (boolean later : new boolean[] {false, true}) {
            String[] is = ((String) walk.invoke(null, later)).split("/"), was = Land.walk(later).split("/");
            assert is[0].equals(was[0]) && Integer.parseInt(is[1]) < Integer.parseInt(was[1]) / 2;
        }
    }

    /** The same springs for every block, in the same order, whether they are near, equally far or all alike. */
    private static void springs(Client client) throws Exception {
        assert client.refusal("nearest_springs") == null;
        for (int corner : new int[] {0, 16, -16}) assert client.loadClass("game.Ground").getMethod("land", int.class).invoke(null, corner).equals(Ground.land(corner));
    }

    /** Other work gets its turn between the searches, and a search that fails tells the game why. */
    private static void turns(Client client) throws Exception {
        assert client.refusal("search_turns") == null;
        var search = client.loadClass("game.Ring").getMethod("search", int.class, Executor.class);
        var threads = Executors.newSingleThreadExecutor();
        try {
            var found = (CompletableFuture<?>) search.invoke(null, 600, threads);
            assert CompletableFuture.supplyAsync(() -> !found.isDone(), threads).get();
            var values = (List<?>) found.get();
            for (int i = 0; i < 600; i++) assert (int) values.get(i) == (i % 2 == 0 ? 1 : -1) * (1000 / (i - 700));
            try {
                ((CompletableFuture<?>) search.invoke(null, 701, threads)).join();
                assert false;
            } catch (CompletionException failure) {
                assert failure.getCause() instanceof ArithmeticException;
            }
        } finally {
            threads.shutdown();
        }
    }

    static void verify(Path root) throws Exception {
        for (int i = 0; i < 256; i++) {
            double channel = i / 255f;
            for (double value : new double[]{channel, Math.nextUp(channel), Math.nextDown(channel)})
                for (double power : new double[]{2.2, 1 / 2.2})
                    assert Double.compare(Gamma.pow(value, power), Math.pow(value, power)) == 0;
        }
        var client = new Client(root, Speaker.class);
        assert client.refusal("model_roots") == null;
        var selector = client.loadClass("game.Selector").getConstructor().newInstance();
        assert (boolean) selector.getClass().getMethod("matches").invoke(selector);
        speech(client, true);
        // Without the splash edit nothing resumes the warmup, so load its owner explicitly.
        client.classes.putIfAbsent("axial/runtime/Presentation", TestPasses.class.getResourceAsStream(
            "/axial/runtime/Presentation.class").readAllBytes());
        fixers(client);
        audio(client);
        for (var main : List.of(Main.class, Early.class)) startup(new Client(root, main, Speaker.class, Sound.class), main == Main.class);
        files(client);
        climate(client);
        corners(client);
        colours(client);
        springs(client);
        turns(client);
        devices(root, null);
        devices(root, "headphones");
        assert client.refusal("archive_index") == Reason.MISSING;
        speech(new Client(root, Counting.class), false);
        var copies = new Client(root, Speaker.class, "Speaker", "Schemas", "Sound");
        for (String id : List.of("speech", "lazy_dfu", "audio_init")) assert copies.refusal(id) == Reason.AMBIGUOUS;
        assert copies.refusal("screen_narration") == Reason.MISSING_PREREQUISITE;
    }
}
