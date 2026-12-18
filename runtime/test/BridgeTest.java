package axial;

import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Collection;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.FutureTask;
import java.util.concurrent.TimeUnit;
import java.util.function.Function;
import java.util.function.Predicate;
import java.util.stream.Stream;
import java.util.zip.InflaterInputStream;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;
import axial.runtime.asm.ClassReader;
import axial.runtime.asm.ClassWriter;

public final class BridgeTest {
    private static int calls;

    private static boolean join(Object face, Object mask, Object operation) {
        calls++;
        return face == mask;
    }

    public static void main(String[] args) throws Throwable {
        assert Bridge.start != 0;
        assert Target.select("1.21.1", 25) == null;
        assert Target.select("26.1.2", 21) == null;
        assert Target.select("unknown", 21) == null;
        assert Target.select("1.0", 8).wrapper;
        assert Target.select("1.8.9", 8).screen.classic;
        assert Target.select("1.17", 16).screen.pose;
        assert Target.select("1.20.4", 17).shapes == null;
        assert Target.select("1.20.5", 21).shapes != null;
        assert Target.select("1.20.1", 17).titleReturns == 2;
        assert Target.select("1.21.6", 21).titleReturns == 1;
        assert Target.select("26.4.1", 25).screen.cursor;
        var initial = new Object();
        assert Menu.overlayDuration(initial, false) == 100f;
        assert Menu.overlayDuration(initial, true) == 1000f;
        assert Menu.overlayDuration(new Object(), false) == 1000f;
        assert Menu.titleDuration(initial, 2000f) == 200f;
        assert Menu.titleDuration(new Object(), 2000f) == 2000f;
        try (var rows = new java.io.BufferedReader(new java.io.InputStreamReader(
                Target.class.getResourceAsStream("releases.tsv"), java.nio.charset.StandardCharsets.US_ASCII))) {
            for (String line : rows.lines().toList()) {
                var fields = line.split("\t");
                var game = Target.select(fields[0], Integer.parseInt(fields[1]));
                assert fields.length == 17 && game.classes.size() >= 2;
                assert (game.fonts == null) == fields[13].equals("-");
                assert game.titleReturns == 1 || game.titleReturns == 2;
                assert game.shapes == null || !fields[9].equals("-");
                assert game.classes.containsKey("net/minecraft/world/level/block/WallBlock") == fields[0].startsWith("26.");
                boolean named = fields[0].startsWith("26.");
                assert game.classes.containsKey("net/minecraft/client/Minecraft") == named;
                assert game.classes.containsKey("net/minecraft/client/main/Main") == (named && !fields[0].startsWith("26.1"));
                assert game.classes.values().stream().anyMatch(patch -> patch.hook == Target.Hook.UNIHEX) == (game.fonts != null);
                for (var patch : game.classes.values()) assert patch.digest.matches("[0-9a-f]{64}");
            }
        }
        var lookup = MethodHandles.lookup();
        var type = MethodType.methodType(boolean.class, Object.class, Object.class, Object.class);
        var original = lookup.findStatic(BridgeTest.class, "join", type);
        var face = new Object();
        var op = new Object();

        Support.begin();
        Function<String, Object> build = state -> new Object();
        var outline = Support.wall(build, Stream::of, 16, 14);
        var shape = outline.apply("post");
        assert Support.wall(build, Stream::of, 16, 14).apply(new String("post")) == shape;
        assert outline.apply("side") != shape;
        assert Support.wall(build, Stream::of, 24, 24).apply("post") != shape;
        assert Support.wall(build, Stream::of, 16, 24) == build;
        assert Support.wall(build, Stream::of, 24, 14) == build;
        var center = Support.link(lookup, "support", type, original);
        var rigid = Support.link(lookup, "support", type, original);
        var test = center.dynamicInvoker();
        assert (boolean) test.invoke(face, face, op);
        assert (boolean) test.invoke(face, face, op);
        assert !(boolean) test.invoke(face, new Object(), op);
        assert (boolean) test.invoke(face, face, new Object());
        assert !(boolean) rigid.dynamicInvoker().invoke(face, op, op);
        assert calls == 4 && Support.hits == 1;

        var worker = new FutureTask<Boolean>(() -> {
            assert outline.apply("post") != shape;
            assert Support.wall(build, Stream::of, 16, 14) == build;
            try {
                return (boolean) test.invoke(face, face, op);
            } catch (Throwable failure) {
                throw new AssertionError(failure);
            }
        });
        var thread = Thread.startVirtualThread(worker);
        thread.join();
        assert worker.get() && calls == 5 && Support.hits == 1;
        Support.finish();
        assert outline.apply("post") != shape;
        assert Support.wall(build, Stream::of, 16, 14) == build;
        assert center.getTarget() == original && rigid.getTarget() == original;
        assert (boolean) test.invoke(face, face, op);
        assert calls == 6 && Support.hits == 1;

        startup();
        initialReload();
        for (int i = 0; i < 256; i++) assert Fonts.digit((byte) i) == "0123456789ABCDEF".indexOf(i);
        coverage();
        transparentPixels();
        textureBuffers();
        fontWarmup();
        models();
        parents();
        faces();
    }

