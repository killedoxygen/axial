package axial.runtime;

import java.io.*;
import java.lang.invoke.*;
import java.nio.ByteBuffer;
import java.nio.charset.StandardCharsets;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Predicate;

public final class TestPreparation {
    private static Preparation read(byte[] wire) throws IOException {
        return Preparation.receive(new DataInputStream(new ByteArrayInputStream(wire)), wire.length);
    }

    private static void exchange() throws IOException {
        var key = new Preparation.Key(Preparation.Kind.FONT, new byte[]{1, 2});
        var cache = new Preparation();
        byte[] glyph = {1, 2, 3};
        cache.put(key, glyph);
        byte[] wire = cache.encode();
        var copy = read(wire);
        assert Arrays.equals(copy.get(key), glyph);
        assert copy.encode().length == 0;
        assert copy.get(new Preparation.Key(Preparation.Kind.PACK, new byte[]{1, 2})) == null;
        assert copy.get(new Preparation.Key(Preparation.Kind.FONT, new byte[]{2, 1})) == null;
        for (int i = 0; i < wire.length; i++) {
            byte[] damaged = wire.clone();
            damaged[i] ^= 1;
            byte[] result = read(damaged).get(key);
            assert result == null || Arrays.equals(result, glyph);
            assert read(Arrays.copyOf(wire, i)).get(key) == null;
        }
        byte[] tooLarge = new byte[Preparation.LIMIT];
        copy.replace(key, tooLarge);
        assert Arrays.equals(copy.get(key), glyph);
    }

    private static byte[] parse(String hex) {
        byte[] bytes = hex.getBytes(StandardCharsets.US_ASCII);
        return Glyphs.parse(bytes, bytes.length);
    }

    private static void glyphs() {
        for (int i = 0; i < 256; i++)
            assert Resources.digit((byte)i) == "0123456789ABCDEF".indexOf(i);
        for (int n : new int[]{16, 32, 48, 64}) {
            String row = "10FFFF:" + "AD".repeat(n);
            byte[] glyph = parse(row + "\n");
            assert glyph != null && Glyphs.valid(glyph) && glyph.length == n + 4;
            assert !Glyphs.valid(Arrays.copyOf(glyph, glyph.length - 1));
            assert parse(row) == null && parse(row + "0\n") == null;
        }
        for (String code : List.of("A", "XYZ1", "00aa", "110000", "0000001"))
            assert parse(code + ":" + "03".repeat(16) + "\n") == null;
    }

    private static void masks() throws IOException {
        var random = new Random(42);
        int[] pixels = new int[32 * 33], queue = new int[pixels.length];
        for (int i = 0; i < pixels.length; i++)
            pixels[i] = random.nextBoolean() ? 0 : random.nextInt() | 0xff000000;
        Preparation.active = new Preparation();
        int seeds = Resources.propagate(pixels.clone(), 32, queue);
        var cache = read(Preparation.active.encode());
        // The visibility mask is shared. Every colour comes from the current input.
        for (int i = 0; i < pixels.length; i++) pixels[i] ^= 0xabcdef;
        int[] fresh = pixels.clone(), cached = pixels.clone();
        Preparation.active = null;
        assert Resources.propagate(fresh, 32, queue) == seeds;
        Preparation.active = cache;
        assert Resources.propagate(cached, 32, queue) == seeds;
        assert cache.encode().length == 0 && Arrays.equals(cached, fresh);
        for (int i = seeds; i < pixels.length; i++) assert pixels[queue[i]] >>> 24 == 0;
        Preparation.active = null;
        assert Winding.rectangle(0, 1, 3) >= 0;
        assert Winding.rectangle(0, 1, 2) < 0;
        assert Winding.extent(Float.NaN, 1, 2, 3) < 0;
        assert ModelRecipe.decode(new byte[]{'o', 0, 1}) == null;
    }

    private static void readers() throws Throwable {
        // The resource name alone cannot authorize a recipe. A freshly opened
        // override must reach the original parser with its own reader intact.
        var cache = new Preparation();
        Preparation.active = cache;
        var source = new StringReader("override");
        var parser = MethodHandles.dropArguments(MethodHandles.identity(Reader.class), 0, Object.class);
        parser = MethodHandles.dropArguments(parser, 2, Class.class);
        assert ModelRecipe.read(null, source, String.class, parser) == source;
        assert source.read() == 'o';
        Preparation.active = null;
    }

    private static void providers() throws Throwable {
        var eager = List.of(1, 2, 3);
        assert Resources.eager(eager, null, Integer.class, Byte.class, Long.class, Double.class);
        assert !Resources.eager(List.of(1, "custom"), null, Integer.class, Byte.class, Long.class, Double.class);
    }

    private static void failNative() throws IOException { throw new IOException("native"); }

    private static void overlap() throws Throwable {
        var fail = MethodHandles.lookup().findStatic(TestPreparation.class, "failNative", MethodType.methodType(void.class));
        var joined = new AtomicBoolean();
        try {
            Startup.overlap(fail, () -> {
                joined.set(true);
                throw new IllegalStateException();
            });
            throw new AssertionError();
        } catch (IOException expected) {
            assert joined.get() && expected.getMessage().equals("native");
        }
        Startup.check();
        Startup.overlap(MethodHandles.empty(MethodType.methodType(void.class)), () -> { throw new EOFException(); });
        try {
            Startup.check();
            throw new AssertionError();
        } catch (EOFException expected) {
            Startup.check();
        }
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
        var source = new net.minecraft.client.renderer.ShaderManager.Configs();
        var allocate = MethodHandles.lookup().findStatic(ByteBuffer.class, "allocate",
            MethodType.methodType(ByteBuffer.class, int.class));
        var pristine = ByteBuffer.wrap(new byte[]{1, 2, 3});
        var original = MethodHandles.dropArguments(MethodHandles.constant(ByteBuffer.class, pristine),
            0, Collections.nCopies(7, Object.class));
        Preparation.active = new Preparation();
        var first = Shaders.compile(compiler, "id", "text", 1, "options", source, device, original, allocate);
        first.put(0, (byte) 4);
        var second = Shaders.compile(compiler, "id", "text", 1, "options", source, device, original, allocate);
        assert first != second && second.get(0) == 1;
        assert Shaders.compile(compiler, "id", "text", 1, "options", source, new Object(), original, allocate) == first;
        assert Shaders.compile(compiler, "id", "text", 1, "options", new Object(), device, original, allocate) == first;
        assert Shaders.compile(compiler, "id", "other", 1, "options", source, device, original, allocate) == first;
        Preparation.active = null;
        assert Shaders.compile(compiler, "id", "text", 1, "options", source, device, original, allocate) == first;
    }

    private static void listings() throws IOException {
        var path = java.nio.file.Files.createTempFile("pack", ".zip");
        try {
            try (var zip = new java.util.zip.ZipOutputStream(java.nio.file.Files.newOutputStream(path))) {
                zip.putNextEntry(new java.util.zip.ZipEntry("model"));
            }
            try (var file = new java.util.zip.ZipFile(path.toFile())) {
                Preparation.active = new Preparation();
                var first = Resources.entries(file).nextElement();
                assert first == Resources.entries(file).nextElement();
                Preparation.active = new Preparation();
                assert first != Resources.entries(file).nextElement();
                Preparation.active = null;
                assert first != Resources.entries(file).nextElement();
            }
        } finally {
            Preparation.active = null;
            java.nio.file.Files.delete(path);
        }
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
        listings();
        predicates();
        narration();
        exchange();
        glyphs();
        masks();
        readers();
        providers();
        overlap();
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
