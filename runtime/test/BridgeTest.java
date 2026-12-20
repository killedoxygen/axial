package axial;

import java.lang.invoke.MethodHandles;
import java.lang.invoke.MethodType;
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.Collection;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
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
import static axial.runtime.asm.Opcodes.*;

public final class BridgeTest {
    private static int calls;

    private static boolean join(Object face, Object mask, Object operation) {
        calls++;
        return face == mask;
    }

    public static void main(String[] args) throws Throwable {
        Minecraft gameApi = Minecraft.current();
        assert gameApi.version.equals("1.21.1");
        assert gameApi.timings().firstDrawNanos == 0;
        gameApi.drewMenu();
        long draw = gameApi.timings().firstDrawNanos;
        gameApi.drewMenu();
        assert draw > 0 && gameApi.timings().firstDrawNanos == draw;
        List<String> labels = new ArrayList<>();
        Drawing canvas = new Drawing() {
            public void fill(int left, int top, int right, int bottom, int color) {
                if (graphics == null) throw new IllegalStateException("no context");
                assert left < right && top < bottom;
            }
            public void text(String label, int x, int y, int color) { labels.add(label); }
        };
        Menu overlay = new Menu(gameApi);
        canvas.draw(overlay, new Object(), new Object(), new Object(), 0, 0);
        assert labels.size() == 2 && labels.get(0).equals("Axial");
        assert canvas.screen == null && canvas.graphics == null && canvas.font == null;
        canvas.draw(overlay, new Object(), new Object(), new Object(), 9, 9);
        assert labels.contains("Minecraft") && labels.contains(gameApi.version);
        assert labels.contains("Java") && labels.contains(gameApi.java);
        try {
            canvas.draw(overlay, new Object(), null, new Object(), 0, 0);
            throw new AssertionError("Expected drawing failure");
        } catch (IllegalStateException expected) {
            assert canvas.screen == null && canvas.graphics == null && canvas.font == null;
        }
        assert Target.select("1.21.1", 25) == null;
        assert Target.select("26.1.2", 21) == null;
        assert Target.select("unknown", 21) == null;
        assert Target.select("1.0", 8).wrapper;
        assert Target.select("1.8.9", 8).screen.classic;
        assert Target.select("1.17", 16).screen.descriptor().endsWith(";IIF)V");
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
                assert fields.length == 19 && game.classes.size() >= 2;
                assert (game.fonts == null) == fields[13].equals("-");
                assert game.titleReturns == 1 || game.titleReturns == 2;
                assert game.shapes == null || !fields[9].equals("-");
                assert game.classes.containsKey("net/minecraft/world/level/block/WallBlock") == fields[0].startsWith("26.");
                boolean named = fields[0].startsWith("26.");
                assert game.classes.containsKey("net/minecraft/world/level/block/state/StateDefinition") == named;
                assert game.classes.containsKey("net/minecraft/world/level/block/state/BlockBehaviour$BlockStateBase") == named;
                boolean states = !fields[14].equals("-");
                assert game.classes.values().stream().anyMatch(p -> p.hook == Target.Hook.WALL) == states;
                assert game.classes.values().stream().anyMatch(p -> p.hook == Target.Hook.NEIGHBORS) == (states && !named);
                assert (game.geometry != null) == (named || fields[0].matches("1\\.21\\.([2-9]|1[01])"));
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
        blockStates();
        olderStates();
        wallParts();
        assert Support.hits == 19;
        Support.finish();
        assert Support.neighbors == null;
        assert Neighbors.build(null, null, null, null, null, null) == null;
        assert outline.apply("post") != shape;
        assert Support.wall(build, Stream::of, 16, 14) == build;
        assert center.getTarget() == original && rigid.getTarget() == original;
        assert (boolean) test.invoke(face, face, op);
        assert calls == 6 && Support.hits == 19;

        startup();
        initialReload();
        for (int i = 0; i < 256; i++) assert Fonts.digit((byte) i) == "0123456789ABCDEF".indexOf(i);
        coverage();
        transparentPixels();
        preparation();
        worldEntry();
        textureBuffers();
        fontWarmup();
        models();
        parents();
        faces();
    }

    private static final class State {
        final Comparable<?>[] values;
        State[][] neighbors;

        State(Comparable<?>[] values) { this.values = values; }
        void initialize(Object[][] graph) { neighbors = (State[][]) graph; }
    }

