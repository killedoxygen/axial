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
    /** An interface of the game, which nothing may load before a site needs it. */
    public interface Own { int value(int number); }

    public static class Main {
        public static final List<Object> seen = new ArrayList<>();
        private static final IntSupplier[] numbers = {() -> 1, () -> 2, () -> 3};
        private final String name = "own";

        private static int ask(Own own) { return own.value(7); }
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
            Own own = value -> value + small;
            seen.add(ask(own));
        }

        @SuppressWarnings("unchecked")
        private static Function<Object, Object> cast(Function<String, Integer> length) { return (Function<Object, Object>) (Object) length; }
    }

    private static byte[] bytes(Class<?> type) throws IOException {
        try (var in = type.getResourceAsStream("/" + Type.getInternalName(type) + ".class")) { return in.readAllBytes(); }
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
        var found = new HashSet<String>();
        // Java checks the whole class here and runs none of its methods yet.
        var main = Class.forName(Startup.MAIN.replace('/', '.'), true, new ClassLoader(ClassLoader.getPlatformClassLoader()) {
            @Override protected Class<?> findClass(String name) throws ClassNotFoundException {
                byte[] bytes = classes.get(name.replace('.', '/'));
                if (bytes == null) throw new ClassNotFoundException(name);
                found.add(name);
                return defineClass(name, bytes, 0, bytes.length);
            }
        });
        assert !found.contains(Own.class.getName()) : "loaded before its site runs";
        main.getMethod("main", String[].class).invoke(null, (Object) null);
        return main.getField("seen").get(null);
    }

    private static Map<String, byte[]> with(Map<String, byte[]> classes, String name, byte[] bytes) {
        var all = new HashMap<>(classes);
        all.put(name, bytes);
        return all;
    }

    private static List<String> sites(byte[] bytes) {
        var type = new ClassNode();
        new ClassReader(bytes).accept(type, 0);
        var found = new ArrayList<String>();
        for (var method : type.methods) for (var node : method.instructions)
            if (node instanceof InvokeDynamicInsnNode site && site.bsm.getOwner().endsWith("LambdaMetafactory")) found.add(site.bsm.getName());
        return found;
    }

    /** Two listeners for texts and one for numbers in the game, and the first two of them in a mod. That one lies in another class. */
    private static String events(Path root) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            var host = new ClassWriter(0);
            host.visit(V17, ACC_PUBLIC, "mod/Host", null, "java/lang/Object", null);
            host.visitNestMember("mod/Type");
            zip.putNextEntry(new ZipEntry("mod/Host.class"));
            zip.write(host.toByteArray());
            for (String name : List.of("net/minecraft/Type", "mod/Type")) {
                var type = new ClassWriter(ClassWriter.COMPUTE_MAXS);
                type.visit(V17, ACC_PUBLIC, name, null, "java/lang/Object", null);
                if (name.startsWith("mod")) type.visitNestHost("mod/Host");
                var start = type.visitMethod(ACC_STATIC, "<clinit>", "()V", null, null);
                for (String event : name.startsWith("mod") ? List.of("String", "String") : List.of("String", "String", "Integer")) {
                    var body = new Handle(H_INVOKESTATIC, name, "on", "(Ljava/lang/" + event + ";)V", false);
                    start.visitInvokeDynamicInsn("accept", "()Ljava/util/function/Consumer;", new Handle(H_INVOKESTATIC, "java/lang/invoke/LambdaMetafactory", "metafactory",
                        "(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodType;Ljava/lang/invoke/MethodHandle;Ljava/lang/invoke/MethodType;)Ljava/lang/invoke/CallSite;", false),
                        Type.getType("(Ljava/lang/Object;)V"), body, Type.getType(body.getDesc()));
                    start.visitInsn(POP);
                }
                start.visitInsn(RETURN);
                start.visitMaxs(0, 0);
                for (String event : List.of("String", "Integer")) {
                    var on = type.visitMethod(ACC_PRIVATE | ACC_STATIC, "on", "(Ljava/lang/" + event + ";)V", null, null);
                    on.visitInsn(RETURN);
                    on.visitMaxs(0, 0);
                }
                zip.putNextEntry(new ZipEntry(name + ".class"));
                zip.write(type.toByteArray());
            }
        }
        String digest = Inputs.digest(bytes.toByteArray());
        Files.write(root.resolve(digest), bytes.toByteArray());
        return digest;
    }

    static void verify(Path root) throws Exception {
        for (int version : List.of(V1_8, V17)) {
            byte[] main = main(version), own = bytes(Own.class);
            String api = Type.getInternalName(Own.class);
            var bytes = new ByteArrayOutputStream();
            try (var zip = new ZipOutputStream(bytes)) {
                zip.putNextEntry(new ZipEntry(Startup.MAIN + ".class"));
                zip.write(main);
                zip.putNextEntry(new ZipEntry(api + ".class"));
                zip.write(own);
            }
            String digest = Inputs.digest(bytes.toByteArray());
            Files.write(root.resolve(digest), bytes.toByteArray());
            var inputs = new Inputs(root, new Inputs.Request(17, new Inputs.FileSpec(digest, digest), List.of()));
            var lambdas = new Lambdas(inputs, Map.of(Startup.MAIN, main));
            var expected = run(Map.of(Startup.MAIN, main, api, own));
            assert run(with(lambdas.classes, api, own)).equals(expected) : expected;
            // Only the serializable ones stay.
            var left = sites(lambdas.classes.get(Startup.MAIN));
            assert left.stream().allMatch("altMetafactory"::equals) : left;
            int calls = sites(main).size() - left.size();
            // The caller and one class less than its captured conversions need. The order also has the interface.
            assert lambdas.classes.size() == calls - 1 && lambdas.order.size() == calls;
            // With mods, two conversions share a class only if both have the same types. The host can come from elsewhere, so it stays as it is.
            assert run(with(new Lambdas(inputs).classes, api, own)).equals(expected);
            String events = events(root);
            var shared = new Lambdas(new Inputs(root, new Inputs.Request(17, new Inputs.FileSpec(events, events), List.of())));
            assert shared.classes.keySet().equals(Set.of("mod/Type", "mod/Type$axial$0", "mod/Type$axial$1", "net/minecraft/Type", "net/minecraft/Type$axial$0", "net/minecraft/Type$axial$1")) : shared.classes.keySet();
        }
    }
}