    private static void startup() throws Throwable {
        var main = Thread.currentThread();
        var library = MethodHandles.lookup().findVirtual(Runnable.class, "run", MethodType.methodType(void.class));
        var entered = new CountDownLatch(1);
        var release = new CountDownLatch(1);
        var prepared = new Exception("prepare");
        var libraries = new UnsatisfiedLinkError("native");
        var owner = new Thread[1];
        Runnable load = () -> {
            try {
                assert Thread.currentThread() == main && entered.await(10, TimeUnit.SECONDS);
                main.interrupt();
            } catch (InterruptedException failure) {
                throw new AssertionError(failure);
            } finally {
                release.countDown();
            }
        };
        Startup.overlap(library.bindTo(load), () -> {
            owner[0] = Thread.currentThread();
            entered.countDown();
            release.await();
            throw prepared;
        });
        boolean interrupted = Thread.interrupted();
        assert interrupted && owner[0] != main && !owner[0].isAlive();
        try {
            Startup.check();
            throw new AssertionError("Lost preparation failure");
        } catch (Exception failure) {
            assert failure == prepared;
        }
        try {
            Startup.overlap(library.bindTo((Runnable) () -> { throw libraries; }), () -> {
                owner[0] = Thread.currentThread();
                throw prepared;
            });
            throw new AssertionError("Lost native failure");
        } catch (UnsatisfiedLinkError failure) {
            assert failure == libraries && !owner[0].isAlive();
        }
        Startup.check();
    }

    // Exercise both branches of the emitted constructor, including an accessibility refusal.
    private static void initialReload() throws Throwable {
        var reader = new ClassReader(BridgeTest.class.getResourceAsStream("BridgeTest$Client.class"));
        var writer = new ClassWriter(reader, ClassWriter.COMPUTE_MAXS);
        var adapter = Adapter.forClass(writer, reader.getClassName(), Target.select("26.4.1", 25), Target.Hook.LOAD);
        reader.accept(adapter, ClassReader.EXPAND_FRAMES);
        assert adapter.complete();
        var lookup = MethodHandles.lookup().defineHiddenClass(writer.toByteArray(), true, MethodHandles.Lookup.ClassOption.NESTMATE);
        var construct = lookup.findConstructor(lookup.lookupClass(), MethodType.methodType(void.class, Steps.class));
        var quiet = new Steps(false);
        construct.invoke(quiet);
        assert quiet.calls.equals(List.of("textures", "packs", "reload", "speech", "off", "screen", "ready"));
        var spoken = new Steps(true);
        construct.invoke(spoken);
        assert spoken.calls.equals(List.of("speech", "on", "textures", "screen", "packs", "reload", "ready"));
        var refused = new Steps(true);
        refused.refuse = true;
        try {
            construct.invoke(refused);
            throw new AssertionError("Skipped narrator status check");
        } catch (IllegalStateException expected) {
            assert refused.calls.equals(List.of("speech", "on"));
        }
    }

    private static final class Steps {
        final Boolean enabled;
        final List<String> calls = new ArrayList<>();
        boolean refuse;