    private static void blockStates() throws Throwable {
        var lookup = MethodHandles.lookup();
        var index = lookup.findVirtual(List.class, "indexOf", MethodType.methodType(int.class, Object.class));
        var constructor = lookup.findConstructor(State.class, MethodType.methodType(void.class, Comparable[].class));
        var create = MethodHandles.dropArguments(constructor, 0, Object.class, Object.class, Object[].class);
        var init = lookup.findVirtual(State.class, "initialize", MethodType.methodType(void.class, Object[][].class));
        var choices = List.of(List.of(1, 0), List.of(5, 6, 7), List.of(8, 9));
        var keys = choices.toArray();
        var states = (State[]) States.build(choices, null, null, keys, State.class, index, create, init);
        assert states.length == 12 && List.of(states[6].values).equals(List.of(0, 5, 8));
        for (State state : states) {
            for (int p = 0; p < choices.size(); p++) {
                var row = state.neighbors[p];
                for (int j = 0; j < row.length; j++) {
                    var expected = state.values.clone();
                    expected[p] = choices.get(p).get(j);
                    assert java.util.Arrays.equals(row[j].values, expected) && row[j].neighbors[p] == row;
                }
            }
        }
        keys[1] = List.of(7, 6, 5);
        assert States.build(choices, null, null, keys, State.class, index, null, null) == null;

        var build = MethodHandles.dropArguments(lookup.findConstructor(Object.class, MethodType.methodType(void.class)), 0, Object.class);
        var fixed = MethodHandles.dropArguments(MethodHandles.constant(boolean.class, false), 0, Object.class);
        var shape = MethodHandles.dropArguments(MethodHandles.identity(Object.class), 0, Object.class);
        var collision = MethodHandles.dropArguments(shape, 2, Object.class);
        var surface = MethodHandles.dropArguments(shape, 1, Object.class);
        Object a = new String("a"), b = new String("a");
        Object cached = Support.geometry(a, null, a, b, build, fixed, collision, surface);
        assert Support.geometry(b, null, a, b, build, fixed, collision, surface) == cached;
        assert Support.geometry(b, null, a, a, build, fixed, collision, surface) != cached;
        assert Support.geometry(b, null, b, b, build, fixed, collision, surface) != cached;
        assert Support.geometry(b, cached, a, b, build, fixed, collision, surface) != cached;
        var offset = MethodHandles.dropArguments(MethodHandles.constant(boolean.class, true), 0, Object.class);
        assert Support.geometry(b, null, a, b, build, offset, collision, surface) != cached;
    }

    private static void olderStates() throws Throwable {
        var choices = MethodHandles.identity(List.class);
        var empty = MethodHandles.lookup().findConstructor(LinkedHashMap.class, MethodType.methodType(void.class, int.class));
        var first = List.of(1, 0);
        var second = List.of(3, 5, 6);
        var variants = new LinkedHashMap<Map<List<Integer>, Integer>, Object>();
        for (int a : first) for (int b : second) {
            var tuple = new LinkedHashMap<List<Integer>, Integer>();
            tuple.put(first, a);
            tuple.put(second, b);
            variants.put(tuple, new Object());
        }
        var states = variants.values().toArray();
        assert Neighbors.build(states[1], variants, choices, empty, null, null) == null;
        for (int i = 0; i < states.length; i++) {
            var map = (Map<?, ?>) Neighbors.build(states[i], variants, choices, empty, null, null);
            assert ((Object[]) map.get(first))[1] == states[3 + i % 3];
            assert ((Object[]) map.get(second))[0] == states[i - i % 3];
        }
        var reversed = new LinkedHashMap<>(variants.reversed());
        assert Neighbors.build(states[5], reversed, choices, empty, null, null) == null;
        reversed.remove(reversed.lastEntry().getKey());
        assert Neighbors.build(states[5], new LinkedHashMap<>(reversed), choices, empty, null, null) == null;
    }

    private enum WallSide { NONE, LOW, TALL }

