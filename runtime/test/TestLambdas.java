package axial;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.function.*;
import java.util.zip.*;
import org.objectweb.asm.*;
import org.objectweb.asm.commons.*;
import org.objectweb.asm.tree.*;

import static org.objectweb.asm.Opcodes.*;

/** The written classes must do what the platform's own do. */
final class TestLambdas {
    public static class Main {
        public static final List<Object> seen = new ArrayList<>();
        private static final IntSupplier[] numbers = {() -> 1, () -> 2, () -> 3};
        private final String name = "own";

        private static int twice(int value) { return value * 2; }
        private static Supplier<Object> same() { return () -> "same"; }
        private static Supplier<Object> fresh(Object value) { return () -> value; }
        private Supplier<Object> member() { return () -> name; }

        public static void main(String[] args) {
            for (var number : numbers) seen.add(number.getAsInt());
            seen.add(same() == same());
            seen.add(fresh(1) == fresh(1));
            seen.add(same().get());
            seen.add(new Main().member().get());
            byte small = 3;
            long wide = 1L << 40;
            double real = .5;
            char letter = 'c';
            ToDoubleBiFunction<Integer, Long> mixed = (a, b) -> small + wide + real + letter + a + b;
            seen.add(mixed.applyAsDouble(1, 2L));
            Function<Integer, Integer> boxed = Main::twice;
            seen.add(boxed.apply(4));
            IntFunction<Object> widened = Main::twice;
            seen.add(widened.apply(5));
            Function<String, StringBuilder> create = StringBuilder::new;
            seen.add(create.apply("text").append('!').toString());
            IntFunction<int[]> array = int[]::new;
            seen.add(array.apply(6).length);
            var counter = new AtomicInteger();
            Runnable dropped = counter::incrementAndGet;
            dropped.run();
            seen.add(counter.get());
            Comparator<String> order = String::compareTo;
            seen.add(order.compare("a", "b"));
            Function<Object, Object> unchecked = cast(String::length);
            try { unchecked.apply(1); } catch (ClassCastException expected) { seen.add("cast"); }
            try { fresh(null).get().hashCode(); } catch (NullPointerException expected) { seen.add("null"); }
            String absent = null;
            try { Supplier<Integer> bound = absent::length; } catch (NullPointerException expected) { seen.add("bound"); }
            Runnable kept = (Runnable & Serializable) () -> seen.add("serializable");
            kept.run();
            seen.add(kept instanceof Serializable);
        }

        @SuppressWarnings("unchecked")
        private static Function<Object, Object> cast(Function<String, Integer> length) { return (Function<Object, Object>) (Object) length; }
    }

    private static byte[] main(int version) throws IOException {
        var out = new ClassWriter(0);
        String original = Type.getInternalName(Main.class);
        try (var in = Main.class.getResourceAsStream("/" + original + ".class")) {
            new ClassReader(in).accept(new ClassRemapper(new ClassVisitor(ASM9, out) {
                @Override public void visit(int old, int access, String name, String signature, String parent, String[] interfaces) {
                    super.visit(version, access, name, signature, parent, interfaces);
                }
                @Override public void visitNestHost(String host) {}
                @Override public void visitInnerClass(String name, String outer, String inner, int flags) {}
            }, new Remapper(ASM9) {
                @Override public String map(String type) { return type.equals(original) ? Startup.MAIN : type; }
            }), 0);
        }
        return out.toByteArray();
    }

    private static Object run(Map<String, byte[]> classes) throws Exception {
        var main = new ClassLoader(ClassLoader.getPlatformClassLoader()) {
            @Override protected Class<?> findClass(String name) throws ClassNotFoundException {
                byte[] bytes = classes.get(name.replace('.', '/'));
                if (bytes == null) throw new ClassNotFoundException(name);
                return defineClass(name, bytes, 0, bytes.length);
            }
        }.loadClass(Startup.MAIN.replace('/', '.'));
        main.getMethod("main", String[].class).invoke(null, (Object) null);
        return main.getField("seen").get(null);
    }

    private static List<String> sites(byte[] bytes) {
        var type = new ClassNode();
        new ClassReader(bytes).accept(type, 0);
        var found = new ArrayList<String>();
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof InvokeDynamicInsnNode site && site.bsm.getOwner().endsWith("LambdaMetafactory")) found.add(site.bsm.getName());
        return found;
    }

    static void verify(Path root) throws Exception {
        for (int version : List.of(V1_8, V17)) {
            byte[] main = main(version);
            var bytes = new ByteArrayOutputStream();
            try (var zip = new ZipOutputStream(bytes)) {
                zip.putNextEntry(new ZipEntry(Startup.MAIN + ".class"));
                zip.write(main);
            }
            String digest = Inputs.digest(bytes.toByteArray());
            Files.write(root.resolve(digest), bytes.toByteArray());
            var inputs = new Inputs(root, new Inputs.Request(17, new Inputs.FileSpec(digest, digest), List.of(), List.of(), null));
            var lambdas = new Lambdas(inputs, Map.of(Startup.MAIN, main));
            var expected = run(Map.of(Startup.MAIN, main));
            assert run(lambdas.classes).equals(expected) : expected;
            // Serializable ones stay. Before nests existed, a private instance method answered to its own class alone.
            var left = sites(lambdas.classes.get(Startup.MAIN));
            assert left.stream().filter("metafactory"::equals).count() == (version == V17 ? 0 : 1) : left;
            int calls = sites(main).size() - left.size();
            // The caller and one class less than its captured conversions need.
            assert lambdas.classes.size() == calls - 1 && lambdas.order.size() == calls - 1;
        }
    }
}
