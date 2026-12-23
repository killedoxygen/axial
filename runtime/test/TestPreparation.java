package axial.runtime;

import java.awt.image.BufferedImage;
import java.io.*;
import java.lang.invoke.*;
import java.net.*;
import java.nio.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Predicate;
import java.util.zip.*;
import javax.imageio.ImageIO;

public final class TestPreparation {
    // Every lookup of one reload shares its results. The next reload starts without them.
    private static void lifetime() {
        Preparation.start();
        var first = Preparation.active;
        var names = List.of("block/stone.png", "item/stick.png");
        first.keep("textures", names);
        first.keep("textures", List.of("block/dirt.png"));
        first.keep("models", Collections.nCopies(48000, "stone.json"));
        assert first.listing("textures") == names && first.listing("models") == null;
        Preparation.start();
        assert Preparation.active == first;
        var reload = new CompletableFuture<Void>();
        var next = new CompletableFuture<Void>();
        Preparation.finishWith(reload);
        assert Preparation.active == first;
        reload.completeExceptionally(new IOException("reload"));
        assert Preparation.active == null;
        Preparation.start();
        Preparation.finishWith(next);
        next.complete(null);
        assert Preparation.active == null;
    }

    // The direct decoder must build what ImageIO builds and leave every other file to it.
    private static void images() throws IOException {
        var random = new Random(7);
        for (int type : new int[]{BufferedImage.TYPE_4BYTE_ABGR, BufferedImage.TYPE_3BYTE_BGR, BufferedImage.TYPE_BYTE_INDEXED,
                BufferedImage.TYPE_BYTE_GRAY, BufferedImage.TYPE_BYTE_BINARY}) {
            var image = new BufferedImage(33, 17, type);
            for (int y = 0; y < 17; y++) for (int x = 0; x < 33; x++) image.setRGB(x, y, x > 20 ? 0xff336699 : random.nextInt());
            var out = new ByteArrayOutputStream();
            ImageIO.write(image, "png", out);
            byte[] file = out.toByteArray();
            var expected = ImageIO.read(new ByteArrayInputStream(file));
            var direct = Images.decode(ByteBuffer.wrap(file));
            assert (direct != null) == (type == BufferedImage.TYPE_4BYTE_ABGR || type == BufferedImage.TYPE_3BYTE_BGR
                || type == BufferedImage.TYPE_BYTE_INDEXED);
            var actual = Images.read(new ByteArrayInputStream(file));
            assert actual.getType() == expected.getType() && actual.getTransparency() == expected.getTransparency();
            assert Arrays.equals(actual.getRGB(0, 0, 33, 17, null, 0, 33), expected.getRGB(0, 0, 33, 17, null, 0, 33));
            for (int end = 0; end < file.length - 12; end += 7) assert Images.decode(ByteBuffer.wrap(file, 0, end)) == null;
        }
        assert Images.read(new ByteArrayInputStream(new byte[80])) == null;
    }

    private static void glyphs() throws Throwable {
        for (int i = 0; i < 256; i++)
            assert Glyphs.digit((byte)i) == "0123456789ABCDEF".indexOf(i);
        assert Glyphs.loaded(List.of(1, 2), null, Byte.class, Integer.class);
        assert !Glyphs.loaded(List.of(1, "custom"), null, Byte.class, Integer.class);
        var unwrap = MethodHandles.lookup().findVirtual(Optional.class, "get", MethodType.methodType(Object.class));
        assert Glyphs.loaded(List.of(Optional.of(1)), unwrap, Integer.class);
    }