    private static void wallParts() {
        var sides = WallSide.values();
        for (int height : new int[]{16, 24}) for (boolean post : new boolean[]{true, false}) {
            for (var a : sides) for (var b : sides) for (var c : sides) for (var d : sides) {
                assert Support.wallPart(height, post, a, b, c, d, null) == null;
                Object shape = new Object();
                Support.wallPart(height, post, a, b, c, d, shape);
                assert Support.wallPart(height, post, a, b, c, d, null) == shape;
            }
        }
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
        var delayed = new Steps(false);
        delayed.pending = true;
        construct.invoke(delayed);
        assert delayed.calls.equals(List.of("textures", "packs", "reload", "speech", "off", "social", "friends", "screen", "ready"));
        var quiet = new Steps(false);
        construct.invoke(quiet);
        assert quiet.calls.equals(List.of("social", "friends", "textures", "packs", "reload", "speech", "off", "screen", "ready"));
        var spoken = new Steps(true);
        spoken.pending = true;
        construct.invoke(spoken);
        assert spoken.calls.equals(List.of("social", "friends", "speech", "on", "textures", "screen", "packs", "reload", "ready"));
        var refused = new Steps(true);
        refused.refuse = true;
        try {
            construct.invoke(refused);
            throw new AssertionError("Skipped narrator status check");
        } catch (IllegalStateException expected) {
            assert refused.calls.equals(List.of("social", "friends", "speech", "on"));
        }
    }

    private static final class Steps {
        final Boolean enabled;
        final List<String> calls = new ArrayList<>();
        boolean refuse, pending;

        Steps social() { calls.add("social"); return this; }
        boolean isFriendListEnabled() { return true; }
        void start() { calls.add("friends"); }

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
        void runTick(boolean render) {}
        void tick() {}
        static final Boolean OFF = Boolean.FALSE;
        final Steps profileKeyPairManager, narrator, reportingContext, remoteFriendListUpdateHandler, playerSocialManager;
        final java.util.concurrent.CompletableFuture<Void> userPropertiesFuture;

