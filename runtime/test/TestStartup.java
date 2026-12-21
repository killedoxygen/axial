package axial;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.function.Supplier;
import java.util.zip.*;
import org.objectweb.asm.Type;

/** Each region is ordinary code. The analysis reads its bytes and never runs it. */
final class TestStartup {
    interface Task { int run(int input); }

    static class Shared { static int value = 1; }
    static class First { static int value = Second.value + 1; static void touch() {} }
    static class Second { static int value = First.value + 1; static void touch() {} }
    static class Late { static final Object KEY = new Object(); static int run(int input) { return First.value; } }

    static class Left { static void run() { First.touch(); } }
    static class Right { static void run() { Second.touch(); } }
    static class Apart { static int run() { return Shared.value; } }
    static class Writer { static void run() { Shared.value = 2; } }
    static class Streams { static void run() { System.setErr(null); } }
    static class Printer { static void run() { System.err.println(); } }
    static class Idle { static Object run() { Task task = Late::run; return task; } }
    static class Busy { static int run(Task other) { Task task = Late::run; return other.run(0); } }
    static class Handed { static Object run() { Supplier<Object> task = () -> First.value; return task; } }
    static class Named { static Object run() { return new Object() { @Override public String toString() { return "" + First.value; } }; } }
    static class Careful { static void run() { if (Shared.value > 9) throw new IllegalStateException("" + First.value); } }
    static class Careless { static void run() { if (Shared.value > 9) throw new IllegalStateException("" + Second.value); } }

    static class Base { static int value = 1; }
    static class Entry extends Base {
        static void main() { Apart.run(); Late.run(new Leaf().run(1)); }
    }
    static class Leaf implements Task { public int run(int input) { return Shared.value; } }

    private static Overlap.Method method(Class<?> type) {
        var run = Arrays.stream(type.getDeclaredMethods()).filter(m -> m.getName().equals("run")).findFirst().orElseThrow();
        return new Overlap.Method(Type.getInternalName(type), "run" + Type.getMethodDescriptor(run));
    }

    private static Set<String> conflict(Overlap overlap, Class<?> first, Class<?> second) {
        return new HashSet<>(overlap.conflict(method(first), method(second)).orElse(List.of()));
    }

    static void verify(Path root) throws Exception {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            var types = new ArrayList<>(List.of(TestStartup.class.getDeclaredClasses()));
            types.add(Class.forName(TestStartup.class.getName() + "$Named$1", false, TestStartup.class.getClassLoader()));
            for (var type : types) {
                String name = Type.getInternalName(type) + ".class";
                zip.putNextEntry(new ZipEntry(name));
                try (var in = TestStartup.class.getResourceAsStream("/" + name)) { in.transferTo(zip); }
            }
        }
        String digest = Inputs.digest(bytes.toByteArray());
        Files.write(root.resolve(digest), bytes.toByteArray());
        var inputs = new Inputs(root, new Inputs.Request(21, "named", new Inputs.FileSpec(digest, digest), List.of(), List.of(), null, null));
        var program = new Program(inputs);

        String first = Type.getInternalName(First.class), second = Type.getInternalName(Second.class);
        var overlap = new Overlap(program);
        assert conflict(overlap, Left.class, Right.class).equals(Set.of(first, second));
        assert overlap.settle(List.of(first), method(Right.class)).isEmpty() == false;
        assert conflict(overlap, Left.class, Right.class).isEmpty();
        assert new Overlap(program).settle(List.of(first, second), method(Apart.class)).isEmpty();

        overlap = new Overlap(program);
        for (var pair : List.of(List.of(Left.class, Apart.class), List.of(Apart.class, Apart.class),
                List.of(Idle.class, Right.class), List.of(Streams.class, Apart.class), List.of(Careless.class, Careful.class)))
            assert conflict(overlap, pair.get(0), pair.get(1)).isEmpty() : pair;
        for (var type : List.of(Busy.class, Handed.class, Named.class, Careful.class)) {
            assert conflict(overlap, type, Right.class).equals(Set.of(first, second)) : type;
            assert conflict(overlap, Right.class, type).equals(Set.of(first, second)) : type;
        }
        assert !conflict(overlap, Writer.class, Apart.class).isEmpty() && !conflict(overlap, Apart.class, Writer.class).isEmpty();
        assert !conflict(overlap, Streams.class, Printer.class).isEmpty() && !conflict(overlap, Printer.class, Streams.class).isEmpty();

        var order = ClassOrder.from(inputs, Type.getInternalName(Entry.class), "main()V");
        assert order.equals(java.util.stream.Stream.of(Base.class, Entry.class, Apart.class, Shared.class, Task.class, Leaf.class,
            Late.class, First.class, Second.class).map(Type::getInternalName).toList()) : order;
    }
}