        Steps(boolean enabled) { this.enabled = enabled; }
        Steps speech() { calls.add("speech"); return this; }
        void checkStatus(boolean active) {
            calls.add(active ? "on" : "off");
            if (refuse) throw new IllegalStateException();
        }
        void registerPanoramaTextures() { calls.add("textures"); }
        void setScreen() { calls.add("screen"); }
        List<String> openAllSelected() { calls.add("packs"); return calls; }
        List<String> createReload(List<String> packs) { packs.add("reload"); return packs; }
    }

    private static final class Client {
        static final Boolean OFF = Boolean.FALSE;
        final Steps profileKeyPairManager, narrator, reportingContext;

        Client(Steps steps) {
            profileKeyPairManager = steps;
            narrator = steps.speech();
            narrator.checkStatus(steps.enabled != OFF);
            reportingContext = steps;
            steps.registerPanoramaTextures();
            steps.setScreen();
            var packs = steps.openAllSelected();
            var reload = steps.createReload(packs);
            reload.add("ready");
        }
    }

    private static Collection<?> dependencies(Object model) {
        return new ArrayList<>(List.of(model));
    }

    private static Predicate<Object> compile(Object condition, Object definition) {
        if (definition == null) throw new IllegalArgumentException();
        return state -> state == definition;
    }

    private static void models() throws Throwable {
        var a = new String("stone");
        var b = new String("stone");
        var roots = List.of(a, b, b, a);
        var order = new ArrayList<String>();
        Models.resolve(roots, order::add);
        Models.resolve(roots, order::add);
        assert order.size() == 4 && order.get(0) == a && order.get(1) == b && order.get(2) == a;

        var lookup = MethodHandles.lookup();
        var load = lookup.findStatic(BridgeTest.class, "dependencies", MethodType.methodType(Collection.class, Object.class));
        var cache = new Models.Dependencies();
        var first = Models.Dependencies.of(a, cache, load);
        assert Models.Dependencies.of(a, cache, load) == first;
        assert Models.Dependencies.of(b, cache, load).iterator().next() == b;
        assert Models.Dependencies.of(a, cache, load) != first;
        assert Models.Dependencies.of(a, null, load) != Models.Dependencies.of(a, null, load);

        var compile = lookup.findStatic(BridgeTest.class, "compile",
            MethodType.methodType(Predicate.class, Object.class, Object.class));
        var rule = new Models.Rule();
        var predicate = rule.compile(rule, a, compile);
        assert rule.compile(rule, a, compile) == predicate;
        try {
            rule.compile(rule, null, compile);
            throw new AssertionError("Invalid selector accepted");
        } catch (IllegalArgumentException expected) {
            assert rule.compile(rule, a, compile) == predicate;
        }
        assert rule.compile(rule, b, compile) != predicate;
    }

    private static void parents() {
        var root = new Parent(null);
        root.valid = true;
        var path = new ArrayList<Parent>();
        Parent tail = root;
        for (int i = 0; i < 20000; i++) path.add(tail = new Parent(tail));
        var branch = new Parent(tail);
        var shared = new Parent(tail);
        var self = new Parent(null);
        self.parent = self;
        var a = new Parent(null);
        var b = new Parent(a);
        a.parent = b;
        var dependent = new Parent(a);
        path.addAll(List.of(branch, shared, self, dependent, b, a));
        Parent.validate(path);
        assert root.valid && shared.valid && branch.valid && path.subList(0, 20000).stream().allMatch(node -> node.valid);
        assert !self.valid && !a.valid && !b.valid && !dependent.valid;
    }

    private enum Side { NORTH, SOUTH, EAST, WEST, UP, DOWN }