    // Two properties: every pair of states that differ in one value reaches the other, and only through that value.
    private static void neighbours() {
        Object[][] domains = {{false, 1000}, {"x", "y", "z"}};
        Object[] states = {"false x", "false y", "false z", "1000 x", "1000 y", "1000 z"};
        var all = Neighbours.of(new Object[]{"first", "second"}, domains, new int[]{3, 1}, states);
        for (int i = 0; i < states.length; i++) {
            for (int k = 0; k < 2; k++)
                assert Neighbours.get(all[i], "first", k == 0 ? (Object) false : Integer.valueOf(1000), states[i]) == (k == i / 3 ? null : states[k * 3 + i % 3]);
            for (int k = 0; k < 3; k++)
                assert Neighbours.get(all[i], "second", domains[1][k], states[i]) == (k == i % 3 ? null : states[i / 3 * 3 + k]);
            assert Neighbours.get(all[i], "first", "x", states[i]) == null && Neighbours.get(all[i], "third", "x", states[i]) == null;
            assert Neighbours.get(all[i], "second", null, states[i]) == null && Neighbours.get(all[i], null, "x", states[i]) == null;
        }
        assert Neighbours.of(new Object[0], new Object[0][], new int[0], new Object[]{"only"}).length == 1;
    }

    private static void roots() {
        var seen = new ArrayList<Object>();
        Object shared = new String("wall"), custom = new Date();
        Models.roots(Arrays.asList(shared, shared, custom, custom, null), seen::add, String.class);
        assert seen.equals(Arrays.asList(shared, custom, custom, null));
    }

    private static void failNative() throws IOException { throw new IOException("native"); }

    private static final AtomicBoolean joined = new AtomicBoolean();

    static final class Broken {
        static { joined.set(true); if (joined.get()) throw new IllegalStateException("broken"); }
    }

    // The original call fails first. An initializer's own error waits for the place that needed it.
    private static void overlap() throws Throwable {
        var fail = MethodHandles.lookup().findStatic(TestPreparation.class, "failNative", MethodType.methodType(void.class));
        String broken = TestPreparation.class.getName() + "$Broken";
        try {
            Startup.load(TestPreparation.class, "test", "", broken, fail);
            throw new AssertionError();
        } catch (IOException expected) {
            assert joined.get() && expected.getMessage().equals("native");
        }
        Startup.check();
        for (var types : List.of(List.of("", broken), List.of(broken, ""))) {
            Startup.load(TestPreparation.class, "test", types.get(0), types.get(1), MethodHandles.empty(MethodType.methodType(void.class)));
            try {
                Startup.check();
                throw new AssertionError();
            } catch (LinkageError expected) {
                Startup.check();
            }
        }
        var last = MethodHandles.lookup().findStatic(TestPreparation.class, "report", MethodType.methodType(void.class));
        var idle = MethodHandles.empty(MethodType.methodType(void.class));
        Startup.load(TestPreparation.class, "test", "", "", last, idle);
        assert reports.equals(List.of("Prepare crash reports"));
        Startup.check();
        Startup.report(last);
        Startup.report(last);
        assert reports.equals(List.of("Prepare crash reports", Thread.currentThread().getName()));
        // The native call fails first, then an initializer and then the report, whichever thread finished first.
        try {
            Startup.load(TestPreparation.class, "test", "", broken, last, fail);
            throw new AssertionError();
        } catch (IOException expected) {
            assert reports.size() == 3;
        }
        Startup.check();
        Startup.report(last);
        assert reports.size() == 4 && reports.get(3).equals(Thread.currentThread().getName());
        Startup.load(TestPreparation.class, "test", "", broken, last, idle);
        try {
            Startup.check();
            throw new AssertionError();
        } catch (LinkageError expected) {
            assert reports.size() == 5;
        }
        try {
            Startup.load(TestPreparation.class, "test", "", broken, fail, idle);
            Startup.check();
            throw new AssertionError();
        } catch (LinkageError expected) {
            assert expected instanceof NoClassDefFoundError;
        }
        Startup.load(TestPreparation.class, "test", "", TestPreparation.class.getName() + "$Meeting", MethodHandles.lookup().findStatic(TestPreparation.class,
            "meet", MethodType.methodType(void.class)), idle);
        Startup.check();
        Startup.report(fail);
        Startup.load(TestPreparation.class, "test", "", "", fail, idle);
        Startup.check();
        try {
            Startup.report(last);
            throw new AssertionError();
        } catch (IOException expected) {
            assert reports.size() == 5;
        }
    }