        Client(Steps steps) {
            userPropertiesFuture = new java.util.concurrent.CompletableFuture<>();
            if (!steps.pending) userPropertiesFuture.complete(null);
            remoteFriendListUpdateHandler = steps;
            playerSocialManager = steps.social();
            if (playerSocialManager.isFriendListEnabled()) remoteFriendListUpdateHandler.start();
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
        var fonts = new Fonts(new String[]{"-", "java/lang/Object", "-", "axial/BridgeTest"});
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

    private static void worldEntry() throws Throwable {
        Minecraft before = Minecraft.client;
        Minecraft game = new Minecraft(Target.select("26.4.1", 25), System.nanoTime());
        Minecraft.client = game;
        try {
            var site = Minecraft.linkFrame(MethodHandles.lookup(), "frame", MethodType.methodType(void.class, Object.class));
            var observer = site.getTarget();
            var frame = site.dynamicInvoker();
            var fake = new FakeClient();
            frame.invoke(fake);
            assert game.milestone() == Minecraft.Milestone.LOADING;
            fake.gui.screen = null;
            frame.invoke(fake);
            fake.gui.overlay = new Object();
            frame.invoke(fake);
            fake.gui.overlay = null;
            frame.invoke(fake);
            assert game.timings().firstWorldNanos == 0;
            frame.invoke(fake);
            assert game.milestone() == Minecraft.Milestone.WORLD;
            long world = game.timings().firstWorldNanos;
            assert (site.getTarget() == observer) == Gameplay.DIAGNOSTICS;
            if (Gameplay.DIAGNOSTICS) {
                for (int i = 0; i < 200; i++) {
                    Minecraft.tick(true);
                    Minecraft.tick(false);
                    frame.invoke(fake);
                }
            }
            assert site.getTarget() != observer;
            frame.invoke(new Object());
            assert game.timings().firstWorldNanos == world;
        } finally {
            Minecraft.client = before;
        }
    }

    public static class FakeClient {
        public Object level = new Object(), player = new Object();
        public Ui gui = new Ui();
        public boolean isGameLoadFinished() { return true; }
        public static class Ui {
            Object screen = new Object(), overlay;
            public Object screen() { return screen; }
            public Object overlay() { return overlay; }
        }
    }

    private static void reverse(Object[] vertices, long[] uv, Enum<?> face) {
        java.util.Collections.reverse(java.util.Arrays.asList(vertices));
        for (int i = 0; i < 2; i++) {
            long next = uv[i];
            uv[i] = uv[3-i];
            uv[3-i] = next;
        }
    }

    private static void drawPixel(int[] image, int x, int y, int color) { image[y*32+x] = color; }

    private static Preparation restore(byte[] bytes) throws Exception {
        return Preparation.receive(new java.io.DataInputStream(new java.io.ByteArrayInputStream(bytes)), bytes.length);
    }

    private static void preparation() throws Throwable {
        var cache = new Preparation();
        var key = new Preparation.Key(Preparation.Kind.MODEL, new byte[]{1,2,3});
        cache.put(key, new byte[]{1});
        assert cache.get(new Preparation.Key(Preparation.Kind.MODEL, new byte[]{1,2})) == null;
        assert cache.get(new Preparation.Key(Preparation.Kind.PACK, new byte[]{1,2,3})) == null;
        var original = MethodHandles.lookup().findStatic(BridgeTest.class, "reverse",
            MethodType.methodType(void.class, Object[].class, long[].class, Enum.class));
        var normal = MethodHandles.dropArguments(MethodHandles.constant(Side.class, Side.WEST), 0, Object[].class);
        int rectangle = Winding.rectangle(Winding.extent(-1, -1, 2, 2), Winding.extent(0, 1, 1, 0), 0);
        assert rectangle >= 0 && Winding.rectangle(1, 1, 0) < 0 && Winding.rectangle(2, 3, 4) < 0;
        assert Winding.extent(0, 0, 1, 2) < 0 && Winding.extent(0, 0, Float.NaN, 1) < 0;
        assert cache.winding().resolve(cache, 0, rectangle, new Object[]{1,2,3,4}, new long[4], normal, original) == Side.WEST;
        var write = MethodHandles.lookup().findStatic(BridgeTest.class, "drawPixel",
            MethodType.methodType(void.class, int[].class, int.class, int.class, int.class));
        int[] pixels = new int[1024];
        for (int i = 0; i < 1024; i += 13) pixels[i] = 0xff000000 | i;
        Preparation.active = cache;
        Textures.fillTransparentPixels(pixels.clone(), 32, pixels.clone(), write);
        Preparation.finish();
        byte[] body = cache.encode();
        var warm = restore(body);
        assert warm.get(key)[0] == 1;
        warm.replace(key, new byte[Preparation.LIMIT]);
        warm.replace(key, new byte[]{1});
        assert warm.get(key).length == 1 && warm.encode().length == 0;
        var raw = new java.util.zip.InflaterInputStream(new java.io.ByteArrayInputStream(body)).readAllBytes();
        var cursor = java.nio.ByteBuffer.wrap(raw);
        cursor.position(8);
        while (cursor.hasRemaining()) {
            int kind = cursor.get();
            if (kind == Preparation.Kind.MODEL.ordinal()) raw[cursor.position()]--;
            cursor.position(cursor.position() + 33);
            int length = cursor.getInt();
            cursor.position(cursor.position() + length);
        }
        var encoded = new java.io.ByteArrayOutputStream();
        try (var out = new java.util.zip.DeflaterOutputStream(encoded)) { out.write(raw); }
        var expired = restore(encoded.toByteArray());
        assert expired.get(key) == null;
        assert expired.winding().resolve(expired, 0, rectangle, new Object[]{1,2,3,4}, new long[4], normal, null) == Side.WEST;
        var vertices = new Object[]{1,2,3,4};
        long[] uv = {56,78,87,95};
        assert warm.winding().resolve(warm, 0, rectangle, vertices, uv, normal, null) == Side.WEST;
        assert java.util.Arrays.equals(vertices, new Object[]{4,3,2,1});
        assert java.util.Arrays.equals(uv, new long[]{95,87,78,56});
        for (int i = 0; i < 1024; i++) pixels[i] ^= 0x0080ff55;
        int[] expected = pixels.clone(), actual = pixels.clone();
        Textures.fillTransparentPixels(expected, 32, pixels.clone(), write);
        Preparation.active = warm;
        Textures.fillTransparentPixels(actual, 32, pixels.clone(), write);
        Preparation.finish();
        assert java.util.Arrays.equals(actual, expected) && warm.encode().length == 0;
        warm.replace(key, new byte[]{2, 3});
        assert java.util.Arrays.equals(restore(warm.encode()).get(key), new byte[]{2, 3});
        body[body.length-1] ^= 1;
        assert restore(body).get(key) == null;
        assert Glyphs.parse("004Z:123".getBytes(), 8) == null;
        assert !Glyphs.valid(new byte[]{0,0,0,16,1});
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