    private static void faces() {
        var faces = Faces.create();
        assert !faces.putAll(Side.DOWN, List.of()) && faces.isEmpty();
        for (var side : Side.values()) {
            assert faces.get(side).isEmpty();
            faces.put(side, side);
            faces.putAll(side, List.of(1, 2, 1));
        }
        assert !faces.isEmpty();
        for (var side : Side.values()) assert faces.get(side).equals(List.of(side, 1, 2, 1));
        assert Faces.create().isEmpty();
    }
    private static void textureBuffers() throws Exception {
        try (var custom = new InflaterInputStream(java.io.InputStream.nullInputStream()) {
            @Override public int available() { throw new AssertionError("Probed a custom stream"); }
        }) {
            assert Textures.initialSize(custom) == 8192;
        }
        var archive = Files.createTempFile("textures", ".zip");
        try {
            var sizes = List.of(151, 511, 512, 8191, 8192, 17000);
            try (var zip = new ZipOutputStream(Files.newOutputStream(archive))) {
                for (int size : sizes) {
                    zip.putNextEntry(new ZipEntry(Integer.toString(size)));
                    zip.write(new byte[size]);
                }
            }
            try (var fs = FileSystems.newFileSystem(archive)) {
                for (int size : sizes) {
                    try (var in = Files.newInputStream(fs.getPath(Integer.toString(size)))) {
                        int capacity = Textures.initialSize(in);
                        if (size == 151 && in instanceof InflaterInputStream
                            && in.getClass().getClassLoader() == ClassLoader.getPlatformClassLoader()) {
                            assert capacity == 512;
                        }
                        assert capacity >= 512 && capacity <= 8192;
                        assert size < 8192 ? capacity > size : capacity == 8192;
                        assert in.readAllBytes().length == size;
                    }
                }
            }
        } finally {
            Files.delete(archive);
        }
    }

    private record Conditional(Object provider) {}

    private static void fontWarmup() throws Throwable {
        var fonts = new Fonts(new String[]{"-", "java/lang/Object", "-", "axial/BridgeTest"}, false);
        var eager = new BridgeTest();
        var lazy = new Object();
        assert !fonts.needsWarmup(List.of(eager, eager), null);
        assert fonts.needsWarmup(List.of(eager, lazy), null);
        var unwrap = MethodHandles.lookup().findVirtual(Conditional.class, "provider",
            MethodType.methodType(Object.class));
        assert !fonts.needsWarmup(List.of(new Conditional(eager)), unwrap);
        assert fonts.needsWarmup(List.of(new Conditional(lazy), new Conditional(eager)), unwrap);
    }

    private static void coverage() {
        for (int mask = 0; mask < 16; mask++) {
            int a = mask & 1, b = mask >> 1 & 1, c = mask >> 2 & 1, d = mask >> 3 & 1;
            for (float cutoff : new float[]{.3f, .5f}) {
                int expected = 0;
                for (float u = .125f; u < 1; u += .25f) {
                    for (float v = .125f; v < 1; v += .25f) {
                        float alpha = (1-v) * ((1-u)*a + u*b) + v * ((1-u)*c + u*d);
                        if (alpha > cutoff) expected++;
                    }
                }
                int samples = Coverage.samples(a, b, c, d, cutoff);
                assert Coverage.firstRow(samples) == 4 && Coverage.covered(samples) == expected;
            }
        }
        assert Coverage.samples(0, 1, 1, 1, .4f) == -1;
        assert Coverage.samples(1, 1, 1, 1, .4f) == 16;
        int mixed = Coverage.samples(0, 1, .5f, 0, .5f);
        assert Coverage.firstRow(mixed) == 0 && Coverage.covered(mixed) == 0;
    }

    private static void setPixel(int[] image, int x, int y, int color) {
        image[y * 3 + x] = color;
    }

    private static void transparentPixels() throws Throwable {
        var write = MethodHandles.lookup().findStatic(BridgeTest.class, "setPixel",
            MethodType.methodType(void.class, int[].class, int.class, int.class, int.class));
        for (int mask = 0; mask < 512; mask++) {
            int[] source = new int[9];
            for (int i = 0; i < 9; i++) source[i] = ((mask >> i & 1) << 24) | (i + 1);
            int[] result = source.clone();
            Textures.fillTransparentPixels(result, 3, source.clone(), write);
            // Independent nearest-source search, including every tie and the empty image.
            for (int i = 0; i < 9; i++) {
                int nearest = 5, expected = 0;
                for (int x = 0; x < 3; x++) {
                    for (int y = 0; y < 3; y++) {
                        int color = source[y * 3 + x];
                        int distance = Math.abs(i % 3 - x) + Math.abs(i / 3 - y);
                        if (color >>> 24 != 0 && distance < nearest) {
                            nearest = distance;
                            expected = distance == 0 ? color : color & 0x00ffffff;
                        }
                    }
                }
                assert result[i] == expected;
            }
        }
    }
}