    static final class Fresh { static { report(); } }

    static final class Early { static { if (joined.get()) throw new IllegalStateException("early"); } }

    // The report ends before the game goes on. Its error waits for the original call and yields to any earlier one.
    private static void fixers() throws Throwable {
        String self = TestPreparation.class.getName() + "$", entry = Thread.currentThread().getName();
        var report = MethodHandles.lookup().findStatic(TestPreparation.class, "report", MethodType.methodType(void.class));
        var fail = MethodHandles.lookup().findStatic(TestPreparation.class, "failNative", MethodType.methodType(void.class));
        reports.clear();
        Startup.fixers(TestPreparation.class, "test", "", self + "Fresh", report);
        Startup.report(fail);
        assert reports.size() == 2 && reports.containsAll(List.of(entry, "Prepare crash reports"));
        Startup.report(report);
        assert reports.size() == 3 && reports.get(2).equals(entry);
        Startup.fixers(TestPreparation.class, "test", "", "", fail);
        try {
            Startup.report(report);
            throw new AssertionError();
        } catch (IOException expected) {
            assert reports.size() == 3;
        }
        // An error of a shared type comes before the report starts. One of the fixers comes before the report's own.
        for (var types : List.of(List.of(self + "Broken", ""), List.of("", self + "Early"))) {
            try {
                Startup.fixers(TestPreparation.class, "test", types.get(0), types.get(1), types.get(0).isEmpty() ? fail : report);
                throw new AssertionError();
            } catch (ExceptionInInitializerError expected) {
                assert types.get(0).isEmpty() && expected.getCause().getMessage().equals("early");
            } catch (NoClassDefFoundError expected) {
                assert !types.get(0).isEmpty() && reports.size() == 3;
            }
        }
    }

    static final class Native { static { report(); } }

    static final class Unloaded { static { if (joined.get()) throw new UnsatisfiedLinkError("library"); } }

    // The library starts on its own thread. Its error appears where the game asks for it, in the original form.
    private static void natives() throws Throwable {
        String self = TestPreparation.class.getName() + "$";
        reports.clear();
        Startup.loaded();
        Startup.natives(self + "Native");
        Startup.loaded();
        assert reports.equals(List.of("Prepare native access"));
        System.setProperty("jna.tmpdir", "folder");
        Startup.natives(self + "Unloaded");
        Startup.loaded();
        System.clearProperty("jna.tmpdir");
        Startup.natives(self + "Unloaded");
        try {
            Startup.loaded();
            throw new AssertionError();
        } catch (UnsatisfiedLinkError expected) {
            assert expected.getMessage().equals("library");
        }
        Startup.loaded();
    }

    private static final List<String> setups = new CopyOnWriteArrayList<>();

    static final class Bridge {
        static { init(); }
        private static void init() { setups.add(Thread.currentThread().getName()); }
    }

    static final class Unbridged {
        static { init(); }
        private static void init() { throw new UncheckedIOException(new IOException("bridge")); }
    }

    // The native setup also runs where the game first needs it. An error keeps its original form and place.
    private static void bridge() throws Throwable {
        String self = TestPreparation.class.getName() + "$", entry = Thread.currentThread().getName();
        Startup.bridged();
        Startup.bridge(TestPreparation.class, "test", "", self + "Bridge");
        Startup.bridged();
        assert setups.equals(List.of("Prepare window bridge", entry));
        Startup.bridged();
        assert setups.size() == 2;
        for (var types : List.of(List.of("", self + "Unbridged"), List.of(self + "Broken", self + "Bridge"))) {
            Startup.bridge(TestPreparation.class, "test", types.get(0), types.get(1));
            try {
                Startup.bridged();
                throw new AssertionError();
            } catch (ExceptionInInitializerError expected) {
                assert types.get(0).isEmpty() && expected.getCause().getCause().getMessage().equals("bridge");
            } catch (NoClassDefFoundError expected) {
                assert !types.get(0).isEmpty();
            }
            Startup.bridged();
        }
        assert setups.size() == 2;
    }

