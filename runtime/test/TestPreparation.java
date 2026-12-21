package axial.runtime;

import java.awt.image.BufferedImage;
import java.io.*;
import java.lang.invoke.*;
import java.nio.ByteBuffer;
import java.util.*;
import java.util.concurrent.atomic.AtomicBoolean;
import java.util.function.Predicate;
import javax.imageio.ImageIO;

public final class TestPreparation {
    private static List<String> received(byte[] wire) {
        var reload = new Preparation();
        reload.receive(wire);
        return reload.listing("textures");
    }

    private static void exchange() throws IOException {
        var reload = new Preparation();
        var names = List.of("block/stone.png", "item/stick.png");
        reload.keep("textures", names);
        reload.keep("models", List.of("../outside"));
        byte[] wire = reload.encode();
        assert received(wire).equals(names) && reload.listing("models") == null;
        var next = new Preparation();
        next.receive(wire);
        assert next.encode().length == 0;
        for (int i = 0; i < wire.length; i++) {
            byte[] damaged = wire.clone();
            damaged[i] ^= 1;
            var result = received(damaged);
            assert result == null || result.equals(names);
            assert received(Arrays.copyOf(wire, i)) == null;
        }
        // The reload does not wait for a snapshot. Its own listing is as good.
        var late = new Preparation();
        late.keep("textures", List.of("block/dirt.png"));
        late.receive(wire);
        assert late.listing("textures").size() == 1;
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
            Startup.load("", broken, fail);
            throw new AssertionError();
        } catch (IOException expected) {
            assert joined.get() && expected.getMessage().equals("native");
        }
        Startup.check();
        for (var types : List.of(List.of("", broken), List.of(broken, ""))) {
            Startup.load(types.get(0), types.get(1), MethodHandles.empty(MethodType.methodType(void.class)));
            try {
                Startup.check();
                throw new AssertionError();
            } catch (LinkageError expected) {
                Startup.check();
            }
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
        exchange();
        glyphs();
        images();
        roots();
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
