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
    interface Job { Object run(int input); }

    static class Shared { static int value = 1; }
    static class First { static int value = Second.value + 1; static void touch() {} }
    static class Second { static int value = First.value + 1; static void touch() {} }
    static class Late { static final Object KEY = new Object(); static int run(int input) { return First.value; } }

    /** The platform side of these tests is one library. This class starts it. */
    static class Far { static Object value = Type.INT_TYPE; static Object run(int input) { return value; } }

    static class Left { static void run() { First.touch(); } }
    static class Apart { static int run() { return Shared.value; } }
    static class Idle { static Object run() { Job task = Far::run; return task; } }
    static class Busy { static Object run(Job other) { Job task = Far::run; return other.run(0); } }
    static class Handed { static Object run() { Supplier<Object> task = () -> Far.value; return task; } }
    static class Named { static Object run() { return new Object() { @Override public String toString() { return "" + Far.value; } }; } }
    static class Careful { static void run() { if (Shared.value > 9) throw new IllegalStateException("" + Far.value); } }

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

    static class Straight { static void main() { if (Shared.value > 1) Apart.run(); Left.run(); Far.run(0); } }
    static class Maybe { static void main() { if (Shared.value > 1) Left.run(); } }
    static class Caught { static void main() { try { Left.run(); } catch (IllegalStateException next) { Apart.run(); } } }
    static class Rethrown { static void main() { try { Left.run(); } catch (IllegalStateException last) { throw new Error(last); } } }

    static class Later implements Job { public Object run(int input) { return Far.value; } }
    static class Registry { static final Job TASK = make(); private static Job make() { return new Later(); } }
    static class User { static Object run() { return Registry.TASK.run(0); } }

    static class Local { static final int VALUE = Shared.value; static { Shared.value = 4; } }
    static class Abroad { static final Object VALUE = Type.INT_TYPE; }
    static class Asking { static void run() { Type.getType("I"); } }

    private static Overlap.Method method(Class<?> type) {
        var run = Arrays.stream(type.getDeclaredMethods()).filter(m -> m.getName().equals("run")).findFirst().orElseThrow();
        return new Overlap.Method(Type.getInternalName(type), "run" + Type.getMethodDescriptor(run));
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
        var inputs = new Inputs(root, new Inputs.Request(21, jar(root, types), List.of(), List.of(), null));
        var program = new Program(inputs);

        // Only what certainly runs counts as started.
        String first = Type.getInternalName(First.class), far = Type.getInternalName(Type.class);
        for (var type : List.of(Straight.class, Rethrown.class, Maybe.class, Caught.class))
            assert new Overlap(program).settle(List.of(first), new Overlap.Method(Type.getInternalName(type), "main()V")).isPresent()
                == (type == Straight.class || type == Rethrown.class) : type;

        // A package of its own is out of reach for a region that never enters it.
        for (var region : List.of(Apart.class, Left.class, Idle.class)) assert new Overlap(program).apart(far, method(region)) : region;
        for (var region : List.of(Busy.class, Handed.class, Named.class, Careful.class, Asking.class, User.class))
            assert !new Overlap(program).apart(far, method(region)) : region;
        for (String end : List.of("Left", "Far")) {
            var part = new Overlap(program);
            String owner = Type.getInternalName(Straight.class);
            var entry = entry(program, owner);
            part.until(owner, entry, call(entry, end));
            assert part.apart(far, Overlap.Method.of(owner, entry)) : end;
        }
        assert !new Overlap(program).apart(far, new Overlap.Method(Type.getInternalName(Straight.class), "main()V"));
        var foreign = new Overlap.Method(far, "getType(Ljava/lang/String;)" + Type.getDescriptor(Type.class));
        String known = Type.getInternalName(Known.class);
        assert new Overlap(program).apart(known, foreign) && !new Overlap(program).apart(known, method(Apart.class));
        assert new Overlap(program).apart(Type.getInternalName(Local.class), foreign);
        assert !new Overlap(program).apart(Type.getInternalName(Abroad.class), foreign);

        // An object keeps its behavior when the class that holds it started long ago.
        var overlap = new Overlap(program);
        overlap.settle(List.of(Type.getInternalName(Registry.class)), method(User.class));
        assert !overlap.apart(far, method(User.class));

        // An answer names every class that it depends on.
        overlap = new Overlap(program);
        overlap.settle(List.of(first), method(Left.class));
        assert overlap.types.equals(new TreeSet<>(List.of(Type.getInternalName(Left.class), Type.getInternalName(Second.class), first))) : overlap.types;

        // Nothing outside its own class may matter to an initializer that runs beside everything.
        var isolated = new Overlap(new Program(new Inputs(root, new Inputs.Request(21, jar(root, List.of(Entry.class)),
            List.of(), List.of(jar(root, types.stream().filter(type -> type != Entry.class).toList())), null))));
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