    private static final CyclicBarrier together = new CyclicBarrier(2);

    static final class Meeting { static { meet(); } }

    private static void meet() {
        try {
            together.await(10, TimeUnit.SECONDS);
        } catch (Exception alone) {
            throw new IllegalStateException(alone);
        }
    }

    private static final List<String> reports = Collections.synchronizedList(new ArrayList<>());

    private static void report() { reports.add(Thread.currentThread().getName()); }

    private static URL archive(String name, Object... files) throws IOException {
        var file = File.createTempFile(name, ".jar");
        file.deleteOnExit();
        try (var zip = new ZipOutputStream(new FileOutputStream(file))) {
            for (int i = 0; i < files.length; i += 2) {
                zip.putNextEntry(new ZipEntry((String) files[i]));
                zip.write((byte[]) files[i + 1]);
            }
        }
        return file.toURI().toURL();
    }

    // The index names the archive that the loader would choose. It declines every path that it cannot see through.
    private static void assets() throws Exception {
        byte[] file = {1, 2, 3};
        var first = archive("first", "assets/a.json", file, "Game.class", file);
        var second = archive("second", "assets/a.json", file, "assets/dir/", new byte[0], "assets/b c.json", file, "other/a.json", file);
        var found = new HashMap<String, Assets.Archive>();
        assert Assets.list(first, found) && Assets.list(second, found) && Assets.list(new URL(first + ".absent"), found);
        assert found.keySet().equals(Set.of("assets/a.json", "assets/dir", "assets/b c.json"));
        try (var loader = new URLClassLoader(new URL[]{first, second}, null)) {
            for (String name : List.of("assets/a.json", "assets/b c.json"))
                assert new URL(found.get(name).root, name.replace(" ", "%20")).toString().equals(loader.getResource(name).toString());
        }
        try (var in = found.get("assets/a.json").open("assets/a.json")) { assert Arrays.equals(in.readAllBytes(), file); }
        String link = "Manifest-Version: 1.0\r\nClass-Path: " + new File(second.toURI()).getName() + "\r\n\r\n";
        var folder = new File(first.toURI()).getParentFile().toURI().toURL();
        assert !Assets.list(folder, found) && !Assets.list(archive("linked", "META-INF/MANIFEST.MF", link.getBytes()), found);
        assert Assets.list(archive("plain", "META-INF/MANIFEST.MF", link.replace("Class-Path", "Other").getBytes()), found);
        var damaged = new File(archive("damaged", "assets/a.json", file).toURI());
        try (var out = new FileOutputStream(damaged, true)) { out.write(0); }
        assert !Assets.list(damaged.toURI().toURL(), found);
        for (String inside : List.of("/assets/a.json", "/assets/../a.json", "/assets/A.json", "/other/a.json", "/")) {
            var path = new File(new File(first.toURI()).getParent() + "/x/../y.jar!" + inside);
            var url = new File("file:" + path.getPath());
            // Windows takes no colon there. The first answer and the kept one are both compared.
            for (int turn = 0; turn < 2; turn++) assert canonical(() -> Assets.getCanonicalPath(url)).equals(canonical(url::getCanonicalPath));
            assert Assets.getCanonicalPath(path).equals(path.getCanonicalPath());
        }
        for (String name : List.of("/axial/runtime/Assets.class", "/assets/absent.png", "assets/absent.png"))
            assert Objects.equals(Assets.getResource(Assets.class, name), Assets.class.getResource(name))
                && (Assets.getResourceAsStream(Assets.class, name) == null) == (Assets.class.getResource(name) == null);
    }

    private static String canonical(Callable<String> path) throws Exception {
        try { return path.call(); }
        catch (IOException refusal) { return refusal.toString(); }
    }

    private static final List<Long> closed = Collections.synchronizedList(new ArrayList<>());

