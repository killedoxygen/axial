package axial;

import java.io.*;
import java.nio.file.*;
import java.util.*;
import java.util.function.Supplier;
import java.util.zip.*;
import org.objectweb.asm.Type;
import org.objectweb.asm.tree.*;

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

    static class Known { static final Object KEY = new Object(); }
    static class Lone { static final Object KEY = Known.KEY; static { System.getProperty("lone"); } }
    static class Reader { static final int VALUE = Shared.value; }
    static class Speaker { static { Shared.value = 3; } }
    static class Teller { static { System.err.println(); } }
    static class Risky { static { if (Known.KEY == null) throw new IllegalStateException("" + First.value); } }

    static class Base { static int value = 1; }
    static class Entry extends Base {
        static void main() { Apart.run(); Late.run(new Leaf().run(1)); }
    }
    static class Leaf implements Task { public int run(int input) { return Shared.value; } }

    static class Straight { static void main() { if (Shared.value > 1) Apart.run(); Left.run(); Late.run(0); } }
    static class Maybe { static void main() { if (Shared.value > 1) Left.run(); Late.run(0); } }
    static class Caught { static void main() { try { Left.run(); } catch (IllegalStateException next) { Apart.run(); } Late.run(0); } }
    static class Rethrown { static void main() { try { Left.run(); } catch (IllegalStateException last) { throw new Error(last); } Late.run(0); } }

    static class Later implements Task { public int run(int input) { return First.value; } }
    static class Registry { static final Task TASK = make(); private static Task make() { return new Later(); } }
    static class User { static int run() { return Registry.TASK.run(0); } }

    static class Local { static final int VALUE = Shared.value; static { Shared.value = 4; } }
    static class Abroad { static final Object VALUE = Type.INT_TYPE; }
    static class Asking { static void run() { Type.getType("I"); } }

    private static Overlap.Method method(Class<?> type) {
        var run = Arrays.stream(type.getDeclaredMethods()).filter(m -> m.getName().equals("run")).findFirst().orElseThrow();
        return new Overlap.Method(Type.getInternalName(type), "run" + Type.getMethodDescriptor(run));
    }

    private static Set<String> conflict(Overlap overlap, Class<?> first, Class<?> second) {
        return new HashSet<>(overlap.conflict(method(first), method(second)).orElse(List.of()));
    }

    /** The analysis of what follows the part of an entry method that ends with this call. */
    private static Overlap after(Program program, Class<?> type, String last) {
        var overlap = new Overlap(program);
        String owner = Type.getInternalName(type);
        var entry = entry(program, owner);
        overlap.after(owner, entry, call(entry, last));
        return overlap;
    }

    private static MethodNode entry(Program program, String owner) {
        return program.code(owner).methods.stream().filter(m -> m.name.equals("main")).findFirst().orElseThrow();
    }

    private static MethodInsnNode call(MethodNode method, String owner) {
        for (var node : method.instructions) if (node instanceof MethodInsnNode call && call.owner.endsWith("$" + owner)) return call;
        throw new AssertionError(owner);
    }

    private static Inputs.FileSpec jar(Path root, Collection<Class<?>> types) throws IOException {
        var bytes = new ByteArrayOutputStream();
        try (var zip = new ZipOutputStream(bytes)) {
            for (var type : types) {
                String name = Type.getInternalName(type) + ".class";
                zip.putNextEntry(new ZipEntry(name));
                try (var in = TestStartup.class.getResourceAsStream("/" + name)) { in.transferTo(zip); }
            }
        }
        String digest = Inputs.digest(bytes.toByteArray());
        Files.write(root.resolve(digest), bytes.toByteArray());
        return new Inputs.FileSpec(digest, digest);
    }

    static void verify(Path root) throws Exception {
        var types = new ArrayList<>(List.of(TestStartup.class.getDeclaredClasses()));
        types.add(Class.forName(TestStartup.class.getName() + "$Named$1", false, TestStartup.class.getClassLoader()));
        types.add(Type.class);
        var inputs = new Inputs(root, new Inputs.Request(21, "named", jar(root, types), List.of(), List.of(), null, null));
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

        // Only what certainly ran before an instruction is out of the way there.
        for (var type : List.of(Straight.class, Rethrown.class)) assert conflict(after(program, type, "Late"), Left.class, Right.class).isEmpty() : type;
        for (var type : List.of(Maybe.class, Caught.class))
            assert conflict(after(program, type, "Late"), Left.class, Right.class).equals(Set.of(first, second)) : type;
        for (String end : List.of("Left", "Late")) {
            var part = new Overlap(program);
            String owner = Type.getInternalName(Straight.class);
            var entry = entry(program, owner);
            part.until(owner, entry, call(entry, end));
            assert part.conflict(Overlap.Method.of(owner, entry), method(Right.class)).isPresent() == end.equals("Late") : end;
        }

        // An object keeps its behavior when the class that holds it started long ago.
        overlap = new Overlap(program);
        overlap.settle(List.of(Type.getInternalName(Registry.class)), method(User.class));
        assert conflict(overlap, User.class, Right.class).equals(Set.of(first, second));

        // An answer names every class that it depends on.
        overlap = new Overlap(program);
        assert !conflict(overlap, Left.class, Right.class).isEmpty();
        assert overlap.types.equals(new TreeSet<>(List.of(Type.getInternalName(Left.class), Type.getInternalName(Right.class), first, second))) : overlap.types;

        // A package of its own is out of reach for a region that never enters it.
        String other = Type.getInternalName(Type.class), known = Type.getInternalName(Known.class);
        for (var region : List.of(Apart.class, Asking.class))
            assert new Overlap(program).apart(other, method(region)) == (region == Apart.class) : region;
        var foreign = new Overlap.Method(other, "getType(Ljava/lang/String;)" + Type.getDescriptor(Type.class));
        assert new Overlap(program).apart(known, foreign) && !new Overlap(program).apart(known, method(Apart.class));
        assert new Overlap(program).apart(Type.getInternalName(Local.class), foreign);
        assert !new Overlap(program).apart(Type.getInternalName(Abroad.class), foreign);

        // Nothing outside its own class may matter to an initializer that runs beside everything.
        var isolated = new Overlap(new Program(new Inputs(root, new Inputs.Request(21, "named", jar(root, List.of(Entry.class)),
            List.of(), List.of(jar(root, types.stream().filter(type -> type != Entry.class).toList())), null, null))));
        assert !isolated.isolated(Type.getInternalName(Lone.class));
        for (var type : List.of(Known.class, Shared.class)) isolated.settle(List.of(Type.getInternalName(type)),
            new Overlap.Method(Type.getInternalName(type), "<clinit>()V"));
        assert isolated.isolated(Type.getInternalName(Lone.class)) && !overlap.isolated(Type.getInternalName(Lone.class));
        for (var type : List.of(Reader.class, Speaker.class, Teller.class, Risky.class, First.class))
            assert !isolated.isolated(Type.getInternalName(type)) : type;

        var order = ClassOrder.from(inputs, Type.getInternalName(Entry.class), "main()V");
        assert order.equals(java.util.stream.Stream.of(Base.class, Entry.class, Apart.class, Shared.class, Task.class, Leaf.class,
            Late.class, First.class, Second.class).map(Type::getInternalName).toList()) : order;
    }
}
