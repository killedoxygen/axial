package axial.runtime;

import java.awt.image.BufferedImage;
import java.io.*;
import java.lang.invoke.*;
import java.net.*;
import java.nio.*;
import java.util.*;
import java.util.concurrent.*;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.*;
import java.util.stream.IntStream;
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
        var font = new Unicode(new ByteArrayInputStream(("0041:" + "18".repeat(16) + "\n1F600:" + "8001".repeat(16)).getBytes()));
        assert font.read() && font.count == 2 && font.characters[1] == 0x1f600 && font.widths[1] == 16;
        assert ((byte[]) font.rows[0])[15] == 0x18 && ((short[]) font.rows[1])[0] == (short) 0x8001;
        for (String other : List.of("41:" + "18".repeat(16), "0041:" + "18".repeat(15), "0041:" + "1g".repeat(16), "0041"))
            assert !new Unicode(new ByteArrayInputStream(other.getBytes())).read();
        var pages = Glyphs.keep("first", null, 0x1ff);
        assert Glyphs.page(null, 0) == null && Glyphs.page(pages, 0xff) == null && Glyphs.page(pages, 0x100).equals("first");
        assert Glyphs.page(pages, -1) == null && Glyphs.page(Glyphs.keep("far", pages, 0x10000), 0x10000) == null;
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

    private static final AtomicBoolean failing = new AtomicBoolean(true);

    static final class Broken {
        static { if (failing.get()) throw new IllegalStateException("broken"); }
    }

    static final class Native { static { report(); } }

    static final class Unloaded { static { if (failing.get()) throw new UnsatisfiedLinkError("library"); } }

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
        Startup.bridge(TestPreparation.class, "", self + "Bridge");
        Startup.bridged();
        assert setups.equals(List.of("Prepare window bridge", entry));
        Startup.bridged();
        assert setups.size() == 2;
        for (var types : List.of(List.of("", self + "Unbridged"), List.of(self + "Broken", self + "Bridge"))) {
            Startup.bridge(TestPreparation.class, types.get(0), types.get(1));
            try {
                Startup.bridged();
                throw new AssertionError();
            } catch (ExceptionInInitializerError expected) {
                assert expected.getCause().getMessage().endsWith(types.get(0).isEmpty() ? "bridge" : "broken");
            }
            Startup.bridged();
        }
        assert setups.size() == 2;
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
            var first = Models.compile(condition, state, new Class<?>[]{Condition.class}, compile);
            assert first == Models.compile(condition, state, new Class<?>[]{Condition.class}, compile);
            assert condition.calls == 1;
            Models.compile(condition, new Object(), new Class<?>[]{Condition.class}, compile);
            Models.compile(condition, state, new Class<?>[]{Object.class}, compile);
            assert condition.calls == 3;
        } finally {
            Preparation.active = null;
        }
        Models.compile(condition, state, new Class<?>[]{Condition.class}, compile);
        Models.compile(condition, state, new Class<?>[]{Condition.class}, compile);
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

    private static final class Alone {}

    // Whatever gets ready first, a listener finishes after all those before it. One that stands alone finishes sooner.
    private static void order() {
        for (int seed = 0; seed < 200; seed++) {
            var random = new Random(seed);
            Preparation.active = new Preparation();
            int count = 6;
            var main = new ArrayDeque<Runnable>();
            var done = new ArrayList<Integer>();
            var ready = new ArrayList<Integer>();
            var all = new CompletableFuture<Void>();
            var left = new int[]{count};
            var prepared = new ArrayList<CompletableFuture<Integer>>();
            var alone = new boolean[count];
            CompletableFuture<?> last = CompletableFuture.completedFuture(null);
            for (int i = 0; i < count; i++) {
                alone[i] = random.nextBoolean();
                Object listener = alone[i] ? new Alone() : new Object[0];
                var previous = last;
                Order.threads(Runnable::run, listener, String.class);
                prepared.add(new CompletableFuture<>());
                last = prepared.get(i).thenCompose(own -> {
                    main.add(() -> { if (--left[0] == 0) all.complete(null); });
                    return Order.hold(all, previous, (others, before) -> own, listener, new Class<?>[]{Alone.class});
                }).thenAcceptAsync(done::add, main::add);
                ready.add(i);
            }
            Collections.shuffle(ready, random);
            while (!ready.isEmpty() || !main.isEmpty())
                if (main.isEmpty() || !ready.isEmpty() && random.nextBoolean()) prepared.get(ready.get(0)).complete(ready.remove(0)); else main.poll().run();
            assert done.size() == count : done;
            for (int i = 0; i < count; i++) if (!alone[i]) for (int before = 0; before < i; before++) assert done.indexOf(before) < done.indexOf(i) : done;
        }
        Preparation.active = null;
    }

    /** The game's own way to fill its two tables. A mod changes one model and wraps all of them. */
    @SuppressWarnings("unchecked")
    private static void baked() throws Exception {
        var results = new ArrayList<Object>();
        for (boolean later : new boolean[] {false, true}) {
            var made = Collections.synchronizedList(new ArrayList<Object>());
            Map<Object, Object> sources = new LinkedHashMap<>(), names = new HashMap<>(), states = new IdentityHashMap<>();
            for (String name : List.of("oak", "birch", "broken", "self", "stone")) sources.put(name, name.length());
            var missed = new LinkedHashMap<Object, Object>(Map.of("start", "no texture"));
            if (later) {
                names = (Map<Object, Object>) Baked.table(names);
                states = (Map<Object, Object>) Baked.table(states);
            }
            Map<Object, Object> byName = names, byState = states;
            Baked.each(sources, (BiConsumer<Object, Object>) (name, source) -> {
                made.add(name);
                if (name.equals("stone")) missed.put(name, "no texture");
                if (!name.equals("broken")) byName.put(name, name + ":" + source + (name.equals("self") ? byName.get(name) : ""));
            }, names);
            var told = new ArrayList<Object>();
            Baked.missing(missed, (BiConsumer<Object, Object>) (name, text) -> told.add(name));
            assert told.contains("start") && made.isEmpty() == later;
            assert names.put("birch", "own").equals("birch:5") && names.keySet().size() >= 4;
            names.replaceAll((name, model) -> model + "+");
            names.put("new", "added");
            Baked.each(List.of("oak", "broken", "stone", "none"), (Consumer<Object>) state -> byState.put(state, byName.getOrDefault(state, "missing")), states);
            // Several threads ask for the same model. It is made once.
            var reads = new ArrayList<CompletableFuture<Object>>();
            for (int i = 0; i < 64; i++) reads.add(CompletableFuture.supplyAsync(() -> byState.get("stone")));
            for (var read : reads) assert read.get().equals("stone:5+") && read.get() == states.get("stone");
            assert !later || made.equals(List.of("birch", "stone")) && told.equals(List.of("start", "stone")) : made + " " + told;
            assert !names.containsKey("broken") && names.get("broken") == null && names.getOrDefault("broken", 1).equals(1);
            assert names.remove("self").equals("self:4null+") && !names.containsKey("self");
            var seen = new TreeMap<Object, Object>();
            names.forEach((name, model) -> {
                if (model != null) seen.put(name, model);
            });
            results.add(List.of(seen, states.get("broken"), states.get("none"), new HashSet<>(states.values()), Collections.frequency(made, "stone")));
        }
        assert results.get(0).equals(results.get(1)) : results;
        // The code that makes one model waits for a thread that asks for another with several parts. That thread waits once.
        var parts = (Map<Object, Object>) Baked.table(new HashMap<>());
        Baked.each(List.of(0, 1, 2, 3, 4), (Consumer<Object>) part -> parts.put(part, part.equals(0) ? CompletableFuture.supplyAsync(() -> parts.get(1)).join()
            : part.equals(4) ? "made" : parts.get((Integer) part + 1)), parts);
        long asked = System.nanoTime();
        assert parts.get(0).equals("made") && System.nanoTime() - asked < 9e9 : System.nanoTime() - asked;
    }

    /** A step that finishes a reload and the making of a model never overlap, and neither waits for ever for the other. */
    @SuppressWarnings("unchecked")
    private static void steps() throws Exception {
        var game = Executors.newSingleThreadExecutor();
        var pool = new ForkJoinPool(4);
        Preparation.active = new Preparation();
        assert game.submit(() -> Baked.steps(game)).get() == game;
        Preparation.active = null;
        var steps = Baked.steps(game);
        var inside = new AtomicBoolean();
        var overlaps = new ArrayList<Object>();
        Consumer<Object> both = what -> {
            if (!inside.compareAndSet(false, true)) overlaps.add(what);
            Thread.onSpinWait();
            inside.set(false);
        };
        var names = (Map<Object, Object>) Baked.table(new HashMap<>());
        Baked.each(IntStream.range(0, 20_000).boxed().toList(), (Consumer<Object>) name -> {
            both.accept(name);
            names.put(name, "model " + name);
        }, names);
        var asked = pool.submit(() -> IntStream.range(0, 10_000).parallel().forEach(names::get));
        for (int i = 0; i < 10_000; i++) {
            Object own = 10_000 + i;
            steps.execute(() -> {
                both.accept(own);
                if (!names.get(own).equals("model " + own)) overlaps.add(own);
            });
        }
        asked.get();
        CompletableFuture.runAsync(() -> {}, steps).get();
        // Nobody passes a step that works, even if it takes longer than the pause below.
        var works = new CountDownLatch(1);
        steps.execute(() -> {
            inside.set(true);
            works.countDown();
            for (long end = System.nanoTime() + 6_000_000_000L; System.nanoTime() < end; ) Thread.onSpinWait();
            inside.set(false);
        });
        works.await();
        Baked.each(List.of("late"), both, names);
        pool.submit(() -> names.get("late")).get();
        assert overlaps.isEmpty() : overlaps;
        // A step waits for a helper that asks for several models. The helper goes on after one pause.
        Baked.each(List.of("a", "b", "c"), (Consumer<Object>) name -> names.put(name, name), names);
        long began = System.nanoTime();
        assert CompletableFuture.supplyAsync(() -> pool.submit(() -> List.of(names.get("a"), names.get("b"), names.get("c"))).join(), steps).get().size() == 3;
        assert System.nanoTime() - began < 9e9 : System.nanoTime() - began;
        // A model waits for a later step. The steps go on after one pause, and those in between ask for models too.
        var later = new CompletableFuture<Object>();
        var making = new CountDownLatch(1);
        Baked.each(List.of("slow", "d", "e"), (Consumer<Object>) name -> {
            making.countDown();
            names.put(name, name.equals("slow") ? later.join() : name);
        }, names);
        began = System.nanoTime();
        var slow = pool.submit(() -> names.get("slow"));
        making.await();
        for (String name : List.of("d", "e")) steps.execute(() -> names.get(name));
        steps.execute(() -> later.complete("made"));
        assert slow.get().equals("made") && System.nanoTime() - began < 9e9 : System.nanoTime() - began;
        game.shutdown();
        pool.shutdown();
    }

    /** Newer games fill the table on all threads, copy it and then give each state without a model the missing one. */
    @SuppressWarnings("unchecked")
    private static void copied() {
        for (boolean later : new boolean[] {false, true}) {
            var made = new ArrayList<Object>();
            var sources = Map.of("oak", 3, "broken", 0);
            BiFunction<Object, Object, Object> block = (name, source) -> {
                made.add(name);
                return name.equals("broken") ? null : name + ":" + source;
            };
            Map<Object, Object> states = new HashMap<>();
            if (later) states = (Map<Object, Object>) Baked.each(sources, block, Runnable::run).join();
            else for (var entry : sources.entrySet()) if (block.apply(entry.getKey(), entry.getValue()) != null) states.put(entry.getKey(), block.apply(entry.getKey(), entry.getValue()));
            var all = states;
            var copy = Baked.copy(states);
            var missing = new ArrayList<Object>();
            for (String state : List.of("oak", "broken", "none")) Baked.each(List.of(state), (Consumer<Object>) key -> {
                if (all.putIfAbsent(key, "missing") == null) missing.add(key);
            }, states);
            assert made.isEmpty() == later;
            assert copy.get("oak").equals("oak:3") && copy.get("none") == null;
            assert states.get("oak").equals("oak:3") && states.get("broken").equals("missing") && states.get("none").equals("missing");
            assert new HashSet<>(missing).equals(Set.of("broken", "none")) : missing;
            assert !later || made.equals(List.of("oak", "broken")) : made;
        }
    }

    public static void verify() throws Throwable {
        baked();
        steps();
        copied();
        predicates();
        order();
        narration();
        lifetime();
        glyphs();
        images();
        roots();
        natives();
        bridge();
        neighbours();
        assets();
        atlas();
        device();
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