    private static boolean close(long device) { return closed.add(device); }

    // A mod can keep the request itself from being edited. Then nobody takes the prepared device.
    private static void device() throws Throwable {
        var find = MethodHandles.lookup();
        var open = MethodHandles.dropArguments(MethodHandles.constant(long.class, 5L), 0, ByteBuffer.class);
        Audio.prepare(open, find.findStatic(TestPreparation.class, "close", MethodType.methodType(boolean.class, long.class)));
        Audio.expire(0);
        Audio.expire(0);
        assert closed.equals(Runtime.getRuntime().availableProcessors() < 2 ? List.of() : List.of(5L));
        assert Audio.open((ByteBuffer) null, MethodHandles.dropArguments(MethodHandles.constant(long.class, 6L), 0, ByteBuffer.class)) == 6;
    }

    // One 2 by 3 sprite in a 16 by 8 atlas with a border of one texel.
    private static void atlas() {
        var source = IntBuffer.wrap(new int[]{1, 2, 3, 4, 5, 6});
        for (int level = 0; level < 2; level++) {
            var blocks = Atlas.blocks(2, 16, 8);
            float[] block = {2f / 16, 0, 0, 0, 0, 2f / 8, 0, 0, 0, 0, -1, 0, -1, -1, 0, 1, 4, 0, 0, 0, 0, 5, 0, 0, 0, 0, 1, 0, 3, 2, 0, 1, .5f, 1 / 3f};
            for (int i = 0; i < block.length; i++) blocks.putFloat(level * Atlas.BLOCK + i * 4, block[i]);
            blocks.putInt(level * Atlas.BLOCK + block.length * 4, level);
            var target = IntBuffer.allocate(16 * 8);
            assert Atlas.place(blocks, level, source, 2, 3, target, 16, 8);
            int[] rows = {1, 1, 3, 5, 5};
            for (int y = 0; y < 8; y++) for (int x = 0; x < 16; x++) {
                boolean inside = x >= 3 && x < 7 && y >= 2 && y < 7;
                assert target.get(y * 16 + x) == (inside ? rows[y - 2] + (x < 5 ? 0 : 1) : 0);
            }
            // Another scale, place, rotation or level belongs to the graphics device.
            for (int i : new int[]{1, 12, 16, 17, 28, 32}) {
                float kept = blocks.getFloat(level * Atlas.BLOCK + i * 4);
                blocks.putFloat(level * Atlas.BLOCK + i * 4, kept + (i == 28 ? 20 : .5f));
                assert !Atlas.place(blocks, level, source, 2, 3, target, 16, 8);
                blocks.putFloat(level * Atlas.BLOCK + i * 4, kept);
            }
            assert !Atlas.place(blocks, 1 - level, source, 2, 3, target, 16, 8);
        }
        assert Atlas.blocks(1, 1 << 14, 1 << 13) == null;
    }

    private static CallSite support;
    private static MethodHandle comparison;

    private static void abortBootstrap() throws Throwable {
        support = Geometry.support(MethodHandles.lookup(), "support", comparison.type(), comparison);
        var test = support.dynamicInvoker();
        Object face = new Object(), mask = new Object(), op = new Object();
        assert (boolean) test.invokeExact(face, mask, op);
        assert (boolean) test.invokeExact(face, mask, op);
        assert !(boolean) test.invokeExact(face, new Object(), op);
        throw new EOFException();
    }

    private static void geometry() throws Throwable {
        var once = new AtomicBoolean(true);
        var change = MethodHandles.lookup().findVirtual(AtomicBoolean.class, "getAndSet",
            MethodType.methodType(boolean.class, boolean.class)).bindTo(once);
        comparison = MethodHandles.dropArguments(MethodHandles.insertArguments(change, 0, false),
            0, Object.class, Object.class, Object.class);
        try {
            Geometry.bootstrap(MethodHandles.lookup().findStatic(TestPreparation.class, "abortBootstrap",
                MethodType.methodType(void.class)));
            throw new AssertionError();
        } catch (EOFException expected) {
            assert !once.get() && support.getTarget() == comparison;
        }
    }

    private static void shaders() throws Throwable {
        var compiler = new Object();
        var device = new Object();
        record Texts() {}
        Object source = new Texts(), other = new Texts();
        var allocate = MethodHandles.lookup().findStatic(ByteBuffer.class, "allocate",
            MethodType.methodType(ByteBuffer.class, int.class));
        var pristine = ByteBuffer.wrap(new byte[]{1, 2, 3});
        var original = MethodHandles.dropArguments(MethodHandles.constant(ByteBuffer.class, pristine),
            0, Collections.nCopies(7, Object.class));
        Preparation.active = new Preparation();
        var first = Shaders.compile(compiler, "id", "text", 1, "options", source, device, Texts.class, allocate, original);
        first.put(0, (byte) 4);
        var second = Shaders.compile(compiler, "id", "text", 1, "options", source, device, Texts.class, allocate, original);
        assert first != second && second.get(0) == 1;
        assert Shaders.compile(compiler, "id", "text", 1, "options", source, new Object(), Texts.class, allocate, original) == first;
        assert Shaders.compile(compiler, "id", "text", 1, "options", new Object(), device, Texts.class, allocate, original) == first;
        assert Shaders.compile(compiler, "id", "other", 1, "options", source, device, Texts.class, allocate, original) == first;
        // The preloaded interface has its own source. The reload that follows starts over.
        assert Shaders.compile(compiler, "id", "text", 1, "options", other, device, Texts.class, allocate, original) == first;
        assert Shaders.compile(compiler, "id", "text", 1, "options", other, device, Texts.class, allocate, original) != first;
        Preparation.active = null;
        assert Shaders.compile(compiler, "id", "text", 1, "options", source, device, Texts.class, allocate, original) == first;
    }

    private static void predicates() throws Throwable {
        class Condition {
            int calls;
            Predicate<Object> compile(Object state) { calls++; return state::equals; }
        }
        var compile = MethodHandles.lookup().findVirtual(Condition.class, "compile",
            MethodType.methodType(Predicate.class, Object.class));
        var condition = new Condition();
        Object state = new Object();
        try {
            Preparation.active = new Preparation();
            var first = Models.compile(condition, state, Condition.class, compile);
            assert first == Models.compile(condition, state, Condition.class, compile);
            assert condition.calls == 1;
            Models.compile(condition, new Object(), Condition.class, compile);
            Models.compile(condition, state, Object.class, compile);
            assert condition.calls == 3;
        } finally {
            Preparation.active = null;
        }
        Models.compile(condition, state, Condition.class, compile);
        Models.compile(condition, state, Condition.class, compile);
        assert condition.calls == 5;
    }

    private static void narration() throws Throwable {
        var state = new AtomicBoolean(false);
        var status = MethodHandles.lookup().findVirtual(AtomicBoolean.class, "get", MethodType.methodType(boolean.class));
        var active = MethodHandles.dropArguments(MethodHandles.constant(boolean.class, true), 0, AtomicBoolean.class);
        assert Speech.automatic(state, active);
        var engine = Speech.create(status, Boolean.FALSE);
        assert !Speech.automatic(state, active);
        state.set(true);
        assert Speech.automatic(state, active);
        engine.clear();
        engine.destroy();
    }

    public static void verify() throws Throwable {
        predicates();
        narration();
        lifetime();
        glyphs();
        images();
        roots();
        overlap();
        fixers();
        natives();
        bridge();
        neighbours();
        assets();
        atlas();
        device();
        geometry();
        shaders();
        assert !Presentation.complete(true);
        assert Presentation.title(2000f) == 2000f;
        assert Presentation.complete(false);
        assert Presentation.title(2000f) == 200f;
        assert !Presentation.complete(false);
        assert Presentation.exit(false) == 1000f;
        System.out.println("Preparation checks passed");
    }
}
